//! A closed owner with one ordinary Spawn and one shared evaluator File DAG.

use std::mem::size_of;

use slug_analysis_v2::ConfiguredNodeResult;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::ArtifactInputSource;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::ProviderValue;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedRunfiles;
use slug_build_api_v2::RetainedSpawnInvocation;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::SpawnExecutable;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::WrittenGraphValue;
use starlark_map::small_map::SmallMap;

use super::super::aquery_file_action_fields::write_field_artifact_reference;
use super::super::file_depset_graph::FileOccurrenceOrdinals;
use super::super::file_depset_graph::NativeFileSlot;
use super::super::file_depset_graph::file_occurrence_ordinal;
use super::super::file_depset_graph::native_file_slot;

// Tag 2 also binds definition zero to Inputs[0], DefaultInfo.files and
// DefaultInfo.files_to_run.files. The runfiles File roots and sole hidden
// OutputGroupInfo bind the canonical Default empty.
pub(super) const SUPPLEMENT: u16 = 2;
const MAX_NODES: usize = 256;
const MAX_SCRATCH: usize = 32 << 10;
const MAX_SEGMENTS: usize = 16;
const MAX_CALLS: usize = 128;
const SHAPE: GraphReceiptError = GraphReceiptError::Unsupported("File depset owner shape");
const ORIGIN: GraphReceiptError = GraphReceiptError::Unsupported("File depset authored origin");
const ALIAS: GraphReceiptError = GraphReceiptError::Unsupported("File depset owner alias");
type Nodes = SmallMap<AnalysisDepsetNodeIdentity, ()>;
type Written = Result<WrittenGraphValue, GraphReceiptError>;

fn no_runfiles(runfiles: &RetainedRunfiles, empty: &RetainedRunfiles) -> bool {
    runfiles.files.node_identity() == empty.files.node_identity()
        && runfiles.symlinks.shares_node_with(&empty.symlinks)
        && runfiles
            .root_symlinks
            .shares_node_with(&empty.root_symlinks)
        && runfiles
            .empty_filenames
            .shares_node_with(&empty.empty_filenames)
        && runfiles.conflict_policy == empty.conflict_policy
        && runfiles.repository_prefix == empty.repository_prefix
}

pub(super) struct FileOwnerFrame {
    segment: u32,
    call: u32,
    binding: AnalysisDepsetNodeIdentity,
}

fn charge(work: &mut usize, amount: usize) -> Result<(), GraphReceiptError> {
    *work = work
        .checked_sub(amount)
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
    Ok(())
}

pub(super) fn admit(
    owner: &ConfiguredNodeResult,
    work: &mut usize,
) -> Result<FileOwnerFrame, GraphReceiptError> {
    charge(work, 1)?;
    let [action] = owner.actions() else {
        return Err(SHAPE);
    };
    let spawn = action.spawn_spec().ok_or(SHAPE)?;
    let [ArtifactInputSource::Depset(inputs)] = spawn.inputs().sources() else {
        return Err(SHAPE);
    };
    if !matches!(
        spawn.invocation(),
        RetainedSpawnInvocation::Executable(
            SpawnExecutable::Path(_) | SpawnExecutable::Artifact(_)
        )
    ) || spawn.resource_set().is_some()
        || !spawn.tools().sources().is_empty()
        || spawn.unused_inputs_list().is_some()
    {
        return Err(SHAPE);
    }
    let mut providers = owner.providers().iter();
    let Some((_, ProviderValue::DefaultInfo(default))) = providers.next() else {
        return Err(SHAPE);
    };
    // Configured Starlark rules always publish this native output group.
    // In this closed owner it binds the same canonical empty File DAG as
    // both runfiles slots. Any other group or provider keeps the omission.
    let Some((_, ProviderValue::OutputGroupInfo(output_groups))) = providers.next() else {
        return Err(SHAPE);
    };
    let mut groups = output_groups.groups().iter();
    let Some((name, hidden)) = groups.next() else {
        return Err(SHAPE);
    };
    let empty = RetainedRunfiles::empty();
    if name.as_str() != "_hidden_top_level_INTERNAL_"
        || hidden.node_identity() != empty.files.node_identity()
        || groups.next().is_some()
        || providers.next().is_some()
        || default.executable().is_some()
        || default.files_to_run().support.is_some()
        || !no_runfiles(default.default_runfiles(), &empty)
        || !no_runfiles(default.data_runfiles(), &empty)
    {
        return Err(SHAPE);
    }

    let mut selected = None;
    let segments = spawn.command_line().segments();
    if segments.len() > MAX_SEGMENTS {
        return Err(SHAPE);
    }
    let mut calls_left = MAX_CALLS;
    for (segment, value) in segments.iter().enumerate() {
        charge(work, 1)?;
        let RetainedCommandLineSegment::ArgsSnapshot(snapshot) = value else {
            continue;
        };
        let calls = snapshot.recipe().calls();
        calls_left = calls_left.checked_sub(calls.len()).ok_or(SHAPE)?;
        for (call, value) in calls.iter().enumerate() {
            charge(work, 1)?;
            let vector = match value {
                RetainedArgCall::Scalar(_) => continue,
                RetainedArgCall::AddAll(vector) | RetainedArgCall::AddJoined(vector) => vector,
            };
            if matches!(vector.source(), RetainedVectorSource::Sequence(_)) {
                continue;
            }
            let root = vector.source().authored_file_depset().ok_or(ORIGIN)?;
            if selected
                .replace((segment as u32, call as u32, root))
                .is_some()
            {
                return Err(SHAPE);
            }
        }
    }
    let (segment, call, root) = selected.ok_or(ORIGIN)?;
    let binding = root.node_identity();
    if inputs.retained_depset().node_identity() != binding
        || default.files().node_identity() != binding
        || default.files_to_run().files().node_identity() != binding
    {
        return Err(ALIAS);
    }
    Ok(FileOwnerFrame::new(segment, call, binding))
}

impl FileOwnerFrame {
    pub(super) fn new(segment: u32, call: u32, binding: AnalysisDepsetNodeIdentity) -> Self {
        Self { segment, call, binding }
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn coordinate(&self) -> [usize; 2] {
        [self.segment as usize, self.call as usize]
    }

    pub(super) fn write(
        self,
        row: &mut GraphReceiptRecord<'_>,
        action_ordinal: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    ) -> Result<(), GraphReceiptError> {
        self.write_with_node_bound(row, action_ordinal, MAX_NODES, |value, file| {
            write_field_artifact_reference(value, file, coordinate)
        })
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn write_direct(
        self,
        row: &mut GraphReceiptRecord<'_>,
        action_ordinal: u32,
        coordinate: &impl Fn(&AnalysisArtifact) -> Option<(u32, u32)>,
    ) -> Result<(), GraphReceiptError> {
        self.write_with_node_bound(row, action_ordinal, 1, |value, file| {
            write_field_artifact_reference(value, file, coordinate)
        })
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn write_direct_coordinates(
        self,
        row: &mut GraphReceiptRecord<'_>,
        action_ordinal: u32,
        mapped: &AnalysisDepset,
        mut coordinate: impl FnMut(&AnalysisArtifact) -> Result<(u32, u32), GraphReceiptError>,
    ) -> Result<(), GraphReceiptError> {
        // The range pass must see these very slots in this order. Equal
        // paths, values or occurrence IDs do not establish node identity.
        if self.binding != mapped.node_identity() {
            return Err(ALIAS);
        }
        self.write_with_node_bound(row, action_ordinal, 1, |value, file| {
            let (producer, slot) = coordinate(file)?;
            value.bytes_parts([&producer.to_be_bytes(), &slot.to_be_bytes()])
        })
    }

    fn write_with_node_bound(
        self,
        row: &mut GraphReceiptRecord<'_>,
        action_ordinal: u32,
        node_bound: usize,
        write_file: impl FnMut(GraphReceiptValue<'_>, &AnalysisArtifact) -> Written,
    ) -> Result<(), GraphReceiptError> {
        row.field(1, |value| value.u32(action_ordinal))?;
        row.field(2, |value| {
            value.bytes_parts([&self.segment.to_be_bytes(), &self.call.to_be_bytes()])
        })?;
        row.field(3, |value| {
            write_definitions_with_bound(value, self.binding, node_bound, write_file)
        })
    }
}

pub(super) fn definition_scratch() -> Result<(usize, usize), GraphReceiptError> {
    definition_scratch_with_bound(MAX_NODES)
}

pub(super) fn direct_definition_scratch() -> Result<(usize, usize), GraphReceiptError> {
    definition_scratch_with_bound(1)
}

fn definition_scratch_with_bound(bound: usize) -> Result<(usize, usize), GraphReceiptError> {
    Nodes::fresh_reservation_quote(bound)
        .zip(FileOccurrenceOrdinals::fresh_reservation_quote(bound))
        .and_then(|((node_work, node_bytes), (alias_work, alias_bytes))| {
            Some((
                node_work.checked_add(alias_work)?,
                node_bytes.checked_add(alias_bytes)?,
            ))
        })
        .filter(|&(_, peak)| peak <= MAX_SCRATCH)
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))
}

pub(super) fn write_definitions(
    value: GraphReceiptValue<'_>,
    binding: AnalysisDepsetNodeIdentity,
    write_file: impl FnMut(GraphReceiptValue<'_>, &AnalysisArtifact) -> Written,
) -> Written {
    write_definitions_with_bound(value, binding, MAX_NODES, write_file)
}

fn write_definitions_with_bound(
    value: GraphReceiptValue<'_>,
    binding: AnalysisDepsetNodeIdentity,
    node_bound: usize,
    write_file: impl FnMut(GraphReceiptValue<'_>, &AnalysisArtifact) -> Written,
) -> Written {
    definition_scratch_with_bound(node_bound)?;
    let mut nodes = Nodes::with_capacity(node_bound);
    nodes.insert(binding, ());
    write_definition_rows(value, nodes, node_bound, write_file)
}

pub(super) fn joined_definition_scratch() -> Result<(usize, usize), GraphReceiptError> {
    let (work, bytes) = definition_scratch()?;
    // Two extra root lookups/inserts against a table with at most three
    // seeded keys, and their borrowed root and ordinal controls.
    let bytes = bytes.checked_add(size_of::<[&AnalysisDepset; 2]>() + size_of::<[u32; 2]>())
        .filter(|&bytes| bytes <= MAX_SCRATCH)
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
    Ok((work + 6, bytes))
}

pub(super) fn write_joined_definitions(
    value: GraphReceiptValue<'_>,
    binding: AnalysisDepsetNodeIdentity,
    providers: [&AnalysisDepset; 2],
    write_file: impl FnMut(GraphReceiptValue<'_>, &AnalysisArtifact) -> Written,
) -> Written {
    joined_definition_scratch()?;
    let mut nodes = Nodes::with_capacity(MAX_NODES);
    nodes.insert(binding, ());
    let roots = providers.map(|provider| {
        let key = provider.node_identity();
        if let Some(id) = nodes.get_index_of(&key) {
            return id as u32;
        }
        let id = nodes.len();
        nodes.insert(key, ());
        id as u32
    });
    // Root zero is the mapped operand. Explicit ordered provider roots
    // preserve the same native/occurrence domain even after normalization
    // removed their carrier from that operand.
    value.record(2, |row| {
        row.field(1, |value| value.bytes_parts([
            &roots[0].to_be_bytes()[..], &roots[1].to_be_bytes()[..],
        ]))?;
        row.field(2, |value| write_definition_rows(value, nodes, MAX_NODES, write_file))
    })
}

fn write_definition_rows(
    value: GraphReceiptValue<'_>,
    mut nodes: Nodes,
    node_bound: usize,
    mut write_file: impl FnMut(GraphReceiptValue<'_>, &AnalysisArtifact) -> Written,
) -> Written {
    let mut occurrences = FileOccurrenceOrdinals::with_capacity(node_bound);
    value.streaming_sequence(node_bound, |items| {
        let mut ordinal = 0;
        while let Some((key, _)) = nodes.get_index(ordinal) {
            let depset = key.depset().clone();
            let occurrence =
                file_occurrence_ordinal(&mut occurrences, node_bound, depset.occurrence(), |_| {
                    Ok(())
                })?;
            let order = match depset.order() {
                DepsetOrder::Default => 1,
                DepsetOrder::Postorder => 2,
                DepsetOrder::Preorder => 3,
                DepsetOrder::Topological => 4,
            };
            let slots = depset.successors();
            items.item(|value| {
                value.record(1, |row| {
                    row.field(1, |value| {
                        value.bytes_parts([&occurrence.to_be_bytes()[..], &[order][..]])
                    })?;
                    row.field(2, |value| {
                        value.sequence(slots.len(), |items| {
                            for slot in slots {
                                items.item(|value| {
                                    match native_file_slot(slot, "authored File depset leaf")? {
                                        NativeFileSlot::Direct(file) => write_file(value, file),
                                        NativeFileSlot::Transitive(child) => {
                                            if node_bound == 1 {
                                                return Err(SHAPE);
                                            }
                                            let key = child.node_identity();
                                            let index =
                                                if let Some(index) = nodes.get_index_of(&key) {
                                                    index
                                                } else {
                                                    let index = nodes.len();
                                                    if index == node_bound {
                                                        return Err(GraphReceiptError::Limit(
                                                            GraphReceiptLimit::Rows,
                                                        ));
                                                    }
                                                    nodes.insert(key, ());
                                                    index
                                                };
                                            // A File is a record or packed producer bytes;
                                            // only a transitive slot is a plain u32 ordinal.
                                            value.u32(index as u32)
                                        }
                                    }
                                })?;
                            }
                            Ok(())
                        })
                    })
                })
            })?;
            ordinal += 1;
        }
        Ok(())
    })
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn check_direct_definition_sizing() {
    use slug_build_api_v2::AnalysisValue;
    use slug_identity_v2::CanonicalLabel;
    use slug_query_v2::receipt::{GraphReceiptLimits, GraphReceiptVerb, GraphReceiptWriter};
    let members = (0..36).map(|n| AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse(&format!("@@//pkg:stdlib_{n}")).unwrap(),
    ))).collect::<Vec<_>>();
    let direct = AnalysisDepset::new(DepsetOrder::Default, members, vec![]).unwrap();
    let transitive = AnalysisDepset::new(DepsetOrder::Default, vec![AnalysisValue::artifact(AnalysisArtifact::Source(
        CanonicalLabel::parse("@@//:extra").unwrap(),
    ))], vec![direct.clone()]).unwrap();
    let prove = |depset: &AnalysisDepset, compact: bool, visits: usize| {
        let mut writer = GraphReceiptWriter::new(GraphReceiptVerb::Aquery, "file_owner",
            GraphReceiptLimits::new(1, visits, 128 << 10, 16)).unwrap();
        let work = if compact { direct_definition_scratch() } else { definition_scratch() }?.0;
        writer.record(2, |row| {
            row.charge_shape_visits(work)?;
            let frame = FileOwnerFrame::new(2, 3, depset.node_identity());
            if compact { frame.write_direct(row, 7, &|_| None) } else { frame.write(row, 7, &|_| None) }
        })?;
        writer.finish()
    };
    let old = prove(&direct, false, 8192).unwrap();
    let exact = prove(&direct, true, 8192).unwrap();
    assert_eq!((old.sha256, old.encoded_bytes, old.rows), (exact.sha256, exact.encoded_bytes, exact.rows));
    assert_eq!(old.visits - exact.visits, definition_scratch().unwrap().0 - direct_definition_scratch().unwrap().0);
    assert!(old.visits > exact.visits);
    assert_eq!(prove(&direct, true, exact.visits).unwrap().sha256, exact.sha256);
    assert_eq!(prove(&direct, true, exact.visits - 1), Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)));
    assert!(prove(&transitive, true, 8192).is_err());
}

pub(super) fn refusal(error: GraphReceiptError) -> &'static str {
    match error {
        SHAPE => "file_depset_owner_shape",
        ORIGIN => "file_depset_owner_origin",
        ALIAS => "file_depset_owner_alias",
        _ => super::refusal_reason(error),
    }
}
