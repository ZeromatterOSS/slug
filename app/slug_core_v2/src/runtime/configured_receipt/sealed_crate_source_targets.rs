//! Late source Target proofs borrow exact already-sealed File definitions.

use slug_analysis_v2::ConfiguredAttributeDependency;
use slug_analysis_v2::ConfiguredEdge;
use slug_analysis_v2::ConfiguredEdgeKind;
use slug_analysis_v2::ConfiguredNodeResult;
use slug_analysis_v2::receipt_dependency_target_matches;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::ProviderValue;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::SealedOccurrenceOrdinal;
use slug_build_api_v2::published_value::SourceFrozenOrdinalFrame;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptWriter;

use super::super::CqueryCommandEvaluation;
use super::super::TerminalSourceWork;
#[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
use super::super::artifact_depsets::SOURCE_FILE_BATCH;
use super::super::artifact_depsets::SealedSourceArtifacts;
use super::super::native_payloads::write_slot_fields;
use super::DepsetOrdinalSuffix;
use super::Depsets;
use super::FileNodes;
use super::Originals;
use super::SealedCrateFields;
use super::cc_info;
use super::descriptor_error;
use super::discard_depset_ordinals_after;
use super::order_tag;
use super::source_target_file_aliases;
use super::source_target_parts;
use super::try_depset_ordinal;

const FRAME_TAG: u16 = 16;
const NATIVE_TARGET_FRAME_TAG: u16 = 20;
const NATIVE_TARGET_MEMBER_WORDS: usize = 9;
const NATIVE_FILEGROUP_FRAME_TAG: u16 = 23;
const FILEGROUP_ROOTS: usize = 4;
const FILEGROUP_WORDS: usize = 1 + FILEGROUP_ROOTS * 3;
// Two passes over at most three provider slots and four sealed File roots,
// including their links into the existing joint ordinal table.
const FILEGROUP_MEMBER_WORK: usize = 48;
const HIDDEN_OUTPUT_GROUP: &str = "_hidden_top_level_INTERNAL_";
// Preserve the existing retry capacity: its admission already pays for
// four context references, the files-only member, and its two wire arrays.
pub(super) const NATIVE_TARGET_BASELINE_BYTES: usize = std::mem::size_of::<[usize; 8]>()
    + std::mem::size_of::<[u32; 2]>()
    + std::mem::size_of::<[[u32; NATIVE_TARGET_MEMBER_WORDS]; 2]>();
const NATIVE_TARGET_MEMBER_BYTES: usize = std::mem::size_of::<NativeTargetMember<'_>>()
    + std::mem::size_of::<[[u32; NATIVE_TARGET_MEMBER_WORDS]; 2]>()
    + 2 * std::mem::size_of::<Option<FilegroupMember<'_>>>()
    + std::mem::size_of::<[[u32; FILEGROUP_WORDS]; 2]>();
const UNPROVED_ORIGINAL: GraphReceiptError =
    GraphReceiptError::Unsupported("unproved CrateInfo source Target original");
const UNPROVED_SHAPE: GraphReceiptError =
    GraphReceiptError::Unsupported("unproved CrateInfo source Target shape");
const NATIVE_CANDIDATE: GraphReceiptError = GraphReceiptError::Unsupported(
    "selected CrateInfo Target may have a complete native DefaultInfo",
);
const UNPROVED_SELECTED_FILE: GraphReceiptError =
    GraphReceiptError::Unsupported("unproved CrateInfo source Target selected File");
const WORDS: usize = 5;
const CHUNK: usize = 64;
const SOURCE_CHUNK_BYTES: usize = std::mem::size_of::<[[[u8; 4]; WORDS]; CHUNK]>();

// A legacy supplement uses 10 visits / 112 bytes before its chunks,
// which each contain up to CHUNK paid members at 20 bytes/member plus
// a 9-byte header. A native frame uses 10 visits / at most 176 bytes
// before members at one visit and at most 97 bytes each, after prepaying
// eight shape visits/member. These bound mixed successful and partial
// attempts even if the entire remaining original-work allowance is used.
pub(super) fn terminal_wire_reserve(candidates: usize, work: usize) -> (usize, usize) {
    (11 * candidates + work / 8, 185 * candidates + 21 * work)
}
struct SourceAliasSlots<'a> {
    depsets: &'a mut Depsets,
    suffix: &'a mut DepsetOrdinalSuffix,
    files: &'a FileNodes,
}

// The scoped loan and its sibling borrows replace the old ordinal checkpoint
// and optional root-charge snapshot, inside the unchanged Source frame.
const _: () = assert!(
    std::mem::size_of::<SourceFrozenOrdinalFrame<'_>>()
        + std::mem::size_of::<SourceAliasSlots<'_>>()
        <= std::mem::size_of::<super::OriginalOrdinalCheckpoint>()
            + std::mem::size_of::<Option<usize>>()
);

pub(super) const TERMINAL_FRAME_BYTES: usize = SOURCE_CHUNK_BYTES
        + std::mem::size_of::<[[u32; 6]; 2]>()
        + std::mem::size_of::<[[u32; WORDS]; 2]>()
        + std::mem::size_of::<super::OriginalOrdinalCheckpoint>()
        + std::mem::size_of::<Option<usize>>()
        + std::mem::size_of::<SourceOriginalGate>()
        + std::mem::size_of::<GraphReceiptWriter>()
        + std::mem::size_of::<[usize; 3]>();

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub(in super::super) enum SourceOriginalGate {
    // Diagnostic wire order. Only the first failed admission is counted.
    ProviderOrigin,
    RootOriginal,
    TargetOriginal,
    FrozenEntries,
    FrozenWork,
    FrozenOtherLimit,
    DepsetOrdinal,
}

impl SourceOriginalGate {
    pub(in super::super) const COUNT: usize = Self::DepsetOrdinal as usize + 1;
}

pub(in super::super) enum SourceFieldAdmission {
    Written,
    OriginalUnproved(SourceOriginalGate),
    ShapeUnproved,
    NativeCandidate,
    SelectedFileUnproved,
    Limit,
}

pub(in super::super) struct NativeTargetContext<'a> {
    pub(in super::super) evaluation: &'a CqueryCommandEvaluation,
    pub(in super::super) sources: &'a SealedSourceArtifacts,
    pub(in super::super) topology_digest: &'a [u8; 32],
    pub(in super::super) artifacts_digest: &'a [u8; 32],
    pub(in super::super) complete_native_default: Option<&'a [u8; 32]>,
}

// The context survives both passes. Only the source writer owns its
// membership chunk, and it retires before any native member processing.
const _: () = assert!(
    std::mem::size_of::<NativeTargetContext<'_>>() <= NATIVE_TARGET_BASELINE_BYTES
        && std::mem::size_of::<NativeTargetContext<'_>>() + NATIVE_TARGET_MEMBER_BYTES
            <= NATIVE_TARGET_BASELINE_BYTES + SOURCE_CHUNK_BYTES
);

fn compile_data_edges(
    analysis: &ConfiguredNodeResult,
) -> impl Iterator<Item = (usize, &ConfiguredEdge)> {
    analysis.edges().iter().enumerate().filter(|(_, edge)| {
        matches!(edge.kind(), ConfiguredEdgeKind::Attribute { attribute, hidden: false, .. }
            if attribute.as_str() == "compile_data")
    })
}

struct NativeTargetMember<'a> {
    index: usize,
    node: &'a ConfiguredNodeResult,
    files: &'a AnalysisDepset,
    files_id: u32,
    hidden_files: &'a AnalysisDepset,
    hidden_id: u32,
    filegroup: Option<FilegroupMember<'a>>,
}

struct FilegroupMember<'a> {
    default_slot: u32,
    roots: [(&'a AnalysisDepset, u32); FILEGROUP_ROOTS],
}

impl NativeTargetContext<'_> {
    fn member(
        &self,
        edge: &ConfiguredEdge,
        expected: usize,
        charge_filegroup: impl FnOnce() -> bool,
    ) -> Option<NativeTargetMember<'_>> {
        if !matches!(edge.kind(), ConfiguredEdgeKind::Attribute {
            index, dependency: ConfiguredAttributeDependency::Target
                | ConfiguredAttributeDependency::Starlark { exec_group: None, .. }, ..
        } if *index as usize == expected)
        {
            return None;
        }
        let index = self.evaluation.selected_node_index(edge.target())?;
        let node = self.evaluation.analysis_at(index)?;
        let providers = node.providers();
        if !matches!(node.kind(), slug_analysis_v2::ConfiguredNodeKind::Rule) {
            return None;
        }
        let default = providers.default_info()?;
        let (files, filegroup) = match providers.len() {
            2 => (default.receipt_files_only()?, None),
            3 if self.complete_native_default.is_some()
                && node.prerequisite_rule_class() == Some("filegroup") =>
            {
                if !charge_filegroup() {
                    return None;
                }
                (default.files(), Some(self.filegroup_member(node)?))
            }
            _ => return None,
        };
        let groups = providers.output_group_info()?.groups();
        if groups.len() != 1 {
            return None;
        }
        let hidden_files = groups.get(HIDDEN_OUTPUT_GROUP)?;
        Some(NativeTargetMember {
            index,
            node,
            files,
            files_id: self.sources.native_id(files)?,
            hidden_files,
            hidden_id: self.sources.native_default_empty_id(hidden_files)?,
            filegroup,
        })
    }

    fn filegroup_member<'a>(&self, node: &'a ConfiguredNodeResult) -> Option<FilegroupMember<'a>> {
        let providers = node.providers();
        let default = providers.default_info()?;
        let default_runfiles = default.default_runfiles();
        let data_runfiles = default.data_runfiles();
        if default.executable().is_some()
            || default.files_to_run().support.is_some()
            || default.files_to_run().files().node_identity() != default.files().node_identity()
            || [default_runfiles, data_runfiles]
                .into_iter()
                .any(|runfiles| {
                    !runfiles.symlinks.is_empty()
                        || !runfiles.root_symlinks.is_empty()
                        || !runfiles.empty_filenames.is_empty()
                })
        {
            return None;
        }
        let default_slot = providers
            .iter()
            .position(|(_, provider)| matches!(provider, ProviderValue::DefaultInfo(_)))?;
        let [instrumented, metadata] = providers
            .occurrences()
            .find_map(ProviderOccurrence::receipt_native_empty_coverage)?;
        Some(FilegroupMember {
            default_slot: default_slot as u32,
            roots: [
                (
                    &default_runfiles.files,
                    self.sources.native_id(&default_runfiles.files)?,
                ),
                (
                    &data_runfiles.files,
                    self.sources.native_id(&data_runfiles.files)?,
                ),
                (
                    instrumented,
                    self.sources.native_default_empty_id(instrumented)?,
                ),
                (metadata, self.sources.native_default_empty_id(metadata)?),
            ],
        })
    }
}

/// Read the same compact Source target shape as tag 16. This probe only
/// checks the committed frontier; missing originals never trigger replay.
#[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
pub(super) fn preview_legacy_source_targets(
    field: &slug_build_api_v2::AnalysisValue,
    root: &PublishedValueRef,
    frozen: &slug_build_api_v2::published_value::InheritedFrozenAliases<'_>,
    sources: &SealedSourceArtifacts,
    work: &mut usize,
) -> [usize; 8] {
    const WORK: PublishedValueError = PublishedValueError::Limit("legacy Source preview");
    const SHAPE: PublishedValueError = PublishedValueError::Unsupported("legacy Source preview");
    const FILE_WORK: PublishedValueError =
        PublishedValueError::Limit("legacy Source File definition preview");
    // Status, total members, compact members, sealed File definitions, root
    // original (3 = unvisited), resolved members, committed members, work.
    let mut report = [0, 0, 0, 0, 3, 0, 0, 0];
    let initial = *work;
    let mut charge = |amount| {
        *work = work.checked_sub(amount).ok_or(WORK)?;
        Ok(())
    };
    let result = (|| {
        charge(1)?;
        if !field.original_origin().is_some_and(|origin| origin.same_original(root)) {
            return Err(SHAPE);
        }
        let PublishedNode::Depset(set) = root.node() else {
            return Err(SHAPE);
        };
        let inputs = root.arena().depset_inputs(set)?;
        report[1] = inputs.len();
        if inputs.is_empty() || set.element_type != AnalysisValueType::ConfiguredTarget {
            return Err(SHAPE);
        }
        let (root_resolved, root_ordinal) =
            frozen.resolved_slot_and_ordinal_with_work(root, &mut charge)?;
        report[4] = usize::from(root_resolved) + usize::from(root_ordinal.is_some());
        let mut batch: Option<[slug_build_api_v2::AnalysisDepsetNodeIdentity; SOURCE_FILE_BATCH]> =
            None;
        for (position, input) in inputs.iter().enumerate() {
            charge(1)?;
            if input.is_transitive() {
                return Err(SHAPE);
            }
            let target = root.arena().resolve(input.edge())?;
            let (_, files) = source_target_parts(&target).ok_or(SHAPE)?;
            if inputs.len() <= SOURCE_FILE_BATCH {
                charge(1).map_err(|_| FILE_WORK)?;
                let key = files.node_identity();
                if batch.is_none() {
                    charge(SOURCE_FILE_BATCH).map_err(|_| FILE_WORK)?;
                }
                let ordered = batch.get_or_insert_with(|| std::array::from_fn(|_| key.clone()));
                ordered[position] = key;
            }
            report[2] += 1;
            let (resolved, ordinal) = frozen.resolved_slot_and_ordinal_with_work(&target, &mut charge)?;
            report[5] += usize::from(resolved);
            report[6] += usize::from(ordinal.is_some());
        }
        if let Some(batch) = batch {
            report[3] = sources
                .selected_source_ids_with_work(&batch[..inputs.len()], |amount| {
                    charge(amount).map_err(|_| FILE_WORK)
                })?
                .into_iter()
                .flatten()
                .count();
            return Ok(());
        }
        // Keep the existing bounded lookup for wider field shapes.
        for input in inputs.iter() {
            charge(1).map_err(|_| FILE_WORK)?;
            let target = root.arena().resolve(input.edge())?;
            let (_, files) = source_target_parts(&target).ok_or(SHAPE)?;
            report[3] += usize::from(
                sources.selected_source_with_work(files, &mut |amount| {
                    charge(amount).map_err(|_| FILE_WORK)
                })?,
            );
        }
        Ok(())
    })();
    report[0] = match result {
        Ok(()) => 0,
        Err(PublishedValueError::Unsupported(_)) => 1,
        Err(PublishedValueError::Limit("legacy Source File definition preview")) => 4,
        Err(PublishedValueError::Limit(_)) => 2,
        Err(_) => 3,
    };
    report[7] = initial - *work;
    report
}

pub(super) fn source_field_root(
    provider: &ProviderOccurrence,
) -> Result<Result<(usize, PublishedValueRef), SourceFieldAdmission>, GraphReceiptError> {
    let Some(origin) = provider.original_origin() else {
        return Ok(Err(SourceFieldAdmission::OriginalUnproved(
            SourceOriginalGate::ProviderOrigin,
        )));
    };
    let Some(slot) = provider.fields().get_index_of("compile_data_targets") else {
        return Ok(Err(SourceFieldAdmission::ShapeUnproved));
    };
    // The required CrateInfo pass already checked this exact retained schema.
    let invalid = || {
        descriptor_error(PublishedValueError::Invalid(
            "CrateInfo source Target field",
        ))
    };
    let PublishedNode::Provider(row) = origin.node() else {
        return Err(invalid());
    };
    let edge = origin
        .arena()
        .edges(row.values)
        .map_err(descriptor_error)?
        .get(slot)
        .ok_or_else(invalid)?;
    Ok(Ok((
        slot,
        origin.arena().resolve(edge).map_err(descriptor_error)?,
    )))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn record_source_lookup_stop(
    stop: Option<&mut Option<[usize; 6]>>,
    stage: usize,
    member: usize,
    gate: SourceOriginalGate,
    before: Option<[usize; 4]>,
    work: Option<&TerminalSourceWork>,
) {
    if gate == SourceOriginalGate::FrozenWork
        && let (Some(stop), Some([offered, slot, ordinal, probes]), Some(work)) =
            (stop, before, work)
    {
        *stop = Some([
            stage,
            member,
            offered,
            work.slot - slot,
            work.ordinal - ordinal,
            work.probes - probes,
        ]);
    }
}

impl SealedCrateFields {
    pub(in super::super) fn optional_writer_exhausted(&self) -> bool {
        self.1
            .as_ref()
            .is_some_and(cc_info::CcInfos::optional_writer_exhausted)
    }

    pub(in super::super) fn write_selected_source_field(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        (node, provider_slot): (u32, u32),
        provider: &ProviderOccurrence,
        sources: &SealedSourceArtifacts,
        artifacts_digest: &[u8; 32],
        mut work: Option<&mut TerminalSourceWork>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        mut frozen_stop: Option<&mut Option<[usize; 6]>>,
    ) -> Result<SourceFieldAdmission, GraphReceiptError> {
        let terminal = work.is_some();
        let (slot, root) = match source_field_root(provider)? {
            Ok(root) => root,
            Err(admission) => return Ok(admission),
        };
        let PublishedNode::Depset(set) = root.node() else {
            return Ok(SourceFieldAdmission::ShapeUnproved);
        };
        let inputs = root.arena().depset_inputs(set).map_err(descriptor_error)?;
        if inputs.is_empty() || set.element_type != AnalysisValueType::ConfiguredTarget {
            return Ok(SourceFieldAdmission::ShapeUnproved);
        }
        let originals = self
            .0
            .as_mut()
            .expect("the required CrateInfo original was visited");
        let usage = writer.finished_usage()?;
        let checkpoint = u32::try_from(originals.ordinal_checkpoint().depsets)
            .expect("bounded Source depset ordinals");
        let mut frozen = originals.resolver.open_source_ordinal_frame(checkpoint, terminal);
        let aliases = SourceAliasSlots {
            depsets: &mut originals.depsets,
            suffix: &mut originals.depset_suffix,
            files: &originals.file_nodes,
        };
        let mut original_gate = SourceOriginalGate::RootOriginal;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let members_before = work.as_ref().map_or(0, |work| work.members);
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let lookup_start =
            |observe: bool, frozen: &SourceFrozenOrdinalFrame<'_>, work: Option<&TerminalSourceWork>| {
                work.filter(|_| observe).map(|work| [
                    frozen.remaining_work(), work.slot, work.ordinal, work.probes,
                ])
            };
        let write = |row: &mut GraphReceiptRecord<'_>| {
            write_slot_fields(row, node, provider_slot, |value| {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let lookup = lookup_start(frozen_stop.is_some(), &frozen, work.as_deref());
                let frozen_root = source_frame_ordinal(
                    &mut frozen,
                    &root,
                    SourceOriginalGate::RootOriginal,
                    &mut original_gate,
                    work.as_deref_mut(),
                );
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                record_source_lookup_stop(frozen_stop.as_deref_mut(), 1, 0, original_gate, lookup, work.as_deref());
                let frozen_root = frozen_root?;
                if let Some(work) = work.as_deref_mut() {
                    work.depset += frozen.remaining_work();
                }
                let occurrence =
                    try_depset_ordinal(&mut frozen, aliases.depsets, aliases.suffix, &set.occurrence);
                if let Some(work) = work.as_deref_mut() {
                    work.depset -= frozen.remaining_work();
                }
                let Ok(occurrence) = occurrence else {
                    original_gate = SourceOriginalGate::DepsetOrdinal;
                    return Err(UNPROVED_ORIGINAL);
                };
                let coordinates = [
                    slot as u32,
                    frozen_root,
                    occurrence,
                    order_tag(set.order),
                    set.depth as u32,
                    inputs.len() as u32,
                ]
                .map(u32::to_be_bytes);
                value.record(1, |row| {
                    row.field(1, |value| {
                        value.bytes_parts([coordinates.as_flattened(), artifacts_digest])
                    })?;
                    row.field(2, |value| {
                        let mut inputs = inputs.iter();
                        value.sequence(inputs.len().div_ceil(CHUNK), |rows| {
                            let mut chunk = [[[0; 4]; WORDS]; CHUNK];
                            while inputs.len() != 0 {
                                let count = inputs.len().min(CHUNK);
                                for (entry, input) in
                                    chunk[..count].iter_mut().zip(inputs.by_ref().take(count))
                                {
                                    if let Some(work) = work.as_deref_mut() {
                                        if frozen.charge_work(1).is_err() {
                                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                            if let Some(stop) = frozen_stop.as_deref_mut() {
                                                *stop = Some([0, work.members - members_before + 1, 0, 0, 0, 0]);
                                            }
                                            original_gate = SourceOriginalGate::FrozenWork;
                                            return Err(UNPROVED_ORIGINAL);
                                        }
                                        work.members += 1;
                                    }
                                    if input.is_transitive() {
                                        return Err(UNPROVED_SHAPE);
                                    }
                                    let target = root
                                        .arena()
                                        .resolve(input.edge())
                                        .map_err(descriptor_error)?;
                                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                    let lookup = lookup_start(frozen_stop.is_some(), &frozen, work.as_deref());
                                    let alias = source_frame_ordinal(
                                        &mut frozen,
                                        &target,
                                        SourceOriginalGate::TargetOriginal,
                                        &mut original_gate,
                                        work.as_deref_mut(),
                                    );
                                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                    record_source_lookup_stop(
                                        frozen_stop.as_deref_mut(), 2,
                                        work.as_ref().map_or(0, |work| work.members - members_before),
                                        original_gate, lookup, work.as_deref(),
                                    );
                                    let alias = alias?;
                                    let (_, files) =
                                        source_target_parts(&target).ok_or(NATIVE_CANDIDATE)?;
                                    let id =
                                        sources.selected_id(files).ok_or(UNPROVED_SELECTED_FILE)?;
                                    // Preserve aliases in the existing occurrence domains
                                    // used by required fields and optional providers.
                                    let [occurrence, backing] = source_target_file_aliases(
                                        aliases.depsets, aliases.suffix, aliases.files, files,
                                    );
                                    *entry = [
                                        alias,
                                        id,
                                        occurrence,
                                        backing,
                                        files.depth() as u32,
                                    ]
                                    .map(u32::to_be_bytes);
                                }
                                rows.item(|value| {
                                    value.bytes(chunk[..count].as_flattened().as_flattened())
                                })?;
                            }
                            Ok(())
                        })
                    })
                })
            })
        };
        let result = if terminal {
            writer.try_supplement_within(FRAME_TAG, budget, write)
        } else {
            writer.try_record_within(FRAME_TAG, *budget, write)
                .map(|outcome| outcome.map_err(GraphReceiptError::Limit))
        };
        if matches!(result, Ok(Ok(()))) {
            let returned = frozen.commit();
            if let Some(work) = work {
                work.ordinal -= returned;
            }
        } else {
            let checkpoint = frozen.sibling_checkpoint();
            drop(frozen);
            discard_depset_ordinals_after(aliases.depsets, aliases.suffix, checkpoint);
        }
        match result {
            Ok(Ok(())) => {
                if !terminal {
                    let (visits, bytes) = writer.finished_usage()?;
                    budget.0 -= visits - usage.0;
                    budget.1 -= bytes - usage.1;
                }
                Ok(SourceFieldAdmission::Written)
            }
            Ok(Err(GraphReceiptError::Limit(_))) => Ok(SourceFieldAdmission::Limit),
            Ok(Err(UNPROVED_ORIGINAL)) | Err(UNPROVED_ORIGINAL) => {
                Ok(SourceFieldAdmission::OriginalUnproved(original_gate))
            }
            Ok(Err(UNPROVED_SHAPE)) | Err(UNPROVED_SHAPE) => {
                Ok(SourceFieldAdmission::ShapeUnproved)
            }
            Ok(Err(NATIVE_CANDIDATE)) | Err(NATIVE_CANDIDATE) => {
                Ok(SourceFieldAdmission::NativeCandidate)
            }
            Ok(Err(UNPROVED_SELECTED_FILE)) | Err(UNPROVED_SELECTED_FILE) => {
                Ok(SourceFieldAdmission::SelectedFileUnproved)
            }
            Ok(Err(cause)) | Err(cause) => Err(cause),
        }
    }

    pub(in super::super) fn write_native_target_field(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        (node, provider_slot): (u32, u32),
        provider: &ProviderOccurrence,
        analysis: &ConfiguredNodeResult,
        context: &NativeTargetContext<'_>,
    ) -> Result<SourceFieldAdmission, GraphReceiptError> {
        use SourceFieldAdmission::*;
        let (slot, root) = match source_field_root(provider)? {
            Ok(root) => root,
            Err(admission) => return Ok(admission),
        };
        let PublishedNode::Depset(set) = root.node() else {
            return Ok(ShapeUnproved);
        };
        let inputs = root.arena().depset_inputs(set).map_err(descriptor_error)?;
        if inputs.is_empty() || set.element_type != AnalysisValueType::ConfiguredTarget {
            return Ok(ShapeUnproved);
        }
        let originals = self.0.as_mut().expect("selected CrateInfo proof");
        // Preflight every exact dependency before asking the original resolver
        // to replay any of this frame. The second pass reads the same immutable rows.
        let shape_work = analysis.edges().len() * 2 + inputs.len() * 8;
        if originals.resolver.charge_terminal_work(shape_work).is_err() {
            return Ok(OriginalUnproved(SourceOriginalGate::FrozenWork));
        }
        let mut uses_filegroup = false;
        let mut exhausted = false;
        let mut edges = compile_data_edges(analysis);
        for (index, input) in inputs.iter().enumerate() {
            if input.is_transitive() {
                return Ok(ShapeUnproved);
            }
            let Some(member) = edges.next().and_then(|(_, edge)| {
                context.member(edge, index, || {
                    exhausted = originals
                        .resolver
                        .charge_terminal_work(FILEGROUP_MEMBER_WORK)
                        .is_err();
                    !exhausted
                })
            }) else {
                return Ok(if exhausted {
                    OriginalUnproved(SourceOriginalGate::FrozenWork)
                } else {
                    ShapeUnproved
                });
            };
            uses_filegroup |= member.filegroup.is_some();
        }
        if edges.next().is_some() {
            return Ok(ShapeUnproved);
        }

        let checkpoint = originals.ordinal_checkpoint();
        let mut gate = SourceOriginalGate::RootOriginal;
        let native_digest = context.complete_native_default.filter(|_| uses_filegroup);
        let tag = if native_digest.is_some() {
            NATIVE_FILEGROUP_FRAME_TAG
        } else {
            NATIVE_TARGET_FRAME_TAG
        };
        let result = writer.try_supplement_within(tag, budget, |row| {
            write_slot_fields(row, node, provider_slot, |value| {
                let frozen = source_frozen_ordinal(
                    originals,
                    &root,
                    SourceOriginalGate::RootOriginal,
                    &mut gate,
                    None,
                )?;
                let occurrence = originals.depset_ordinal(&set.occurrence).ok_or_else(|| {
                    gate = SourceOriginalGate::DepsetOrdinal;
                    UNPROVED_ORIGINAL
                })?;
                let coordinates = [
                    slot as u32,
                    frozen,
                    occurrence,
                    order_tag(set.order),
                    set.depth as u32,
                    inputs.len() as u32,
                ]
                .map(u32::to_be_bytes);
                value.record(1, |row| {
                    row.field(1, |value| {
                        value.bytes_parts([
                            coordinates.as_flattened(),
                            context.topology_digest,
                            context.artifacts_digest,
                            native_digest.map_or(&[][..], |digest| digest.as_slice()),
                        ])
                    })?;
                    row.field(2, |value| {
                        value.sequence(inputs.len(), |rows| {
                            let edges = compile_data_edges(analysis);
                            for (index, (input, (raw, edge))) in
                                inputs.iter().zip(edges).enumerate()
                            {
                                // The second pass uses the same immutable rows and paid work.
                                let member =
                                    context.member(edge, index, || true).ok_or(UNPROVED_SHAPE)?;
                                let target = root
                                    .arena()
                                    .resolve(input.edge())
                                    .map_err(descriptor_error)?;
                                let alias = source_frozen_ordinal(
                                    originals,
                                    &target,
                                    SourceOriginalGate::TargetOriginal,
                                    &mut gate,
                                    None,
                                )?;
                                if !receipt_dependency_target_matches(
                                    &target,
                                    &originals.resolver,
                                    member.node,
                                ) {
                                    return Err(UNPROVED_SHAPE);
                                }
                                let [file_occurrence, file_backing] =
                                    originals.source_target_file_aliases(member.files);
                                let [hidden_occurrence, hidden_backing] =
                                    originals.source_target_file_aliases(member.hidden_files);
                                // Each definition ID owns its exact node and occurrence;
                                // the additional links preserve aliases into the joint table.
                                let entry: [u32; NATIVE_TARGET_MEMBER_WORDS] = [
                                    alias,
                                    raw as u32,
                                    member.index as u32,
                                    member.files_id,
                                    file_occurrence,
                                    file_backing,
                                    member.hidden_id,
                                    hidden_occurrence,
                                    hidden_backing,
                                ];
                                let entry = entry.map(u32::to_be_bytes);
                                rows.item(|value| {
                                    if native_digest.is_none() {
                                        return value.bytes(entry.as_flattened());
                                    }
                                    let mut additional = [0; FILEGROUP_WORDS];
                                    if let Some(filegroup) = member.filegroup {
                                        // Zero denotes a files-only member of a mixed field.
                                        additional[0] = filegroup.default_slot + 1;
                                        for (words, (root, id)) in
                                            additional[1..].chunks_exact_mut(3).zip(filegroup.roots)
                                        {
                                            let [occurrence, backing] =
                                                originals.source_target_file_aliases(root);
                                            words.copy_from_slice(&[id, occurrence, backing]);
                                        }
                                    }
                                    let additional = additional.map(u32::to_be_bytes);
                                    value.bytes_parts([
                                        entry.as_flattened(),
                                        additional.as_flattened(),
                                    ])
                                })?;
                            }
                            Ok(())
                        })
                    })
                })
            })
        });
        if !matches!(result, Ok(Ok(()))) {
            originals.discard_ordinals_after(checkpoint);
        }
        match result {
            Ok(Ok(())) => Ok(Written),
            Ok(Err(GraphReceiptError::Limit(_))) => Ok(Limit),
            Ok(Err(UNPROVED_ORIGINAL)) => Ok(OriginalUnproved(gate)),
            Ok(Err(UNPROVED_SHAPE)) => Ok(ShapeUnproved),
            Ok(Err(error)) | Err(error) => Err(error),
        }
    }
}

fn source_frame_ordinal(
    frozen: &mut SourceFrozenOrdinalFrame<'_>,
    value: &PublishedValueRef,
    unavailable: SourceOriginalGate,
    refusal: &mut SourceOriginalGate,
    terminal: Option<&mut TerminalSourceWork>,
) -> Result<u32, GraphReceiptError> {
    let checkpoint = frozen.checkpoint();
    let (result, charge) = frozen.identify_prefer_terminal(value);
    source_ordinal_result(result, unavailable, refusal, terminal.map(|work| (work, checkpoint, charge)))
}

pub(super) fn source_frozen_ordinal(
    originals: &mut Originals,
    value: &PublishedValueRef,
    unavailable: SourceOriginalGate,
    refusal: &mut SourceOriginalGate,
    terminal: Option<(&mut TerminalSourceWork, usize)>,
) -> Result<u32, GraphReceiptError> {
    let (result, charge) = if terminal.is_some() {
        originals.resolver.identify_with_terminal_work(value)
    } else {
        (originals.resolver.identify(value), [0; 3])
    };
    source_ordinal_result(
        result, unavailable, refusal, terminal.map(|(work, checkpoint)| (work, checkpoint, charge)),
    )
}

fn source_ordinal_result(
    result: Result<Option<SealedOccurrenceOrdinal>, PublishedValueError>,
    unavailable: SourceOriginalGate,
    refusal: &mut SourceOriginalGate,
    terminal: Option<(&mut TerminalSourceWork, usize, [usize; 3])>,
) -> Result<u32, GraphReceiptError> {
    if let Some((work, checkpoint, [slot, ordinal, probes])) = terminal {
        work.slot += slot;
        work.ordinal += ordinal;
        work.probes += probes;
        // The suffix opens only after the preceding range fills. Ordinals
        // below the frame checkpoint belong to prior committed proofs.
        if matches!(&result, Ok(Some(ordinal)) if (ordinal.ordinal() as usize) < checkpoint) {
            work.committed_hits += 1;
        }
    }
    *refusal = match result {
        Ok(Some(ordinal)) => return Ok(ordinal.ordinal()),
        Ok(None) => unavailable,
        Err(PublishedValueError::Limit("receipt original occurrence entries")) => {
            SourceOriginalGate::FrozenEntries
        }
        Err(PublishedValueError::Limit("receipt original occurrence work")) => {
            SourceOriginalGate::FrozenWork
        }
        Err(PublishedValueError::Limit(_)) => SourceOriginalGate::FrozenOtherLimit,
        Err(cause) => return Err(descriptor_error(cause)),
    };
    Err(UNPROVED_ORIGINAL)
}
