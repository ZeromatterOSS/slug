//! Late source Target proofs borrow exact already-sealed File definitions.

use slug_analysis_v2::ConfiguredAttributeDependency;
use slug_analysis_v2::ConfiguredEdge;
use slug_analysis_v2::ConfiguredEdgeKind;
use slug_analysis_v2::ConfiguredNodeResult;
use slug_analysis_v2::receipt_dependency_target_matches;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptWriter;

use super::super::CqueryCommandEvaluation;
use super::super::TerminalSourceWork;
use super::super::artifact_depsets::SealedSourceArtifacts;
use super::super::native_payloads::write_slot_fields;
use super::Originals;
use super::SealedCrateFields;
use super::cc_info;
use super::descriptor_error;
use super::order_tag;
use super::source_target_parts;

const FRAME_TAG: u16 = 16;
const NATIVE_TARGET_FRAME_TAG: u16 = 20;
const NATIVE_TARGET_MEMBER_WORDS: usize = 9;
const HIDDEN_OUTPUT_GROUP: &str = "_hidden_top_level_INTERNAL_";
pub(super) const NATIVE_TARGET_MEMBER_BYTES: usize = std::mem::size_of::<NativeTargetMember<'_>>()
    + std::mem::size_of::<[[u32; NATIVE_TARGET_MEMBER_WORDS]; 2]>();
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
pub(super) const TERMINAL_FRAME_BYTES: usize =
    std::mem::size_of::<[[[u8; 4]; WORDS]; CHUNK]>()
        + std::mem::size_of::<[[u32; 6]; 2]>()
        + std::mem::size_of::<[[u32; WORDS]; 2]>()
        + std::mem::size_of::<super::OriginalOrdinalCheckpoint>()
        + std::mem::size_of::<SourceOriginalGate>()
        + std::mem::size_of::<GraphReceiptWriter>()
        + std::mem::size_of::<[usize; 3]>()
        + std::mem::size_of::<Option<usize>>();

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
}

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
}

impl NativeTargetContext<'_> {
    fn member(&self, edge: &ConfiguredEdge, expected: usize) -> Option<NativeTargetMember<'_>> {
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
        if providers.len() != 2
            || !matches!(node.kind(), slug_analysis_v2::ConfiguredNodeKind::Rule)
        {
            return None;
        }
        let files = providers.default_info()?.receipt_files_only()?;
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
        })
    }
}

fn source_field_root(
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
        let checkpoint = originals.ordinal_checkpoint();
        let usage = writer.finished_usage()?;
        let mut original_gate = SourceOriginalGate::RootOriginal;
        let write = |row: &mut GraphReceiptRecord<'_>| {
            write_slot_fields(row, node, provider_slot, |value| {
                let frozen = source_frozen_ordinal(
                    originals,
                    &root,
                    SourceOriginalGate::RootOriginal,
                    &mut original_gate,
                    work.as_deref_mut().map(|work| (work, checkpoint.frozen)),
                )?;
                let before = terminal.then(|| originals.resolver.remaining_work());
                let occurrence = originals.depset_ordinal(&set.occurrence);
                if let (Some(work), Some(before)) = (work.as_deref_mut(), before) {
                    work.depset += before - originals.resolver.remaining_work();
                }
                let Some(occurrence) = occurrence else {
                    original_gate = SourceOriginalGate::DepsetOrdinal;
                    return Err(UNPROVED_ORIGINAL);
                };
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
                                        if originals.resolver.charge_terminal_work(1).is_err() {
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
                                    let alias = source_frozen_ordinal(
                                        originals,
                                        &target,
                                        SourceOriginalGate::TargetOriginal,
                                        &mut original_gate,
                                        work.as_deref_mut().map(|work| (work, checkpoint.frozen)),
                                    )?;
                                    let (_, files) =
                                        source_target_parts(&target).ok_or(NATIVE_CANDIDATE)?;
                                    let id =
                                        sources.selected_id(files).ok_or(UNPROVED_SELECTED_FILE)?;
                                    // Preserve aliases in the existing occurrence domains
                                    // used by required fields and optional providers.
                                    let [occurrence, backing] =
                                        originals.source_target_file_aliases(files);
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
        if !matches!(result, Ok(Ok(()))) {
            originals.discard_ordinals_after(checkpoint);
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
        let mut edges = compile_data_edges(analysis);
        for (index, input) in inputs.iter().enumerate() {
            if input.is_transitive()
                || edges
                    .next()
                    .and_then(|(_, edge)| context.member(edge, index))
                    .is_none()
            {
                return Ok(ShapeUnproved);
            }
        }
        if edges.next().is_some() {
            return Ok(ShapeUnproved);
        }

        let checkpoint = originals.ordinal_checkpoint();
        let mut gate = SourceOriginalGate::RootOriginal;
        let result = writer.try_supplement_within(NATIVE_TARGET_FRAME_TAG, budget, |row| {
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
                        ])
                    })?;
                    row.field(2, |value| {
                        value.sequence(inputs.len(), |rows| {
                            let edges = compile_data_edges(analysis);
                            for (index, (input, (raw, edge))) in
                                inputs.iter().zip(edges).enumerate()
                            {
                                let member = context.member(edge, index).ok_or(UNPROVED_SHAPE)?;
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
                                rows.item(|value| value.bytes(entry.as_flattened()))?;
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

pub(super) fn source_frozen_ordinal(
    originals: &mut Originals,
    value: &PublishedValueRef,
    unavailable: SourceOriginalGate,
    refusal: &mut SourceOriginalGate,
    terminal: Option<(&mut TerminalSourceWork, usize)>,
) -> Result<u32, GraphReceiptError> {
    let result = if let Some((work, checkpoint)) = terminal {
        let (result, [slot, ordinal, probes]) =
            originals.resolver.identify_with_terminal_work(value);
        work.slot += slot;
        work.ordinal += ordinal;
        work.probes += probes;
        // The suffix opens only after the preceding range fills. Ordinals
        // below the frame checkpoint belong to prior committed proofs.
        if matches!(&result, Ok(Some(ordinal)) if (ordinal.ordinal() as usize) < checkpoint) {
            work.committed_hits += 1;
        }
        result
    } else {
        originals.resolver.identify(value)
    };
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
