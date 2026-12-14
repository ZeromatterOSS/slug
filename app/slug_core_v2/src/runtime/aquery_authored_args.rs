//! Exact authored Spawn call operands and options. No Args callback is evaluated here.

use slug_analysis_v2::ConfiguredAction;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedScalarValue;
use slug_build_api_v2::RetainedVectorArg;
use slug_build_api_v2::RetainedVectorOptions;
use slug_build_api_v2::RetainedVectorSource;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimits;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptVerb;
use slug_query_v2::receipt::GraphReceiptWriter;
use slug_query_v2::receipt::WrittenGraphValue;

use super::super::aquery_file_action_fields::write_field_artifact_reference;
use super::BuildCommandEvaluation;
use super::MAX_ACTIONS;

pub(super) const SECTION: &str = "aquery_authored_args";
type Written = Result<WrittenGraphValue, GraphReceiptError>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub(super) enum BlockedRecipe {
    FileDepset,
    EmptyDepset,
    StringDepset,
    IntegerDepset,
    OtherDepset,
    MappedSequence,
    MappedDepset,
    WorkspaceStatus,
}

pub(super) const BLOCKED_RECIPE_KEYS: [&str; 8] = [
    "file_depset_origin_unknown",
    "empty_depset_origin_unknown",
    "string_depset",
    "integer_depset",
    "other_depset",
    "map_each_sequence",
    "map_each_depset",
    "workspace_status_argument",
];

pub(super) const BLOCKER_GROUPS: usize = BLOCKED_RECIPE_KEYS.len() + 1;
const _: () = assert!(BLOCKED_RECIPE_KEYS.len() <= u8::BITS as usize);

#[derive(Clone, Copy, Default)]
pub(super) struct RecipeBlockers {
    first: Option<BlockedRecipe>,
    seen: u8,
}

impl RecipeBlockers {
    fn note(&mut self, reason: BlockedRecipe) {
        self.first.get_or_insert(reason);
        self.seen |= 1 << reason as usize;
    }

    pub(super) fn blocked(self) -> Option<(BlockedRecipe, usize)> {
        let first = self.first?;
        let group = if self.seen.is_power_of_two() {
            first as usize
        } else {
            // All actions with more than one distinct blocker share this bin.
            BLOCKER_GROUPS - 1
        };
        Some((first, group))
    }
}

impl BlockedRecipe {
    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::FileDepset
            | Self::EmptyDepset
            | Self::StringDepset
            | Self::IntegerDepset
            | Self::OtherDepset => "retained_args_depset",
            Self::MappedSequence => "map_each_sequence",
            Self::MappedDepset => "map_each_depset",
            Self::WorkspaceStatus => "workspace_status_argument",
        }
    }
}

pub(super) fn capture<'a>(
    evaluation: &'a BuildCommandEvaluation,
    visits: usize,
    bytes: usize,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    mut observe: impl FnMut(u32, &'a ConfiguredAction, RecipeBlockers),
) -> Result<GraphReceiptWriter, (Option<u32>, GraphReceiptError)> {
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Aquery,
        SECTION,
        GraphReceiptLimits::new(MAX_ACTIONS, visits, bytes, 16),
    )
    .map_err(|error| (None, error))?;
    for (ordinal, action) in evaluation
        .analyses()
        .flat_map(|node| node.actions())
        .enumerate()
    {
        let Some(spawn) = action.spawn_spec() else {
            continue;
        };
        let segments = spawn.command_line().segments();
        let mut omission = RecipeBlockers::default();
        let result = writer.record(1, |row| {
            row.field(1, |value| value.u32(ordinal as u32))?;
            row.field(2, |value| {
                value.sequence(segments.len(), |items| {
                    for segment in segments {
                        items.item(|value| match segment {
                            // The action-fields receipt already owns the ordered literal bytes.
                            RetainedCommandLineSegment::LiteralRun(_) => value.absent(),
                            RetainedCommandLineSegment::ArgsSnapshot(snapshot) => {
                                value.present(|value| {
                                    let calls = snapshot.recipe().calls();
                                    value.sequence(calls.len(), |items| {
                                        for call in calls {
                                            items.item(|value| {
                                                write_call(value, call, coordinate, &mut omission)
                                            })?;
                                        }
                                        Ok(())
                                    })
                                })
                            }
                        })?;
                    }
                    Ok(())
                })
            })?;
            row.field(3, |value| match spawn.unused_inputs_list() {
                None => value.absent(),
                Some(artifact) => {
                    value.present(|value| write_artifact(value, artifact, coordinate, &mut omission))
                }
            })
        });
        result.map_err(|error| (Some(ordinal as u32), error))?;
        observe(ordinal as u32, action, omission);
    }
    writer.finished_usage().map_err(|error| (None, error))?;
    Ok(writer)
}

fn write_call(
    value: GraphReceiptValue<'_>,
    call: &RetainedArgCall,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    omission: &mut RecipeBlockers,
) -> Written {
    match call {
        RetainedArgCall::Scalar(arg) => value.record(1, |row| {
            let (name, atom, format) = arg.authored_parts();
            row.field(1, |value| optional_text(value, name))?;
            row.field(2, |value| write_scalar(value, atom, coordinate, omission))?;
            row.field(3, |value| optional_text(value, format))
        }),
        RetainedArgCall::AddAll(arg) => write_vector(value, 4, arg, coordinate, omission),
        RetainedArgCall::AddJoined(arg) => write_vector(value, 5, arg, coordinate, omission),
    }
}

fn write_vector(
    value: GraphReceiptValue<'_>,
    tag: u16,
    arg: &RetainedVectorArg,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    omission: &mut RecipeBlockers,
) -> Written {
    value.record(tag, |row| {
        write_vector_options(row, arg.options())?;
        row.field(3, |value| match arg.source() {
            RetainedVectorSource::Sequence(values) => value.record(1, |row| {
                row.field(1, |value| {
                    value.sequence(values.len(), |items| {
                        for atom in values.iter() {
                            items.item(|value| write_scalar(value, atom, coordinate, omission))?;
                        }
                        Ok(())
                    })
                })
            }),
            // Distinct typed omissions. No allocation addresses, flattened
            // values, evaluated callback outputs or rendered Debug strings.
            RetainedVectorSource::Depset(depset) => {
                // The retained wrapper carries element type, but cannot distinguish
                // raw evaluator depsets from restored or unwrapped originals.
                omission.note(match depset.element_type() {
                    AnalysisValueType::Artifact => BlockedRecipe::FileDepset,
                    AnalysisValueType::Empty => BlockedRecipe::EmptyDepset,
                    AnalysisValueType::String => BlockedRecipe::StringDepset,
                    AnalysisValueType::Integer => BlockedRecipe::IntegerDepset,
                    _ => BlockedRecipe::OtherDepset,
                });
                value.record(2, |row| row.field(1, |value| value.absent()))
            }
            RetainedVectorSource::EvaluatorFileDepset(_) => {
                omission.note(BlockedRecipe::FileDepset);
                value.record(2, |row| row.field(1, |value| value.absent()))
            }
            RetainedVectorSource::Mapped { inputs, .. } => value.record(3, |row| {
                row.field(1, |value| match inputs {
                    RetainedArgsInputs::Sequence(values) => {
                        omission.note(BlockedRecipe::MappedSequence);
                        value.present(|value| value.u64(values.len() as u64))
                    }
                    RetainedArgsInputs::Depset(_) | RetainedArgsInputs::PublishedDepset(_) => {
                        omission.note(BlockedRecipe::MappedDepset);
                        value.absent()
                    }
                })
            }),
        })
    })
}

// Tags 4 and 5 use a fixed presence mask and keep supplied strings in slot
// order. A present empty string is distinct from an absent option.
fn write_vector_options(
    row: &mut GraphReceiptRecord<'_>,
    options: &RetainedVectorOptions,
) -> Result<(), GraphReceiptError> {
    let strings = [
        options.arg_name.as_deref(),
        options.format_each.as_deref(),
        options.before_each.as_deref(),
        options.join_with.as_deref(),
        options.format_joined.as_deref(),
        options.terminate_with.as_deref(),
    ];
    let mut flags = u32::from(options.omit_if_empty)
        | (u32::from(options.uniquify) << 1)
        | (u32::from(options.expand_directories) << 2);
    for (slot, option) in strings.iter().enumerate() {
        flags |= u32::from(option.is_some()) << (slot + 3);
    }
    row.field(1, |value| value.u32(flags))?;
    row.field(2, |value| {
        let strings = strings.into_iter().flatten();
        value.sequence(strings.clone().count(), |items| {
            for text in strings {
                items.item(|value| value.text(text))?;
            }
            Ok(())
        })
    })
}

fn write_scalar(
    value: GraphReceiptValue<'_>,
    atom: &RetainedScalarValue,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    omission: &mut RecipeBlockers,
) -> Written {
    match atom {
        RetainedScalarValue::String(text) => {
            value.record(1, |row| row.field(1, |value| value.text(text)))
        }
        RetainedScalarValue::Integer(text) => {
            value.record(2, |row| row.field(1, |value| value.text(text)))
        }
        RetainedScalarValue::Artifact(artifact) => value.record(3, |row| {
            row.field(1, |value| write_artifact(value, artifact, coordinate, omission))
        }),
    }
}

fn write_artifact(
    value: GraphReceiptValue<'_>,
    artifact: &AnalysisArtifact,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    omission: &mut RecipeBlockers,
) -> Written {
    if matches!(artifact, AnalysisArtifact::WorkspaceStatus(_)) {
        // Status input roles are covered separately in aquery_declarations.
        omission.note(BlockedRecipe::WorkspaceStatus);
        return value.absent();
    }
    value.present(|value| write_field_artifact_reference(value, artifact, coordinate))
}

fn optional_text(value: GraphReceiptValue<'_>, text: Option<&str>) -> Written {
    match text {
        Some(text) => value.present(|value| value.text(text)),
        None => value.absent(),
    }
}

#[test]
fn authored_artifact_uses_only_exact_declared_coordinates() {
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::ActionOutputKind;
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_identity_v2::CanonicalLabel;
    use slug_query_v2::receipt::GraphReceiptLimit;

    let root = crate::runtime::configured_output::test_root();
    let derived = |label, kind| AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse(label).unwrap(),
            root.configuration().canonical_bytes(),
        ),
        output: ActionOutput::new(root.clone(), "shared-path", kind),
    };
    let expected = derived("@@//:owner", ActionOutputKind::File);
    let other_owner = derived("@@//:other", ActionOutputKind::File);
    let other_kind = derived("@@//:owner", ActionOutputKind::Directory);
    let full_budget = 2 * root.configuration().canonical_bytes().len() + 1024;
    let emit = |artifact, reference, budget| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            SECTION,
            GraphReceiptLimits::new(1, 128, budget, 16),
        )?;
        let mut omission = RecipeBlockers::default();
        writer.record(1, |row| {
            row.field(1, |value| {
                write_artifact(
                    value,
                    artifact,
                    &|candidate| (candidate == &expected).then_some(reference).flatten(),
                    &mut omission,
                )
            })
        })?;
        assert!(omission.blocked().is_none());
        writer.finish()
    };

    let coordinate = Some((7, 2));
    let compact = emit(&expected, coordinate, full_budget).unwrap();
    let full = emit(&expected, None, full_budget).unwrap();
    assert!(compact.encoded_bytes < full.encoded_bytes);
    assert_ne!(
        compact.sha256,
        emit(&expected, Some((7, 3)), full_budget).unwrap().sha256
    );
    assert_eq!(
        emit(&expected, coordinate, compact.encoded_bytes).unwrap().sha256,
        compact.sha256
    );
    assert!(matches!(
        emit(&expected, coordinate, compact.encoded_bytes - 1),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))
    ));
    for artifact in [&other_owner, &other_kind] {
        assert_eq!(
            emit(artifact, coordinate, full_budget).unwrap().sha256,
            emit(artifact, None, full_budget).unwrap().sha256
        );
    }
}

#[test]
fn authored_args_differ_when_equal_rendered_words_hide_options_or_types() {
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::RetainedArgsDepset;
    use slug_build_api_v2::RetainedArgsRecipe;
    use slug_build_api_v2::RetainedParamFileFormat;
    use slug_build_api_v2::RetainedScalarArg;
    use slug_identity_v2::CanonicalLabel;

    let digest_calls = |calls| {
        let recipe = RetainedArgsRecipe::new(calls, RetainedParamFileFormat::Multiline);
        let words = recipe.render().unwrap();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            SECTION,
            GraphReceiptLimits::new(3, 96, 4096, 16),
        )
        .unwrap();
        let mut omission = RecipeBlockers::default();
        for call in recipe.calls() {
            writer
                .record(1, |row| {
                    row.field(1, |value| write_call(value, call, &|_| None, &mut omission))
                })
                .unwrap();
        }
        (words, writer.finish().unwrap().sha256, omission.blocked())
    };
    let digest = |call| digest_calls(vec![call]);
    let literal =
        |value| RetainedArgCall::Scalar(RetainedScalarArg::new(None::<&str>, value, None::<&str>));
    let text = digest(literal(RetainedScalarValue::String("42".into())));
    let integer = digest(literal(RetainedScalarValue::Integer("42".into())));
    assert_eq!(text.0, integer.0);
    assert_ne!(text.1, integer.1);
    assert_eq!((text.2, integer.2), (None, None));
    let vector = |source, uniquify| {
        RetainedArgCall::AddAll(RetainedVectorArg::new(
            source,
            RetainedVectorOptions {
                arg_name: None,
                format_each: None,
                before_each: None,
                join_with: None,
                format_joined: None,
                omit_if_empty: true,
                uniquify,
                expand_directories: false,
                terminate_with: None,
            },
        ))
    };
    let sequence =
        || RetainedVectorSource::Sequence(vec![RetainedScalarValue::String("42".into())].into());
    let first = digest(vector(sequence(), false));
    let second = digest(vector(sequence(), true));
    assert_eq!(first.0, second.0);
    assert_ne!(first.1, second.1);
    assert_eq!((first.2, second.2), (None, None));

    let empty_sequence = digest(vector(
        RetainedVectorSource::Sequence(Vec::new().into()),
        false,
    ));
    let empty = RetainedArgsDepset::new(AnalysisDepset::empty(DepsetOrder::Default)).unwrap();
    let empty_call = || vector(RetainedVectorSource::Depset(empty.clone()), false);
    let depset = digest(empty_call());
    assert_eq!(empty_sequence.0, depset.0);
    assert_eq!(empty_sequence.2, None);
    assert_eq!(depset.2, Some((BlockedRecipe::EmptyDepset, BlockedRecipe::EmptyDepset as usize)));

    let file = AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//:input").unwrap(),
    ));
    let files = AnalysisDepset::new(DepsetOrder::Default, vec![file], Vec::new()).unwrap();
    let files = RetainedArgsDepset::new(files).unwrap();
    let file_call = || vector(RetainedVectorSource::Depset(files.clone()), false);
    let files = digest(file_call());
    assert_eq!(
        files.1, depset.1,
        "the census must not change the authored digest"
    );
    let file_only = Some((BlockedRecipe::FileDepset, BlockedRecipe::FileDepset as usize));
    assert_eq!(files.2, file_only);
    assert_eq!(digest_calls(vec![file_call(), file_call()]).2, file_only);
    assert_eq!(
        digest_calls(vec![file_call(), empty_call(), file_call()]).2,
        Some((BlockedRecipe::FileDepset, BLOCKER_GROUPS - 1))
    );
}

#[test]
fn compact_authored_vector_options_preserve_presence_and_exact_visit_limits() {
    use slug_query_v2::receipt::GraphReceiptLimit;

    let baseline = RetainedVectorOptions {
        arg_name: None,
        format_each: None,
        before_each: None,
        join_with: None,
        format_joined: None,
        omit_if_empty: true,
        uniquify: false,
        expand_directories: false,
        terminate_with: None,
    };
    let emit = |options: &RetainedVectorOptions, visits| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            SECTION,
            GraphReceiptLimits::new(1, visits, 1024, 8),
        )?;
        writer.record(4, |row| write_vector_options(row, options))?;
        writer.finish()
    };
    let empty = emit(&baseline, 96).unwrap();
    let mut digests = std::collections::BTreeSet::from([empty.sha256]);
    assert!(empty.visits < 19);
    assert_eq!(emit(&baseline, empty.visits).unwrap().sha256, empty.sha256);
    assert!(matches!(
        emit(&baseline, empty.visits - 1),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
    ));
    for slot in 0..6 {
        let mut options = baseline.clone();
        let string = match slot {
            0 => &mut options.arg_name,
            1 => &mut options.format_each,
            2 => &mut options.before_each,
            3 => &mut options.join_with,
            4 => &mut options.format_joined,
            _ => &mut options.terminate_with,
        };
        *string = Some("".into());
        assert!(digests.insert(emit(&options, 96).unwrap().sha256));
    }
    for options in [
        RetainedVectorOptions {
            omit_if_empty: false,
            ..baseline.clone()
        },
        RetainedVectorOptions {
            uniquify: true,
            ..baseline.clone()
        },
        RetainedVectorOptions {
            expand_directories: true,
            ..baseline
        },
    ] {
        assert!(digests.insert(emit(&options, 96).unwrap().sha256));
    }
}
