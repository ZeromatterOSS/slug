//! Exact frozen CrateInfo shells and edge-free fields from the sealed provider.

use std::sync::Arc;

use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::published_value::InheritedFrozenAliases;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::SealedOccurrenceResolver;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptWriter;
use starlark_map::small_map::SmallMap;

use super::PENDING_CRATE_FIELDS;
use super::ReceiptConfigurations;
use super::Written;
use super::label_components;
use super::write_crate_label;

#[path = "sealed_build_info.rs"]
mod build_info;
pub(super) use build_info::BuildInfoRefusal;
pub(super) const BUILD_INFO_TERMINAL_WORK_LIMIT: &str = "build_info_terminal_work_limit";
#[path = "sealed_cc_info.rs"]
mod cc_info;
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    feature = "native-probe-observer"
))]
pub(super) use cc_info::ConfirmedCompileData;
pub(super) use cc_info::DEFINITION_LIMIT;
pub(super) use cc_info::WALK_WORK as SHAPE_WORK_LIMIT;
#[path = "sealed_crate_compile_data.rs"]
mod compile_data;
pub(super) use compile_data::PreparedCompileData;
pub(super) use cc_info::{InheritedDefinitionPass, PreparedCompleteCrate};
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) use cc_info::PairedCrateProbe;
pub(super) use compile_data::CommittedCompilePair;
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) use compile_data::{
    InstalledPairAliasComparison, InstalledPairPreparation, RefusedCompilePair,
};
pub(super) use compile_data::CompilePairRow;
pub(super) use compile_data::PreparedCompileDataPair;
pub(super) use compile_data::PreparedCrateCohort;
#[path = "sealed_crate_source_targets.rs"]
mod source_targets;
pub(super) use source_targets::NativeTargetContext;
pub(super) use source_targets::SourceFieldAdmission;
pub(super) use source_targets::SourceOriginalGate;


const MAX_ORIGINALS: usize = 8_192;
const CC_ORIGINALS: usize = MAX_ORIGINALS + cc_info::MAX_NODES;
const MAX_DEPSET_OCCURRENCES: usize = 2_048;
const MAX_REPLAY_WORK: usize = 262_144;
// Only the final source-target phase may use the artifact registry's unused work.
const _: () = assert!(MAX_REPLAY_WORK + super::artifact_depsets::MAX_WORK == 524_288);
const MAX_SCRATCH: usize = 3 << 20;
type Depsets = SmallMap<AnalysisDepsetOccurrence, ()>;
const LATE_DEPSET_OCCURRENCES: usize =
    cc_info::PACKED_DEPSET_OCCURRENCES - MAX_DEPSET_OCCURRENCES;

enum DepsetOrdinalSuffix {
    Closed,
    Ready,
    Refused,
    Open(Depsets),
}

pub(super) const DEPSET_OCCURRENCE_LIMIT: &str = "cc_info_depset_occurrence_limit";
pub(super) const TERMINAL_DEP_INFO_DEPSET_REASONS: [&str; 3] = [
    "dep_info_depset_legacy_full",
    "dep_info_depset_prefix_append_work",
    "dep_info_depset_prefix_append_index",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DepsetOrdinalRefusal {
    LegacyFull,
    PrefixAppendWork,
    PrefixAppendIndex,
    Suffix,
}

impl DepsetOrdinalRefusal {
    fn from_prefix_append(error: PublishedValueError) -> Self {
        match error {
            PublishedValueError::Limit("receipt original occurrence work") => Self::PrefixAppendWork,
            _ => Self::PrefixAppendIndex,
        }
    }

    fn terminal_dep_info_reason(self) -> &'static str {
        match self {
            Self::LegacyFull => TERMINAL_DEP_INFO_DEPSET_REASONS[0],
            Self::PrefixAppendWork => TERMINAL_DEP_INFO_DEPSET_REASONS[1],
            Self::PrefixAppendIndex => TERMINAL_DEP_INFO_DEPSET_REASONS[2],
            Self::Suffix => DEPSET_OCCURRENCE_LIMIT,
        }
    }
}
type FileNodes = SmallMap<AnalysisDepsetNodeIdentity, ()>;
const MAX_SOURCE_MEMBERS_PER_FIELD: usize = 256;
const MAX_SOURCE_MEMBERS: usize = 2_048;
const MAX_SOURCE_PROBES: usize = 8_192;
const MAX_SOURCE_ENCODED_BYTES: usize = 512 << 10;
// Keep the original five-word-per-member frame allowance. Order and depth
// now come from the immutable File backing already borrowed by the writer.
const MAX_SOURCE_FRAME_BYTES: usize =
    MAX_SOURCE_MEMBERS_PER_FIELD * std::mem::size_of::<(PublishedValueRef, [u32; 5])>();
const TERMINAL_ORDINAL_CONTROL_BYTES: usize =
    SealedOccurrenceResolver::TERMINAL_ORDINAL_CONTROL_BYTES;
const _: () = assert!(
    MAX_SOURCE_MEMBERS_PER_FIELD * std::mem::size_of::<SourceTarget>()
        + std::mem::size_of::<SourceTargets>()
        + TERMINAL_ORDINAL_CONTROL_BYTES
        + std::mem::size_of::<Option<super::TerminalSourceRetry>>()
        <= MAX_SOURCE_FRAME_BYTES,
);
// The direct-capture Vec has retired before the optional membership bitmap
// and streaming chunk are live together.
const SOURCE_TERMINAL_BYTES: usize = TERMINAL_ORDINAL_CONTROL_BYTES
    + std::mem::size_of::<super::PendingProofs>()
    + std::mem::size_of::<Option<Vec<u64>>>()
    + std::mem::size_of::<bool>()
    + std::mem::size_of::<Option<[usize; 4]>>()
    + std::mem::size_of::<Option<[usize; 2]>>()
    + std::mem::size_of::<Option<super::TerminalSourceRetry>>()
    + std::mem::size_of::<super::TerminalSourceRetry>()
    + std::mem::size_of::<[usize; 6]>()
    + source_targets::TERMINAL_FRAME_BYTES;
// The native cohort shares the remaining physical source frame allowance.
pub(super) const NATIVE_TARGET_RETRY_ROWS: usize = (MAX_SOURCE_FRAME_BYTES
    - SOURCE_TERMINAL_BYTES
    - std::mem::size_of::<super::NativeTargetRetries>()
    - source_targets::NATIVE_TARGET_BASELINE_BYTES
    - std::mem::size_of::<[usize; 12]>())
    / std::mem::size_of::<u16>();
const _: () = assert!(NATIVE_TARGET_RETRY_ROWS > 0);

/// Borrowed paid prefix and bounded work census for a retained provider turn.
pub(super) struct RetainedSuffixPrefix<'a> {
    pub(super) index: &'a slug_build_api_v2::published_value::PreparedFrozenPrefixIndex,
    pub(super) attempts: std::cell::Cell<usize>,
    pub(super) work: std::cell::Cell<usize>,
}

const _: () = assert!(std::mem::size_of::<RetainedSuffixPrefix<'_>>() <=
    std::mem::size_of::<slug_build_api_v2::published_value::PreparedFrozenPrefixIndex>());

#[derive(Default)]
pub(super) struct SealedCrateFields(Option<Originals>, Option<cc_info::CcInfos>);

#[derive(Clone, Copy, Debug)]
pub(super) enum InheritedCrateUnavailable {
    Originals,
    Definitions,
    Prefix,
}

pub(super) struct InheritedCrates<'a> {
    joint: &'a cc_info::CcInfos,
    indexed: Option<&'a cc_info::InheritedDefinitions<'a>>,
    originals: InheritedFrozenAliases<'a>,
}

#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    feature = "native-probe-observer"
))]
pub(super) struct CompileDataPrefix {
    owner: PublishedValueRef,
    raw: [std::num::NonZeroUsize; 9],
    len: usize,
    prior: [Option<u32>; 9],
    pub(super) counts: [usize; 3],
    pub(super) work: [usize; 3],
    pub(super) at_source_entry: bool,
}

enum PairedOriginals<'a> {
    HitOnly(InheritedFrozenAliases<'a>),
    Indexed {
        resolver: &'a mut SealedOccurrenceResolver,
        prefix: &'a slug_build_api_v2::published_value::PreparedFrozenPrefixIndex,
    },
}

pub(super) struct PairedCrates<'a> {
    joint: &'a cc_info::CcInfos,
    indexed: Option<&'a cc_info::InheritedDefinitions<'a>>,
    originals: PairedOriginals<'a>,
}

pub(super) use cc_info::TerminalEnvOrdinals;

impl PairedCrates<'_> {
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn shared_definition_probes(&self) -> usize {
        self.indexed.map_or(0, cc_info::InheritedDefinitions::probes)
    }

    pub(super) fn prepare_complete_crate<'a>(
        &self,
        remaining: &mut (usize, usize),
        pair: CompilePairRow<'a>,
        selected: &super::SelectedCrateLinks<'_>,
        required_digest: &[u8; 32],
        env: &mut TerminalEnvOrdinals,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] probe: &mut PairedCrateProbe,
    ) -> Result<Result<PreparedCompleteCrate<'a>, cc_info::CrateOverlayRefusal>, GraphReceiptError> {
        let current;
        let (originals, env) = match &self.originals {
            PairedOriginals::HitOnly(originals) => (originals, None),
            PairedOriginals::Indexed { resolver, prefix } => {
                current = resolver.inherited_frozen_aliases_from_prefix(prefix)
                    .ok_or(GraphReceiptError::Unsupported("changed paired CrateInfo original prefix"))?;
                (&current, Some(env))
            }
        };
        self.joint.prepare_complete_crate(
            self.indexed, originals, remaining, pair, selected, required_digest, env,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            probe,
        )
    }

    pub(super) fn write_complete_crate(
        &mut self,
        prepared: PreparedCompleteCrate<'_>,
        ticket: CommittedCompilePair<'_, '_>,
        residual: &mut (usize, usize),
        work: &mut usize,
        env: TerminalEnvOrdinals,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] probe: &mut PairedCrateProbe,
    ) -> Result<bool, GraphReceiptError> {
        if prepared.has_deferred_aliases() {
            let PairedOriginals::Indexed { resolver, prefix } = &mut self.originals else {
                return Ok(false);
            };
            return prepared.write_with_streamed_collections(
                ticket, residual, work, resolver, prefix, env,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                probe,
            );
        }
        if env.is_empty() {
            return prepared.write(ticket, residual);
        }
        let PairedOriginals::Indexed { resolver, prefix } = &mut self.originals else {
            return Ok(false);
        };
        prepared.write_with_env_ordinals(ticket, residual, work, resolver, prefix, env)
    }
}

impl InheritedCrates<'_> {
    #[cfg(all(
        test,
        feature = "installed-cquery-diagnostic",
        feature = "native-probe-observer"
    ))]
    pub(super) fn capture_compile_data_prefix(
        &self,
        provider: &ProviderOccurrence,
        work: &mut usize,
    ) -> Option<CompileDataPrefix> {
        // Paid linear coordinate lookup and the existing closed raw walk.
        let setup = provider.fields().len() + 1;
        if *work < setup + 1024 {
            return None;
        }
        let resolver = self.originals.resolver();
        let counts = resolver.committed_frozen_counts();
        if counts[2] != 0 {
            return None;
        }
        let initial = *work;
        *work -= setup;
        let raw = (|| {
            let owner = provider.original_origin()?;
            let (_, field) = provider
                .fields()
                .iter()
                .find(|(name, _)| name.as_str() == "compile_data")?;
            let wrapper = field.original_origin()?;
            let probe =
                slug_analysis_v2::receipt_direct_file_occurrences(owner, "compile_data", wrapper)
                    .ok()??;
            Some((owner, probe))
        })();
        let Some((owner, probe)) = raw else {
            *work -= 1024;
            return None;
        };
        *work -= probe.work;
        let after_raw = *work;
        let keys = probe.frozen_keys();
        let found = resolver.probe_committed_frozen_batch(keys, work).ok()?;
        let mut raw = [keys[0]; 9];
        let mut prior = [None; 9];
        raw[..keys.len()].copy_from_slice(keys);
        for (prior, found) in prior.iter_mut().zip(found) {
            *prior = found.map(|slot| slot.ordinal());
        }
        Some(CompileDataPrefix {
            owner: owner.clone(),
            raw,
            len: keys.len(),
            prior,
            counts,
            work: [initial, initial - after_raw, after_raw - *work],
            at_source_entry: false,
        })
    }

    pub(super) fn write_from_residual(
        &mut self,
        writer: &mut GraphReceiptWriter,
        residual: &mut (usize, usize),
        source_reserve: (usize, usize),
        required_body_digest: &[u8; 32],
        selected: &super::SelectedCrateLinks<'_>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] census: Option<
            &mut CrateOverlayCensus,
        >,
        #[cfg(all(
            test,
            feature = "installed-cquery-diagnostic",
            feature = "native-probe-observer"
        ))]
        continuation: Option<&mut ConfirmedCompileData<'_>>,
    ) -> Result<Result<(), cc_info::CrateOverlayRefusal>, GraphReceiptError> {
        self.joint.write_inherited_crate_from_residual(
            self.indexed,
            &self.originals,
            writer,
            residual,
            source_reserve,
            required_body_digest,
            selected,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            census,
            #[cfg(all(
                test,
                feature = "installed-cquery-diagnostic",
                feature = "native-probe-observer"
            ))]
            continuation,
        )
    }
}

pub(super) use build_info::{BuildInfoRetry, MAX_PENDING_BUILD_INFOS, is_build_info};
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) use cc_info::{CrateOverlayCensus, CrateOverlayRefusal, DepInfoDepsetCutoffRows};
pub(super) use cc_info::{
    CC_INFO_REFUSALS, DEP_INFO_REFUSALS, LateIndexWork, is_cc_info, is_late_candidate,
    is_selected_link_payload, selected_rust_payload_kind,
};

#[derive(Clone, Copy)]
#[cfg_attr(test, derive(Debug, PartialEq))]
struct OriginalOrdinalCheckpoint {
    frozen: usize,
    synthetic: usize,
    depsets: usize,
    file_nodes: usize,
}

struct Originals {
    resolver: SealedOccurrenceResolver,
    late_ordinals: bool,
    depsets: Depsets,
    depset_suffix: DepsetOrdinalSuffix,
    file_nodes: FileNodes,
    source_probes: usize,
    source_members: usize,
    source_bytes: usize,
    build_info: build_info::Budget,
}

#[derive(Default)]
pub(super) struct CrateOriginalFrame {
    shell: Option<(u32, bool)>,
    covered: u64,
    fields: [[u8; 10]; PENDING_CRATE_FIELDS.len()],
    count: usize,
    source_targets: Option<(usize, SourceTargets)>,
    build_info_deps: Option<(usize, build_info::BuildInfoDeps)>,
}

impl CrateOriginalFrame {
    pub(super) fn covered(&self) -> u64 {
        self.covered
    }

    pub(super) fn has_evidence(&self) -> bool {
        self.shell.is_some() || self.covered != 0
    }

    pub(super) fn overlay_links(&self, provider: &ProviderOccurrence) -> super::CrateOverlayLinks {
        let fields = provider.fields();
        let mut bits = if self.shell.is_some() {
            super::CrateOverlayLinks::REQUIRED_SHELL
        } else {
            0
        };
        for (bit, name) in PENDING_CRATE_FIELDS.iter().enumerate() {
            if fields
                .get_index_of(*name)
                .is_some_and(|slot| self.covered & (1 << slot) != 0)
            {
                bits |= 1 << bit;
            }
        }
        super::CrateOverlayLinks(bits)
    }

    pub(super) fn write(
        &self,
        value: GraphReceiptValue<'_>,
        configurations: &mut ReceiptConfigurations,
    ) -> Written {
        let (shell, schema) = self.shell.unwrap_or((u32::MAX, false));
        // One optional shell and one ordered fixed-width row for each bit in
        // the supplemental mask. Dict rows have no typed depset ordinal.
        let source_bit = self
            .source_targets
            .as_ref()
            .map_or(0, |(slot, _)| 1 << slot);
        let build_info_bit = self.build_info_deps.as_ref().map_or(0, |(slot, _)| 1 << slot);
        let scalar_fields = |value: GraphReceiptValue<'_>| {
            value.bytes_parts([
                &shell.to_be_bytes(),
                &[u8::from(schema)],
                &(self.covered & !(source_bit | build_info_bit)).to_be_bytes(),
                self.fields[..self.count].as_flattened(),
            ])
        };
        if source_bit == 0 && build_info_bit == 0 {
            return scalar_fields(value);
        }
        value.record(1, |row| {
            row.field(1, scalar_fields)?;
            if let Some((slot, targets)) = &self.source_targets {
                row.field(2, |value| value.u32(*slot as u32))?;
                row.field(3, |value| targets.write(value))?;
            }
            if let Some((slot, build_info)) = &self.build_info_deps {
                row.field(4, |value| value.u32(*slot as u32))?;
                row.field(5, |value| build_info.write(value, configurations))?;
            }
            Ok(())
        })
    }
}

fn descriptor_error(_: PublishedValueError) -> GraphReceiptError {
    GraphReceiptError::Unsupported("invalid sealed CrateInfo descriptor")
}

pub(super) fn is_allocator_archive(identity: &ProviderIdentity) -> bool {
    identity.user_id().is_some_and(|id| {
        id.source_label() == super::build_info_shapes::PROVIDERS_SOURCE
            && id.exported_name() == "AllocatorLibrariesImplInfo"
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub(super) enum AllocatorArchiveRefusal {
    Schema,
    MissingOriginal,
    NativeFile,
    OrdinalBudget,
    OrdinalUnavailable,
    OrdinalEntries,
    LateConfiguration,
    LateReceiptLimit,
}

impl AllocatorArchiveRefusal {
    pub(super) const NAMES: [&str; 8] = [
        "allocator_archive_schema",
        "allocator_archive_missing_original",
        "allocator_archive_native_file",
        "allocator_archive_ordinal_budget",
        "allocator_archive_ordinal_unavailable",
        "allocator_archive_ordinal_entries",
        "allocator_archive_late_configuration",
        "allocator_archive_late_receipt_limit",
    ];
}

pub(super) struct AllocatorArchive {
    provider: u32,
    file: u32,
    artifact: AnalysisArtifact,
}

impl AllocatorArchive {
    pub(super) fn write(
        &self,
        value: GraphReceiptValue<'_>,
        configurations: &mut ReceiptConfigurations,
    ) -> Written {
        self.write_with(value, |bytes| configurations.register(bytes))
    }

    fn write_with(
        &self,
        value: GraphReceiptValue<'_>,
        configuration_id: impl FnMut(&Arc<[u8]>) -> Result<u32, GraphReceiptError>,
    ) -> Written {
        value.record(1, |row| {
            row.field(1, |value| value.u32(self.provider))?;
            row.field(2, |value| {
                super::write_crate_artifact_with(value, &self.artifact, Some(self.file), configuration_id)
            })
        })
    }
}

impl SealedCrateFields {
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn compile_data_donor_probe(
        &self,
        provider: &ProviderOccurrence,
        artifacts: Option<&super::artifact_depsets::SealedSourceArtifacts>,
    ) -> Option<serde_json::Value> {
        const LOOKUP_WORK: usize = 16_384;
        let origin = provider.original_origin()?;
        let PublishedNode::Provider(row) = origin.node() else { return None };
        let slot = row.names.field_index("compile_data")?;
        if row.identity.as_ref() != provider.identity()
            || !row.has_schema
            || row.files_to_run.is_some()
            || provider.fields().get_index_of("compile_data") != Some(slot)
        {
            return None;
        }
        let field = provider.field("compile_data")?;
        let AnalysisValueKind::Depset(projected) = field.kind() else { return None };
        let edge = origin.arena().edges(row.values).ok()?.get(slot)?;
        let raw = origin.arena().resolve(edge).ok()?;
        let PublishedNode::Depset(set) = raw.node() else { return None };
        if !field.original_origin().is_some_and(|field| field.same_original(&raw))
            || set.element_type != AnalysisValueType::Artifact
            || projected.element_type() != set.element_type
            || projected.order() != set.order
            || projected.depth() != set.depth
            || !projected.occurrence().shares_with(&set.occurrence)
        {
            return None;
        }
        // Projection admission already compared the ordered body or an admitted
        // canonical rewrap. Distinguish the immediate rewrap without walking children.
        let inputs = raw.arena().depset_inputs(set).ok()?;
        let root_rewrap = if inputs.len() == 1
            && let Some(input) = inputs.get(0).filter(|input| input.is_transitive())
        {
            let inner = raw.arena().resolve(input.edge()).ok()?;
            let PublishedNode::Depset(inner) = inner.node() else { return None };
            inner.order != set.order
        } else {
            false
        };

        let mut work = LOOKUP_WORK;
        let mut charge = |spent| {
            work = work.checked_sub(spent)
                .ok_or(PublishedValueError::Limit("compile_data donor diagnostic"))?;
            Ok(())
        };
        let artifact = artifacts.map(|artifacts| artifacts.compile_data_donor(projected, &mut charge));
        let frozen = self.0.as_ref().map(|originals| {
            originals.resolver.existing_resolved_ordinal_with_work(&raw, &mut charge)
        });
        let (artifact, artifact_status) = match artifact {
            Some(Ok(Some(row))) => (Some(row), 0),
            Some(Ok(None)) => (None, 1),
            None => (None, 2),
            Some(Err(PublishedValueError::Limit(_))) => (None, 3),
            Some(Err(_)) => (None, 4),
        };
        let (frozen, frozen_status) = match frozen {
            Some(Ok(Some(ordinal))) => (Some(ordinal.ordinal()), 0),
            Some(Ok(None)) => (None, 1),
            None => (None, 2),
            Some(Err(PublishedValueError::Limit(_))) => (None, 3),
            Some(Err(_)) => (None, 4),
        };
        Some(serde_json::json!({
            "artifact": artifact,
            "frozen": frozen,
            "status": [artifact_status, frozen_status],
            "root": [inputs.len(), projected.successors().len(), usize::from(root_rewrap)],
            "work": LOOKUP_WORK - work,
        }))
    }

    pub(super) fn reserve_selected_rust_shape_work(&mut self) -> Result<(), GraphReceiptError> {
        if self.1.is_none() {
            self.1 = Some(cc_info::CcInfos::with_reserved_rust_definitions()?);
        }
        self.1.as_mut().expect("admitted joint proof").reserve_rust_shape();
        Ok(())
    }

    pub(super) fn release_selected_rust_shape_work(&mut self) {
        if let Some(joint) = &mut self.1 {
            joint.release_rust_shape();
        }
    }

    #[cfg(test)]
    pub(super) fn prepare_extended_rust_for_test(&mut self) -> Result<(), GraphReceiptError> {
        let mut originals = Originals::new()?;
        originals.resolver.open_reserved_ordinal_prefix(CC_ORIGINALS).map_err(descriptor_error)?;
        self.0 = Some(originals);
        self.begin_extended_rust()
    }

    pub(super) fn begin_extended_rust(&mut self) -> Result<(), GraphReceiptError> {
        self.1
            .as_mut()
            .expect("admitted joint proof")
            .open_rust_definition_suffix()?;
        self.open_late_ordinals()
    }

    pub(super) fn with_terminal_shape_work<T>(
        &mut self,
        allowance: usize,
        run: impl FnOnce(&mut Self, bool) -> T,
    ) -> Result<(T, usize), GraphReceiptError> {
        if allowance == 0 || self.1.is_none() || self.optional_writer_exhausted() {
            return Ok((run(self, false), 0));
        }
        if self.1.as_ref().is_some_and(cc_info::CcInfos::has_reserved_rust_definitions) {
            self.begin_extended_rust()?;
        }
        let previous = self.1.as_mut().expect("admitted joint proof")
            .begin_terminal_shape_work(allowance);
        let result = run(self, true);
        let used = self.1.as_mut().expect("admitted joint proof")
            .finish_terminal_shape_work(allowance, previous);
        Ok((result, used))
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn with_retained_cc_shape_work<T>(
        &mut self,
        allowance: usize,
        run: impl FnOnce(&mut Self, bool) -> T,
    ) -> (T, usize) {
        let ready = self.0.as_ref().is_some_and(|originals| {
            originals.late_ordinals && !originals.build_info.synthetic_ordinal_storage_is_live()
        }) && self
            .1
            .as_ref()
            .is_some_and(cc_info::CcInfos::retained_cc_shape_ready);
        if allowance == 0 || !ready {
            return (run(self, false), 0);
        }
        let originals = self.0.as_ref().expect("retained Cc originals");
        let checkpoint = originals.ordinal_checkpoint();
        let frontier = originals.resolver.terminal_frontier();
        let previous = self
            .1
            .as_mut()
            .expect("retained Cc shape")
            .begin_terminal_shape_work(allowance);
        let result = run(self, true);
        let used = self
            .1
            .as_mut()
            .expect("retained Cc shape")
            .finish_terminal_shape_work(allowance, previous);
        let originals = self.0.as_ref().expect("retained Cc originals");
        assert_eq!(originals.ordinal_checkpoint(), checkpoint);
        assert_eq!(originals.resolver.terminal_frontier(), frontier);
        assert!(!originals.build_info.synthetic_ordinal_storage_is_live());
        (result, used)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn write_retained_cc_link_payload(
        &mut self,
        writer: &mut GraphReceiptWriter,
        node: u32,
        slot: usize,
        provider: &ProviderOccurrence,
        configurations: &mut ReceiptConfigurations,
        budget: &mut (usize, usize),
    ) -> Result<Result<(), &'static str>, GraphReceiptError> {
        let Some(origin) = provider.original_origin() else {
            return Ok(Err("cc_info_original_unavailable"));
        };
        let (Some(originals), Some(joint)) = (&mut self.0, &mut self.1) else {
            return Err(GraphReceiptError::Unsupported(
                "missing retained Cc proof owner",
            ));
        };
        joint.write_retained_cc(
            originals,
            writer,
            configurations,
            budget,
            (node, slot),
            origin,
        )
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn with_retained_suffix_shape_work<T>(
        &mut self, allowance: usize, run: impl FnOnce(&mut Self, bool) -> T,
    ) -> (T, usize) {
        let ready = self.0.as_ref().is_some_and(|originals| {
            originals.late_ordinals && !originals.build_info.synthetic_ordinal_storage_is_live()
        }) && self.1.as_ref().is_some_and(cc_info::CcInfos::retained_cc_shape_ready);
        if allowance == 0 || !ready {
            return (run(self, false), 0);
        }
        let originals = self.0.as_ref().expect("retained suffix originals");
        let before = originals.ordinal_checkpoint();
        let frontier = originals.resolver.terminal_frontier();
        let joint = self.1.as_mut().expect("retained suffix definitions");
        joint.retire_shared_definition_index();
        let previous = joint.begin_terminal_shape_work(allowance);
        let result = run(self, true);
        let used = self.1.as_mut().expect("retained suffix definitions")
            .finish_terminal_shape_work(allowance, previous);
        let originals = self.0.as_ref().expect("retained suffix originals");
        let after = originals.ordinal_checkpoint();
        let next_frontier = originals.resolver.terminal_frontier();
        assert_eq!((next_frontier[1], next_frontier[2]), (frontier[1], frontier[2]));
        assert!(next_frontier[3] <= frontier[3]);
        assert!((before.frozen..=frontier[1]).contains(&after.frozen));
        assert_eq!((after.synthetic, after.file_nodes), (before.synthetic, before.file_nodes));
        assert!((before.depsets..=cc_info::PACKED_DEPSET_OCCURRENCES).contains(&after.depsets));
        assert!(!originals.build_info.synthetic_ordinal_storage_is_live());
        (result, used)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn charge_retained_suffix(&self, work: usize) -> bool {
        self.1.as_ref().is_some_and(|joint| joint.charge_retained_suffix(work))
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) const RETAINED_BODY_INITIAL_WORK: usize = cc_info::CcInfos::RETAINED_BODY_INITIAL_WORK;

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn retained_suffix_work(&self) -> usize {
        self.1.as_ref().expect("retained suffix definitions").retained_suffix_work()
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn with_retained_body_work<T>(
        &mut self, offer: usize, run: impl FnOnce(&mut Self) -> T,
    ) -> (T, usize) {
        let before = self.1.as_ref().expect("retained suffix definitions")
            .begin_retained_body_work(offer);
        let result = run(self);
        let spent = self.1.as_ref().expect("retained suffix definitions")
            .finish_retained_body_work(before, offer);
        (result, spent)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn retained_frozen_prefix_ready(
        &self, prefix: &slug_build_api_v2::published_value::PreparedFrozenPrefixIndex,
    ) -> bool {
        self.0.as_ref().is_some_and(|originals| originals.resolver.retained_frozen_prefix_ready(prefix))
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn write_retained_suffix(
        &mut self,
        writer: &mut GraphReceiptWriter,
        coordinate: (u32, usize),
        provider: &ProviderOccurrence,
        configurations: &mut ReceiptConfigurations,
        budget: &mut (usize, usize),
        prefix: Option<&RetainedSuffixPrefix<'_>>,
    ) -> Result<Result<(), &'static str>, GraphReceiptError> {
        let Some(root) = provider.original_origin() else {
            return Ok(Err("cc_info_original_unavailable"));
        };
        let (Some(originals), Some(joint)) = (&mut self.0, &mut self.1) else {
            return Ok(Err(cc_info::DEFINITION_LIMIT));
        };
        joint.write_retained_suffix(originals, writer, configurations, budget, coordinate, root, prefix)
    }

    pub(super) fn allow_terminal_depsets(&mut self) {
        if let Some(originals) = &mut self.0 {
            originals.allow_terminal_depsets();
        }
    }

    pub(super) fn open_remaining_rust_definitions(&mut self) -> bool {
        self.1.as_mut().is_some_and(cc_info::CcInfos::open_remaining_rust_definitions)
    }

    pub(super) fn open_late_ordinals(&mut self) -> Result<(), GraphReceiptError> {
        if self.1.is_none() {
            cc_info::check_definition_scratch(0)?;
        }
        let originals = self.0.as_mut().expect("baseline sealed provider visited");
        if !originals.late_ordinals {
            originals.resolver.open_reserved_ordinal_prefix(CC_ORIGINALS).map_err(descriptor_error)?;
            originals.resolver.allow_late_ordinal_suffix(cc_info::RUST_ORIGINAL_SUFFIX)
                .map_err(descriptor_error)?;
            originals.late_ordinals = true;
        }
        Ok(())
    }

    pub(super) fn allow_terminal_original_ordinal_growth(&mut self) -> Result<(), GraphReceiptError> {
        self.open_late_ordinals()?;
        self.0.as_mut().expect("early BuildInfo has original proof state")
            .resolver.allow_late_ordinal_suffix_growth(cc_info::PACKED_FROZEN_ORIGINALS - CC_ORIGINALS)
            .map_err(descriptor_error)
    }

    pub(super) fn terminal_source_wire_reserve(
        &self,
        candidates: usize,
        artifact_work: &super::artifact_depsets::SealedArtifactWork,
    ) -> (usize, usize) {
        if candidates == 0 {
            return (0, 0);
        }
        let original = self.0.as_ref().map_or(0, |state| state.resolver.remaining_work());
        source_targets::terminal_wire_reserve(candidates, original + artifact_work.remaining())
    }

    pub(super) fn begin_terminal_source_targets(
        &mut self,
        artifact_work: super::artifact_depsets::SealedArtifactWork,
        keep_pair_definitions: bool,
    ) -> Result<(bool, [usize; 2]), GraphReceiptError> {
        self.open_late_ordinals()?;
        let originals = self.0.as_mut().expect("admitted original proof");
        let credit = originals.build_info.retire_for_source_targets()
            .expect("terminal source phase entered once");
        if !keep_pair_definitions {
            drop(self.1.take());
        }
        // Retained Cc definitions stay within their existing scratch cap.
        // Only retired BuildInfo storage is transferred to Source.
        let before = originals.resolver.remaining_work();
        let unused = artifact_work.into_remaining();
        let ready = match originals.resolver.extend_final_ordinals(
            slug_build_api_v2::published_value::RETAINED_FACT_LIMIT,
            credit,
            unused,
        ) {
            Ok(()) => true,
            Err(PublishedValueError::Limit(_)) => false,
            Err(error) => return Err(descriptor_error(error)),
        };
        Ok((ready, [before, unused]))
    }

    #[cfg(all(
        test,
        feature = "installed-cquery-diagnostic",
        feature = "native-probe-observer"
    ))]
    pub(super) fn probe_compile_data_frozen_batch(
        &self,
        keys: &[std::num::NonZeroUsize],
        work: &mut usize,
    ) -> Option<(
        [usize; 3],
        Result<[Option<u32>; SealedOccurrenceResolver::MAX_FROZEN_BATCH], PublishedValueError>,
    )> {
        let resolver = &self.0.as_ref()?.resolver;
        let counts = resolver.committed_frozen_counts();
        let result = resolver
            .probe_committed_frozen_batch(keys, work)
            .map(|ordinals| ordinals.map(|ordinal| ordinal.map(|ordinal| ordinal.ordinal())));
        Some((counts, result))
    }

    #[cfg(all(
        test,
        feature = "installed-cquery-diagnostic",
        feature = "native-probe-observer"
    ))]
    pub(super) fn compile_data_prefix_still_live(&self, prefix: &CompileDataPrefix) -> bool {
        self.0
            .as_ref()
            .is_some_and(|originals| originals.resolver.committed_frozen_counts() == prefix.counts)
    }

    #[cfg(all(
        test,
        feature = "installed-cquery-diagnostic",
        feature = "native-probe-observer"
    ))]
    pub(super) fn probe_compile_data_carried_tail(
        &self,
        prefix: &CompileDataPrefix,
        owner: &PublishedValueRef,
        keys: &[std::num::NonZeroUsize],
        work: &mut usize,
    ) -> Option<(
        [usize; 3],
        Result<[Option<u32>; SealedOccurrenceResolver::MAX_FROZEN_BATCH], PublishedValueError>,
    )> {
        let resolver = &self.0.as_ref()?.resolver;
        let counts = resolver.committed_frozen_counts();
        let result = if *work < keys.len() + 1 {
            Err(PublishedValueError::Limit(
                "receipt original occurrence work",
            ))
        } else {
            *work -= keys.len() + 1;
            if !prefix.at_source_entry
                || !prefix.owner.same_original(owner)
                || keys != &prefix.raw[..prefix.len]
            {
                Err(PublishedValueError::Invalid(
                    "receipt frozen prefix owner changed",
                ))
            } else {
                // Only the Source pass intervenes after the checked entry.
                // Its writer trials rollback their own checkpoints, keeping
                // the previously committed base/suffix prefix intact.
                resolver.probe_frozen_tail_after_committed_prefix(
                    [prefix.counts[0], prefix.counts[1]],
                    keys,
                    &prefix.prior[..prefix.len],
                    work,
                )
            }
        };
        Some((counts, result))
    }

    pub(super) fn terminal_source_frontier(&self) -> [usize; 4] {
        self.0.as_ref().expect("admitted original proof").resolver.terminal_frontier()
    }

    pub(super) fn prepare_shared_definition_index(&mut self, available: &mut usize) {
        if let Some(joint) = &mut self.1 {
            joint.prepare_shared_definition_index(available);
        }
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn retire_shared_definition_index(&mut self) {
        if let Some(joint) = &mut self.1 {
            joint.retire_shared_definition_index();
        }
    }

    pub(super) fn retire_pair_definitions(&mut self) {
        drop(self.1.take());
    }

    pub(super) fn terminal_source_depset_frontier(&self) -> [usize; 2] {
        let originals = self.0.as_ref().expect("admitted original proof");
        let suffix = match &originals.depset_suffix {
            DepsetOrdinalSuffix::Closed => 0,
            DepsetOrdinalSuffix::Ready => 1,
            DepsetOrdinalSuffix::Refused => 2,
            DepsetOrdinalSuffix::Open(_) => 3,
        };
        [originals.ordinal_checkpoint().depsets, suffix]
    }

    pub(super) fn charge_terminal_source_work(&mut self, work: usize) -> bool {
        self.0.as_mut().expect("admitted original proof").resolver
            .charge_terminal_work(work).is_ok()
    }

    pub(super) fn terminal_shape_definitions(&self) -> [u16; 2] {
        self.1
            .as_ref()
            .map_or([0; 2], cc_info::CcInfos::terminal_shape_definitions)
    }

    pub(super) fn proof_work(&self) -> [usize; 3] {
        let original = self
            .0
            .as_ref()
            .map_or(0, |proof| MAX_REPLAY_WORK - proof.resolver.remaining_work());
        let [walk, committed] = self.1.as_ref().map_or([0; 2], cc_info::CcInfos::proof_work);
        [original, walk, committed]
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn enable_dep_info_root_cutoff(&mut self) {
        if let Some(joint) = &mut self.1 {
            joint.enable_dep_info_root_cutoff();
        }
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn used_dep_info_root_cutoff(&self) -> bool {
        self.1.as_ref().is_some_and(cc_info::CcInfos::used_dep_info_root_cutoff)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn dep_info_depset_cutoff(&self) -> Option<DepInfoDepsetCutoffRows> {
        self.1.as_ref().and_then(cc_info::CcInfos::dep_info_depset_cutoff)
    }

    pub(super) fn late_rust_shape(&self) -> Option<([usize; 2], LateIndexWork)> {
        self.1.as_ref().and_then(cc_info::CcInfos::late_rust_shape)
    }

    pub(super) fn write_selected_link_payload(
        &mut self,
        writer: &mut GraphReceiptWriter,
        node: u32,
        slot: usize,
        provider: &ProviderOccurrence,
        configurations: &mut ReceiptConfigurations,
        budget: &mut (usize, usize),
    ) -> Result<Result<(), &'static str>, GraphReceiptError> {
        let Some(origin) = provider.original_origin() else {
            return Ok(Err("cc_info_original_unavailable"));
        };
        if self.0.is_none() {
            self.0 = Some(Originals::new()?);
        }
        if self.1.is_none() {
            self.1 = Some(cc_info::CcInfos::new()?);
        }
        let originals = self.0.as_mut().expect("admitted originals");
        let joint = self.1.as_mut().expect("admitted CcInfo table");
        originals
            .resolver
            .open_reserved_ordinal_prefix(CC_ORIGINALS)
            .map_err(descriptor_error)?;
        joint.write_selected(originals, writer, configurations, budget, (node, slot), origin)
    }

    pub(super) fn write_committed_provider_reference(
        &self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        coordinate: (u32, usize),
        provider: &ProviderOccurrence,
    ) -> Result<bool, GraphReceiptError> {
        let (Some(joint), Some(root)) = (&self.1, provider.original_origin()) else {
            return Ok(false);
        };
        joint.write_committed_provider_reference(writer, budget, coordinate, root)
    }

    pub(super) fn write_committed_crate(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        coordinate: (u32, usize),
        provider: &ProviderOccurrence,
    ) -> Result<Result<(), &'static str>, GraphReceiptError> {
        let Some(original) = provider.original_origin() else {
            return Ok(Err("crate_info_projection_partial"));
        };
        let Some(joint) = &mut self.1 else {
            return Ok(Err("crate_info_original_projection_partial"));
        };
        joint.write_committed_crate(writer, budget, coordinate, original)
    }

    pub(super) fn write_direct_crate(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        coordinate: (u32, usize),
        provider: &ProviderOccurrence,
        configurations: &mut ReceiptConfigurations,
    ) -> Result<Result<(), &'static str>, GraphReceiptError> {
        match self.write_committed_crate(writer, budget, coordinate, provider)? {
            Err("crate_info_original_projection_partial") => self.write_selected_link_payload(
                writer,
                coordinate.0,
                coordinate.1,
                provider,
                configurations,
                budget,
            ),
            outcome => Ok(outcome),
        }
    }

    pub(super) fn write_required_crate_overlay(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        coordinate: (u32, usize),
        provider: &ProviderOccurrence,
        required_body_digest: &[u8; 32],
        selected_links: Option<&super::SelectedCrateLinks<'_>>,
    ) -> Result<Result<(), &'static str>, GraphReceiptError> {
        let (Some(originals), Some(joint)) = (&mut self.0, &self.1) else {
            return Ok(Err(cc_info::DEFINITION_LIMIT));
        };
        joint.write_required_crate_overlay(
            originals,
            writer,
            budget,
            coordinate,
            provider,
            required_body_digest,
            selected_links,
        )
    }

    pub(super) fn with_inherited_crate<T>(
        &mut self,
        residual: &mut (usize, usize),
        prefix: Option<&slug_build_api_v2::published_value::PreparedFrozenPrefixIndex>,
        pass: InheritedDefinitionPass,
        run: impl FnOnce(InheritedCrates<'_>, &mut (usize, usize)) -> T,
    ) -> Result<T, InheritedCrateUnavailable> {
        let originals = self.0.as_mut().ok_or(InheritedCrateUnavailable::Originals)?;
        let joint = self.1.as_mut().ok_or(InheritedCrateUnavailable::Definitions)?;
        if let Some(prefix) = prefix {
            // Validate the carried lease before spending work on a second index.
            let originals = originals.resolver.inherited_frozen_aliases_from_prefix(prefix)
                .ok_or(InheritedCrateUnavailable::Prefix)?;
            return Ok(joint.with_inherited_definitions(residual, pass, |joint, indexed, residual| {
                run(InheritedCrates { joint, indexed, originals }, residual)
            }));
        }
        Ok(joint.with_inherited_definitions(residual, pass, |joint, indexed, residual| {
            let originals = originals.resolver.inherited_frozen_aliases(&mut residual.0);
            run(InheritedCrates { joint, indexed, originals }, residual)
        }))
    }

    pub(super) fn with_paired_crates<T>(
        &mut self,
        residual: &mut (usize, usize),
        prefix: Option<&slug_build_api_v2::published_value::PreparedFrozenPrefixIndex>,
        run: impl FnOnce(PairedCrates<'_>, &mut (usize, usize)) -> T,
    ) -> Result<T, InheritedCrateUnavailable> {
        let originals = self.0.as_mut().ok_or(InheritedCrateUnavailable::Originals)?;
        let joint = self.1.as_mut().ok_or(InheritedCrateUnavailable::Definitions)?;
        let resolver = &mut originals.resolver;
        let originals = if let Some(prefix) = prefix {
            resolver.inherited_frozen_aliases_from_prefix(prefix)
                .ok_or(InheritedCrateUnavailable::Prefix)?;
            PairedOriginals::Indexed { resolver, prefix }
        } else {
            PairedOriginals::HitOnly(resolver.inherited_frozen_aliases(&mut residual.0))
        };
        Ok(joint.with_inherited_definitions(residual, InheritedDefinitionPass::CompletePair, |joint, indexed, residual| {
            run(PairedCrates { joint, indexed, originals }, residual)
        }))
    }

    pub(super) fn write_selected_build_info(
        &mut self,
        writer: &mut GraphReceiptWriter,
        node: u32,
        ordinal: usize,
        provider: &ProviderOccurrence,
        configurations: &mut ReceiptConfigurations,
    ) -> Result<Result<(), BuildInfoRefusal>, GraphReceiptError> {
        if !is_build_info(provider.identity()) {
            return Err(GraphReceiptError::Unsupported("invalid selected BuildInfo identity"));
        }
        let Some(origin) = provider.original_origin() else {
            return Ok(Err(BuildInfoRefusal::MissingOriginal));
        };
        // ProviderOccurrence authenticates its original. The body codec
        // validates the exact declaration, schema and every retained field.
        if self.0.is_none() {
            self.0 = Some(Originals::new()?);
        }
        let originals = self.0.as_mut().expect("original proof bank admitted");
        let mut refusal = BuildInfoRefusal::Schema;
        let Some(body) = build_info::BuildInfoBody::capture_selected(originals, origin, &mut refusal)?
        else {
            return Ok(Err(refusal));
        };
        super::native_payloads::write_slot(writer, 11, node, ordinal, |value| {
            body.write(value, configurations, None)
        })?;
        Ok(Ok(()))
    }

    pub(super) fn write_late_build_info(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        coordinate: (u32, usize),
        provider: &ProviderOccurrence,
        configs: &mut ReceiptConfigurations,
    ) -> Result<Result<(), &'static str>, GraphReceiptError> {
        self.write_build_info(writer, budget, coordinate, provider, configs, false)
    }

    pub(super) fn write_terminal_build_info_work(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        coordinate: (u32, usize),
        provider: &ProviderOccurrence,
        configs: &mut ReceiptConfigurations,
    ) -> Result<Result<(), &'static str>, GraphReceiptError> {
        self.write_build_info(writer, budget, coordinate, provider, configs, true)
    }

    fn write_build_info(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        (node, slot): (u32, usize),
        provider: &ProviderOccurrence,
        configs: &mut ReceiptConfigurations,
        use_residual: bool,
    ) -> Result<Result<(), &'static str>, GraphReceiptError> {
        const UNPROVED: GraphReceiptError =
            GraphReceiptError::Unsupported("selected_build_info_late_unproved");
        if !is_build_info(provider.identity()) {
            return Err(GraphReceiptError::Unsupported("invalid late BuildInfo identity"));
        }
        let origin = provider.original_origin().ok_or(
            GraphReceiptError::Unsupported("missing late BuildInfo original"),
        )?;
        if self.1.is_none() {
            cc_info::check_definition_scratch(0)?;
        }
        let originals = self.0.as_mut().expect("deferred BuildInfo has a baseline original");
        originals.resolver.open_reserved_ordinal_prefix(CC_ORIGINALS).map_err(descriptor_error)?;
        let checkpoint = originals.ordinal_checkpoint();
        let before = writer.finished_usage()?;
        let slot = u32::try_from(slot).map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
        let mut refusal = BuildInfoRefusal::Schema;
        let prepaid = if use_residual {
            build_info::AdmittedBuildInfoBody::capture_from_residual(
                originals, origin, None, &mut refusal, &mut budget.0,
            ).and_then(|body| body.map(Some).ok_or(UNPROVED))
        } else {
            Ok(None)
        };
        let result = prepaid.and_then(|prepaid| writer.try_record_within(11, *budget, |row| {
            super::native_payloads::write_slot_fields(row, node, slot, |value| {
                let body = match prepaid {
                    Some(body) => body,
                    None => build_info::AdmittedBuildInfoBody::capture(originals, origin, None, &mut refusal)?
                        .ok_or(UNPROVED)?,
                };
                body.write(value, configs)
            })
        }));
        let result = match result {
            // Prepaid capture ran outside the trial. Keep its limit in the
            // same optional refusal lane as capture inside the writer.
            Err(GraphReceiptError::Limit(limit)) if use_residual => Ok(Err(limit)),
            result => result,
        };
        if !matches!(result, Ok(Ok(()))) {
            originals.discard_ordinals_after(checkpoint);
        }
        match result {
            Ok(Ok(())) => {
                let after = writer.finished_usage()?;
                budget.0 -= after.0 - before.0;
                budget.1 -= after.1 - before.1;
                Ok(Ok(()))
            }
            Ok(Err(limit)) => Ok(Err(match limit {
                GraphReceiptLimit::Rows => "selected_build_info_late_row_limit",
                GraphReceiptLimit::Visits => "selected_build_info_late_visit_limit",
                GraphReceiptLimit::Bytes => "selected_build_info_late_byte_limit",
                GraphReceiptLimit::Depth => "selected_build_info_late_depth_limit",
            })),
            Err(UNPROVED) => {
                let reason = refusal.reason();
                Ok(Err(if use_residual && BuildInfoRefusal::is_work_refusal(reason) {
                    BUILD_INFO_TERMINAL_WORK_LIMIT
                } else {
                    reason
                }))
            }
            Err(GraphReceiptError::Unsupported(
                reason @ (super::CC_INFO_CONFIGURATION_UNAVAILABLE | super::CC_INFO_CONFIGURATION_WORK_LIMIT),
            )) => Ok(Err(reason)),
            Err(cause) => Err(cause),
        }
    }

    #[cfg(test)]
    pub(super) fn exhaust_original_work_for_test(&mut self) {
        let resolver = &mut self.0.as_mut().unwrap().resolver;
        resolver
            .charge_terminal_work(resolver.remaining_work())
            .unwrap();
    }

    pub(super) fn build_info_original_work_remaining(&self) -> usize {
        self.0.as_ref().map_or(0, |state| state.resolver.remaining_work())
    }

    pub(super) fn write_terminal_build_info_reference(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        (node, slot): (u32, usize),
        provider: &ProviderOccurrence,
        probe_residual: Option<&mut usize>,
        exact_descriptor_hit: Option<&mut bool>,
    ) -> Result<bool, GraphReceiptError> {
        const FRAME: u16 = 19;
        const VISITS: usize = 5;
        const BYTES: usize = 32;
        let (visits, bytes) = writer.finished_usage()?;
        if budget.0 < VISITS || budget.1 < BYTES
            || writer.visit_usage().1 - visits < VISITS
            || writer.encoded_byte_usage().1 - bytes < BYTES
            || writer.row_usage().0 == writer.row_usage().1
        {
            return Ok(false);
        }
        let (Some(originals), Some(joint), Some(root)) = (
            self.0.as_mut(), self.1.as_ref(), provider.original_origin(),
        ) else {
            return Ok(false);
        };
        let definition = if let Some(work) = probe_residual {
            // This lookup reads admitted identities only. It can spend the
            // final shape residual without opening a frozen ordinal.
            originals.build_info.exchange_probe_work(work);
            let result = joint.committed_build_info(originals, root, true, exact_descriptor_hit);
            originals.build_info.exchange_probe_work(work);
            result
        } else {
            joint.committed_build_info(originals, root, false, exact_descriptor_hit)
        };
        let Some(definition) = definition? else {
            return Ok(false);
        };
        let slot = u32::try_from(slot).map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
        if writer.try_record_within(FRAME, *budget, |row| {
            super::native_payloads::write_slot_fields(row, node, slot, |value| value.u32(definition))
        })?.is_err() {
            return Ok(false);
        }
        let (after_visits, after_bytes) = writer.finished_usage()?;
        budget.0 -= after_visits - visits;
        budget.1 -= after_bytes - bytes;
        Ok(true)
    }

    pub(super) fn capture_allocator_archive(
        &mut self,
        provider: &ProviderOccurrence,
    ) -> Result<Result<AllocatorArchive, AllocatorArchiveRefusal>, GraphReceiptError> {
        use AllocatorArchiveRefusal::*;
        const INVALID: GraphReceiptError =
            GraphReceiptError::Unsupported("invalid sealed allocator descriptor");
        if !is_allocator_archive(provider.identity())
            || !provider.has_schema()
            || provider.fields().len() != 1
            || provider.field("static_archive").is_none()
        {
            return Ok(Err(Schema));
        }
        let Some(origin) = provider.original_origin() else {
            return Ok(Err(MissingOriginal));
        };
        let PublishedNode::Provider(row) = origin.node() else {
            return Err(INVALID);
        };
        if !row.has_schema
            || row.files_to_run.is_some()
            || row.identity.as_ref() != provider.identity()
            || !row
                .names
                .iter()
                .map(|name| name.as_str())
                .eq(["static_archive"])
        {
            return Ok(Err(Schema));
        }
        let edges = origin.arena().edges(row.values).map_err(|_| INVALID)?;
        if edges.len() != 1 {
            return Err(INVALID);
        }
        let file = origin
            .arena()
            .resolve(edges.iter().next().ok_or(INVALID)?)
            .map_err(|_| INVALID)?;
        let PublishedNode::Native(atom) = file.node() else {
            return Ok(Err(NativeFile));
        };
        // rustc.bzl passes either the staticlib output or the .a artifact
        // made by actions.declare_file, including its symlink producer.
        let AnalysisValueKind::Artifact(artifact @ AnalysisArtifact::Derived { output, .. }) =
            atom.value().kind()
        else {
            return Ok(Err(NativeFile));
        };
        if output.kind() != ActionOutputKind::File || atom.value().original_origin().is_some() {
            return Ok(Err(NativeFile));
        }
        if self.0.is_none() {
            self.0 = Some(Originals::new()?);
        }
        let originals = self.0.as_mut().expect("original proof bank admitted");
        // Every candidate is already a retained provider row. Its original
        // lookups share the receipt's bounded resolver with the other fields.
        let checkpoint = originals.resolver.ordinal_checkpoint();
        let mut ordinal = |value: &PublishedValueRef| match originals.resolver.identify(value) {
            Ok(Some(ordinal)) => Ok(Ok(ordinal.ordinal())),
            Ok(None) => Ok(Err(OrdinalUnavailable)),
            Err(PublishedValueError::Limit("receipt original occurrence entries")) => {
                Ok(Err(OrdinalEntries))
            }
            Err(PublishedValueError::Limit(_)) => Ok(Err(OrdinalBudget)),
            Err(error) => Err(descriptor_error(error)),
        };
        // Preserve both lookups and their error precedence even if one is
        // unavailable. In particular a corrupt binding still fails closed.
        let result = (|| match (ordinal(origin)?, ordinal(&file)?) {
            (Ok(provider), Ok(file)) => Ok(Ok(AllocatorArchive {
                provider,
                file,
                artifact: artifact.clone(),
            })),
            // A fresh entry limit can change later only if both original
            // proofs reached the ordinal table.
            (Err(OrdinalEntries), Ok(_) | Err(OrdinalEntries)) | (Ok(_), Err(OrdinalEntries)) => {
                Ok(Err(OrdinalEntries))
            }
            (Err(OrdinalEntries), Err(reason)) | (Err(reason), _) | (_, Err(reason)) => {
                Ok(Err(reason))
            }
        })();
        if !matches!(&result, Ok(Ok(_))) {
            originals.resolver.discard_ordinals_after(checkpoint);
        }
        result
    }

    pub(super) fn write_late_allocator_archive(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        (node, slot): (u32, usize),
        provider: &ProviderOccurrence,
        configurations: &mut ReceiptConfigurations,
    ) -> Result<Result<(), AllocatorArchiveRefusal>, GraphReceiptError> {
        use AllocatorArchiveRefusal::*;
        let (visits, bytes) = writer.finished_usage()?;
        let slot = u32::try_from(slot).map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
        let checkpoint = self.0.as_ref().expect("baseline allocator examined").resolver.ordinal_checkpoint();
        let archive = match self.capture_allocator_archive(provider)? {
            Ok(archive) => archive,
            Err(reason) => return Ok(Err(reason)),
        };
        let result = writer.try_record_within(10, *budget, |row| {
            super::native_payloads::write_slot_fields(row, node, slot, |value| {
                archive.write_with(value, |bytes| configurations.admitted_id(bytes))
            })
        });
        if !matches!(&result, Ok(Ok(()))) {
            self.0.as_mut().expect("baseline allocator examined").resolver.discard_ordinals_after(checkpoint);
        }
        match result {
            Ok(Ok(())) => {
                let (after_visits, after_bytes) = writer.finished_usage()?;
                budget.0 -= after_visits - visits;
                budget.1 -= after_bytes - bytes;
                Ok(Ok(()))
            }
            Ok(Err(_)) => Ok(Err(LateReceiptLimit)),
            Err(GraphReceiptError::Unsupported(
                super::CC_INFO_CONFIGURATION_UNAVAILABLE | super::CC_INFO_CONFIGURATION_WORK_LIMIT,
            )) => Ok(Err(LateConfiguration)),
            Err(error) => Err(error),
        }
    }

    pub(super) fn capture(
        &mut self,
        provider: &ProviderOccurrence,
    ) -> Result<CrateOriginalFrame, GraphReceiptError> {
        let Some(origin) = provider.original_origin() else {
            return Ok(CrateOriginalFrame::default());
        };
        let PublishedNode::Provider(row) = origin.node() else {
            return Err(GraphReceiptError::Unsupported(
                "invalid sealed CrateInfo carrier",
            ));
        };
        // ProviderOccurrence authenticated these exact edges when it acquired
        // its origin. Bind the supplemental mask to that same ordered schema.
        if row.identity.as_ref() != provider.identity()
            || row.has_schema != provider.has_schema()
            || !row.names.iter().eq(provider.fields().keys())
        {
            return Err(GraphReceiptError::Unsupported(
                "invalid sealed CrateInfo carrier",
            ));
        }
        let edges = origin.arena().edges(row.values).map_err(descriptor_error)?;
        if edges.len() != provider.fields().len() || edges.len() > u64::BITS as usize {
            return Err(GraphReceiptError::Unsupported(
                "invalid sealed CrateInfo field count",
            ));
        }
        if self.0.is_none() {
            self.0 = Some(Originals::new()?);
        }
        let originals = self.0.as_mut().expect("original proof bank admitted");
        let mut result = CrateOriginalFrame::default();
        if row.files_to_run.is_none() {
            result.shell = originals.ordinal(origin)?.map(|id| (id, row.has_schema));
        }
        for (slot, (name, edge)) in row.names.iter().zip(edges.iter()).enumerate() {
            if !PENDING_CRATE_FIELDS.contains(&name.as_str()) {
                continue;
            }
            let value = origin.arena().resolve(edge).map_err(descriptor_error)?;
            if name == "compile_data_targets"
                && let Some(targets) = originals.capture_source_targets(&value)?
            {
                result.source_targets = Some((slot, targets));
                result.covered |= 1 << slot;
                continue;
            }
            if name == "deps"
                && let Some(build_info) = build_info::BuildInfoDeps::capture(originals, &value)?
            {
                result.build_info_deps = Some((slot, build_info));
                result.covered |= 1 << slot;
                continue;
            }
            if let Some(frame) = originals.empty_field(name, &value)? {
                result.fields[result.count] = frame;
                result.count += 1;
                result.covered |= 1 << slot;
            }
        }
        Ok(result)
    }
}

trait DepsetOrdinalBank {
    fn reserve(&mut self, count: usize) -> Result<Depsets, PublishedValueError>;
    fn append(
        &mut self, index: &mut Depsets, key: AnalysisDepsetOccurrence,
    ) -> Result<usize, PublishedValueError>;
}

impl DepsetOrdinalBank for SealedOccurrenceResolver {
    fn reserve(&mut self, count: usize) -> Result<Depsets, PublishedValueError> {
        self.reserve_sibling_index(count)
    }

    fn append(
        &mut self, index: &mut Depsets, key: AnalysisDepsetOccurrence,
    ) -> Result<usize, PublishedValueError> {
        self.append_sibling_ordinal(index, key)
    }
}

impl DepsetOrdinalBank for slug_build_api_v2::published_value::SourceFrozenOrdinalFrame<'_> {
    fn reserve(&mut self, count: usize) -> Result<Depsets, PublishedValueError> {
        self.reserve_sibling(count)
    }

    fn append(
        &mut self, index: &mut Depsets, key: AnalysisDepsetOccurrence,
    ) -> Result<usize, PublishedValueError> {
        self.append_sibling(index, key)
    }
}

fn discard_depset_ordinals_after(
    depsets: &mut Depsets,
    depset_suffix: &mut DepsetOrdinalSuffix,
    checkpoint: usize,
) {
    if let DepsetOrdinalSuffix::Open(suffix) = depset_suffix {
        let keep = checkpoint.saturating_sub(depsets.len());
        while suffix.len() > keep {
            let _ = suffix.pop();
        }
    }
    while depsets.len() > checkpoint {
        let _ = depsets.pop();
    }
}

fn existing_depset_ordinal(
    depsets: &Depsets, depset_suffix: &DepsetOrdinalSuffix, key: &AnalysisDepsetOccurrence,
) -> Option<u32> {
    if let Some(ordinal) = depsets.get_index_of(key) {
        return Some(ordinal as u32);
    }
    let DepsetOrdinalSuffix::Open(suffix) = depset_suffix else {
        return None;
    };
    suffix.get_index_of(key).map(|ordinal| (MAX_DEPSET_OCCURRENCES + ordinal) as u32)
}

fn source_target_file_aliases(
    depsets: &Depsets, depset_suffix: &DepsetOrdinalSuffix, file_nodes: &FileNodes,
    files: &slug_build_api_v2::AnalysisDepset,
) -> [u32; 2] {
    [
        existing_depset_ordinal(depsets, depset_suffix, &files.occurrence()).unwrap_or(u32::MAX),
        file_nodes.get_index_of(&files.node_identity()).map_or(u32::MAX, |index| index as u32),
    ]
}

fn try_depset_ordinal(
    bank: &mut impl DepsetOrdinalBank, depsets: &mut Depsets,
    depset_suffix: &mut DepsetOrdinalSuffix, key: &AnalysisDepsetOccurrence,
) -> Result<u32, DepsetOrdinalRefusal> {
    if let Some(id) = depsets.get_index_of(key) {
        return Ok(id as u32);
    }
    if depsets.len() < MAX_DEPSET_OCCURRENCES {
        return bank.append(depsets, key.clone())
            .map(|index| index as u32)
            .map_err(DepsetOrdinalRefusal::from_prefix_append);
    }
    if matches!(depset_suffix, DepsetOrdinalSuffix::Closed) {
        return Err(DepsetOrdinalRefusal::LegacyFull);
    }
    if matches!(depset_suffix, DepsetOrdinalSuffix::Ready) {
        *depset_suffix = match bank.reserve(LATE_DEPSET_OCCURRENCES) {
            Ok(suffix) => DepsetOrdinalSuffix::Open(suffix),
            Err(_) => DepsetOrdinalSuffix::Refused,
        };
    }
    let DepsetOrdinalSuffix::Open(suffix) = depset_suffix else {
        return Err(DepsetOrdinalRefusal::Suffix);
    };
    if let Some(ordinal) = suffix.get_index_of(key) {
        return Ok((MAX_DEPSET_OCCURRENCES + ordinal) as u32);
    }
    if suffix.len() == LATE_DEPSET_OCCURRENCES {
        return Err(DepsetOrdinalRefusal::Suffix);
    }
    bank.append(suffix, key.clone())
        .map(|index| (MAX_DEPSET_OCCURRENCES + index) as u32)
        .map_err(|_| DepsetOrdinalRefusal::Suffix)
}

impl Originals {
    fn ordinal_checkpoint(&self) -> OriginalOrdinalCheckpoint {
        OriginalOrdinalCheckpoint {
            frozen: self.resolver.ordinal_checkpoint(),
            synthetic: self.build_info.synthetic_checkpoint(),
            depsets: self.depsets.len() + match &self.depset_suffix {
                DepsetOrdinalSuffix::Open(suffix) => suffix.len(),
                _ => 0,
            },
            file_nodes: self.file_nodes.len(),
        }
    }

    fn discard_ordinals_after(&mut self, checkpoint: OriginalOrdinalCheckpoint) {
        self.resolver.discard_ordinals_after(checkpoint.frozen);
        self.build_info.discard_synthetic_after(checkpoint.synthetic);
        discard_depset_ordinals_after(&mut self.depsets, &mut self.depset_suffix, checkpoint.depsets);
        while self.file_nodes.len() > checkpoint.file_nodes {
            let _ = self.file_nodes.pop();
        }
    }

    fn try_capture<T>(
        &mut self,
        capture: impl FnOnce(&mut Self) -> Result<Option<T>, GraphReceiptError>,
    ) -> Result<Option<T>, GraphReceiptError> {
        let checkpoint = self.ordinal_checkpoint();
        let result = capture(self);
        if !matches!(&result, Ok(Some(_))) {
            self.discard_ordinals_after(checkpoint);
        }
        result
    }

    fn new() -> Result<Self, GraphReceiptError> {
        let bytes = Depsets::storage_bytes_for_capacity(MAX_DEPSET_OCCURRENCES)
            .zip(FileNodes::storage_bytes_for_capacity(MAX_SOURCE_MEMBERS))
            .and_then(|(depsets, file_nodes)| {
                MAX_SCRATCH
                    .checked_sub(depsets)?
                    .checked_sub(file_nodes)?
                    .checked_sub(std::mem::size_of::<DepsetOrdinalSuffix>())?
                    .checked_sub(SealedOccurrenceResolver::SUFFIX_GROWTH_CONTROL_BYTES)?
                    .checked_sub(SealedOccurrenceResolver::PREPARED_FROZEN_PREFIX_CONTROL_BYTES)?
                    .checked_sub(MAX_SOURCE_FRAME_BYTES)?
                    .checked_sub(build_info::Budget::scratch_bytes()?)
            })
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        // Keep baseline proof and decoder headroom unchanged. Extended frozen
        // ordinals reserve their own exact table only on first overflow.
        let resolver = SealedOccurrenceResolver::with_reserved_ordinal_frontier(
            MAX_ORIGINALS,
            CC_ORIGINALS,
            MAX_REPLAY_WORK,
            bytes,
        )
        .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self {
            resolver,
            late_ordinals: false,
            depsets: Depsets::with_capacity(MAX_DEPSET_OCCURRENCES),
            depset_suffix: DepsetOrdinalSuffix::Closed,
            file_nodes: FileNodes::with_capacity(MAX_SOURCE_MEMBERS),
            source_probes: MAX_SOURCE_PROBES,
            source_members: MAX_SOURCE_MEMBERS,
            source_bytes: MAX_SOURCE_ENCODED_BYTES,
            build_info: build_info::Budget::new(),
        })
    }

    fn ordinal(&mut self, value: &PublishedValueRef) -> Result<Option<u32>, GraphReceiptError> {
        match self.resolver.identify(value) {
            Ok(ordinal) => Ok(ordinal.map(|ordinal| ordinal.ordinal())),
            // Optional proof: an unavailable original leaves its mask bit
            // unchanged. A malformed binding still refuses the receipt.
            Err(PublishedValueError::Limit(_)) => Ok(None),
            Err(error) => Err(descriptor_error(error)),
        }
    }

    fn empty_field(
        &mut self,
        name: &str,
        value: &PublishedValueRef,
    ) -> Result<Option<[u8; 10]>, GraphReceiptError> {
        let mut frame = [0; 10];
        let depset = match (name, value.node()) {
            ("aliases" | "extra_named_deps", PublishedNode::Dictionary(edges))
                if value
                    .arena()
                    .edges(*edges)
                    .map_err(descriptor_error)?
                    .is_empty() =>
            {
                frame[0] = 1;
                None
            }
            ("compile_data_targets" | "deps" | "proc_macro_deps", PublishedNode::Depset(root))
                if root.depth == 0
                    && root.element_type == AnalysisValueType::Empty
                    && value
                        .arena()
                        .depset_inputs(root)
                        .map_err(descriptor_error)?
                        .is_empty() =>
            {
                frame[0] = 2;
                frame[9] = match root.order {
                    DepsetOrder::Default => 1,
                    DepsetOrder::Postorder => 2,
                    DepsetOrder::Preorder => 3,
                    DepsetOrder::Topological => 4,
                };
                Some(&root.occurrence)
            }
            _ => return Ok(None),
        };
        let Some(frozen) = self.ordinal(value)? else {
            return Ok(None);
        };
        frame[1..5].copy_from_slice(&frozen.to_be_bytes());
        if let Some(depset) = depset {
            let Some(occurrence) = self.depset_ordinal(depset) else {
                return Ok(None);
            };
            frame[5..9].copy_from_slice(&occurrence.to_be_bytes());
        }
        Ok(Some(frame))
    }

    fn allow_terminal_depsets(&mut self) {
        if matches!(self.depset_suffix, DepsetOrdinalSuffix::Closed) {
            self.depset_suffix = DepsetOrdinalSuffix::Ready;
        }
    }

    #[cfg(test)]
    fn existing_depset_ordinal(&self, key: &AnalysisDepsetOccurrence) -> Option<u32> {
        existing_depset_ordinal(&self.depsets, &self.depset_suffix, key)
    }

    // The prefix cannot acquire a new ordinal during this turn, even if
    // an optional frame appends and rolls back other kinds of ordinals.
    fn closed_depset_prefix_full(&self) -> bool {
        self.depsets.len() == MAX_DEPSET_OCCURRENCES
            && matches!(self.depset_suffix, DepsetOrdinalSuffix::Closed)
    }

    fn existing_depset_ordinal_charged(
        &self,
        key: &AnalysisDepsetOccurrence,
        mut charge: impl FnMut(usize) -> Result<(), &'static str>,
    ) -> Result<Option<u32>, &'static str> {
        let hash = starlark_map::Hashed::new(key).hash();
        let mut find = |map: &Depsets| {
            map.find_hashed_bounded(hash, |candidate| Ok(candidate == key), &mut |work, _| {
                charge(work)
            })
            .map_err(|error| match error {
                starlark_map::small_map::BoundedMapError::Operation(reason) => reason,
                _ => DEPSET_OCCURRENCE_LIMIT,
            })
        };
        if let Some(ordinal) = find(&self.depsets)? {
            return Ok(Some(ordinal as u32));
        }
        let DepsetOrdinalSuffix::Open(suffix) = &self.depset_suffix else {
            return Ok(None);
        };
        Ok(find(suffix)?.map(|ordinal| (MAX_DEPSET_OCCURRENCES + ordinal) as u32))
    }

    fn retained_suffix_depset_ordinal(
        &mut self,
        key: &AnalysisDepsetOccurrence,
        mut charge: impl FnMut(usize) -> Result<(), &'static str>,
    ) -> Result<u32, &'static str> {
        if let Some(id) = self.existing_depset_ordinal_charged(key, &mut charge)? {
            return Ok(id);
        }
        // Use only the already paid packed suffix. Prepay reversal.
        if self.depsets.len() != MAX_DEPSET_OCCURRENCES {
            return Err(DEPSET_OCCURRENCE_LIMIT);
        }
        let DepsetOrdinalSuffix::Open(suffix) = &mut self.depset_suffix else {
            return Err(DEPSET_OCCURRENCE_LIMIT);
        };
        if suffix.len() >= LATE_DEPSET_OCCURRENCES {
            return Err(DEPSET_OCCURRENCE_LIMIT);
        }
        let map_error = |error| match error {
            starlark_map::small_map::BoundedMapError::Operation(reason) => reason,
            _ => DEPSET_OCCURRENCE_LIMIT,
        };
        suffix.prepare_reserved_append(&mut charge).map_err(map_error)?;
        let index = suffix.len();
        suffix.try_push_reversible_reserved(starlark_map::Hashed::new(key.clone()), (), |visits, bytes| {
            if bytes != 0 {
                return Err(DEPSET_OCCURRENCE_LIMIT);
            }
            charge(visits)
        }).map_err(map_error)?;
        Ok((MAX_DEPSET_OCCURRENCES + index) as u32)
    }

    fn source_target_file_aliases(&self, files: &slug_build_api_v2::AnalysisDepset) -> [u32; 2] {
        source_target_file_aliases(&self.depsets, &self.depset_suffix, &self.file_nodes, files)
    }

    fn depset_ordinal(&mut self, key: &AnalysisDepsetOccurrence) -> Option<u32> {
        self.try_depset_ordinal(key).ok()
    }

    fn try_depset_ordinal(
        &mut self,
        key: &AnalysisDepsetOccurrence,
    ) -> Result<u32, DepsetOrdinalRefusal> {
        try_depset_ordinal(&mut self.resolver, &mut self.depsets, &mut self.depset_suffix, key)
    }

    fn file_node_ordinal(&mut self, key: AnalysisDepsetNodeIdentity) -> Option<u32> {
        if let Some(id) = self.file_nodes.get_index_of(&key) {
            return Some(id as u32);
        }
        let id = self.file_nodes.len();
        if id == MAX_SOURCE_MEMBERS {
            return None;
        }
        self.file_nodes.insert(key, ());
        Some(id as u32)
    }

    fn capture_source_targets(
        &mut self,
        root: &PublishedValueRef,
    ) -> Result<Option<SourceTargets>, GraphReceiptError> {
        self.try_capture(|originals| originals.capture_source_targets_body(root))
    }

    fn capture_source_targets_body(
        &mut self,
        root: &PublishedValueRef,
    ) -> Result<Option<SourceTargets>, GraphReceiptError> {
        let PublishedNode::Depset(depset) = root.node() else {
            return Ok(None);
        };
        if depset.element_type != AnalysisValueType::ConfiguredTarget {
            return Ok(None);
        }
        let inputs = root
            .arena()
            .depset_inputs(depset)
            .map_err(descriptor_error)?;
        let count = inputs.len();
        if count == 0
            || count > MAX_SOURCE_MEMBERS_PER_FIELD
            || count > self.source_probes
            || count > self.source_members
            || self.resolver.remaining_work() == 0
        {
            return Ok(None);
        }
        self.source_probes -= count;
        let mut members = Vec::new();
        members
            .try_reserve_exact(count)
            .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        if members.capacity() > count {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        }
        // A configured (non-source) Target or transitive slot makes the whole
        // direct proof unavailable. Check every member with the existing
        // bounded scratch before starting any original replay.
        let mut remaining_bytes = self.source_bytes;
        for input in inputs.iter() {
            if input.is_transitive() {
                return Ok(None);
            }
            let target = root
                .arena()
                .resolve(input.edge())
                .map_err(descriptor_error)?;
            let Some((label, _)) = source_target_parts(&target) else {
                return Ok(None);
            };
            let ([repo, package, name], mapping) = label_components(label);
            let frame_bytes = [repo, package, name, mapping.unwrap_or("")]
                .into_iter()
                .try_fold(96usize, |bytes, part| bytes.checked_add(part.len()));
            let Some(after) = frame_bytes.and_then(|bytes| remaining_bytes.checked_sub(bytes))
            else {
                return Ok(None);
            };
            remaining_bytes = after;
            members.push(SourceTarget {
                target,
                coordinates: [0; 3],
            });
        }
        let Some(original) = self.ordinal(root)? else {
            return Ok(None);
        };
        let Some(occurrence) = self.depset_ordinal(&depset.occurrence) else {
            return Ok(None);
        };
        for member in &mut members {
            let (_, files) = source_target_parts(&member.target).expect("checked source Target");
            let Some(original) = self.ordinal(&member.target)? else {
                return Ok(None);
            };
            let Some(occurrence) = self.depset_ordinal(&files.occurrence()) else {
                return Ok(None);
            };
            let Some(node) = self.file_node_ordinal(files.node_identity()) else {
                return Ok(None);
            };
            member.coordinates = [original, occurrence, node];
        }
        self.source_members -= count;
        self.source_bytes = remaining_bytes;
        Ok(Some(SourceTargets {
            coordinates: [
                original,
                occurrence,
                order_tag(depset.order),
                depset.depth as u32,
            ],
            members,
        }))
    }
}

fn order_tag(order: DepsetOrder) -> u32 {
    match order {
        DepsetOrder::Default => 1,
        DepsetOrder::Postorder => 2,
        DepsetOrder::Preorder => 3,
        DepsetOrder::Topological => 4,
    }
}

fn source_target_parts(
    target: &PublishedValueRef,
) -> Option<(
    &slug_identity_v2::CanonicalLabel,
    &slug_build_api_v2::AnalysisDepset,
)> {
    let PublishedNode::FileTarget(target) = target.node() else {
        return None;
    };
    let files = target.compact_source_files()?;
    let leaf = files.singleton_value()?;
    if leaf.original_origin().is_some() {
        return None;
    }
    let AnalysisValueKind::Artifact(AnalysisArtifact::Source(label)) = leaf.kind() else {
        return None;
    };
    Some((label, files))
}

struct SourceTarget {
    target: PublishedValueRef,
    coordinates: [u32; 3],
}

struct SourceTargets {
    coordinates: [u32; 4],
    members: Vec<SourceTarget>,
}

impl SourceTargets {
    fn write(&self, value: GraphReceiptValue<'_>) -> Written {
        value.record(1, |row| {
            let root = self.coordinates.map(u32::to_be_bytes);
            row.field(1, |value| value.bytes(root.as_flattened()))?;
            row.field(2, |value| {
                value.sequence(self.members.len(), |items| {
                    for member in &self.members {
                        let (label, files) = source_target_parts(&member.target)
                            .expect("exact retained source Target");
                        let [original, occurrence, node] = member.coordinates;
                        let coordinates = [
                            original,
                            occurrence,
                            node,
                            order_tag(files.order()),
                            files.depth() as u32,
                        ].map(u32::to_be_bytes);
                        items.item(|value| {
                            value.record(1, |row| {
                                row.field(1, |value| value.bytes(coordinates.as_flattened()))?;
                                row.field(2, |value| write_crate_label(value, label))
                            })
                        })?;
                    }
                    Ok(())
                })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedProvider;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    use super::*;

    #[derive(Debug)]
    struct Anchors<const N: usize>([usize; N]);
    impl<const N: usize> PublishedOriginalBinding for Anchors<N> {
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn root_count(&self) -> usize {
            self.0.len()
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            NonZeroUsize::new(*self.0.get(slot.index())?)
        }
    }

    #[test]
    fn source_target_frozen_gates_split_missing_entries_and_work() {
        use slug_build_api_v2::published_value::PublishedNodeId;
        use source_targets::source_frozen_ordinal;

        let mut builder = PublishedValueArenaBuilder::new();
        for index in 0..3 {
            let id = builder.reserve().unwrap();
            let value = builder.string_leaf("equal body").unwrap();
            builder.set_node(id, value).unwrap();
            builder
                .set_original_slot(id, PublishedRootSlot::new(index).unwrap())
                .unwrap();
        }
        let arena = builder.seal(Arc::new(Anchors([7, 8, 0]))).unwrap();
        let value = |id| arena.value(PublishedNodeId::new(id).unwrap()).unwrap();
        let [first, independent, missing] = [value(0), value(1), value(2)];
        let mut originals = Originals::new().unwrap();
        originals.resolver = SealedOccurrenceResolver::new(1, 32, 16_384).unwrap();
        let mut refusal = SourceOriginalGate::RootOriginal;

        assert_eq!(
            source_frozen_ordinal(
                &mut originals,
                &first,
                SourceOriginalGate::RootOriginal,
                &mut refusal,
                None,
            ),
            Ok(0)
        );
        assert!(
            source_frozen_ordinal(
                &mut originals,
                &independent,
                SourceOriginalGate::TargetOriginal,
                &mut refusal,
                None,
            )
            .is_err()
        );
        assert_eq!(refusal, SourceOriginalGate::FrozenEntries);
        let mut work = super::super::TerminalSourceWork::default();
        let checkpoint = originals.ordinal_checkpoint().frozen;
        assert_eq!(
            source_frozen_ordinal(
                &mut originals,
                &first,
                SourceOriginalGate::TargetOriginal,
                &mut refusal,
                Some((&mut work, checkpoint)),
            ),
            Ok(0)
        );
        assert_eq!(
            [work.slot, work.ordinal, work.probes, work.committed_hits],
            [1, 0, 0, 1]
        );
        assert!(
            source_frozen_ordinal(
                &mut originals,
                &missing,
                SourceOriginalGate::TargetOriginal,
                &mut refusal,
                None,
            )
            .is_err()
        );
        assert_eq!(refusal, SourceOriginalGate::TargetOriginal);
        assert_eq!(originals.ordinal_checkpoint().frozen, 1);

        originals.resolver = SealedOccurrenceResolver::new(1, 0, 16_384).unwrap();
        assert!(
            source_frozen_ordinal(
                &mut originals,
                &first,
                SourceOriginalGate::RootOriginal,
                &mut refusal,
                None,
            )
            .is_err()
        );
        assert_eq!(refusal, SourceOriginalGate::FrozenWork);
        assert_eq!(originals.ordinal_checkpoint().frozen, 0);
    }

    #[test]
    fn sealed_compile_data_source_targets_preserve_alias_order_and_refuse_foreign_bodies() {
        use slug_build_api_v2::AnalysisTargetIdentity;
        use slug_build_api_v2::ConfiguredTargetValue;
        use slug_build_api_v2::DefaultInfo;
        use slug_build_api_v2::ProviderCollection;
        use slug_build_api_v2::ProviderValue;
        use slug_build_api_v2::published_value::PublishedDepsetInput;
        use slug_build_api_v2::published_value::SourceFileTarget;
        use slug_identity_v2::CanonicalLabel;

        let project = |anchors, labels: [&str; 2], unsupported: bool, order| {
            let mut builder = PublishedValueArenaBuilder::new();
            let root = builder.reserve().unwrap();
            let left = builder.reserve().unwrap();
            let right = builder.reserve().unwrap();
            let first_label = CanonicalLabel::parse(labels[0]).unwrap();
            let first_default = DefaultInfo::from_source_file_target(first_label.clone(), None);
            let mut values = Vec::new();
            for (index, (id, label)) in [left, right].into_iter().zip(labels).enumerate() {
                let label = CanonicalLabel::parse(label).unwrap();
                let has_default = !unsupported || index == 0;
                let providers = if has_default {
                    let default = if label == first_label {
                        first_default.clone()
                    } else {
                        DefaultInfo::from_source_file_target(label.clone(), None)
                    };
                    vec![ProviderValue::DefaultInfo(default)]
                } else {
                    Vec::new()
                };
                let target = ConfiguredTargetValue::new(
                    AnalysisTargetIdentity::null(label),
                    ProviderCollection::from_values(providers, false).unwrap(),
                );
                let node = if has_default {
                    builder
                        .compact_source_file_target(
                            &SourceFileTarget::from_target(&target).unwrap(),
                            2,
                        )
                        .unwrap()
                } else {
                    PublishedNode::ConfiguredTarget {
                        identity: target.identity().clone(),
                        providers: Arc::from([]),
                    }
                };
                builder.set_node(id, node).unwrap();
                values.push(AnalysisValue::configured_target(target));
            }
            let exact = AnalysisDepset::new(order, values, Vec::new()).unwrap();
            builder
                .set_depset(
                    root,
                    order,
                    exact.element_type(),
                    exact.depth(),
                    exact.occurrence(),
                    &[left, right].map(|id| PublishedDepsetInput::direct(PublishedEdge::Local(id))),
                )
                .unwrap();
            for id in [root, left, right] {
                builder
                    .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
                    .unwrap();
            }
            let arena = builder.seal(Arc::new(Anchors(anchors))).unwrap();
            let mut originals = Originals::new().unwrap();
            if anchors == [7, 8, 9] && labels[0] == labels[1] {
                // Two configured Target descriptions have the same source
                // body but separately allocated frozen originals. The first
                // must keep its packed ordinal across the terminal tier.
                let root = arena.value(root).unwrap();
                let first = arena.value(left).unwrap();
                let independent = arena.value(right).unwrap();
                let mut short = SealedOccurrenceResolver::new(1, 4096, 16 << 10).unwrap();
                short.allow_late_ordinal_suffix(1).unwrap();
                let ordinal = |proof: &mut SealedOccurrenceResolver, value: &PublishedValueRef| {
                    proof.identify(value).map(|id| id.map(|id| id.ordinal()))
                };
                assert_eq!(ordinal(&mut short, &root), Ok(Some(0)));
                assert_eq!(ordinal(&mut short, &first), Ok(Some(1)));
                assert!(matches!(
                    ordinal(&mut short, &independent),
                    Err(PublishedValueError::Limit("receipt original occurrence entries")),
                ));
                short.extend_final_ordinals(16, 0, 0).unwrap();
                assert_eq!(ordinal(&mut short, &independent), Ok(Some(2)));
                assert_eq!(ordinal(&mut short, &first), Ok(Some(1)));
                assert_eq!(ordinal(&mut short, &root), Ok(Some(0)));

                // Exercise the exact terminal member link on this sealed source
                // Target. A prior packed occurrence and a native backing have
                // independent coordinates, and hits allocate neither one.
                let (label, files) = source_target_parts(&first).unwrap();
                let other = DefaultInfo::from_source_file_target(label.clone(), None);
                let mut packed = Originals::new().unwrap();
                for index in 0..MAX_DEPSET_OCCURRENCES {
                    assert_eq!(packed.depset_ordinal(&AnalysisDepsetOccurrence::new()), Some(index as u32));
                }
                packed.allow_terminal_depsets();
                assert_eq!(packed.file_node_ordinal(files.node_identity()), Some(0));
                let checkpoint = packed.ordinal_checkpoint();
                let id = MAX_DEPSET_OCCURRENCES as u32;
                assert_eq!(packed.depset_ordinal(&files.occurrence()), Some(id));
                assert_eq!(packed.source_target_file_aliases(files), [id, 0]);
                assert_eq!(packed.source_target_file_aliases(other.files()), [u32::MAX; 2]);
                assert_eq!(packed.ordinal_checkpoint().depsets, checkpoint.depsets + 1);
                packed.discard_ordinals_after(checkpoint);
                assert_eq!(packed.source_target_file_aliases(files), [u32::MAX, 0]);
            }
            let before = originals.resolver.remaining_work();
            let evidence = originals
                .capture_source_targets(&arena.value(root).unwrap())
                .unwrap();
            if unsupported {
                assert_eq!(originals.resolver.remaining_work(), before);
                assert_eq!(originals.source_probes, MAX_SOURCE_PROBES - 2);
            }
            if evidence.is_none() {
                assert_eq!(originals.resolver.ordinal_checkpoint(), 0);
                assert!(originals.depsets.is_empty());
                assert!(originals.file_nodes.is_empty());
            }
            let evidence = evidence?;
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "source_targets_test",
                GraphReceiptLimits::new(1, 64, 4096, 12),
            )
            .unwrap();
            writer
                .record(1, |row| row.field(1, |value| evidence.write(value)))
                .unwrap();
            Some(writer.finish().unwrap().sha256)
        };
        let single = "@@//pkg:file";
        let shared = project([7, 8, 8], [single; 2], false, DepsetOrder::Default);
        assert!(shared.is_some());
        assert_eq!(
            shared,
            project([71, 81, 81], [single; 2], false, DepsetOrder::Default)
        );
        assert_ne!(
            shared,
            project([7, 8, 9], [single; 2], false, DepsetOrder::Default)
        );
        assert_ne!(
            shared,
            project([7, 8, 8], [single; 2], false, DepsetOrder::Postorder)
        );
        let targets = [single, "@@//pkg:other"];
        let ordered = project([7, 8, 9], targets, false, DepsetOrder::Default);
        assert_ne!(
            ordered,
            project(
                [7, 8, 9],
                [targets[1], targets[0]],
                false,
                DepsetOrder::Default
            )
        );
        assert!(project([7, 8, 9], targets, true, DepsetOrder::Default).is_none());
        assert!(project([7, 8, 0], targets, false, DepsetOrder::Default).is_none());
    }

    #[test]
    fn sealed_build_info_keeps_directory_kind_order_and_descriptor_aliases() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering;

        use slug_build_api_v2::ActionOutput;
        use slug_build_api_v2::ActionOutputKind;
        use slug_build_api_v2::AnalysisConfiguredTargetKey;
        use slug_build_api_v2::AnalysisDepsetInput;
        use slug_build_api_v2::DerivedArtifactRoot;
        use slug_build_api_v2::ProviderId;
        use slug_build_api_v2::ProviderIdentity;
        use slug_build_api_v2::published_value::PublishedDepsetInput;
        use slug_build_api_v2::published_value::PublishedNodeId;
        use slug_configuration_v2::HostPathFlavor;
        use slug_configuration_v2::SlugConfiguration;
        use slug_configuration_v2::native::host::AutoCpuToken;
        use slug_configuration_v2::native::host::HostConversionInputs;
        use slug_identity_v2::CanonicalLabel;

        fn provider<const N: usize>(
            builder: &mut PublishedValueArenaBuilder,
            node: PublishedNodeId,
            name: &str,
            fields: [&str; N],
            values: [PublishedNodeId; N],
        ) {
            let values = builder.append_edges(&values.map(PublishedEdge::Local)).unwrap();
            let identity = ProviderIdentity::user(
                ProviderId::new("@@rules_rust+//rust/private:providers.bzl", name).unwrap(),
            );
            builder
                .set_node(
                    node,
                    PublishedNode::Provider(PublishedProvider {
                        identity: identity.into(),
                        has_schema: true,
                        names: fields.map(|field| field.into()).into(),
                        values,
                        files_to_run: None,
                    }),
                )
                .unwrap();
        }

        let host = HostConversionInputs::new(
            Some(AutoCpuToken::K8),
            Some(HostPathFlavor::Unix),
            None,
            Arc::from([]),
            Arc::from([]),
        )
        .unwrap();
        let cfg = SlugConfiguration::default_target(&host).unwrap();
        let owner = AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//pkg:gen").unwrap(),
            cfg.canonical_bytes_backing().clone(),
        );
        let input = AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse("@@//pkg:input").unwrap(),
        ));
        #[derive(Debug)]
        struct CountedAnchors(Anchors<9>, Arc<AtomicUsize>);

        impl PublishedOriginalBinding for CountedAnchors {
            fn as_any(&self) -> &dyn Any {
                self
            }
            fn root_count(&self) -> usize {
                self.0.root_count()
            }
            fn imported_arenas(&self) -> &[PublishedValueArena] {
                self.0.imported_arenas()
            }
            fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
                self.1.fetch_add(1, Ordering::Relaxed);
                self.0.anchored_occurrence(slot)
            }
        }

        let digest = |anchors, reverse, native, foreign_arm, out_kind, body_only| {
            let mut builder = PublishedValueArenaBuilder::new();
            let [deps, variant, build, compile, none, first, second, out, nested_build] =
                std::array::from_fn(|_| builder.reserve().unwrap());
            let none_value = builder.none_leaf().unwrap();
            builder.set_node(none, none_value).unwrap();
            let directory = AnalysisValue::artifact(AnalysisArtifact::Derived {
                owner: owner.clone(),
                output: ActionOutput::new(
                    DerivedArtifactRoot::bin(cfg.clone()).unwrap(),
                    "pkg/out",
                    out_kind,
                ),
            });
            for (node, artifact) in [
                (first, &input),
                (second, &input),
                (out, &directory),
            ] {
                let atom = builder.native_atom(artifact.clone()).unwrap();
                builder.set_node(node, PublishedNode::Native(atom)).unwrap();
            }
            let (members, values) = if reverse {
                ([first, out, second], [&input, &directory, &input])
            } else {
                ([first, second, out], [&input, &input, &directory])
            };
            let files = AnalysisDepset::from_canonical_successors(
                AnalysisDepsetOccurrence::new(),
                DepsetOrder::Postorder,
                2,
                values
                    .into_iter()
                    .cloned()
                    .map(AnalysisDepsetInput::Direct)
                    .collect(),
            )
            .unwrap();
            if native {
                let atom = builder.depset_atom_borrowed(&files).unwrap();
                builder.set_node(compile, PublishedNode::Native(atom)).unwrap();
            } else {
                builder
                    .set_depset(
                        compile,
                        files.order(),
                        files.element_type(),
                        files.depth(),
                        files.occurrence(),
                        &members.map(|node| PublishedDepsetInput::direct(PublishedEdge::Local(node))),
                    )
                    .unwrap();
            }
            for body in [build, nested_build] {
                provider(
                    &mut builder,
                    body,
                    "BuildInfo",
                    super::super::build_info_shapes::BUILD_INFO_FIELDS,
                    [
                        if foreign_arm && body == nested_build {
                            first
                        } else {
                            compile
                        },
                        none,
                        none,
                        none,
                        none,
                        out,
                        none,
                    ],
                );
            }
            provider(
                &mut builder,
                variant,
                "DepVariantInfo",
                ["build_info", "cc_info", "crate_group_info", "crate_info", "dep_info"],
                [
                    nested_build,
                    if foreign_arm { first } else { none },
                    none,
                    none,
                    none,
                ],
            );
            builder
                .set_depset(
                    deps,
                    DepsetOrder::Default,
                    AnalysisValueType::Struct,
                    0,
                    AnalysisDepset::empty(DepsetOrder::Default).occurrence(),
                    &[PublishedDepsetInput::direct(PublishedEdge::Local(variant))],
                )
                .unwrap();
            for node in [deps, variant, build, compile, none, first, second, out, nested_build] {
                builder
                    .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
                    .unwrap();
            }
            let probes = Arc::new(AtomicUsize::new(0));
            let arena = builder
                .seal(Arc::new(CountedAnchors(Anchors(anchors), probes.clone())))
                .unwrap();
            let mut shared = SealedCrateFields::default();
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "build_info_test",
                GraphReceiptLimits::new(2, 128, 4096, 12),
            )
            .unwrap();
            let mut configurations = ReceiptConfigurations::default();
            if foreign_arm {
                let mut originals = Originals::new().unwrap();
                let before = probes.load(Ordering::Relaxed);
                let wrapped = arena.value(deps).unwrap();
                assert!(
                    build_info::BuildInfoDeps::capture(&mut originals, &wrapped)
                        .unwrap()
                        .is_none()
                );
                let wrong_compile_data = arena.value(nested_build).unwrap();
                assert!(
                    build_info::BuildInfoBody::capture(&mut originals, &wrong_compile_data)
                        .unwrap()
                        .is_none()
                );
                assert_eq!(probes.load(Ordering::Relaxed), before);
                let good = arena.value(build).unwrap();
                assert!(
                    build_info::BuildInfoBody::capture(&mut originals, &good)
                        .unwrap()
                        .is_some()
                );
                assert!(probes.load(Ordering::Relaxed) > before);
            }
            // A late field mismatch occurs after the compile_data root and
            // members have claimed aliases. The next accepted proof starts
            // with the same ordinals as a registry that never saw that shape.
            if out_kind == ActionOutputKind::File && !foreign_arm {
                let invalid = arena.value(build).unwrap();
                let invalid_deps = arena.value(deps).unwrap();
                let mut originals = Originals::new().unwrap();
                assert!(build_info::BuildInfoBody::capture(&mut originals, &invalid).unwrap().is_none());
                assert!(build_info::BuildInfoDeps::capture(&mut originals, &invalid_deps).unwrap().is_none());
                assert_eq!(originals.resolver.ordinal_checkpoint(), 0);
                assert_eq!(originals.build_info.synthetic_checkpoint(), 0);
                assert!(originals.depsets.is_empty());
                assert!(originals.file_nodes.is_empty());
            }
            if body_only {
                let mut file_set = AnalysisValue::depset(files);
                if !native {
                    file_set = AnalysisValue::with_original_origin(
                        file_set,
                        arena.value(compile).unwrap(),
                    )
                    .unwrap();
                }
                let fields = super::super::build_info_shapes::BUILD_INFO_FIELDS
                    .into_iter()
                    .zip([
                        file_set,
                        AnalysisValue::none(),
                        AnalysisValue::none(),
                        AnalysisValue::none(),
                        AnalysisValue::none(),
                        directory,
                        AnalysisValue::none(),
                    ]);
                let provider = arena.value(build).unwrap().project_provider(fields).unwrap();
                if shared
                    .write_selected_build_info(&mut writer, 7, 3, &provider, &mut configurations)
                    .unwrap()
                    .is_err()
                {
                    return None;
                }
            }
            if shared.0.is_none() {
                shared.0 = Some(Originals::new().unwrap());
            }
            let nested = build_info::BuildInfoDeps::capture(
                shared.0.as_mut().unwrap(),
                &arena.value(deps).unwrap(),
            )
            .unwrap();
            if let Some(evidence) = nested {
                writer
                    .record(1, |row| {
                        row.field(1, |value| evidence.write(value, &mut configurations))
                    })
                    .unwrap();
            } else if !body_only {
                return None;
            }
            Some(writer.finish().unwrap())
        };
        let anchors = [1, 2, 3, 4, 5, 6, 6, 8, 3];
        let tree = ActionOutputKind::Directory;
        let renamed = [11, 12, 13, 14, 15, 16, 16, 18, 13];
        let split = [1, 2, 3, 4, 5, 6, 7, 8, 3];
        for body_only in [false, true] {
            let valid = digest(anchors, false, false, false, tree, body_only);
            assert!(valid.is_some());
            assert_eq!(valid, digest(renamed, false, false, false, tree, body_only));
            assert_ne!(valid, digest(split, false, false, false, tree, body_only));
            assert_ne!(valid, digest(anchors, true, false, false, tree, body_only));
            assert!(digest(anchors, false, true, false, tree, body_only).is_some());
            assert!(
                digest(anchors, false, true, false, ActionOutputKind::File, body_only).is_none()
            );
            assert_eq!(
                digest(anchors, false, false, true, tree, body_only).is_some(),
                body_only
            );
            assert!(
                digest(anchors, false, false, false, ActionOutputKind::File, body_only)
                    .is_none()
            );
        }
        let wrapped = digest(anchors, false, false, false, tree, false).unwrap();
        let both = digest(anchors, false, false, false, tree, true).unwrap();
        let selected = digest(anchors, false, false, true, tree, true).unwrap();
        assert_eq!((wrapped.rows, selected.rows, both.rows), (1, 1, 2));
        let split_across_uses = [1, 2, 3, 4, 5, 6, 6, 8, 9];
        assert_eq!(Some(wrapped), digest(split_across_uses, false, false, false, tree, false));
        assert_eq!(Some(selected), digest(split_across_uses, false, false, true, tree, true));
        assert_ne!(Some(both), digest(split_across_uses, false, false, false, tree, true));

        let provider = ProviderOccurrence::empty(ProviderIdentity::user(
            ProviderId::new(super::super::build_info_shapes::PROVIDERS_SOURCE, "BuildInfo")
                .unwrap(),
        ));
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "build_info_test",
            GraphReceiptLimits::new(1, 128, 4096, 12),
        )
        .unwrap();
        assert_eq!(
            SealedCrateFields::default()
                .write_selected_build_info(
                    &mut writer,
                    7,
                    3,
                    &provider,
                    &mut ReceiptConfigurations::default(),
                )
                .unwrap(),
            Err(BuildInfoRefusal::MissingOriginal)
        );
        assert_eq!(writer.finish().unwrap().rows, 0);
    }

    #[test]
    fn terminal_depset_ordinals_preserve_the_paid_prefix_and_exact_tail() {
        let mut fields = SealedCrateFields(
            Some(Originals::new().unwrap()),
            Some(cc_info::CcInfos::with_reserved_rust_definitions().unwrap()),
        );
        let originals = fields.0.as_mut().unwrap();
        let first = AnalysisDepsetOccurrence::new();
        assert_eq!(originals.depset_ordinal(&first), Some(0));
        for index in 1..MAX_DEPSET_OCCURRENCES {
            assert_eq!(originals.depset_ordinal(&AnalysisDepsetOccurrence::new()), Some(index as u32));
        }
        let rejected = AnalysisDepsetOccurrence::new();
        assert_eq!(
            originals.try_depset_ordinal(&rejected),
            Err(DepsetOrdinalRefusal::LegacyFull),
        );
        let rebuild_refusal = PublishedValueError::Limit("receipt original occurrence work");
        assert_eq!(
            DepsetOrdinalRefusal::from_prefix_append(rebuild_refusal),
            DepsetOrdinalRefusal::PrefixAppendWork,
        );
        assert_eq!(
            DepsetOrdinalRefusal::from_prefix_append(PublishedValueError::Invalid(
                "receipt original occurrence index",
            )),
            DepsetOrdinalRefusal::PrefixAppendIndex,
        );

        fields.with_terminal_shape_work(1, |fields, opened| {
            assert!(opened);
            let originals = fields.0.as_mut().unwrap();
            assert_eq!(originals.depset_ordinal(&first), Some(0));
            assert_eq!(originals.depset_ordinal(&rejected), None);
        }).unwrap();
        fields.allow_terminal_depsets();
        let originals = fields.0.as_mut().unwrap();
        let checkpoint = originals.ordinal_checkpoint();
        assert_eq!(originals.depset_ordinal(&rejected), Some(MAX_DEPSET_OCCURRENCES as u32));
        assert_eq!(originals.existing_depset_ordinal(&rejected), Some(MAX_DEPSET_OCCURRENCES as u32));
        assert_eq!(originals.existing_depset_ordinal(&first), Some(0));
        assert_eq!(originals.existing_depset_ordinal(&AnalysisDepsetOccurrence::new()), None);
        originals.discard_ordinals_after(checkpoint);
        assert_eq!(originals.existing_depset_ordinal(&rejected), None);
        for index in MAX_DEPSET_OCCURRENCES..cc_info::PACKED_DEPSET_OCCURRENCES {
            assert_eq!(originals.depset_ordinal(&AnalysisDepsetOccurrence::new()), Some(index as u32));
        }
        assert_eq!(originals.depset_ordinal(&first), Some(0));
        assert_eq!(originals.depset_ordinal(&rejected), None);
        assert_eq!(originals.ordinal_checkpoint().depsets, cc_info::PACKED_DEPSET_OCCURRENCES);
    }

    #[test]
    fn selected_build_info_retries_only_the_prepaid_occurrence_entry_frontier() {
        use slug_build_api_v2::ProviderId;

        let mut arena = PublishedValueArenaBuilder::new();
        let build = arena.reserve().unwrap();
        let compile_data = arena.reserve().unwrap();
        let none = arena.reserve().unwrap();
        let empty = AnalysisDepset::empty(DepsetOrder::Default);
        arena
            .set_depset(
                compile_data,
                empty.order(),
                empty.element_type(),
                empty.depth(),
                empty.occurrence(),
                &[],
            )
            .unwrap();
        let value = arena.none_leaf().unwrap();
        arena.set_node(none, value).unwrap();
        let names = super::super::build_info_shapes::BUILD_INFO_FIELDS;
        let values = arena
            .append_edges(&[compile_data, none, none, none, none, none, none].map(PublishedEdge::Local))
            .unwrap();
        arena
            .set_node(
                build,
                PublishedNode::Provider(PublishedProvider {
                    identity: ProviderIdentity::user(
                        ProviderId::new(super::super::build_info_shapes::PROVIDERS_SOURCE, "BuildInfo")
                            .unwrap(),
                    )
                    .into(),
                    has_schema: true,
                    names: names.map(Into::into).into(),
                    values,
                    files_to_run: None,
                }),
            )
            .unwrap();
        for (index, row) in [build, compile_data, none].into_iter().enumerate() {
            arena.set_original_slot(row, PublishedRootSlot::new(index).unwrap()).unwrap();
        }
        let arena = arena.seal(Arc::new(Anchors([1, 2, 3]))).unwrap();
        let files = AnalysisValue::with_original_origin(
            AnalysisValue::depset(empty),
            arena.value(compile_data).unwrap(),
        )
        .unwrap();
        let provider = arena
            .value(build)
            .unwrap()
            .project_provider(names.into_iter().zip(std::iter::once(files).chain(
                std::iter::repeat_with(AnalysisValue::none).take(6),
            )))
            .unwrap();
        let writer = || {
            GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "build_info_frontier",
                GraphReceiptLimits::new(2, 256, 4096, 12),
            )
            .unwrap()
        };
        let mut originals = Originals::new().unwrap();
        originals.resolver =
            SealedOccurrenceResolver::with_reserved_ordinal_frontier(1, CC_ORIGINALS, MAX_REPLAY_WORK, MAX_SCRATCH)
                .unwrap();
        let mut fields = SealedCrateFields(Some(originals), None);
        let mut configs = ReceiptConfigurations::default();
        let mut retried = writer();
        let initial = retried.finished_usage().unwrap();
        let mut direct = writer();
        SealedCrateFields::default()
            .write_selected_build_info(&mut direct, 7, 3, &provider, &mut configs)
            .unwrap()
            .unwrap();
        let complete = direct.finished_usage().unwrap();
        let budget = (complete.0 - initial.0, complete.1 - initial.1);
        let refusal = fields
            .write_selected_build_info(&mut retried, 7, 3, &provider, &mut configs)
            .unwrap()
            .unwrap_err();
        assert_eq!(refusal, BuildInfoRefusal::OrdinalEntries);
        assert_eq!(refusal.retry(), Some(BuildInfoRetry::OrdinalEntries));
        assert_eq!(fields.0.as_ref().unwrap().resolver.ordinal_checkpoint(), 0);
        assert_eq!(retried.finished_usage().unwrap(), initial);

        let mut one_short = (budget.0, budget.1 - 1);
        assert_eq!(
            fields
                .write_late_build_info(&mut retried, &mut one_short, (7, 3), &provider, &mut configs)
                .unwrap(),
            Err("selected_build_info_late_byte_limit")
        );
        let originals = fields.0.as_ref().unwrap();
        assert_eq!(originals.resolver.ordinal_checkpoint(), 0);
        assert!(originals.depsets.is_empty());
        assert_eq!(retried.finished_usage().unwrap(), initial);

        let mut exact = budget;
        assert_eq!(
            fields
                .write_late_build_info(&mut retried, &mut exact, (7, 3), &provider, &mut configs)
                .unwrap(),
            Ok(())
        );
        let wire = direct.finish().unwrap();
        assert_eq!(retried.finish().unwrap(), wire);

        // The same frozen provider was resolved by a preceding joint
        // definition in both lanes. Passing that exact alias saves one
        // redundant lookup and changes neither the body nor rollback.
        let capture = |reuse: bool, proof_work: usize| {
            let mut originals = Originals::new().unwrap();
            let origin = provider.original_origin().unwrap();
            let alias = build_info::original_ordinal(&mut originals, origin).unwrap().unwrap();
            let before = originals.resolver.remaining_work();
            originals.resolver.charge_terminal_work(before - proof_work).unwrap();
            let mut refusal = BuildInfoRefusal::Schema;
            let body = build_info::AdmittedBuildInfoBody::capture(
                &mut originals, origin, reuse.then_some(alias), &mut refusal,
            ).unwrap();
            let digest = body.map(|body| {
                let mut receipt = writer();
                let mut configurations = ReceiptConfigurations::default();
                receipt.record(1, |row| row.field(1, |value| body.write(value, &mut configurations)))
                    .unwrap();
                receipt.finish().unwrap()
            });
            let work = proof_work - originals.resolver.remaining_work();
            (digest, work, originals.ordinal_checkpoint().frozen, refusal)
        };
        let (duplicate, duplicate_work, count, _) = capture(false, 32);
        let (shared, shared_work, shared_count, _) = capture(true, 32);
        assert!(shared.is_some());
        assert_eq!((shared, shared_count), (duplicate, count));
        assert_eq!(shared_work + 1, duplicate_work);
        assert_eq!(capture(true, shared_work).0, shared);
        let (refused, _, checkpoint, reason) = capture(false, shared_work);
        assert_eq!((refused, checkpoint, reason), (None, 1, BuildInfoRefusal::OriginalWork));

        let run_terminal = |visits| {
            let mut originals = Originals::new().unwrap();
            originals.resolver = SealedOccurrenceResolver::with_reserved_ordinal_frontier(
                1, CC_ORIGINALS, MAX_REPLAY_WORK, MAX_SCRATCH,
            ).unwrap();
            let mut fields = SealedCrateFields(Some(originals), None);
            let mut configs = ReceiptConfigurations::default();
            let mut writer = writer();
            let mut remaining = (visits, budget.1);
            let pending = fields.write_selected_build_info(&mut writer, 7, 3, &provider, &mut configs)
                .unwrap().unwrap_err();
            assert_eq!(pending.retry(), Some(BuildInfoRetry::OrdinalEntries));
            let originals = fields.0.as_mut().unwrap();
            while originals.build_info.probe(16) {}
            let early = fields.write_selected_build_info(&mut writer, 8, 3, &provider, &mut configs)
                .unwrap().unwrap_err();
            assert_eq!(early, BuildInfoRefusal::ProviderWork);
            assert!(early.retry().is_none());
            let late = fields.write_late_build_info(&mut writer, &mut remaining, (7, 3), &provider, &mut configs)
                .unwrap();
            assert_eq!(late, Err(early.reason()));
            let result = fields.write_terminal_build_info_work(
                &mut writer, &mut remaining, (7, 3), &provider, &mut configs,
            ).unwrap();
            let originals = fields.0.as_mut().unwrap();
            assert!(!originals.build_info.probe(16));
            (writer.finish().unwrap(), remaining, result, originals.resolver.ordinal_checkpoint())
        };
        let (ample, remaining, result, _) = run_terminal(256);
        assert_eq!(ample, wire);
        assert_eq!(result, Ok(()));
        let shape = 256 - remaining.0 - budget.0;
        assert!(shape > 0);

        let (exact, remaining, result, count) = run_terminal(shape + budget.0);
        assert_eq!((exact, remaining, result, count), (wire, (0, 0), Ok(()), 3));
        let (short, remaining, result, count) = run_terminal(shape + budget.0 - 1);
        assert_eq!(short.rows, 0);
        assert_eq!(remaining, (budget.0 - 1, budget.1));
        assert_eq!(result, Err("selected_build_info_late_visit_limit"));
        assert_eq!(count, 0);
        let (short, remaining, result, count) = run_terminal(shape - 1);
        assert_eq!(short.rows, 0);
        assert_eq!(remaining, (shape - 1, budget.1));
        assert_eq!(result, Err(BUILD_INFO_TERMINAL_WORK_LIMIT));
        assert_eq!(count, 0);
    }

    #[test]
    fn allocator_archive_receipt_requires_exact_frozen_aliases_and_present_file() {
        use slug_build_api_v2::ActionOutput;
        use slug_build_api_v2::AnalysisConfiguredTargetKey;
        use slug_build_api_v2::DerivedArtifactRoot;
        use slug_build_api_v2::ProviderId;
        use slug_build_api_v2::ProviderIdentity;
        use slug_configuration_v2::HostPathFlavor;
        use slug_configuration_v2::SlugConfiguration;
        use slug_configuration_v2::native::host::AutoCpuToken;
        use slug_configuration_v2::native::host::HostConversionInputs;
        use slug_identity_v2::CanonicalLabel;

        use super::super::build_info_shapes::PROVIDERS_SOURCE;

        let host = HostConversionInputs::new(
            Some(AutoCpuToken::K8),
            Some(HostPathFlavor::Unix),
            None,
            Arc::from([]),
            Arc::from([]),
        )
        .unwrap();
        let config = SlugConfiguration::default_target(&host).unwrap();
        let root = DerivedArtifactRoot::bin(config.clone()).unwrap();
        let artifact = |name, kind| {
            let owner = AnalysisConfiguredTargetKey::new(
                CanonicalLabel::parse(name).unwrap(),
                config.canonical_bytes_backing().clone(),
            );
            AnalysisValue::artifact(AnalysisArtifact::Derived {
                owner,
                output: ActionOutput::new(root.clone(), "pkg/libarchive.a", kind),
            })
        };
        let provider = |source, anchors, payload: AnalysisValue| {
            let mut builder = PublishedValueArenaBuilder::new();
            let file = builder.reserve().unwrap();
            let provider = builder.reserve().unwrap();
            let leaf = if matches!(payload.kind(), AnalysisValueKind::None) {
                builder.none_leaf().unwrap()
            } else {
                PublishedNode::Native(builder.native_atom(payload.clone()).unwrap())
            };
            builder.set_node(file, leaf).unwrap();
            let values = builder.append_edges(&[PublishedEdge::Local(file)]).unwrap();
            let identity = ProviderIdentity::user(
                ProviderId::new(source, "AllocatorLibrariesImplInfo").unwrap(),
            );
            builder
                .set_node(
                    provider,
                    PublishedNode::Provider(PublishedProvider {
                        identity: identity.into(),
                        has_schema: true,
                        names: ["static_archive".into()].into(),
                        values,
                        files_to_run: None,
                    }),
                )
                .unwrap();
            for node in [file, provider] {
                builder
                    .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
                    .unwrap();
            }
            builder
                .seal(Arc::new(Anchors(anchors)))
                .unwrap()
                .value(provider)
                .unwrap()
                .project_provider([("static_archive", payload)])
                .unwrap()
        };
        let digest = |first, second, second_owner, second_kind| {
            let mut originals = SealedCrateFields::default();
            let mut configurations = ReceiptConfigurations::default();
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "allocator_archive_test",
                GraphReceiptLimits::new(2, 64, 4096, 8),
            )
            .unwrap();
            for provider in [
                provider(
                    PROVIDERS_SOURCE,
                    first,
                    artifact("@@//pkg:owner", ActionOutputKind::File),
                ),
                provider(
                    PROVIDERS_SOURCE,
                    second,
                    artifact(second_owner, second_kind),
                ),
            ] {
                let archive = originals.capture_allocator_archive(&provider).unwrap().ok()?;
                writer
                    .record(10, |row| {
                        row.field(1, |value| archive.write(value, &mut configurations))
                    })
                    .unwrap();
            }
            Some(writer.finish().unwrap())
        };
        let file = ActionOutputKind::File;
        let owner = "@@//pkg:owner";
        let shared = digest([1, 2], [1, 3], owner, file);
        assert!(shared.is_some());
        assert_eq!(shared, digest([21, 22], [21, 23], owner, file));
        assert_ne!(shared, digest([1, 2], [4, 3], owner, file));
        assert_ne!(shared, digest([1, 2], [1, 2], owner, file));
        assert_ne!(shared, digest([1, 2], [1, 3], "@@//pkg:other", file));
        assert!(digest([1, 2], [1, 3], owner, ActionOutputKind::Directory).is_none());

        // Repeated covered occurrences spend resolver work without reserving
        // another identity for the same published provider and File.
        let mut originals = SealedCrateFields::default();
        let repeated = provider(PROVIDERS_SOURCE, [1, 2], artifact(owner, file));
        for _ in 0..256 {
            assert!(originals.capture_allocator_archive(&repeated).unwrap().is_ok());
        }
        use AllocatorArchiveRefusal::*;
        let foreign = provider(
            "@@other+//rust/private:providers.bzl",
            [1, 2],
            artifact(owner, file),
        );
        let missing = ProviderOccurrence::new(
            repeated.identity().clone(),
            [("static_archive", artifact(owner, file))],
        )
        .with_schema_classification(true);
        let wrong_kind = provider(PROVIDERS_SOURCE, [1, 2], AnalysisValue::none());
        let no_ordinal = provider(PROVIDERS_SOURCE, [0, 2], artifact(owner, file));
        for (unsupported, reason) in [
            (foreign, Schema),
            (missing, MissingOriginal),
            (wrong_kind, NativeFile),
            (no_ordinal, OrdinalUnavailable),
        ] {
            assert_eq!(
                originals.capture_allocator_archive(&unsupported).unwrap().err(),
                Some(reason)
            );
        }
        let mut exact_budget = Originals::new().unwrap();
        exact_budget.resolver = SealedOccurrenceResolver::new(1, MAX_REPLAY_WORK, MAX_SCRATCH).unwrap();
        let mut short = SealedCrateFields(Some(exact_budget), None);
        assert_eq!(
            short.capture_allocator_archive(&repeated).unwrap().err(),
            Some(OrdinalEntries)
        );
        let resolver = &mut short.0.as_mut().unwrap().resolver;
        assert_eq!(resolver.ordinal_checkpoint(), 0);
        resolver.allow_late_ordinal_suffix(1).unwrap();

        let make_writer = || {
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "allocator_archive_test",
                GraphReceiptLimits::new(2, 64, 4096, 8),
            )
            .unwrap();
            writer.record(1, |row| row.field(1, |value| value.u32(7))).unwrap();
            writer
        };
        let prefix = make_writer().finish().unwrap();
        let mut configurations = ReceiptConfigurations::default();
        let mut writer = make_writer();
        let mut budget = (64, 4096);
        assert_eq!(
            short.write_late_allocator_archive(&mut writer, &mut budget, (0, 0), &repeated, &mut configurations).unwrap(),
            Err(LateConfiguration)
        );
        assert_eq!(writer.finish().unwrap(), prefix);
        assert_eq!(short.0.as_ref().unwrap().resolver.ordinal_checkpoint(), 0);
        configurations.register(config.canonical_bytes_backing()).unwrap();
        let sealed = configurations.finish(GraphReceiptVerb::Cquery).unwrap();
        let mut too_small = make_writer();
        assert_eq!(
            short.write_late_allocator_archive(&mut too_small, &mut (64, 1), (0, 0), &repeated, &mut configurations).unwrap(),
            Err(LateReceiptLimit)
        );
        assert_eq!(too_small.finish().unwrap(), prefix);
        assert_eq!(short.0.as_ref().unwrap().resolver.ordinal_checkpoint(), 0);
        let mut writer = make_writer();
        assert_eq!(
            short.write_late_allocator_archive(&mut writer, &mut budget, (0, 0), &repeated, &mut configurations).unwrap(),
            Ok(())
        );
        assert_eq!(writer.finish().unwrap().rows, 2);
        assert_eq!(short.0.as_ref().unwrap().resolver.ordinal_checkpoint(), 2);
        assert_eq!(configurations.finish(GraphReceiptVerb::Cquery).unwrap(), sealed);
    }

    #[test]
    fn sealed_crate_empty_fields_preserve_aliases_and_unproved_masks() {
        let capture = |anchors, order, schema| {
            let mut builder = PublishedValueArenaBuilder::new();
            let provider = builder.reserve().unwrap();
            let alias = builder.reserve().unwrap();
            let named = builder.reserve().unwrap();
            let deps = builder.reserve().unwrap();
            let empty = builder.append_edges(&[]).unwrap();
            for dict in [alias, named] {
                builder
                    .set_node(dict, PublishedNode::Dictionary(empty))
                    .unwrap();
            }
            let projected_deps = AnalysisDepset::empty(order);
            builder
                .set_depset(
                    deps,
                    order,
                    AnalysisValueType::Empty,
                    0,
                    projected_deps.occurrence(),
                    &[],
                )
                .unwrap();
            let edges = builder
                .append_edges(&[
                    PublishedEdge::Local(alias),
                    PublishedEdge::Local(deps),
                    PublishedEdge::Local(named),
                ])
                .unwrap();
            builder
                .set_node(
                    provider,
                    PublishedNode::Provider(PublishedProvider {
                        identity: super::super::rust_crate_info_identity().into(),
                        has_schema: schema,
                        names: ["aliases".into(), "deps".into(), "extra_named_deps".into()].into(),
                        values: edges,
                        files_to_run: None,
                    }),
                )
                .unwrap();
            for node in [provider, alias, named, deps] {
                builder
                    .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
                    .unwrap();
            }
            let arena = builder.seal(Arc::new(Anchors(anchors))).unwrap();
            let original = |value, id| {
                AnalysisValue::with_original_origin(value, arena.value(id).unwrap()).unwrap()
            };
            let empty_dict = || AnalysisValue::dictionary([]).unwrap();
            let projected = arena
                .value(provider)
                .unwrap()
                .project_provider([
                    ("aliases", original(empty_dict(), alias)),
                    (
                        "deps",
                        original(AnalysisValue::depset(projected_deps), deps),
                    ),
                    ("extra_named_deps", original(empty_dict(), named)),
                ])
                .unwrap();
            let evidence = SealedCrateFields::default().capture(&projected).unwrap();
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "sealed_crate_test",
                GraphReceiptLimits::new(1, 3, 1024, 4),
            )
            .unwrap();
            let mut configurations = ReceiptConfigurations::default();
            writer
                .record(1, |row| {
                    row.field(1, |value| evidence.write(value, &mut configurations))
                })
                .unwrap();
            (evidence.covered(), writer.finish().unwrap().sha256)
        };
        let shared = capture([7, 8, 8, 9], DepsetOrder::Default, true);
        assert_eq!(shared.0, 0b111);
        assert_eq!(
            shared,
            capture([51, 52, 52, 53], DepsetOrder::Default, true)
        );
        assert_ne!(
            shared.1,
            capture([7, 8, 10, 9], DepsetOrder::Default, true).1
        );
        assert_ne!(
            shared.1,
            capture([7, 8, 8, 9], DepsetOrder::Postorder, true).1
        );
        assert_ne!(
            shared.1,
            capture([7, 8, 8, 9], DepsetOrder::Default, false).1
        );
        let unresolved = capture([7, 8, 0, 9], DepsetOrder::Default, true);
        assert_eq!(unresolved.0, 0b011);
    }
}


#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn retained_suffix_depsets_pay_append_and_rollback_without_new_storage() {
    let mut originals = Originals::new().unwrap();
    let first = AnalysisDepsetOccurrence::new();
    assert_eq!(originals.depset_ordinal(&first), Some(0));
    for index in 1..MAX_DEPSET_OCCURRENCES {
        assert_eq!(originals.depset_ordinal(&AnalysisDepsetOccurrence::new()), Some(index as u32));
    }
    let missing = AnalysisDepsetOccurrence::new();
    assert!(originals.retained_suffix_depset_ordinal(&missing, |_| Ok(())).is_err());
    originals.allow_terminal_depsets();
    // A tiny independently paid nonindexed suffix gives identical probe
    // geometry before and after rollback.
    originals.depset_suffix = DepsetOrdinalSuffix::Open(
        originals.resolver.reserve_sibling_index(2).unwrap());
    let prior = AnalysisDepsetOccurrence::new();
    assert_eq!(originals.depset_ordinal(&prior), Some(MAX_DEPSET_OCCURRENCES as u32));
    originals.build_info.retire_for_source_targets().unwrap();
    let before = originals.ordinal_checkpoint();
    let frontier = originals.resolver.terminal_frontier();
    let attempt = |originals: &mut Originals, work: &mut usize| {
        originals.retained_suffix_depset_ordinal(&missing, |visits| {
            *work = work.checked_sub(visits).ok_or(cc_info::WALK_WORK)?;
            Ok(())
        })
    };
    let mut available = 65_536;
    assert_eq!(attempt(&mut originals, &mut available), Ok(MAX_DEPSET_OCCURRENCES as u32 + 1));
    let exact = 65_536 - available;
    originals.discard_ordinals_after(before);
    assert!(attempt(&mut originals, &mut (exact - 1)).is_err());
    assert_eq!(originals.ordinal_checkpoint(), before);
    let mut exact_retry = exact;
    assert_eq!(attempt(&mut originals, &mut exact_retry), Ok(MAX_DEPSET_OCCURRENCES as u32 + 1));
    assert_eq!(exact_retry, 0);
    originals.discard_ordinals_after(before);
    assert_eq!(originals.existing_depset_ordinal(&first), Some(0));
    assert_eq!(originals.existing_depset_ordinal(&prior), Some(MAX_DEPSET_OCCURRENCES as u32));
    assert_eq!(originals.resolver.terminal_frontier(), frontier);
}
