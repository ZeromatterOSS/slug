//! Pinned Cargo runfiles Args input and ordered provider File proofs.

use std::fmt::Write as _;
use std::path::Path;

use slug_analysis_v2::ConfiguredAction;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_analysis_v2::starlark_rule::configured_rule_default_runfiles_pair;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::ArtifactInputSource;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedParamFileFormat;
use slug_build_api_v2::RetainedScalarValue;
use slug_build_api_v2::RetainedVectorOptions;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::SpawnSpec;
use slug_build_api_v2::analysis_value::owner_witness::WitnessBudget;
use slug_build_api_v2::analysis_value::owner_witness::WitnessError;
use slug_build_api_v2::args_mapper::RetainedPublishedArgsDepset;
use slug_build_api_v2::published_value::FunctionOwnerDomain;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptWriter;

use super::super::aquery_file_action_fields::write_field_artifact_reference;
use super::super::configured_receipt::write_label;
use super::plain_file_owner;

pub(super) const FAMILY: &str = "CargoBuildScriptRun";
const OPERAND_SUPPLEMENT: u16 = 5;
const MAX_SLOTS: usize = 64;
const MAX_SCRIPT_CALLS: usize = 128;
const MAX_PROJECTION_SCRATCH: usize = 64 << 10;
const PROVIDER_ATTRIBUTES: [&str; 2] = ["script", "data_runfiles"];
const VISITS: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Visits);
const BYTES: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Bytes);
const SOURCE_MEMBER: &str = "cargo/private/cargo_build_script.bzl";
// rules_rust 0.73.0, tracked archive member.
const SOURCE_SHA256: [u8; 32] = [
    0x61, 0x47, 0xdf, 0x93, 0x87, 0x23, 0xec, 0x58, 0xce, 0xf6, 0x46, 0x16, 0x98, 0x14, 0xc8, 0x5a,
    0x72, 0xfa, 0x0f, 0x74, 0x08, 0x04, 0x71, 0x75, 0x6e, 0x3c, 0x18, 0x91, 0xd0, 0x2f, 0x46, 0x30,
];

// Wire order for map_each_depset_only.cargo.dispositions.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum Disposition {
    RecipeShape,
    MapperShape,
    OperandShape,
    InputShape,
    SlotLimit,
    Missing,
    Ambiguous,
    RootNode,
    RootOccurrence,
    ChildNode,
    ChildOccurrence,
}

#[derive(Default)]
pub(super) struct Census {
    dispositions: [u32; Disposition::ChildOccurrence as usize + 1],
    native_only: u32,
    operand_proofs: [u32; 2],
}

impl Census {
    pub(super) fn note_operand_proof(&mut self, committed: bool) {
        self.operand_proofs[0] += 1;
        self.operand_proofs[1] += u32::from(committed);
    }

    pub(super) fn observe(
        &mut self,
        spawn: &SpawnSpec,
        ordinal: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    ) {
        let disposition = self.classify(spawn, ordinal, coordinate);
        self.dispositions[disposition as usize] += 1;
    }

    pub(super) fn append(&self, output: &mut String, end_limit: usize) {
        if self.dispositions.iter().all(|&count| count == 0) {
            return;
        }
        output.push_str(r#","cargo":{"dispositions":["#);
        for (slot, count) in self.dispositions.iter().enumerate() {
            if slot != 0 {
                output.push(',');
            }
            write!(output, "{count}").unwrap();
        }
        write!(output, r#"],"native_only":{}"#, self.native_only).unwrap();
        let [attempted, committed] = self.operand_proofs;
        if attempted != 0 {
            let base = output.len();
            write!(output, r#","operand_proofs":[{attempted},{committed}]"#).unwrap();
            if output.len() + 1 > end_limit {
                output.truncate(base);
            }
        }
        output.push('}');
    }

    fn classify(
        &mut self,
        spawn: &SpawnSpec,
        ordinal: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    ) -> Disposition {
        let Some((inputs, mapper)) = manifest_call(spawn, ordinal, coordinate) else {
            return Disposition::RecipeShape;
        };
        if !pinned_mapper_header(mapper) {
            return Disposition::MapperShape;
        }
        let (mapped, native_only) = match inputs {
            RetainedArgsInputs::PublishedDepset(input) => (input.depset(), false),
            RetainedArgsInputs::Depset(input) => (input, true),
            RetainedArgsInputs::Sequence(_) => return Disposition::OperandShape,
        };
        // Canonically empty depsets cannot identify the authored occurrence.
        if mapped.element_type() != AnalysisValueType::Artifact {
            return Disposition::OperandShape;
        }
        self.native_only += u32::from(native_only);
        let [ArtifactInputSource::Depset(root)] = spawn.inputs().sources() else {
            return Disposition::InputShape;
        };
        input_binding(root.retained_depset(), mapped)
    }
}

fn manifest_call<'a>(
    spawn: &'a SpawnSpec,
    ordinal: u32,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
) -> Option<(&'a RetainedArgsInputs, &'a PublishedValueRef)> {
    let [
        RetainedCommandLineSegment::ArgsSnapshot(script),
        RetainedCommandLineSegment::ArgsSnapshot(manifest),
    ] = spawn.command_line().segments()
    else {
        return None;
    };
    let policy = manifest.param_file()?;
    if script.param_file().is_some()
        || !policy.use_always()
        || policy.flag_format() != "--cargo_manifest_args=@%s"
        || manifest.recipe().write_format() != RetainedParamFileFormat::Shell
    {
        return None;
    }
    let [
        RetainedArgCall::AddAll(directory),
        RetainedArgCall::Scalar(retain),
        RetainedArgCall::AddAll(mapped),
    ] = manifest.recipe().calls()
    else {
        return None;
    };
    let RetainedVectorSource::Sequence(values) = directory.source() else {
        return None;
    };
    let [RetainedScalarValue::Artifact(artifact @ AnalysisArtifact::Derived { output, .. })] =
        values.as_ref()
    else {
        return None;
    };
    // The published action declares the runfiles directory in output slot six.
    if output.kind() != ActionOutputKind::Directory
        || coordinate(artifact) != Some((ordinal, 6))
        || !default_vector(directory.options(), false)
        || !matches!(
            retain.authored_parts(),
            (None, RetainedScalarValue::String(_), None)
        )
        || !default_vector(mapped.options(), true)
    {
        return None;
    }
    let RetainedVectorSource::Mapped { inputs, mapper, .. } = mapped.source() else {
        return None;
    };
    Some((inputs, mapper.published_callable()))
}

fn default_vector(options: &RetainedVectorOptions, expand_directories: bool) -> bool {
    options.arg_name.is_none()
        && options.format_each.is_none()
        && options.before_each.is_none()
        && options.join_with.is_none()
        && options.format_joined.is_none()
        && options.terminate_with.is_none()
        && options.omit_if_empty
        && !options.uniquify
        && options.expand_directories == expand_directories
}

fn pinned_mapper_header(root: &PublishedValueRef) -> bool {
    let PublishedNode::Function(function) = root.node() else {
        return false;
    };
    let code = &function.code;
    let source = code.source.data();
    let label = &source.root.label;
    let repo = label.package().repo();
    root.original_slot().is_some()
        && function.symbol.owner().domain() == FunctionOwnerDomain::ConfiguredRule
        && code.name == "_runfiles_map"
        && (code.definition.start, code.definition.end) == (12_535, 12_553)
        && repo.as_str() == "rules_rust+"
        && label.package().package().as_str() == "cargo/private"
        && label.target().as_str() == "cargo_build_script.bzl"
        && source.root.source.archive_coordinate() == Some((repo, Path::new(SOURCE_MEMBER)))
        // The loader puts the defining module first in both its raw and
        // effective source tables. Match that exact row without scanning.
        && source.reachable.first().is_some_and(|row| {
            row.source_digest == SOURCE_SHA256 && row.identity == source.root
        })
}

fn input_binding(root: &AnalysisDepset, mapped: &AnalysisDepset) -> Disposition {
    input_binding_slot(root, mapped).0
}

fn input_binding_slot(
    root: &AnalysisDepset,
    mapped: &AnalysisDepset,
) -> (Disposition, Option<usize>) {
    let mapped_node = mapped.node_identity();
    let mut found = if root.shares_occurrence_with(mapped) {
        let binding = if root.node_identity() == mapped_node {
            Disposition::RootNode
        } else {
            Disposition::RootOccurrence
        };
        Some((binding, None))
    } else {
        None
    };
    if !root.has_implicit_direct_successors() {
        let children = root.successors();
        if children.len() > MAX_SLOTS {
            return (Disposition::SlotLimit, None);
        }
        for (index, slot) in children.enumerate() {
            let AnalysisDepsetSuccessor::Transitive(child) = slot else {
                continue;
            };
            if !child.shares_occurrence_with(mapped) {
                continue;
            }
            let disposition = if child.node_identity() == mapped_node {
                Disposition::ChildNode
            } else {
                Disposition::ChildOccurrence
            };
            if found.replace((disposition, Some(index))).is_some() {
                return (Disposition::Ambiguous, None);
            }
        }
    }
    found.unwrap_or((Disposition::Missing, None))
}

// The ordinary authored record binds the other calls and options. This
// supplement closes only the operand at Args segment 1, call 2, and the raw
// input and provider paths that denote the same authored File occurrence.
type ProviderFiles<'a> = (&'a ConfiguredTargetKey, &'a AnalysisDepset);

struct BoundOperand<'a> {
    mapped: &'a RetainedPublishedArgsDepset,
    input: (Disposition, Option<usize>),
    providers: [ProviderFiles<'a>; 2],
}

fn charge(budget: &mut WitnessBudget, visits: usize) -> Result<(), GraphReceiptError> {
    budget.charge(visits, 0).map_err(|_| VISITS)
}

fn bind_operand<'a>(
    action: &'a ConfiguredAction,
    ordinal: u32,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    budget: &mut WitnessBudget,
) -> Result<BoundOperand<'a>, GraphReceiptError> {
    charge(budget, 6)?;
    let spawn = action
        .spawn_spec()
        .filter(|spawn| spawn.mnemonic() == FAMILY)
        .ok_or(GraphReceiptError::Unsupported("cargo_spawn"))?;
    let (inputs, mapper) = manifest_call(spawn, ordinal, coordinate)
        .ok_or(GraphReceiptError::Unsupported("cargo_recipe_shape"))?;
    if !pinned_mapper_header(mapper) {
        return Err(GraphReceiptError::Unsupported("cargo_mapper_shape"));
    }
    let PublishedNode::Function(function) = mapper.node() else {
        return Err(GraphReceiptError::Unsupported("cargo_mapper_shape"));
    };
    let [RetainedCommandLineSegment::ArgsSnapshot(script), _] = spawn.command_line().segments()
    else {
        return Err(GraphReceiptError::Unsupported("cargo_recipe_shape"));
    };
    let calls = script.recipe().calls();
    if calls.len() > MAX_SCRIPT_CALLS {
        return Err(VISITS);
    }
    charge(budget, calls.len())?;
    if calls.iter().any(|call| {
        matches!(call,
            RetainedArgCall::AddAll(vector) | RetainedArgCall::AddJoined(vector)
                if matches!(vector.source(), RetainedVectorSource::Mapped { .. })
        )
    }) {
        return Err(GraphReceiptError::Unsupported("cargo_recipe_shape"));
    }
    let RetainedArgsInputs::PublishedDepset(mapped) = inputs else {
        return Err(GraphReceiptError::Unsupported("cargo_mapped_original"));
    };
    let [ArtifactInputSource::Depset(declared)] = spawn.inputs().sources() else {
        return Err(GraphReceiptError::Unsupported("cargo_action_input_shape"));
    };
    let declared = declared.retained_depset();
    let slots = if declared.has_implicit_direct_successors() {
        0
    } else {
        declared.successors().len()
    };
    charge(budget, 1 + slots.min(MAX_SLOTS))?;
    let input = input_binding_slot(declared, mapped.depset());
    match input {
        (Disposition::RootNode, None) | (Disposition::ChildNode, Some(_)) => {}
        (Disposition::RootOccurrence, None) => {
            validate_projection(mapped.original(), declared, budget)?;
        }
        (Disposition::ChildOccurrence, Some(index)) => {
            charge(budget, 1 + index)?;
            let Some(AnalysisDepsetSuccessor::Transitive(child)) = declared.successors().nth(index)
            else {
                return Err(GraphReceiptError::Unsupported("cargo_action_input_binding"));
            };
            validate_projection(mapped.original(), &child, budget)?;
        }
        (Disposition::SlotLimit, _) => return Err(VISITS),
        _ => return Err(GraphReceiptError::Unsupported("cargo_action_input_binding")),
    }
    let providers = configured_rule_default_runfiles_pair(
        function.symbol.owner(),
        action.context().owner(),
        PROVIDER_ATTRIBUTES,
        budget,
    )
    .map_err(|error| match error {
        WitnessError::Limit => VISITS,
        _ => GraphReceiptError::Unsupported("cargo_provider_authority"),
    })?;
    join_provider_slots(
        mapped.original(),
        mapped.depset(),
        providers.map(|(_, files)| files),
        budget,
    )?;
    Ok(BoundOperand {
        mapped,
        input,
        providers,
    })
}

fn join_provider_slots(
    root: &PublishedValueRef,
    mapped: &AnalysisDepset,
    providers: [&AnalysisDepset; 2],
    budget: &mut WitnessBudget,
) -> Result<(), GraphReceiptError> {
    const SHAPE: GraphReceiptError = GraphReceiptError::Unsupported("cargo_provider_shape");
    const EDGES: GraphReceiptError = GraphReceiptError::Unsupported("cargo_mapped_edges");
    charge(budget, 1)?;
    let PublishedNode::Depset(row) = root.node() else {
        return Err(SHAPE);
    };
    if root.original_slot().is_none()
        || row.element_type != AnalysisValueType::Artifact
        || row.order != DepsetOrder::Default
        || providers[0].shares_occurrence_with(providers[1])
    {
        return Err(SHAPE);
    }
    let edges = root.arena().depset_inputs(row).map_err(|_| EDGES)?;
    let mut children = mapped.successors();
    if edges.len() != 2 || children.len() != 2 {
        return Err(SHAPE);
    }
    for (provider, edge) in providers.into_iter().zip(edges.iter()) {
        charge(budget, 1)?;
        if !edge.is_transitive()
            || provider.element_type() != AnalysisValueType::Artifact
            || provider.order() != DepsetOrder::Default
            || provider.singleton_value().is_some()
        {
            return Err(SHAPE);
        }
        let Some(AnalysisDepsetSuccessor::Transitive(child)) = children.next() else {
            return Err(SHAPE);
        };
        if !child.shares_occurrence_with(provider) {
            return Err(GraphReceiptError::Unsupported("cargo_provider_slot"));
        }
        // PublishedArgs authenticated the mapped native DAG against the sealed
        // original. A separately lowered native view needs that same check.
        if child.node_identity() != provider.node_identity() {
            let original = root.arena().resolve(edge.edge()).map_err(|_| EDGES)?;
            validate_projection(&original, provider, budget)?;
        }
    }
    Ok(())
}

fn validate_projection(
    original: &PublishedValueRef,
    native: &AnalysisDepset,
    budget: &mut WitnessBudget,
) -> Result<(), GraphReceiptError> {
    let mut admitted = 0;
    original
        .validate_depset_projection_metered(native, |work, peak| {
            let (visits, bytes) = budget.remaining();
            let increase = peak.saturating_sub(admitted);
            if work > visits {
                return Err(PublishedValueError::Limit("Cargo File projection visits"));
            }
            if increase > bytes || peak > MAX_PROJECTION_SCRATCH {
                return Err(PublishedValueError::Limit("Cargo File projection scratch"));
            }
            budget
                .charge(work, increase)
                .map_err(|_| PublishedValueError::Limit("Cargo File projection scratch"))?;
            admitted = admitted.max(peak);
            Ok(())
        })
        .map_err(|error| match error {
            PublishedValueError::Limit(
                "Cargo File projection visits" | "depset validation visits",
            ) => VISITS,
            PublishedValueError::Limit(_) => BYTES,
            _ => GraphReceiptError::Unsupported("cargo_file_projection"),
        })
}

pub(super) fn try_write_operand(
    writer: &mut GraphReceiptWriter,
    remaining: &mut (usize, usize),
    action: &ConfiguredAction,
    ordinal: u32,
    coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
) -> Result<Result<(), GraphReceiptError>, GraphReceiptError> {
    let mut budget = WitnessBudget::new(remaining.0, remaining.1);
    let result = bind_operand(action, ordinal, coordinate, &mut budget);
    *remaining = budget.remaining();
    let operand = match result {
        Ok(operand) => operand,
        Err(error) => return Ok(Err(error)),
    };
    let (work, bytes) = match plain_file_owner::definition_scratch() {
        Ok(scratch) => scratch,
        Err(error) => return Ok(Err(error)),
    };
    if work > remaining.0 {
        return Ok(Err(VISITS));
    }
    if bytes > remaining.1 {
        return Ok(Err(BYTES));
    }
    remaining.0 -= work;
    remaining.1 -= bytes;
    writer.try_supplement_within(OPERAND_SUPPLEMENT, remaining, |row| {
        row.field(1, |value| value.u32(ordinal))?;
        row.field(2, |value| {
            value.bytes_parts([&1u32.to_be_bytes(), &2u32.to_be_bytes()])
        })?;
        row.field(3, |value| {
            let (route, index) = operand.input;
            let kind = match route {
                Disposition::RootNode => 0,
                Disposition::RootOccurrence => 1,
                Disposition::ChildNode => 2,
                Disposition::ChildOccurrence => 3,
                _ => return Err(GraphReceiptError::Unsupported("cargo_action_input_binding")),
            };
            value.bytes_parts([&[kind], &(index.unwrap_or(0) as u32).to_be_bytes()])
        })?;
        row.field(4, |value| {
            value.sequence(2, |items| {
                for (target, _) in operand.providers {
                    let configuration = target.configuration().slug_configuration().ok_or(
                        GraphReceiptError::Unsupported("cargo_provider_configuration"),
                    )?;
                    items.item(|value| {
                        value.record(1, |entry| {
                            entry.field(1, |value| write_label(value, target.label()))?;
                            entry.field(2, |value| value.bytes(configuration.canonical_bytes()))?;
                            entry.field(3, |value| {
                                value.boolean(target.should_apply_rule_transition())
                            })?;
                            entry.field(4, |value| match target.toolchain_execution_platform() {
                                Some(platform) => {
                                    value.present(|value| write_label(value, platform))
                                }
                                None => value.absent(),
                            })
                        })
                    })?;
                }
                Ok(())
            })
        })?;
        row.field(5, |value| {
            plain_file_owner::write_definitions(
                value,
                operand.mapped.depset().node_identity(),
                |value, file| match file {
                    AnalysisArtifact::Source(_) => {
                        write_field_artifact_reference(value, file, &|_| None)
                    }
                    AnalysisArtifact::Derived { .. } => {
                        let (producer, slot) = coordinate(file).ok_or(
                            GraphReceiptError::Unsupported("cargo_operand_file_producer"),
                        )?;
                        value.bytes_parts([&producer.to_be_bytes(), &slot.to_be_bytes()])
                    }
                    _ => Err(GraphReceiptError::Unsupported("cargo_operand_file_kind")),
                },
            )
        })
    })
}

#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) mod installed {
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    use super::*;

    pub(in crate::runtime) fn check_provider_file_join(
        action: &ConfiguredAction,
        ordinal: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    ) -> Result<[usize; 4], &'static str> {
        let initial = (262_144, 3 * MAX_PROJECTION_SCRATCH);
        let mut budget = WitnessBudget::new(initial.0, initial.1);
        let proof =
            bind_operand(action, ordinal, coordinate, &mut budget).map_err(
                |error| match error {
                    GraphReceiptError::Unsupported(reason) => reason,
                    GraphReceiptError::Limit(GraphReceiptLimit::Visits) => "cargo_operand_visits",
                    GraphReceiptError::Limit(GraphReceiptLimit::Bytes) => "cargo_operand_bytes",
                    _ => "cargo_operand_proof",
                },
            )?;
        let (_, script) = proof.providers[0];
        let (_, data) = proof.providers[1];
        if join_provider_slots(
            proof.mapped.original(),
            proof.mapped.depset(),
            [data, script],
            &mut budget,
        ) != Err(GraphReceiptError::Unsupported("cargo_provider_slot"))
        {
            return Err("cargo_swapped_providers_admitted");
        }
        if !matches!(proof.input, (Disposition::ChildOccurrence, Some(_))) {
            return Err("cargo_expected_child_occurrence");
        }

        // Exercise the production graph frame with the fixture's actual
        // producers. Keep the ordinary row identical in every trial.
        let baseline = || {
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Aquery,
                super::super::authored_args::SECTION,
                GraphReceiptLimits::new(1, 262_144, 1 << 20, 16),
            )?;
            writer.record(1, |row| row.field(1, |value| value.u32(ordinal)))?;
            Ok::<_, GraphReceiptError>(writer)
        };
        let run = |mut remaining| {
            let mut writer = baseline()?;
            let result =
                try_write_operand(&mut writer, &mut remaining, action, ordinal, coordinate)?;
            Ok::<_, GraphReceiptError>((writer.finish()?, result, remaining))
        };
        let baseline = baseline()
            .and_then(GraphReceiptWriter::finish)
            .map_err(|_| "cargo_operand_wire")?;
        let ample = (262_144, 1 << 20);
        let (committed, result, remaining) = run(ample).map_err(|_| "cargo_operand_wire")?;
        if result.is_err() || committed.rows != baseline.rows || committed.sha256 == baseline.sha256
        {
            return Err("cargo_operand_not_committed");
        }
        let used = (ample.0 - remaining.0, ample.1 - remaining.1);
        let (exact, result, leftover) = run(used).map_err(|_| "cargo_operand_wire")?;
        if result.is_err() || exact != committed || leftover != (0, 0) {
            return Err("cargo_exact_work_refused");
        }
        let (short, result, _) = run((used.0 - 1, used.1)).map_err(|_| "cargo_operand_wire")?;
        if result != Err(VISITS) || short != baseline {
            return Err("cargo_one_short_rollback");
        }
        Ok([
            used.0,
            used.1,
            committed.visits - baseline.visits,
            committed.encoded_bytes - baseline.encoded_bytes,
        ])
    }
}

#[test]
fn cargo_input_binding_distinguishes_a_raw_occurrence_from_equal_contents_and_descendants() {
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;
    use slug_identity_v2::CanonicalLabel;

    let leaf = |label| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(label).unwrap(),
        ))
    };
    let new =
        |direct, transitive| AnalysisDepset::new(DepsetOrder::Default, direct, transitive).unwrap();
    let values = vec![leaf("@@//:file"), leaf("@@//:other")];
    let mapped = new(values.clone(), vec![]);
    let counterfeit = new(values.clone(), vec![]);
    let projected = AnalysisDepset::new_with_occurrence(
        mapped.occurrence(),
        DepsetOrder::Default,
        values,
        vec![],
    )
    .unwrap();
    let wrap = |child| new(vec![leaf("@@//:extra")], vec![child]);
    assert_eq!(input_binding(&mapped, &mapped), Disposition::RootNode);
    assert_eq!(
        input_binding(&projected, &mapped),
        Disposition::RootOccurrence
    );
    assert_eq!(
        input_binding(&wrap(mapped.clone()), &mapped),
        Disposition::ChildNode
    );
    assert_eq!(
        input_binding(&wrap(projected), &mapped),
        Disposition::ChildOccurrence
    );
    assert_eq!(
        input_binding(&wrap(counterfeit), &mapped),
        Disposition::Missing
    );
    assert_eq!(
        input_binding(&wrap(wrap(mapped.clone())), &mapped),
        Disposition::Missing
    );
}
