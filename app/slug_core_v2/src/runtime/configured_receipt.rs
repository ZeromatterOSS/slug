//! Receipt-only projection of one accepted configured-query selection.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::hash::Hash;
use std::hash::Hasher;
use std::sync::Arc;

use compact_str::CompactString;
use sha2::Digest;
use sha2::Sha256;
use slug_analysis_v2::ConfiguredAttributeDependency;
use slug_analysis_v2::ConfiguredEdge;
use slug_analysis_v2::ConfiguredEdgeKind;
use slug_analysis_v2::ConfiguredExecGroup;
use slug_analysis_v2::ConfiguredNodeKey;
use slug_analysis_v2::ConfiguredNodeKind;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ActionOutputMetadata;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::OutputGroupInfo;
use slug_build_api_v2::ProviderCollection;
use slug_build_api_v2::ProviderId;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::ProviderValue;
use slug_build_api_v2::RunEnvironmentInfo;
use slug_build_api_v2::analysis_value::AnalysisProjectionIdentity;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_identity_v2::CanonicalLabel;
use slug_query_v2::receipt::GRAPH_RECEIPT_VERSION;
use slug_query_v2::receipt::GraphReceiptDigest;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptLimits;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptVerb;
use slug_query_v2::receipt::GraphReceiptWriter;
use slug_query_v2::receipt::WrittenGraphValue;
use starlark_map::small_map::SmallMap;

use super::CqueryCommandError;
use super::CqueryCommandEvaluation;
use crate::error::json_escape;

mod artifact_depsets;
mod build_info_shapes;
mod native_default;
mod native_payloads;
mod sealed_crate_fields;
use artifact_depsets::ArtifactDepsets;
use sealed_crate_fields::AllocatorArchiveRefusal;
use sealed_crate_fields::BuildInfoRefusal;
use sealed_crate_fields::BuildInfoRetry;
use sealed_crate_fields::DEFINITION_LIMIT;
use sealed_crate_fields::SHAPE_WORK_LIMIT;
use sealed_crate_fields::SourceOriginalGate;
use sealed_crate_fields::MAX_PENDING_BUILD_INFOS;
use sealed_crate_fields::is_allocator_archive;
use sealed_crate_fields::is_build_info;
use sealed_crate_fields::selected_rust_payload_kind;

mod build_setting;

const CONFIGURATIONS: usize = 512;
pub(super) const CONFIGURATION_BYTES: usize = 8 * 1024 * 1024;
const CONFIGURATION_VISITS: usize = 10_000;
const CONFIGURATION_WORK_BYTES: usize = 256 * 1024 * 1024;
const MEMO_BACKINGS: usize = 4_096;
const CONFIGURATION_SECTION: &str = "configurations";
const RETAINED_EDGES_SECTION: &str = "retained_configured_edges";
const FILTERED_TOPOLOGY_SECTION: &str = "selected_filtered_topology";
const TOPOLOGY_NODES: usize = 32_768;
// Cquery sections share 2M visits and 64 MiB of emitted bytes.
const CQUERY_VISITS: usize = 2_000_000;
const CQUERY_BYTES: usize = 64 << 20;
// Each exact Rust provider identity occurs at most once per selected node.
type PendingProofs = [u64; TOPOLOGY_NODES.div_ceil(64)];
// Two deferred Rust provider kinds, allocator rows, and one CrateInfo
// bitmap reused after the source-target pass.
const LATE_RUST_PROOF_STORAGE: usize = std::mem::size_of::<[PendingProofs; 4]>();
const LATE_BUILD_INFO_PROOF_STORAGE: usize = std::mem::size_of::<PendingProofs>();
const BUILD_INFO_LATE_TAG: u16 = BuildInfoRetry::OrdinalEntries as u16;
const _: () = assert!(TOPOLOGY_NODES <= BUILD_INFO_LATE_TAG as usize);
const _: () = assert!(std::mem::size_of::<PendingBuildInfos>() <= LATE_BUILD_INFO_PROOF_STORAGE);

const BUILD_INFO_LATE_REFUSALS: [&str; 8] = [
    "selected_build_info_prior_optional_limit",
    "selected_build_info_late_row_limit",
    "selected_build_info_late_visit_limit",
    "selected_build_info_late_byte_limit",
    "selected_build_info_late_depth_limit",
    CC_INFO_CONFIGURATION_UNAVAILABLE,
    CC_INFO_CONFIGURATION_WORK_LIMIT,
    sealed_crate_fields::BUILD_INFO_TERMINAL_WORK_LIMIT,
];

const BUILD_INFO_REFUSAL_COUNT: usize =
    BUILD_INFO_LATE_REFUSALS.len() + BuildInfoRefusal::NAMES.len() + 1;
const BUILD_INFO_EARLY_WORK: u8 = 1 << (u8::BITS - 1);
const BUILD_INFO_FINAL_REFERENCE: u8 = 1 << (u8::BITS - 2);
const _: () = assert!(
    BUILD_INFO_REFUSAL_COUNT + BuildInfoRefusal::ORIGINAL_BUDGET_DETAIL_NAMES.len()
        < BUILD_INFO_FINAL_REFERENCE as usize
);

fn build_info_late_refusal_names() -> impl Iterator<Item = &'static str> {
    BUILD_INFO_LATE_REFUSALS.into_iter().chain(BuildInfoRefusal::NAMES)
}

fn build_info_pending_refusal_names() -> impl Iterator<Item = &'static str> {
    build_info_late_refusal_names().chain(BuildInfoRefusal::ORIGINAL_BUDGET_DETAIL_NAMES)
}

fn build_info_refusal_code(reason: &str) -> Option<u8> {
    build_info_pending_refusal_names()
        .position(|known| known == reason)
        .map(|code| (code + 1) as u8)
}

struct PendingBuildInfos {
    rows: [u16; MAX_PENDING_BUILD_INFOS],
    // Low bits index refusal names, with zero meaning none.
    // The high bit marks a work refusal from selected baseline capture.
    refusals: [u8; MAX_PENDING_BUILD_INFOS],
    len: usize,
}

impl PendingBuildInfos {
    const INVALID: GraphReceiptError =
        GraphReceiptError::Unsupported("invalid pending BuildInfo coordinate");

    fn new() -> Self {
        Self {
            rows: [0; MAX_PENDING_BUILD_INFOS],
            refusals: [0; MAX_PENDING_BUILD_INFOS],
            len: 0,
        }
    }

    fn push(&mut self, node: u32, retry: BuildInfoRetry) -> Result<(), GraphReceiptError> {
        self.push_row(node, retry as u16, 0)
    }

    fn push_early_work(
        &mut self,
        node: u32,
        refusal: BuildInfoRefusal,
    ) -> Result<bool, GraphReceiptError> {
        let reason = refusal.reason();
        if self.len == MAX_PENDING_BUILD_INFOS || !BuildInfoRefusal::is_work_refusal(reason) {
            return Ok(false);
        }
        // CompileDataWork paid a baseline frame, like the classic retries.
        // ProviderWork cannot spend a subsequent frame, so it takes only
        // the capacity those rows leave available.
        let code = build_info_refusal_code(reason).ok_or(Self::INVALID)?;
        self.push_row(node, 0, BUILD_INFO_EARLY_WORK | code)?;
        Ok(true)
    }

    fn push_row(&mut self, node: u32, tag: u16, refusal: u8) -> Result<(), GraphReceiptError> {
        let node = u16::try_from(node)
            .ok()
            .filter(|&node| (node as usize) < TOPOLOGY_NODES)
            .ok_or(Self::INVALID)?;
        if self.rows[..self.len]
            .last()
            .is_some_and(|&previous| previous & !BUILD_INFO_LATE_TAG >= node)
        {
            return Err(Self::INVALID);
        }
        *self.rows.get_mut(self.len).ok_or(Self::INVALID)? = node | tag;
        self.refusals[self.len] = refusal;
        self.len += 1;
        Ok(())
    }

    fn is_standard_retry(row: u16, refusal: u8, retry: BuildInfoRetry) -> bool {
        refusal & BUILD_INFO_EARLY_WORK == 0 && row & BUILD_INFO_LATE_TAG == retry as u16
    }

    #[cfg(test)]
    fn nodes(&self, retry: BuildInfoRetry) -> impl Iterator<Item = usize> + '_ {
        self.rows[..self.len].iter().zip(&self.refusals[..self.len])
            .filter_map(move |(&row, &refusal)| {
                Self::is_standard_retry(row, refusal, retry)
                    .then_some((row & !BUILD_INFO_LATE_TAG) as usize)
            })
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum TerminalBuildInfoPass {
    Reference,
    LateWork,
    EarlyWork,
    OriginalWorkReference,
}

impl TerminalBuildInfoPass {
    fn reason(self, refusal: u8) -> Result<Option<&'static str>, GraphReceiptError> {
        if self == Self::OriginalWorkReference || refusal == BUILD_INFO_FINAL_REFERENCE {
            return Ok((self == Self::OriginalWorkReference
                && refusal == BUILD_INFO_FINAL_REFERENCE)
                .then_some(BuildInfoRefusal::OriginalWork.reason()));
        }
        let early = refusal & BUILD_INFO_EARLY_WORK != 0;
        if early != (self == Self::EarlyWork) {
            return Ok(None);
        }
        let Some(code) = (refusal & !BUILD_INFO_EARLY_WORK).checked_sub(1) else {
            return Ok(None);
        };
        let reason = build_info_pending_refusal_names().nth(usize::from(code))
            .ok_or(PendingBuildInfos::INVALID)?;
        Ok((self == Self::Reference || BuildInfoRefusal::is_work_refusal(reason)).then_some(reason))
    }
}

// Keep the existing sparse DepInfo capacity when the actual selected
// provider ranks do not fit the shared BuildInfo pending quote.
const TERMINAL_SHAPE_WORDS: usize =
    (LATE_BUILD_INFO_PROOF_STORAGE - std::mem::size_of::<PendingBuildInfos>()
        - std::mem::size_of::<[usize; 3]>()) / std::mem::size_of::<u16>();

#[derive(Clone, Copy)]
enum TerminalShapeMode {
    Dense { counts: [u16; 2], dep_rows: u16 },
    Sparse { len: u16, baseline_end: u16, primary_end: u16 },
}

struct TerminalShapes {
    rows: [u16; TERMINAL_SHAPE_WORDS],
    mode: TerminalShapeMode,
}

const LATE_PENDING_CONTROL_BYTES: usize =
    std::mem::size_of::<(PendingBuildInfos, TerminalShapes, [usize; 2])>();
const _: () = assert!(LATE_PENDING_CONTROL_BYTES <= LATE_BUILD_INFO_PROOF_STORAGE);

impl TerminalShapes {
    const PER_WORD: usize = u16::BITS as usize / 2;
    const DEFINITION_REFUSAL: u16 = 1 << (u16::BITS - 1);

    fn new(counts: [u16; 2]) -> Self {
        let total = counts.into_iter().map(usize::from).sum::<usize>();
        let mode = if total <= TERMINAL_SHAPE_WORDS * Self::PER_WORD {
            TerminalShapeMode::Dense { counts, dep_rows: 0 }
        } else {
            TerminalShapeMode::Sparse { len: 0, baseline_end: 0, primary_end: 0 }
        };
        Self { rows: [0; TERMINAL_SHAPE_WORDS], mode }
    }

    fn has_family(&self, family: usize) -> bool {
        match self.mode {
            TerminalShapeMode::Dense { dep_rows, .. } if family == 0 => dep_rows != 0,
            TerminalShapeMode::Dense { counts, .. } => (0..usize::from(counts[family]))
                .any(|rank| self.dense_refusal(family, rank).is_some()),
            TerminalShapeMode::Sparse { len, .. } => family == 0 && len != 0,
        }
    }

    fn dense_count(&self, family: usize) -> Option<usize> {
        match self.mode {
            TerminalShapeMode::Dense { counts, .. } => Some(usize::from(counts[family])),
            TerminalShapeMode::Sparse { .. } => None,
        }
    }

    fn dense_position(counts: [u16; 2], family: usize, rank: usize) -> (usize, usize) {
        assert!(rank < usize::from(counts[family]));
        let index = if family == 0 { rank } else { usize::from(counts[0]) + rank };
        (index / Self::PER_WORD, 2 * (index % Self::PER_WORD))
    }

    fn dense_refusal(&self, family: usize, rank: usize) -> Option<&'static str> {
        let TerminalShapeMode::Dense { counts, .. } = self.mode else { return None };
        let (word, shift) = Self::dense_position(counts, family, rank);
        match (self.rows[word] >> shift) & 3 {
            0 => None,
            1 => Some(SHAPE_WORK_LIMIT),
            2 => Some(DEFINITION_LIMIT),
            _ => unreachable!("invalid terminal refusal"),
        }
    }

    fn record(&mut self, family: usize, node: usize, rank: Option<usize>, reason: &'static str) -> bool {
        let state = match reason {
            SHAPE_WORK_LIMIT => 1,
            DEFINITION_LIMIT => 2,
            _ => return false,
        };
        match &mut self.mode {
            TerminalShapeMode::Dense { counts, dep_rows } => {
                // Keep the original DepInfo arrival frontier even when the
                // selected rank representation has room for more coordinates.
                if family == 0 {
                    if usize::from(*dep_rows) == TERMINAL_SHAPE_WORDS {
                        return false;
                    }
                    *dep_rows += 1;
                }
                let (word, shift) = Self::dense_position(*counts, family, rank.expect("selected provider rank"));
                debug_assert_eq!((self.rows[word] >> shift) & 3, 0);
                self.rows[word] |= state << shift;
            }
            TerminalShapeMode::Sparse { len, .. } if family == 0 => {
                let Some(row) = self.rows.get_mut(usize::from(*len)) else { return false };
                debug_assert!(node < TOPOLOGY_NODES);
                *row = node as u16 | if state == 2 { Self::DEFINITION_REFUSAL } else { 0 };
                *len += 1;
            }
            TerminalShapeMode::Sparse { .. } => return false,
        }
        true
    }

    fn end_baseline(&mut self) {
        if let TerminalShapeMode::Sparse { len, baseline_end, .. } = &mut self.mode {
            *baseline_end = *len;
        }
    }

    fn end_primary(&mut self) {
        if let TerminalShapeMode::Sparse { len, primary_end, .. } = &mut self.mode {
            *primary_end = *len;
        }
    }

    fn sparse_cohorts(&self) -> [&[u16]; 3] {
        let TerminalShapeMode::Sparse { len, baseline_end, primary_end } = self.mode else {
            return [&[]; 3];
        };
        let [len, baseline_end, primary_end] = [len, baseline_end, primary_end].map(usize::from);
        [&self.rows[..baseline_end], &self.rows[baseline_end..primary_end], &self.rows[primary_end..len]]
    }
}

fn previous_terminal_rank(remaining: &mut Option<usize>, occurs: impl FnOnce() -> bool) -> Option<usize> {
    let rank = remaining.as_mut()?;
    if !occurs() {
        return None;
    }
    *rank = rank.checked_sub(1).expect("exact selected provider count");
    Some(*rank)
}

fn mark_pending(pending: &mut PendingProofs, node: usize) {
    pending[node / 64] |= 1 << (node % 64);
}

fn is_pending(pending: &PendingProofs, node: usize) -> bool {
    pending[node / 64] & (1 << (node % 64)) != 0
}

fn clear_pending(pending: &mut PendingProofs, node: usize) {
    pending[node / 64] &= !(1 << (node % 64));
}

fn retain_terminal_crate(
    pending: &mut PendingProofs,
    shape_refusals: &mut PendingProofs,
    node: usize,
    result: Result<(), &'static str>,
) -> bool {
    debug_assert!(is_pending(pending, node));
    match result {
        Err(DEFINITION_LIMIT) => true,
        Err(SHAPE_WORK_LIMIT) => {
            mark_pending(shape_refusals, node);
            true
        }
        _ => {
            clear_pending(pending, node);
            false
        }
    }
}

const TOPOLOGY_VISITS: usize = 1_150_000;
const TOPOLOGY_BYTES: usize = 34 << 20;
const PROVIDER_IDENTITY_SECTION: &str = "selected_provider_identities";
const CRATE_INFO_FIELD_SECTION: &str = "selected_rules_rust_crate_fields";
const OUTPUT_GROUP_ROOT_SECTION: &str = "selected_output_group_roots";
type Written = Result<WrittenGraphValue, GraphReceiptError>;

type ReceiptResult<T> = Result<T, CqueryReceiptFailure>;

#[derive(Debug)]
enum CqueryReceiptProgress {
    RegistrationRows(usize, usize),
    ArtifactDefinitions {
        rows: (usize, usize),
        bypassed_direct_slots: u64,
        writer_bytes: (usize, usize),
    },
}

#[derive(Debug)]
pub(super) struct CqueryReceiptFailure {
    section: &'static str,
    cause: GraphReceiptError,
    visits: Option<(&'static str, usize, usize)>,
    progress: Option<CqueryReceiptProgress>,
}

impl CqueryReceiptFailure {
    fn section(section: &'static str, cause: GraphReceiptError) -> Self {
        Self {
            section,
            cause,
            visits: None,
            progress: None,
        }
    }

    fn with_visits(mut self, meter: &'static str, (used, limit): (usize, usize)) -> Self {
        self.visits = Some((meter, used, limit));
        self
    }

    fn with_registration_rows(mut self, used: usize, limit: usize) -> Self {
        self.progress = Some(CqueryReceiptProgress::RegistrationRows(used, limit));
        self
    }
}

impl std::fmt::Display for CqueryReceiptFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "cquery receipt {}: {}", self.section, self.cause)?;
        if let Some((meter, used, limit)) = self.visits {
            write!(f, " ({meter} visits {used}/{limit})")?;
        }
        match self.progress {
            Some(CqueryReceiptProgress::RegistrationRows(used, limit)) => {
                write!(f, " (registration rows {used}/{limit})")?;
            }
            Some(CqueryReceiptProgress::ArtifactDefinitions {
                rows: (rows, total_rows),
                bypassed_direct_slots,
                writer_bytes: (bytes, byte_limit),
            }) => {
                write!(
                    f,
                    " (definition rows {rows}/{total_rows}, bypassed direct slots {bypassed_direct_slots}, writer bytes {bytes}/{byte_limit})",
                )?;
            }
            None => {}
        }
        Ok(())
    }
}

struct CqueryReceiptSection {
    writer: GraphReceiptWriter,
    section: &'static str,
}

impl CqueryReceiptSection {
    fn new(section: &'static str, limits: GraphReceiptLimits) -> ReceiptResult<Self> {
        let writer = GraphReceiptWriter::new(GraphReceiptVerb::Cquery, section, limits)
            .map_err(|cause| CqueryReceiptFailure::section(section, cause))?;
        Ok(Self { writer, section })
    }

    fn write<T>(
        &mut self,
        write: impl FnOnce(&mut GraphReceiptWriter) -> Result<T, GraphReceiptError>,
    ) -> ReceiptResult<T> {
        write(&mut self.writer).map_err(|cause| {
            CqueryReceiptFailure::section(self.section, cause)
                .with_visits("writer", self.writer.visit_usage())
        })
    }

    fn record(
        &mut self,
        tag: u16,
        fields: impl FnOnce(&mut GraphReceiptRecord<'_>) -> Result<(), GraphReceiptError>,
    ) -> ReceiptResult<()> {
        self.write(|writer| writer.record(tag, fields))
    }

    fn finish(self) -> ReceiptResult<GraphReceiptDigest> {
        let visits = self.writer.visit_usage();
        self.writer.finish().map_err(|cause| {
            CqueryReceiptFailure::section(self.section, cause).with_visits("writer", visits)
        })
    }
}

const MAX_OMISSION_SAMPLES: usize = 6;
const MAX_OMISSION_COUNT_KINDS: usize = 32;
const MAX_OMISSION_IDENTITY_BYTES: usize = 160;

#[derive(Debug)]
struct OmissionSample {
    coordinate: (usize, usize),
    identity: ProviderIdentity,
    reason: &'static str,
}

#[derive(Clone, Copy, Debug, Default)]
struct TerminalShapeProgress {
    opened: bool,
    candidates: u16,
    attempted: u16,
    written: u16,
    work: [u32; 2],
    definitions: [u16; 3],
}

// Additional Rust refusals that are outside the shared CcInfo vocabulary.
const DEP_INFO_OTHER_REASONS: [&str; 5] = [
    "dep_info_unadmitted_payload",
    "dep_info_extended_shape_deferred",
    "dep_info_build_info_shape_or_proof_limit",
    "allocator_libraries_unadmitted_payload",
    "crate_group_unadmitted_members",
];
const DEP_INFO_OTHER_BUCKETS: usize =
    sealed_crate_fields::CC_INFO_REFUSALS.len() + DEP_INFO_OTHER_REASONS.len();
const DEP_INFO_OTHER_LOG_BYTES: usize = {
    let groups: [&[&str]; 2] = [&sealed_crate_fields::CC_INFO_REFUSALS, &DEP_INFO_OTHER_REASONS];
    let mut bytes = r#","other_refusals":{}"#.len();
    let mut group = 0;
    while group < groups.len() {
        let mut index = 0;
        while index < groups[group].len() {
            bytes += groups[group][index].len() + r#","":65535"#.len();
            index += 1;
        }
        group += 1;
    }
    bytes
};

fn dep_info_other_reasons() -> impl Iterator<Item = &'static str> {
    sealed_crate_fields::CC_INFO_REFUSALS.into_iter().chain(DEP_INFO_OTHER_REASONS)
}

#[derive(Debug, Default)]
struct ProviderOmissions {
    samples: Vec<OmissionSample>,
    counts: SmallMap<ProviderIdentity, usize>,
    outside_count_slots: usize,
    oversize_identities: usize,
    proof_work: Option<[[usize; 3]; 3]>,
    late_rust_shape: Option<([usize; 2], sealed_crate_fields::LateIndexWork)>,
    terminal_shapes: [Option<TerminalShapeProgress>; 2],
    terminal_dep_info_other: [u16; DEP_INFO_OTHER_BUCKETS],
    dep_info_refusals: [u32; sealed_crate_fields::DEP_INFO_REFUSALS.len()],
    cc_info_refusals: [u32; sealed_crate_fields::CC_INFO_REFUSALS.len()],
    allocator_archive_refusals: [u32; AllocatorArchiveRefusal::NAMES.len()],
    build_info_refusals: [u32; BUILD_INFO_REFUSAL_COUNT],
    // Work, bytes, slots, arenas, initial selected capture, and terminal work.
    build_info_original_budget_causes: [u32; 6],
}

impl ProviderOmissions {
    fn record_terminal_dep_info_other(&mut self, reason: &'static str) {
        let reasons = &sealed_crate_fields::DEP_INFO_REFUSALS;
        if !reasons[..reasons.len() - 1].contains(&reason) {
            let fallback = sealed_crate_fields::CC_INFO_REFUSALS.len() - 1;
            let index = dep_info_other_reasons().position(|name| name == reason).unwrap_or(fallback);
            self.terminal_dep_info_other[index] += 1;
        }
    }

    fn record_terminal_outcome(
        &mut self,
        (node, slot): (usize, usize),
        identity: &ProviderIdentity,
        result: Result<(), &'static str>,
        unprojected: &mut usize,
    ) {
        match result {
            Ok(()) => *unprojected -= 1,
            Err(reason) => self.record(node, slot, identity, reason),
        }
    }

    fn record(&mut self, node: usize, slot: usize, identity: &ProviderIdentity, mut reason: &'static str) {
        let coordinate = (node, slot);
        // The ordered baseline and late passes record only terminal omissions.
        if selected_rust_payload_kind(identity) == Some(0) {
            let reasons = sealed_crate_fields::DEP_INFO_REFUSALS;
            let bucket = reasons.iter().position(|&name| name == reason).unwrap_or(reasons.len() - 1);
            self.dep_info_refusals[bucket] += 1;
        } else if sealed_crate_fields::is_cc_info(identity) {
            let reasons = sealed_crate_fields::CC_INFO_REFUSALS;
            let bucket = reasons
                .iter()
                .position(|&name| name == reason)
                .unwrap_or(reasons.len() - 1);
            self.cc_info_refusals[bucket] += 1;
        }
        if is_build_info(identity) {
            if let Some(cause) = BuildInfoRefusal::ORIGINAL_BUDGET_DETAIL_NAMES
                .iter().position(|&name| name == reason)
            {
                self.build_info_original_budget_causes[cause] += 1;
                reason = BuildInfoRefusal::OriginalBudget.reason();
            }
            let bucket = build_info_late_refusal_names()
                .position(|name| name == reason)
                .unwrap_or(BUILD_INFO_REFUSAL_COUNT - 1);
            self.build_info_refusals[bucket] += 1;
        }
        let identity_bytes = match identity {
            ProviderIdentity::Builtin(name) => name.len(),
            ProviderIdentity::User(id) => id.source_label().len().saturating_add(id.exported_name().len()),
        };
        if identity_bytes > MAX_OMISSION_IDENTITY_BYTES {
            self.oversize_identities += 1;
            return;
        }
        if let Some(count) = self.counts.get_mut(identity) {
            *count += 1;
        } else if self.counts.len() < MAX_OMISSION_COUNT_KINDS {
            // ProviderIdentity owns only the identity strings, never the value.
            self.counts.insert(identity.clone(), 1);
        } else {
            self.outside_count_slots += 1;
        }
        if self.samples.len() == MAX_OMISSION_SAMPLES
            && self.samples.last().is_some_and(|sample| sample.coordinate <= coordinate)
        {
            return;
        }
        if let Some(index) = self.samples.iter().position(|sample| {
            &sample.identity == identity && sample.reason == reason
        }) {
            if self.samples[index].coordinate <= coordinate {
                return;
            }
            self.samples.remove(index);
        }
        if self.samples.len() == MAX_OMISSION_SAMPLES {
            self.samples.pop();
        }
        let index = self.samples.partition_point(|sample| sample.coordinate < coordinate);
        self.samples.insert(index, OmissionSample { coordinate, identity: identity.clone(), reason });
    }

    fn record_build_info_attempt(
        &mut self, node: usize, slot: usize, identity: &ProviderIdentity, reason: &'static str,
        terminal: bool,
    ) {
        if reason == BuildInfoRefusal::OriginalBudget.reason()
            || BuildInfoRefusal::ORIGINAL_BUDGET_DETAIL_NAMES.contains(&reason)
        {
            self.build_info_original_budget_causes[4 + usize::from(terminal)] += 1;
        }
        self.record(node, slot, identity, reason);
    }

    fn record_allocator_archive(
        &mut self,
        node: usize,
        slot: usize,
        identity: &ProviderIdentity,
        refusal: AllocatorArchiveRefusal,
    ) {
        let bucket = refusal as usize;
        self.allocator_archive_refusals[bucket] += 1;
        self.record(node, slot, identity, AllocatorArchiveRefusal::NAMES[bucket]);
    }

    fn write_stderr(&self, stderr: &mut String) {
        if self.samples.is_empty() && self.oversize_identities == 0 {
            return;
        }
        let start = stderr.len();
        write!(stderr, r#"{{"slug_graph_omissions":{{"version":{},"verb":"cquery","samples":["#,
               GRAPH_RECEIPT_VERSION).unwrap();
        for (index, sample) in self.samples.iter().enumerate() {
            if index != 0 {
                stderr.push(',');
            }
            let (node, slot) = sample.coordinate;
            write!(stderr, r#"{{"node":{node},"slot":{slot},"reason":"{}","#, sample.reason).unwrap();
            Self::write_identity(stderr, &sample.identity);
            stderr.push('}');
        }
        write!(stderr, r#"],"oversize_identity_skipped":{},"counts":{{"rows":["#,
               self.oversize_identities != 0).unwrap();
        for (index, (identity, count)) in self.counts.iter().enumerate() {
            if index != 0 {
                stderr.push(',');
            }
            stderr.push('{');
            Self::write_identity(stderr, identity);
            write!(stderr, r#","count":{count}}}"#).unwrap();
        }
        write!(
            stderr,
            r#"],"outside_slots":{},"oversize":{}}}"#,
            self.outside_count_slots, self.oversize_identities
        )
        .unwrap();
        if let Some(proof_work) = self.proof_work {
            // Three checkpoints. Each row contains charged original work,
            // charged shape work, and committed joint definitions.
            stderr.push_str(r#","proof_work":{"#);
            let phases = ["before_cc", "before_dep_info", "after_source_targets"];
            for (index, (phase, [original, shape, definitions])) in
                phases.into_iter().zip(proof_work).enumerate()
            {
                if index != 0 {
                    stderr.push(',');
                }
                write!(stderr, r#""{phase}":[{original},{shape},{definitions}]"#).unwrap();
            }
            stderr.push('}');
        }
        if let Some(([work, definitions], index)) = &self.late_rust_shape {
            write!(
                stderr,
                concat!(
                    r#","late_rust_shape":{{"work":{},"definitions":{},"rebuilt":{},"#,
                    r#""rebuild_work":{},"rebuild_refusals":{},"probe_work":{},"#,
                    r#""frame_work":[{},{}],"first_refusal":"#,
                ),
                work, definitions, index.rebuilt, index.charged, index.refused, index.probe_work,
                index.frame_work[0], index.frame_work[1],
            )
            .unwrap();
            if let Some([quote, available]) = index.first_refusal {
                write!(stderr, "[{quote},{available}]").unwrap();
            } else {
                stderr.push_str("null");
            }
            if let Some(capacity) = index.definition_capacity {
                write!(stderr, r#","definition_capacity":{capacity}"#).unwrap();
            }
            if let [roots, children] = index.definition_fit_hits
                && (roots != 0 || children != 0)
            {
                write!(stderr, r#","definition_fit_hits":[{roots},{children}]"#).unwrap();
            }
            if let [hits, saved] = index.prefix_link_reuse
                && hits != 0
            {
                write!(stderr, r#","prefix_link_reuse":[{hits},{saved}]"#).unwrap();
            }
            index.write_failed_frames(stderr);
            stderr.push('}');
        }
        for (key, reasons, counts) in [
            ("dep_info_refusals", &sealed_crate_fields::DEP_INFO_REFUSALS[..], &self.dep_info_refusals[..]),
            ("allocator_archive_refusals", &AllocatorArchiveRefusal::NAMES[..], &self.allocator_archive_refusals[..]),
        ] {
            if counts.iter().all(|&count| count == 0) {
                continue;
            }
            write!(stderr, r#","{key}":{{"#).unwrap();
            let mut separator = "";
            for (name, count) in reasons.iter().zip(counts) {
                write!(stderr, r#"{separator}"{name}":{count}"#).unwrap();
                separator = ",";
            }
            stderr.push('}');
        }
        if self.build_info_refusals.iter().any(|&count| count != 0) {
            stderr.push_str(r#","build_info_refusals":{"#);
            let mut separator = "";
            let names = build_info_late_refusal_names().chain(["other"]);
            for (name, count) in names.zip(self.build_info_refusals) {
                if count != 0 {
                    write!(stderr, r#"{separator}"{name}":{count}"#).unwrap();
                    separator = ",";
                }
            }
            stderr.push('}');
        }
        // Preserve the required envelope even if the optional suffix cannot fit.
        const DETAIL_MAX: usize = r#","build_info_original_budget_causes":[,,,,,]"#.len()
            + 6 * 10; // Maximum decimal widths of the six u32 counters.
        let [work, bytes, slots, arenas, selected, terminal] = self.build_info_original_budget_causes;
        if self.build_info_original_budget_causes.iter().any(|&count| count != 0)
            && stderr.len() - start <= (48 << 10) - DETAIL_MAX - "}}\n".len()
        {
            write!(stderr, concat!(
                r#","build_info_original_budget_causes":["#,
                "{},{},{},{},{},{}]",
            ), work, bytes, slots, arenas, selected, terminal).unwrap();
        }
        const CC_INFO_MAX: usize = {
            let reasons = &sealed_crate_fields::CC_INFO_REFUSALS;
            let mut bytes = r#","cc_info_refusals":{}"#.len();
            let mut index = 0;
            while index < reasons.len() {
                bytes += reasons[index].len() + r#","":4294967295"#.len();
                index += 1;
            }
            bytes
        };
        if self.cc_info_refusals.iter().any(|&count| count != 0)
            && stderr.len() - start <= (48 << 10) - CC_INFO_MAX - "}}\n".len()
        {
            stderr.push_str(r#","cc_info_refusals":{"#);
            let mut separator = "";
            for (name, count) in sealed_crate_fields::CC_INFO_REFUSALS
                .iter()
                .zip(self.cc_info_refusals)
            {
                if count != 0 {
                    write!(stderr, r#"{separator}"{name}":{count}"#).unwrap();
                    separator = ",";
                }
            }
            stderr.push('}');
        }
        // Two static family names and at most 5 digits per ordinal/count
        // or 10 digits per work value.
        const TERMINAL_SHAPES_MAX: usize = 512;
        if self.terminal_shapes.iter().any(Option::is_some)
            && stderr.len() - start <= (48 << 10) - TERMINAL_SHAPES_MAX - "}}\n".len()
        {
            // Preserve the base shape receipt if its optional detail cannot fit.
            let detail_fits = stderr.len() - start
                <= (48 << 10) - TERMINAL_SHAPES_MAX - DEP_INFO_OTHER_LOG_BYTES - "}}\n".len();
            stderr.push_str(r#","terminal_shapes":{"#);
            let mut separator = "";
            for (family, progress) in ["dep_info", "cc_info"]
                .into_iter()
                .zip(self.terminal_shapes)
            {
                let Some(progress) = progress else { continue };
                let [offered, charged] = progress.work;
                let [before, after, capacity] = progress.definitions;
                write!(
                    stderr,
                    concat!(
                        r#"{}"{}":{{"opened":{},"candidates":{},"attempted":{},"written":{},"#,
                        r#""work":[{},{}],"definitions":[{},{},{}]"#,
                    ),
                    separator,
                    family,
                    progress.opened,
                    progress.candidates,
                    progress.attempted,
                    progress.written,
                    offered,
                    charged,
                    before,
                    after,
                    capacity
                )
                .unwrap();
                if family == "dep_info" && detail_fits
                    && self.terminal_dep_info_other.iter().any(|&count| count != 0)
                {
                    stderr.push_str(r#","other_refusals":{"#);
                    let mut separator = "";
                    for (name, count) in dep_info_other_reasons().zip(self.terminal_dep_info_other) {
                        if count != 0 {
                            write!(stderr, r#"{separator}"{name}":{count}"#).unwrap();
                            separator = ",";
                        }
                    }
                    stderr.push('}');
                }
                stderr.push('}');
                separator = ",";
            }
            stderr.push('}');
        }
        stderr.push_str("}}\n");
        // The sample envelope stays below 8 KiB. The identity in each of the
        // 32 count rows has at most 160 bytes, with at most 6x JSON escaping.
        debug_assert!(stderr.len() - start <= 48 << 10);
    }

    fn write_identity(stderr: &mut String, identity: &ProviderIdentity) {
        match identity {
            ProviderIdentity::Builtin(name) => {
                write!(stderr, r#""kind":"builtin","name":"{}""#, json_escape(name)).unwrap();
            }
            ProviderIdentity::User(id) => {
                write!(stderr, r#""kind":"user","name":"{}","source":"{}""#,
                       json_escape(id.exported_name()), json_escape(id.source_label())).unwrap();
            }
        }
    }
}

/// First occurrence orders configuration IDs. Digests and process-local
/// addresses route lookups; every distinct backing is checked by exact bytes.
#[derive(Default)]
pub(super) struct ReceiptConfigurations {
    rows: Vec<Arc<[u8]>>,
    by_digest: BTreeMap<[u8; 32], u32>,
    by_backing: BTreeMap<usize, (Arc<[u8]>, u32)>,
    storage_bytes: usize,
    memo_bytes: usize,
    work_bytes: usize,
}

const CC_INFO_CONFIGURATION_UNAVAILABLE: &str = "cc_info_configuration_unavailable";
const CC_INFO_CONFIGURATION_WORK_LIMIT: &str = "cc_info_configuration_work_limit";

impl ReceiptConfigurations {
    fn admitted_id(&mut self, bytes: &Arc<[u8]>) -> Result<u32, GraphReceiptError> {
        if let Some((known, id)) = self.by_backing.get(&(bytes.as_ptr() as usize))
            && Arc::ptr_eq(known, bytes)
        {
            return Ok(*id);
        }
        // This optional lane uses the already sealed configuration table.
        let digest = self.configuration_digest(bytes).map_err(|_| {
            GraphReceiptError::Unsupported(CC_INFO_CONFIGURATION_WORK_LIMIT)
        })?;
        let Some(&id) = self.by_digest.get(&digest) else {
            return Err(GraphReceiptError::Unsupported(CC_INFO_CONFIGURATION_UNAVAILABLE));
        };
        self.check_configuration_bytes(id, bytes)?;
        Ok(id)
    }

    fn configuration_digest(&mut self, bytes: &[u8]) -> Result<[u8; 32], GraphReceiptError> {
        self.work_bytes = self
            .work_bytes
            .checked_add(bytes.len().saturating_mul(2))
            .filter(|total| *total <= CONFIGURATION_WORK_BYTES)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Sha256::digest(bytes).into())
    }

    fn check_configuration_bytes(&self, id: u32, bytes: &[u8]) -> Result<(), GraphReceiptError> {
        if self.rows[id as usize].as_ref() != bytes {
            return Err(GraphReceiptError::Unsupported("ambiguous configuration digest"));
        }
        Ok(())
    }

    pub(super) fn register(&mut self, bytes: &Arc<[u8]>) -> Result<u32, GraphReceiptError> {
        if bytes.is_empty() {
            return Err(GraphReceiptError::Unsupported(
                "empty configuration identity",
            ));
        }
        let address = bytes.as_ptr() as usize;
        if let Some((known, id)) = self.by_backing.get(&address)
            && Arc::ptr_eq(known, bytes)
        {
            return Ok(*id);
        }
        let digest = self.configuration_digest(bytes)?;
        let id = if let Some(&id) = self.by_digest.get(&digest) {
            self.check_configuration_bytes(id, bytes)?;
            id
        } else {
            if self.rows.len() == CONFIGURATIONS {
                return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
            }
            self.storage_bytes = self
                .storage_bytes
                .checked_add(bytes.len())
                .filter(|total| *total <= CONFIGURATION_BYTES)
                .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
            let id = self.rows.len() as u32;
            self.rows.push(bytes.clone());
            self.by_digest.insert(digest, id);
            id
        };
        if self.by_backing.len() < MEMO_BACKINGS
            && let Some(total) = self.memo_bytes.checked_add(bytes.len())
            && total <= CONFIGURATION_BYTES
        {
            self.by_backing.insert(address, (bytes.clone(), id));
            self.memo_bytes = total;
        }
        Ok(id)
    }

    pub(super) fn finish(
        &self,
        verb: GraphReceiptVerb,
    ) -> Result<GraphReceiptDigest, GraphReceiptError> {
        let mut writer = GraphReceiptWriter::new(
            verb,
            CONFIGURATION_SECTION,
            GraphReceiptLimits::new(CONFIGURATIONS, CONFIGURATION_VISITS, CONFIGURATION_BYTES, 4),
        )?;
        for (id, bytes) in self.rows.iter().enumerate() {
            writer.record(1, |record| {
                record.field(1, |value| value.u32(id as u32))?;
                record.field(2, |value| write_configuration_bytes(value, bytes))
            })?;
        }
        writer.finish()
    }
}

pub(super) fn write_configuration_bytes(value: GraphReceiptValue<'_>, bytes: &[u8]) -> Written {
    value.bytes(bytes)
}

pub(super) fn label_components(label: &CanonicalLabel) -> ([&str; 3], Option<&str>) {
    (
        [
            label.package().repo().as_str(),
            label.package().package().as_str(),
            label.target().as_str(),
        ],
        label.mapping_id().map(|id| id.as_str()),
    )
}

pub(super) fn write_label(value: GraphReceiptValue<'_>, label: &CanonicalLabel) -> Written {
    let ([repository, package, target], mapping) = label_components(label);
    value.record(1, |record| {
        record.field(1, |value| value.text(repository))?;
        record.field(2, |value| value.text(package))?;
        record.field(3, |value| value.text(target))?;
        record.field(4, |value| match mapping {
            Some(id) => value.present(|value| value.text(id)),
            None => value.absent(),
        })
    })
}

pub(super) fn write_artifact_owner(
    value: GraphReceiptValue<'_>,
    owner: &AnalysisConfiguredTargetKey,
    configuration: u32,
) -> Written {
    value.record(1, |record| {
        record.field(1, |value| write_label(value, owner.label()))?;
        record.field(2, |value| value.u32(configuration))?;
        record.field(3, |value| {
            write_optional_label(value, owner.toolchain_execution_platform().map(Arc::as_ref))
        })
    })
}

fn write_optional_label(value: GraphReceiptValue<'_>, label: Option<&CanonicalLabel>) -> Written {
    match label {
        Some(label) => value.present(|value| write_label(value, label)),
        None => value.absent(),
    }
}

fn register_node_configuration(
    key: &ConfiguredTargetKey,
    configurations: &mut ReceiptConfigurations,
) -> Result<u32, GraphReceiptError> {
    let configuration =
        key.configuration()
            .slug_configuration()
            .ok_or(GraphReceiptError::Unsupported(
                "opaque configured query key",
            ))?;
    configurations.register(configuration.canonical_bytes_backing())
}

fn write_node_key(
    value: GraphReceiptValue<'_>,
    key: &ConfiguredNodeKey,
    configurations: &mut ReceiptConfigurations,
) -> Written {
    let configured = key
        .configured_target()
        .map(|key| {
            register_node_configuration(key, configurations).map(|id| {
                (
                    id,
                    key.should_apply_rule_transition(),
                    key.toolchain_execution_platform().map(Arc::as_ref),
                )
            })
        })
        .transpose()?;
    write_packed_node_key(value, key.label(), configured)
}

fn write_packed_node_key(
    value: GraphReceiptValue<'_>,
    label: &CanonicalLabel,
    configured: Option<(u32, bool, Option<&CanonicalLabel>)>,
) -> Written {
    let Some((id, transition, platform)) = configured else {
        return write_packed_label_prefixed(value, label, &[0]);
    };
    let mut prefix = [1, u8::from(transition), 0, 0, 0, 0];
    prefix[2..].copy_from_slice(&id.to_be_bytes());
    match platform {
        None => write_packed_label_prefixed(value, label, &prefix),
        // A record distinguishes the optional platform from the scalar
        // no-platform key. Both labels retain all four independent parts.
        Some(platform) => value.record(1, |row| {
            row.field(1, |value| {
                write_packed_label_prefixed(value, label, &prefix)
            })?;
            row.field(2, |value| write_packed_label_prefixed(value, platform, &[]))
        }),
    }
}

pub(super) fn write_exec_group(value: GraphReceiptValue<'_>, group: &ConfiguredExecGroup) -> Written {
    match group {
        ConfiguredExecGroup::Default => value.record(1, |_| Ok(())),
        ConfiguredExecGroup::Named(name) => {
            value.record(2, |row| row.field(1, |value| value.text(name)))
        }
        ConfiguredExecGroup::Automatic(label) => {
            value.record(3, |row| row.field(1, |value| write_label(value, label)))
        }
    }
}

fn write_attribute_dependency(
    value: GraphReceiptValue<'_>,
    dependency: &ConfiguredAttributeDependency,
) -> Written {
    match dependency {
        ConfiguredAttributeDependency::Target => value.record(1, |_| Ok(())),
        ConfiguredAttributeDependency::Exec(group) => value.record(2, |row| {
            row.field(1, |value| write_exec_group(value, group))
        }),
        ConfiguredAttributeDependency::Starlark {
            outputs,
            exec_group,
        } => value.record(3, |row| {
            row.field(1, |value| {
                value.sequence(outputs.len(), |items| {
                    for label in outputs.iter() {
                        items.item(|value| write_label(value, label))?;
                    }
                    Ok(())
                })
            })?;
            row.field(2, |value| match exec_group {
                Some(group) => value.present(|value| write_exec_group(value, group)),
                None => value.absent(),
            })
        }),
    }
}

fn write_edge_kind(value: GraphReceiptValue<'_>, edge: &ConfiguredEdge) -> Written {
    use ConfiguredEdgeKind::*;
    match edge.kind() {
        Attribute {
            attribute,
            index,
            hidden,
            dependency: ConfiguredAttributeDependency::Target,
        } => {
            // The byte frame bounds the trailing name. Its fixed prefix is
            // the target-attribute kind, provenance flags and big-endian slot.
            value.bytes_parts([
                &[1, attribute_flags(edge, *hidden)],
                &index.to_be_bytes(),
                attribute.as_bytes(),
            ])
        }
        Attribute {
            attribute,
            index,
            hidden,
            dependency,
        } => value.record(1, |row| {
            row.field(1, |value| value.text(attribute))?;
            row.field(2, |value| value.u32(*index))?;
            row.field(3, |value| {
                if edge.attribute_provenance().is_some() {
                    value.u32(u32::from(attribute_flags(edge, *hidden)))
                } else {
                    value.boolean(*hidden)
                }
            })?;
            row.field(4, |value| write_attribute_dependency(value, dependency))
        }),
        AliasActual { rule_class } => value.record(2, |row| {
            row.field(1, |value| match rule_class {
                Some(class) => value.present(|value| value.text(class)),
                None => value.absent(),
            })
        }),
        GeneratedBy => value.record(3, |_| Ok(())),
        Source => value.record(4, |_| Ok(())),
        DeclaringVisibility => value.record(5, |_| Ok(())),
        PackageDefaultVisibility => value.record(15, |_| Ok(())),
        PackageGroupInclude { index } => {
            value.record(6, |row| row.field(1, |value| value.u32(*index)))
        }
        ToolchainRequirement => value.record(7, |_| Ok(())),
        SelectedToolchainImplementation => value.record(8, |_| Ok(())),
        CandidateExecutionPlatform { index } => {
            value.record(9, |row| row.field(1, |value| value.u32(*index)))
        }
        HostPlatform => value.record(10, |_| Ok(())),
        PlatformConstraint { index } => {
            value.record(11, |row| row.field(1, |value| value.u32(*index)))
        }
        ConstraintSetting => value.record(12, |_| Ok(())),
        FunctionTransitionAllowlist => value.record(13, |_| Ok(())),
        SelectorCondition => value.record(14, |_| Ok(())),
    }
}

fn attribute_flags(edge: &ConfiguredEdge, hidden: bool) -> u8 {
    use slug_loading_v2::AttributeProvenance;
    let hidden = u8::from(hidden);
    // Bit 0 is the existing hidden marker, bits 1-2 encode occurrence
    // provenance, and bit 3 is the effective configured query classification.
    let origin = match edge.attribute_provenance() {
        None => return hidden,
        Some(AttributeProvenance::Explicit) => 1,
        Some(AttributeProvenance::Default) => 2,
        Some(AttributeProvenance::Implicit) => 3,
    };
    hidden | (origin << 1) | (u8::from(edge.implicit()) << 3)
}

fn write_selected_exec_attribute(
    value: GraphReceiptValue<'_>,
    endpoint: [u8; 4],
    flags: u8,
    index: u32,
    attribute: &str,
    group: &ConfiguredExecGroup,
) -> Written {
    // The attribute is followed by the selected group payload, so its length
    // is explicit. The automatic group has the same four exact components as
    // write_label, including absent versus present mapping provenance.
    let attribute_len = u32::try_from(attribute.len())
        .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
    let mut header = [0; 14];
    header[..4].copy_from_slice(&endpoint);
    header[4..6].copy_from_slice(&[16, flags]);
    header[6..10].copy_from_slice(&index.to_be_bytes());
    header[10..].copy_from_slice(&attribute_len.to_be_bytes());
    let attribute = attribute.as_bytes();
    match group {
        ConfiguredExecGroup::Default => value.bytes_parts([&header, &[1], attribute]),
        ConfiguredExecGroup::Named(name) => {
            value.bytes_parts([&header, &[2], attribute, name.as_bytes()])
        }
        ConfiguredExecGroup::Automatic(label) => {
            let ([repo, package, target], mapping) = label_components(label);
            let lengths =
                packed_crate_text_lengths([Some(repo), Some(package), Some(target), mapping])?;
            value.bytes_parts([
                &header,
                &[3],
                attribute,
                lengths.as_flattened(),
                repo.as_bytes(),
                package.as_bytes(),
                target.as_bytes(),
                mapping.unwrap_or("").as_bytes(),
            ])
        }
    }
}

fn write_edge(
    value: GraphReceiptValue<'_>,
    edge: &ConfiguredEdge,
    selected_endpoint: Option<u32>,
    configurations: &mut ReceiptConfigurations,
) -> Written {
    if let Some(endpoint) = selected_endpoint {
        use ConfiguredEdgeKind::*;
        let endpoint = endpoint.to_be_bytes();
        let simple = match edge.kind() {
            Attribute {
                attribute,
                index,
                hidden,
                dependency,
            } => match dependency {
                ConfiguredAttributeDependency::Target => {
                    // Keep the existing Target frame, whose trailing bytes are the name.
                    return value.bytes_parts([
                        &endpoint,
                        &[1, attribute_flags(edge, *hidden)],
                        &index.to_be_bytes(),
                        attribute.as_bytes(),
                    ]);
                }
                ConfiguredAttributeDependency::Exec(group) => {
                    return write_selected_exec_attribute(
                        value,
                        endpoint,
                        attribute_flags(edge, *hidden),
                        *index,
                        attribute,
                        group,
                    );
                }
                // Keep the counted sequence of exact output labels and optional group.
                ConfiguredAttributeDependency::Starlark { .. } => None,
            },
            AliasActual { rule_class } => {
                return value.bytes_parts([
                    &endpoint,
                    &[2, u8::from(rule_class.is_some())],
                    rule_class.as_deref().unwrap_or("").as_bytes(),
                ]);
            }
            GeneratedBy => Some((3, None)),
            Source => Some((4, None)),
            DeclaringVisibility => Some((5, None)),
            PackageGroupInclude { index } => Some((6, Some(*index))),
            ToolchainRequirement => Some((7, None)),
            SelectedToolchainImplementation => Some((8, None)),
            CandidateExecutionPlatform { index } => Some((9, Some(*index))),
            HostPlatform => Some((10, None)),
            PlatformConstraint { index } => Some((11, Some(*index))),
            ConstraintSetting => Some((12, None)),
            FunctionTransitionAllowlist => Some((13, None)),
            SelectorCondition => Some((14, None)),
            PackageDefaultVisibility => Some((15, None)),
        };
        if let Some((tag, index)) = simple {
            // The distinct kind determines whether a fixed-width slot follows.
            let index = index.map(u32::to_be_bytes);
            return value.bytes_parts([
                &endpoint,
                &[tag],
                index.as_ref().map_or(&[][..], |bytes| bytes.as_slice()),
            ]);
        }
    }
    value.record(1, |row| {
        // Each selected row already declares its complete key. Only endpoints
        // outside the selected graph require a standalone node key.
        row.field(1, |value| match selected_endpoint {
            Some(index) => value.u32(index),
            None => write_node_key(value, edge.target(), configurations),
        })?;
        row.field(2, |value| write_edge_kind(value, edge))
    })
}

fn node_kind(kind: &ConfiguredNodeKind) -> u32 {
    match kind {
        ConfiguredNodeKind::Rule => 1,
        ConfiguredNodeKind::Alias => 2,
        ConfiguredNodeKind::SourceFile => 3,
        ConfiguredNodeKind::GeneratedFile => 4,
        ConfiguredNodeKind::PackageGroup => 5,
        ConfiguredNodeKind::Platform => 6,
        ConfiguredNodeKind::ConstraintValue => 7,
        ConfiguredNodeKind::ConstraintSetting => 8,
        ConfiguredNodeKind::ToolchainType => 9,
        ConfiguredNodeKind::ToolchainDeclaration => 10,
        ConfiguredNodeKind::ConfigSetting => 11,
    }
}

pub(super) fn write_provider_identity(value: GraphReceiptValue<'_>, identity: &ProviderIdentity) -> Written {
    match identity {
        ProviderIdentity::Builtin(name) => {
            value.record(1, |row| row.field(1, |value| value.text(name)))
        }
        ProviderIdentity::User(id) => value.record(2, |row| {
            row.field(1, |value| value.text(id.source_label()))?;
            row.field(2, |value| value.text(id.exported_name()))
        }),
    }
}

fn rust_crate_info_identity() -> ProviderIdentity {
    ProviderIdentity::user(
        ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "CrateInfo")
            .expect("pinned CrateInfo identity"),
    )
}

// Packed text fields are framed by their canonical ordered u32 lengths.
// u32::MAX means absent, distinct from an empty value.
fn packed_crate_text_lengths<const N: usize>(
    parts: [Option<&str>; N],
) -> Result<[[u8; 4]; N], GraphReceiptError> {
    let mut lengths = [[0; 4]; N];
    for (slot, text) in lengths.iter_mut().zip(parts) {
        let len = match text {
            Some(text) => u32::try_from(text.len())
                .ok()
                .filter(|&len| len != u32::MAX)
                .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?,
            None => u32::MAX,
        };
        *slot = len.to_be_bytes();
    }
    Ok(lengths)
}

fn write_crate_label(value: GraphReceiptValue<'_>, label: &CanonicalLabel) -> Written {
    write_packed_label_prefixed(value, label, &[])
}

fn write_packed_label_prefixed(
    value: GraphReceiptValue<'_>,
    label: &CanonicalLabel,
    prefix: &[u8],
) -> Written {
    let ([repo, package, target], mapping) = label_components(label);
    let lengths = packed_crate_text_lengths([Some(repo), Some(package), Some(target), mapping])?;
    value.bytes_parts([
        prefix,
        lengths.as_flattened(),
        repo.as_bytes(),
        package.as_bytes(),
        target.as_bytes(),
        mapping.unwrap_or("").as_bytes(),
    ])
}

fn write_crate_file(
    value: GraphReceiptValue<'_>,
    artifact: &AnalysisArtifact,
    configurations: &mut ReceiptConfigurations,
) -> Written {
    write_crate_artifact(value, artifact, configurations, None)
}

fn write_crate_artifact(
    value: GraphReceiptValue<'_>,
    artifact: &AnalysisArtifact,
    configurations: &mut ReceiptConfigurations,
    occurrence: Option<u32>,
) -> Written {
    write_crate_artifact_with(value, artifact, occurrence, |bytes| configurations.register(bytes))
}

fn write_crate_artifact_with(
    value: GraphReceiptValue<'_>,
    artifact: &AnalysisArtifact,
    occurrence: Option<u32>,
    mut configuration_id: impl FnMut(&Arc<[u8]>) -> Result<u32, GraphReceiptError>,
) -> Written {
    match artifact {
        AnalysisArtifact::Source(label) => match occurrence {
            Some(occurrence) => {
                let mut prefix = [1; 5];
                prefix[1..].copy_from_slice(&occurrence.to_be_bytes());
                write_packed_label_prefixed(value, label, &prefix)
            }
            None => write_packed_label_prefixed(value, label, &[3]),
        },
        AnalysisArtifact::Derived { owner, output } => {
            let kind = match output.kind() {
                ActionOutputKind::File => 1,
                ActionOutputKind::Directory if occurrence.is_some() => 2,
                _ => {
                    return Err(GraphReceiptError::Unsupported(
                        "CrateInfo artifact output kind",
                    ));
                }
            };
            let owner_id = configuration_id(owner.configuration_backing())?;
            let root = output.root();
            let root_id = configuration_id(root.configuration().canonical_bytes_backing())?;
            let [root_path, relative] = [root.path(), output.root_relative_path()];
            let metadata = u8::from(output.metadata() == ActionOutputMetadata::Constant);
            let ([repo, package, target], mapping) = label_components(owner.label());
            let lengths = packed_crate_text_lengths([
                Some(repo),
                Some(package),
                Some(target),
                mapping,
                Some(root_path),
                Some(relative),
            ])?;
            let mut header = [0; 15];
            // Preserve BuildInfo's occurrence-bearing tag and layout. A
            // separate plain tag leaves every u32 available as an occurrence
            // and omits the ordinal rather than reserving a sentinel.
            let (tag, coordinates) = if let Some(occurrence) = occurrence {
                header[3..7].copy_from_slice(&occurrence.to_be_bytes());
                (2, 7)
            } else {
                (4, 3)
            };
            header[..3].copy_from_slice(&[tag, kind, metadata]);
            header[coordinates..coordinates + 4].copy_from_slice(&owner_id.to_be_bytes());
            header[coordinates + 4..coordinates + 8].copy_from_slice(&root_id.to_be_bytes());
            let parts = [
                &header[..coordinates + 8],
                lengths.as_flattened(),
                repo.as_bytes(),
                package.as_bytes(),
                target.as_bytes(),
                mapping.unwrap_or("").as_bytes(),
                root_path.as_bytes(),
                relative.as_bytes(),
            ];
            match owner.toolchain_execution_platform() {
                Some(platform) => value.sequence(2, |items| {
                    items.item(|value| value.bytes_parts(parts))?;
                    items.item(|value| write_crate_label(value, platform))
                }),
                None => value.bytes_parts(parts),
            }
        }
        AnalysisArtifact::WorkspaceStatus(_) => Err(GraphReceiptError::Unsupported(
            "workspace status artifact receipt",
        )),
    }
}

fn write_artifact(
    value: GraphReceiptValue<'_>,
    artifact: &AnalysisArtifact,
    configurations: &mut ReceiptConfigurations,
) -> Written {
    write_artifact_with(value, artifact, |bytes| configurations.register(bytes))
}

fn write_artifact_with(
    value: GraphReceiptValue<'_>,
    artifact: &AnalysisArtifact,
    mut configuration_id: impl FnMut(&Arc<[u8]>) -> Result<u32, GraphReceiptError>,
) -> Written {
    match artifact {
        AnalysisArtifact::Source(label) => {
            value.record(1, |row| row.field(1, |value| write_label(value, label)))
        }
        AnalysisArtifact::Derived { owner, output } => {
            let owner_id = configuration_id(owner.configuration_backing())?;
            let root = output.root();
            let root_id = configuration_id(root.configuration().canonical_bytes_backing())?;
            value.record(2, |row| {
                row.field(1, |value| write_artifact_owner(value, owner, owner_id))?;
                row.field(2, |value| value.u32(root_id))?;
                row.field(3, |value| value.text(root.path()))?;
                row.field(4, |value| value.text(output.root_relative_path()))?;
                row.field(5, |value| {
                    value.boolean(output.metadata() == ActionOutputMetadata::Constant)
                })?;
                row.field(6, |value| {
                    value.u32(match output.kind() {
                        ActionOutputKind::File => 1,
                        ActionOutputKind::Directory => 2,
                        ActionOutputKind::Symlink => 3,
                        ActionOutputKind::RunfilesTree => 4,
                    })
                })
            })
        }
        AnalysisArtifact::WorkspaceStatus(_) => Err(GraphReceiptError::Unsupported(
            "workspace status artifact receipt",
        )),
    }
}

// The pinned rules_rust 0.73.0 CrateInfo schema and constructors declare
// these collection shapes. Memo keys guard the original or native occurrence.
#[derive(PartialEq, Eq, Hash)]
enum CrateCollection {
    Original(PublishedValueIdentity),
    Native(AnalysisProjectionIdentity),
}

// One ordinal per alias and one admitted body bit per field codec.
type CrateCollections = SmallMap<CrateCollection, u8>;
const MAX_CRATE_COLLECTIONS: usize = 8_192;
const MAX_CRATE_SCHEMAS: usize = 256;
const MAX_MEMO_SCHEMA_NAME_BYTES: usize = 4_096;

#[derive(Clone, Copy)]
struct CrateFieldSchema<'a> {
    fields: &'a SmallMap<CompactString, AnalysisValue>,
    remaining: u64,
}

impl PartialEq for CrateFieldSchema<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.remaining == other.remaining && self.fields.keys().eq(other.fields.keys())
    }
}

impl Eq for CrateFieldSchema<'_> {}

impl Hash for CrateFieldSchema<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.remaining.hash(state);
        self.fields.len().hash(state);
        for name in self.fields.keys() {
            name.hash(state);
        }
    }
}

type CrateSchemas<'a> = SmallMap<CrateFieldSchema<'a>, ()>;

const MAX_CRATE_MEMO_BYTES: usize = 1 << 20;

fn crate_receipt_memo_bytes() -> Option<usize> {
    CrateCollections::storage_bytes_for_capacity(MAX_CRATE_COLLECTIONS)?
        .checked_add(CrateSchemas::storage_bytes_for_capacity(MAX_CRATE_SCHEMAS)?)
}

fn crate_receipt_memos<'a>() -> Result<(CrateCollections, CrateSchemas<'a>), GraphReceiptError> {
    crate_receipt_memo_bytes()
        .filter(|&bytes| bytes <= MAX_CRATE_MEMO_BYTES)
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
    Ok((
        CrateCollections::with_capacity(MAX_CRATE_COLLECTIONS),
        CrateSchemas::with_capacity(MAX_CRATE_SCHEMAS),
    ))
}

fn write_crate_field_schema<'a>(
    value: GraphReceiptValue<'_>,
    schema: CrateFieldSchema<'a>,
    schemas: &mut CrateSchemas<'a>,
) -> Written {
    let key_fits = schema
        .fields
        .keys()
        .try_fold(0usize, |bytes, name| {
            bytes
                .checked_add(name.len())
                .filter(|&bytes| bytes <= MAX_MEMO_SCHEMA_NAME_BYTES)
        })
        .is_some();
    if key_fits && let Some(id) = schemas.get_index_of(&schema) {
        return value.u32(id as u32);
    }
    let admit = key_fits && schemas.len() < MAX_CRATE_SCHEMAS;
    let written = value.record(if admit { 1 } else { 2 }, |row| {
        if admit {
            row.field(1, |value| value.u32(schemas.len() as u32))?;
        }
        row.field(2, |value| value.u64(schema.remaining))?;
        row.field(3, |value| {
            value.sequence(schema.fields.len(), |items| {
                for name in schema.fields.keys() {
                    items.item(|value| value.text(name))?;
                }
                Ok(())
            })
        })
    })?;
    if admit {
        schemas.insert(schema, ());
    }
    Ok(written)
}

fn write_crate_collection(
    value: GraphReceiptValue<'_>,
    name: &str,
    field: &AnalysisValue,
    configurations: &mut ReceiptConfigurations,
    collections: &mut CrateCollections,
) -> Written {
    let key = match field.original_origin() {
        Some(original) => CrateCollection::Original(original.identity()),
        None => CrateCollection::Native(
            field
                .container_identity()
                .ok_or(GraphReceiptError::Unsupported("CrateInfo collection type"))?,
        ),
    };
    let codec = match (name, field.kind()) {
        ("cfgs", AnalysisValueKind::List(_)) => 1,
        ("rustc_env_files", AnalysisValueKind::List(_)) => 2,
        ("rustc_env", AnalysisValueKind::Dictionary(_)) => 4,
        _ => return Err(GraphReceiptError::Unsupported("CrateInfo collection type")),
    };
    let previous = collections.get_index_of(&key);
    let id = previous.unwrap_or_else(|| collections.len());
    if id == MAX_CRATE_COLLECTIONS {
        return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
    }
    if previous
        .and_then(|index| collections.get_index(index))
        .is_some_and(|(_, admitted)| admitted & codec != 0)
    {
        return value.u32(id as u32);
    }
    let written = value.record(1, |row| {
        row.field(1, |value| value.u32(id as u32))?;
        row.field(2, |value| value.boolean(matches!(key, CrateCollection::Original(_))))?;
        row.field(3, |value| match (name, field.kind()) {
            ("cfgs" | "rustc_env_files", AnalysisValueKind::List(values)) => {
                value.sequence(values.len(), |items| {
                    for member in values {
                        items.item(|value| match (name, member.kind()) {
                            ("cfgs", AnalysisValueKind::String(text)) => value.text(text),
                            ("rustc_env_files", AnalysisValueKind::Artifact(file)) => {
                                write_crate_file(value, file, configurations)
                            }
                            _ => Err(GraphReceiptError::Unsupported(
                                "CrateInfo list element type",
                            )),
                        })?;
                    }
                    Ok(())
                })
            }
            ("rustc_env", AnalysisValueKind::Dictionary(entries)) => {
                value.sequence(entries.len(), |items| {
                    for (key, bound) in entries {
                        let (AnalysisValueKind::String(key), AnalysisValueKind::String(bound)) =
                            (key.kind(), bound.kind())
                        else {
                            return Err(GraphReceiptError::Unsupported("CrateInfo env entry type"));
                        };
                        let lengths = packed_crate_text_lengths([Some(key), Some(bound)])?;
                        items.item(|value| {
                            value.bytes_parts([
                                lengths.as_flattened(),
                                key.as_bytes(),
                                bound.as_bytes(),
                            ])
                        })?;
                    }
                    Ok(())
                })
            }
            _ => Err(GraphReceiptError::Unsupported("CrateInfo collection type")),
        })
    })?;
    if let Some(admitted) = collections.get_mut(&key) {
        *admitted |= codec;
    } else {
        collections.insert(key, codec);
    }
    Ok(written)
}

const REQUIRED_CRATE_FIELDS: [&str; 7] =
    ["owner", "name", "type", "edition", "root", "output", "data"];

// Remaining fields in the pinned rules_rust 0.73.0 declaration. In particular,
// the constructors use depset(ctx.attr.compile_data) for compile_data_targets,
// so that field can hold configured Targets despite the schema's Label wording.
const PENDING_CRATE_FIELDS: [&str; 5] = [
    "aliases",
    "compile_data_targets",
    "deps",
    "extra_named_deps",
    "proc_macro_deps",
];

#[derive(Debug, Default)]
struct CrateFieldShapes {
    absent: u32,
    native_empty_dict: u32,
    original_empty_dict: u32,
    nonempty_dict: u32,
    native_empty_depset: u32,
    original_empty_depset: u32,
    target_depset: u32,
    label_depset: u32,
    struct_projection_depset: u32,
    other: u32,
    original_roots: u32,
}

#[derive(Debug, Default)]
struct CrateInfoShapes {
    original_carriers: u32,
    native_carriers: u32,
    fields: [CrateFieldShapes; PENDING_CRATE_FIELDS.len()],
    build_info: build_info_shapes::BuildInfoShapes,
}

impl CrateInfoShapes {
    fn seal(
        self,
        section: CqueryReceiptSection,
        completed: &mut Option<Self>,
    ) -> ReceiptResult<GraphReceiptDigest> {
        let digest = section.finish()?;
        debug_assert_eq!(
            digest.rows,
            (self.original_carriers + self.native_carriers) as usize
        );
        *completed = Some(self);
        Ok(digest)
    }

    // The caller has already emitted one counted CrateInfo row. This census
    // records five root shapes and a bounded sample of immediate BuildInfo
    // dependency slots. Diagnostic samples never affect receipt coverage.
    fn record(&mut self, provider: &ProviderOccurrence) {
        if provider.original_origin().is_some() {
            self.original_carriers += 1;
        } else {
            self.native_carriers += 1;
        }
        for (name, counts) in PENDING_CRATE_FIELDS.into_iter().zip(&mut self.fields) {
            let Some(field) = provider.field(name) else {
                counts.absent += 1;
                continue;
            };
            if name == "deps" {
                self.build_info.record(field);
            }
            let original = field.original_origin().is_some();
            counts.original_roots += u32::from(original);
            match field.kind() {
                AnalysisValueKind::Dictionary(entries) if entries.is_empty() => {
                    if original {
                        counts.original_empty_dict += 1;
                    } else {
                        counts.native_empty_dict += 1;
                    }
                }
                AnalysisValueKind::Dictionary(_) => counts.nonempty_dict += 1,
                AnalysisValueKind::Depset(root) if root.is_empty() => {
                    if original {
                        counts.original_empty_depset += 1;
                    } else {
                        counts.native_empty_depset += 1;
                    }
                }
                AnalysisValueKind::Depset(root) => match root.element_type() {
                    AnalysisValueType::ConfiguredTarget => counts.target_depset += 1,
                    AnalysisValueType::Label => counts.label_depset += 1,
                    // The projection type groups provider values and plain structs.
                    AnalysisValueType::Struct => counts.struct_projection_depset += 1,
                    _ => counts.other += 1,
                },
                _ => counts.other += 1,
            }
        }
    }

    fn write_stderr(&self, stderr: &mut String) {
        if self.original_carriers == 0 && self.native_carriers == 0 {
            return;
        }
        write!(
            stderr,
            concat!(
                r#"{{"slug_graph_crate_info_shapes":{{"version":{},"verb":"cquery","#,
                r#""original_carriers":{},"native_carriers":{},"fields":{{"#,
            ),
            GRAPH_RECEIPT_VERSION,
            self.original_carriers,
            self.native_carriers,
        )
        .unwrap();
        for (index, (name, counts)) in PENDING_CRATE_FIELDS.into_iter().zip(&self.fields).enumerate() {
            if index != 0 {
                stderr.push(',');
            }
            write!(
                stderr,
                concat!(
                    r#""{}":{{"absent":{},"native_empty_dict":{},"original_empty_dict":{},"#,
                    r#""nonempty_dict":{},"native_empty_depset":{},"original_empty_depset":{},"#,
                    r#""target_depset":{},"label_depset":{},"struct_projection_depset":{},"#,
                    r#""other":{},"original_roots":{}}}"#,
                ),
                name,
                counts.absent,
                counts.native_empty_dict,
                counts.original_empty_dict,
                counts.nonempty_dict,
                counts.native_empty_depset,
                counts.original_empty_depset,
                counts.target_depset,
                counts.label_depset,
                counts.struct_projection_depset,
                counts.other,
                counts.original_roots,
            )
            .unwrap();
        }
        stderr.push_str("},");
        self.build_info.write_json(stderr);
        stderr.push_str("}}\n");
    }
}

#[derive(Clone, Copy, Default)]
#[repr(transparent)]
struct CrateOverlayLinks(u8);

#[derive(Clone, Copy)]
enum CratePriorField {
    RequiredOriginal,
    SelectedSource,
}

impl CrateOverlayLinks {
    const REQUIRED_SHELL: u8 = 1 << 5;
    const SELECTED_SOURCE: u8 = 1 << 6;

    fn source_written(&mut self) {
        self.0 |= Self::SELECTED_SOURCE;
    }

    fn shell(self) -> bool {
        self.0 & Self::REQUIRED_SHELL != 0
    }

    fn has_evidence(self) -> bool {
        self.0 != 0
    }

    fn field(self, name: &str) -> Option<CratePriorField> {
        let bit = PENDING_CRATE_FIELDS
            .iter()
            .position(|&field| field == name)?;
        if self.0 & (1 << bit) != 0 {
            Some(CratePriorField::RequiredOriginal)
        } else if name == "compile_data_targets" && self.0 & Self::SELECTED_SOURCE != 0 {
            Some(CratePriorField::SelectedSource)
        } else {
            None
        }
    }
}

// One ordered field coordinate and one plus its typed artifact definition ID.
// Zero is reserved for a row that did not write compile_data.
#[derive(Clone, Copy, Default)]
#[repr(transparent)]
struct RequiredCompileDataRoot(u32);

impl RequiredCompileDataRoot {
    const FIELD_SHIFT: u32 = 26;
    const ROOT_MASK: u32 = (1 << Self::FIELD_SHIFT) - 1;

    fn new(field: usize, root: u32) -> Self {
        assert!(field < u64::BITS as usize && root < Self::ROOT_MASK);
        Self(((field as u32) << Self::FIELD_SHIFT) | (root + 1))
    }

    fn coordinate(self) -> Option<(usize, u32)> {
        let root = (self.0 & Self::ROOT_MASK).checked_sub(1)?;
        Some(((self.0 >> Self::FIELD_SHIFT) as usize, root))
    }
}

const _: () = assert!(artifact_depsets::MAX_WORK / 2 + 1 <= RequiredCompileDataRoot::ROOT_MASK as usize);

#[derive(Default)]
struct RequiredCrateProof {
    pending_source_targets: bool,
    links: CrateOverlayLinks,
    compile_data: RequiredCompileDataRoot,
}

// The captured byte belongs to the exact selected coordinate and immutable
// provider of the earlier successful record, never to a raw frozen alias.
struct SelectedCrateLinks<'a> {
    coordinate: (u32, usize),
    provider: &'a ProviderOccurrence,
    links: CrateOverlayLinks,
}

impl SelectedCrateLinks<'_> {
    fn for_row(
        &self,
        coordinate: (u32, usize),
        provider: &ProviderOccurrence,
    ) -> CrateOverlayLinks {
        if self.coordinate == coordinate && std::ptr::eq(self.provider, provider) {
            self.links
        } else {
            CrateOverlayLinks::default()
        }
    }
}

fn reserve_crate_overlay_links(count: usize) -> Option<Vec<CrateOverlayLinks>> {
    let total = crate_receipt_memo_bytes()?
        .checked_add(std::mem::size_of::<Option<Vec<CrateOverlayLinks>>>())?
        .checked_add(count.checked_mul(std::mem::size_of::<CrateOverlayLinks>())?)?;
    if count > TOPOLOGY_NODES || total > MAX_CRATE_MEMO_BYTES {
        return None;
    }
    let mut links = Vec::new();
    links.try_reserve_exact(count).ok()?;
    (links.capacity() == count).then_some(links)
}

fn reserve_compile_data_roots(
    count: usize,
    link_capacity: usize,
) -> Option<Vec<RequiredCompileDataRoot>> {
    if count > TOPOLOGY_NODES || link_capacity > TOPOLOGY_NODES {
        return None;
    }
    let bytes = crate_receipt_memo_bytes()?
        .checked_add(std::mem::size_of::<Option<Vec<CrateOverlayLinks>>>())?
        .checked_add(link_capacity.checked_mul(std::mem::size_of::<CrateOverlayLinks>())?)?
        .checked_add(std::mem::size_of::<Option<Vec<RequiredCompileDataRoot>>>())?
        .checked_add(count.checked_mul(std::mem::size_of::<RequiredCompileDataRoot>())?)?;
    if bytes > MAX_CRATE_MEMO_BYTES {
        return None;
    }
    let mut roots = Vec::new();
    roots.try_reserve_exact(count).ok()?;
    (roots.capacity() == count).then_some(roots)
}

#[derive(PartialEq)]
enum RequiredCrateLeaf<'a> {
    None,
    Boolean(bool),
    Text(&'a str),
    Label(&'a CanonicalLabel),
    File(&'a AnalysisArtifact),
}

fn required_crate_leaf<'a>(name: &str, field: &'a AnalysisValue) -> Option<RequiredCrateLeaf<'a>> {
    use RequiredCrateLeaf as Leaf;

    Some(match (name, field.kind()) {
        ("owner", AnalysisValueKind::Label(label)) => Leaf::Label(label),
        (
            "name" | "type" | "edition" | "root_path" | "wrapped_crate_type",
            AnalysisValueKind::String(text),
        ) => Leaf::Text(text),
        (
            "root" | "output" | "std_dylib" | "metadata" | "rustc_output" | "rustc_rmeta_output",
            AnalysisValueKind::Artifact(file),
        ) => Leaf::File(file),
        (
            "metadata" | "rustc_output" | "rustc_rmeta_output" | "wrapped_crate_type",
            AnalysisValueKind::None,
        ) => Leaf::None,
        ("is_test" | "metadata_supports_pipelining", AnalysisValueKind::Boolean(flag)) => {
            Leaf::Boolean(flag)
        }
        _ => return None,
    })
}

/// The mask uses the emitted retained field order. A set bit denotes a field
/// whose name was recorded but whose payload has not been admitted.
fn write_crate_info_fields<'a>(
    value: GraphReceiptValue<'_>,
    provider: &'a ProviderOccurrence,
    configurations: &mut ReceiptConfigurations,
    artifact_depsets: &mut ArtifactDepsets,
    collections: &mut CrateCollections,
    schemas: &mut CrateSchemas<'a>,
    originals: &mut sealed_crate_fields::SealedCrateFields,
    proof: &mut RequiredCrateProof,
) -> Written {
    let fields = provider.fields();
    if fields.len() > u64::BITS as usize {
        return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
    }
    if REQUIRED_CRATE_FIELDS
        .iter()
        .any(|name| !fields.contains_key(*name))
    {
        return Err(GraphReceiptError::Unsupported(
            "missing admitted CrateInfo field",
        ));
    }
    let mut remaining = 0u64;
    for (slot, name) in fields.keys().enumerate() {
        if !matches!(
            name.as_str(),
            "owner"
                | "name"
                | "type"
                | "edition"
                | "root"
                | "output"
                | "data"
                | "root_path"
                | "wrapped_crate_type"
                | "metadata"
                | "rustc_output"
                | "rustc_rmeta_output"
                | "std_dylib"
                | "is_test"
                | "metadata_supports_pipelining"
                | "compile_data"
                | "srcs"
                | "cfgs"
                | "rustc_env"
                | "rustc_env_files"
        ) {
            remaining |= 1 << slot;
        }
    }
    let exact_originals = originals.capture(provider)?;
    let schema = CrateFieldSchema {
        fields,
        remaining: remaining & !exact_originals.covered(),
    };
    let pending_source_targets = fields
        .get_index_of("compile_data_targets")
        .is_some_and(|slot| schema.remaining & (1 << slot) != 0);
    let mut compile_data = RequiredCompileDataRoot::default();
    let written = value.record(2, |row| {
        row.field(1, |value| write_crate_field_schema(value, schema, schemas))?;
        let covered = fields.len() - remaining.count_ones() as usize;
        row.field(2, |value| {
            value.sequence(covered, |items| {
                for (slot, (name, field)) in fields.iter().enumerate() {
                    if remaining & (1 << slot) != 0 {
                        continue;
                    }
                    items.item(|value| {
                        use RequiredCrateLeaf as Leaf;

                        if let Some(leaf) = required_crate_leaf(name, field) {
                            return match leaf {
                                Leaf::None => value.absent(),
                                Leaf::Boolean(flag) => value.boolean(flag),
                                Leaf::Text(text) => value.text(text),
                                Leaf::Label(label) => write_crate_label(value, label),
                                Leaf::File(file) => write_crate_file(value, file, configurations),
                            };
                        }
                        match (name.as_str(), field.kind()) {
                            ("compile_data", AnalysisValueKind::Depset(data)) => {
                                let (written, root) = artifact_depsets.write_root_with_id(value, data)?;
                                compile_data = RequiredCompileDataRoot::new(slot, root);
                                Ok(written)
                            }
                            ("data" | "srcs", AnalysisValueKind::Depset(data)) => {
                                artifact_depsets.write_root(value, data)
                            }
                            (name @ ("cfgs" | "rustc_env" | "rustc_env_files"), _) => {
                                write_crate_collection(
                                    value,
                                    name,
                                    field,
                                    configurations,
                                    collections,
                                )
                            }
                            _ => Err(GraphReceiptError::Unsupported("CrateInfo field type")),
                        }
                    })?;
                }
                Ok(())
            })
        })?;
        if exact_originals.has_evidence() {
            row.field(3, |value| exact_originals.write(value, configurations))?;
        }
        Ok(())
    })?;
    proof.pending_source_targets = pending_source_targets;
    proof.links = exact_originals.overlay_links(provider);
    proof.compile_data = compile_data;
    Ok(written)
}

#[derive(Debug, Default)]
struct SourceTargetFields {
    terminal: Option<[usize; 4]>,
    terminal_work_transfer: Option<[usize; 2]>,
    terminal_retry: Option<TerminalSourceRetry>,
    pending: usize,
    proved: usize,
    origins: [u16; SourceOriginalGate::COUNT],
    shape: usize,
    selected_file: usize,
    writer_limit: usize,
}

const SOURCE_CENSUS_BYTES: usize = 320;
const SOURCE_CENSUS_WITH_RETRY_BYTES: usize = 448;

#[derive(Clone, Copy, Debug, Default)]
#[repr(u8)]
enum SourceRetryStop {
    #[default]
    Complete,
    Setup,
    ScanWork,
    Writer,
    FrozenWork,
}

#[derive(Debug, Default)]
struct TerminalSourceRetry {
    // Written, shape, selected File, writer limit, then SourceOriginalGate order.
    gates: [u16; 4 + SourceOriginalGate::COUNT],
    stop: SourceRetryStop,
    // Original proof work, wire visits and wire bytes spent after setup.
    spent: [usize; 3],
    // Committed depset ordinals and the packed suffix state.
    depsets: [usize; 2],
    originals: TerminalSourceWork,
}

/// Work in existing bounded calls, including work spent on refused frames.
#[derive(Debug, Default)]
struct TerminalSourceWork {
    members: usize,
    slot: usize,
    ordinal: usize,
    probes: usize,
    committed_hits: usize,
    depset: usize,
}

impl TerminalSourceWork {
    fn write_stderr(&self, output: &mut String) {
        let Self {
            members,
            slot,
            ordinal,
            probes,
            committed_hits,
            depset,
        } = self;
        write!(
            output,
            r#","terminal_original_work":[{members},{slot},{ordinal},{probes},{committed_hits},{depset}]"#,
        )
        .unwrap();
    }
}

impl TerminalSourceRetry {
    fn observe(&mut self, outcome: &sealed_crate_fields::SourceFieldAdmission) {
        use sealed_crate_fields::SourceFieldAdmission;
        let gate = match *outcome {
            SourceFieldAdmission::Written => 0,
            SourceFieldAdmission::ShapeUnproved | SourceFieldAdmission::NativeCandidate => 1,
            SourceFieldAdmission::SelectedFileUnproved => 2,
            SourceFieldAdmission::Limit => 3,
            SourceFieldAdmission::OriginalUnproved(gate) => 4 + gate as usize,
        };
        self.gates[gate] += 1;
    }

    fn write_stderr(&self, output: &mut String) {
        output.push_str(r#","terminal_retry":[["#);
        for (index, count) in self.gates.iter().enumerate() {
            if index != 0 {
                output.push(',');
            }
            write!(output, "{count}").unwrap();
        }
        let [original, visits, bytes] = self.spent;
        let [depsets, state] = self.depsets;
        let stop = self.stop as u8;
        write!(output, "],{stop},{original},{visits},{bytes},{depsets},{state}]").unwrap();
    }
}

/// Retained edges cover each selected configured node's ordered edge records,
/// including implicit edges and endpoints outside the selected result set.
/// CrateInfo has partial field coverage. Effective native OutputGroupInfo
/// receives full coverage when all named roots have exact native artifact DAGs.
/// Exact original shells and admitted fields are supplemental evidence.
/// Whole CrateInfo coverage requires a committed exact joint descriptor.
#[derive(Debug)]
pub(super) struct CqueryGraphReceipt {
    pub(super) configurations: GraphReceiptDigest,
    pub(super) topology: GraphReceiptDigest,
    pub(super) filtered_topology: GraphReceiptDigest,
    pub(super) provider_identities: GraphReceiptDigest,
    pub(super) crate_info_fields: GraphReceiptDigest,
    pub(super) output_group_roots: GraphReceiptDigest,
    pub(super) artifact_depsets: GraphReceiptDigest,
    native_default: native_default::NativeDefaultReceipt,
    pub(super) provider_payloads_unprojected: usize,
    provider_omissions: ProviderOmissions,
    source_target_fields: SourceTargetFields,
}

impl CqueryCommandEvaluation {
    /// Project bounded receipt sections from this accepted configured selection.
    pub fn bootstrap_graph_receipt_stderr(&self) -> Result<String, CqueryCommandError> {
        let mut stderr = String::new();
        self.write_bootstrap_graph_receipt_stderr(&mut stderr)?;
        Ok(stderr)
    }

    /// Render optional qualification evidence for an otherwise accepted graph.
    #[doc(hidden)]
    pub fn bootstrap_graph_sidecar_stderr(&self) -> String {
        let mut stderr =
            cquery_graph_sidecar(|stderr| self.write_bootstrap_graph_receipt_stderr(stderr));
        let no_config = slug_configuration_v2::SlugConfiguration::no_config();
        if self.analyses().any(|node| {
            node.key()
                .configured_target()
                .and_then(|target| target.configuration().slug_configuration())
                == Some(&no_config)
        }) {
            writeln!(
                stderr,
                r#"{{"slug_cquery_no_config":{{"version":{},"configuration":"{}"}}}}"#,
                GRAPH_RECEIPT_VERSION, no_config.projection(),
            )
            .unwrap();
        }
        stderr
    }

    /// Append a completed graph receipt, or a completed shape census on error.
    /// The caller retains the original error and owns terminal rendering.
    #[doc(hidden)]
    pub fn write_bootstrap_graph_receipt_stderr(
        &self,
        stderr: &mut String,
    ) -> Result<(), CqueryCommandError> {
        append_cquery_graph_receipt(stderr, |completed| cquery_receipt(self, completed,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            None,
        ))
    }
}

fn cquery_graph_sidecar(
    project: impl FnOnce(&mut String) -> Result<(), CqueryCommandError>,
) -> String {
    let mut stderr = String::new();
    if let Err(error) = project(&mut stderr) {
        let message = json_escape(&error.to_string());
        let message = if message.len() <= 768 {
            message.as_str()
        } else {
            "configured graph receipt refused"
        };
        writeln!(
            stderr,
            r#"{{"slug_graph_coverage":{{"version":{},"verb":"cquery","configured_graph_receipt_unprojected":1}}}}"#,
            GRAPH_RECEIPT_VERSION,
        )
        .unwrap();
        writeln!(
            stderr,
            r#"{{"slug_graph_receipt_refusal":{{"version":{},"verb":"cquery","message":"{}"}}}}"#,
            GRAPH_RECEIPT_VERSION, message,
        )
        .unwrap();
    }
    stderr
}

fn append_cquery_graph_receipt(
    stderr: &mut String,
    project: impl FnOnce(&mut Option<CrateInfoShapes>) -> ReceiptResult<CqueryGraphReceipt>,
) -> Result<(), CqueryCommandError> {
    let mut completed = None;
    let projected = project(&mut completed)
        .map_err(CqueryCommandError::infrastructure)
        .and_then(CqueryGraphReceipt::receipt_stderr)
        .map(|receipt| stderr.push_str(&receipt));
    if let Some(shapes) = completed {
        shapes.write_stderr(stderr);
    }
    projected
}

impl CqueryGraphReceipt {
    fn receipt_stderr(self) -> Result<String, CqueryCommandError> {
        let mut stderr = String::new();
        for (section, digest) in [
            (CONFIGURATION_SECTION, self.configurations),
            (RETAINED_EDGES_SECTION, self.topology),
            (FILTERED_TOPOLOGY_SECTION, self.filtered_topology),
            (PROVIDER_IDENTITY_SECTION, self.provider_identities),
            (CRATE_INFO_FIELD_SECTION, self.crate_info_fields),
            (OUTPUT_GROUP_ROOT_SECTION, self.output_group_roots),
            (artifact_depsets::SECTION, self.artifact_depsets),
            (native_default::SECTION, self.native_default.digest),
        ] {
            let row = digest
                .terminal_json(GraphReceiptVerb::Cquery, section)
                .map_err(CqueryCommandError::infrastructure)?;
            stderr.push_str(&row);
        }
        writeln!(
            stderr,
            concat!(
                r#"{{"slug_graph_coverage":{{"version":{},"verb":"cquery","provider_payloads_unprojected":{},"#,
                r#""native_default_auxiliary_unprojected":{},"native_default_artifact_provenance_unprojected":{},"#,
                r#""native_default_wrappers_unprojected":{}}}}}"#,
            ),
            GRAPH_RECEIPT_VERSION,
            self.provider_payloads_unprojected,
            self.native_default.auxiliary_unprojected,
            self.native_default.artifact_provenance_unprojected,
            self.native_default.wrappers_unprojected,
        )
        .unwrap();
        self.provider_omissions.write_stderr(&mut stderr);
        self.native_default.write_auxiliary_omissions(&mut stderr);
        let SourceTargetFields {
            terminal,
            terminal_work_transfer,
            terminal_retry,
            pending,
            proved,
            origins,
            shape,
            selected_file,
            writer_limit,
        } = self.source_target_fields;
        if pending != 0 {
            let original = origins.into_iter().map(usize::from).sum::<usize>();
            let not_attempted = pending - proved - original - shape - selected_file - writer_limit;
            let start = stderr.len();
            write!(
                stderr,
                concat!(
                    r#"{{"slug_graph_crate_source_targets":{{"version":{},"verb":"cquery","#,
                    r#""proved":{},"unprojected":{},"first_gates":{{"not_attempted":{},"#,
                    r#""writer_limit":{},"original":{},"shape":{},"selected_file":{}}}"#,
                ),
                GRAPH_RECEIPT_VERSION,
                proved,
                pending - proved,
                not_attempted,
                writer_limit,
                original,
                shape,
                selected_file,
            )
            .unwrap();
            if original != 0 {
                let [a, b, c, d, e, f, g] = origins;
                write!(stderr, r#","origins":[{a},{b},{c},{d},{e},{f},{g}]"#).unwrap();
            }
            if let Some([used, entries, work, bytes]) = terminal {
                write!(stderr, r#","terminal_frontier":[{used},{entries},{work},{bytes}]"#).unwrap();
            }
            if let Some([original, artifact]) = terminal_work_transfer {
                let before_transfer = stderr.len();
                write!(stderr, r#","terminal_work_transfer":[{original},{artifact}]"#).unwrap();
                if stderr.len() - start + "}}\n".len() > SOURCE_CENSUS_BYTES {
                    stderr.truncate(before_transfer);
                }
            }
            if let Some(retry) = terminal_retry {
                retry.write_stderr(&mut stderr);
                let before_work = stderr.len();
                retry.originals.write_stderr(&mut stderr);
                if stderr.len() - start + "}}\n".len() > SOURCE_CENSUS_WITH_RETRY_BYTES {
                    stderr.truncate(before_work);
                }
            }
            stderr.push_str("}}\n");
            debug_assert!(stderr.len() - start <= SOURCE_CENSUS_WITH_RETRY_BYTES);
        }
        Ok(stderr)
    }
}

const FILTERED_TOPOLOGY_CHUNK_WORDS: usize = 256;

// Concatenate (selected node ordinal, edge count, raw edge ordinals...) as
// big-endian u32 words. Tag 5 frames equally sized chunks of that stream,
// aside from the last chunk. A node header or edge list may span chunks.
struct FilteredTopologyWords {
    bytes: [u8; FILTERED_TOPOLOGY_CHUNK_WORDS * 4],
    len: usize,
}

impl FilteredTopologyWords {
    fn new() -> Self {
        Self {
            bytes: [0; FILTERED_TOPOLOGY_CHUNK_WORDS * 4],
            len: 0,
        }
    }

    fn write_node(
        &mut self,
        writer: &mut CqueryReceiptSection,
        node: usize,
        count: usize,
        mut ordinals: impl Iterator<Item = usize>,
    ) -> ReceiptResult<()> {
        self.push(writer, node)?;
        self.push(writer, count)?;
        let length_error = || {
            CqueryReceiptFailure::section(FILTERED_TOPOLOGY_SECTION, GraphReceiptError::SequenceLength)
        };
        for _ in 0..count {
            self.push(writer, ordinals.next().ok_or_else(length_error)?)?;
        }
        if ordinals.next().is_some() {
            return Err(length_error());
        }
        Ok(())
    }

    fn push(&mut self, writer: &mut CqueryReceiptSection, word: usize) -> ReceiptResult<()> {
        let word = u32::try_from(word).map_err(|_| {
            CqueryReceiptFailure::section(
                FILTERED_TOPOLOGY_SECTION,
                GraphReceiptError::Limit(GraphReceiptLimit::Rows),
            )
        })?;
        let end = self.len + 4;
        self.bytes[self.len..end].copy_from_slice(&word.to_be_bytes());
        self.len = end;
        if self.len == self.bytes.len() {
            self.flush(writer)?;
        }
        Ok(())
    }

    fn flush(&mut self, writer: &mut CqueryReceiptSection) -> ReceiptResult<()> {
        if self.len != 0 {
            writer.record(5, |row| row.field(1, |value| value.bytes(&self.bytes[..self.len])))?;
            self.len = 0;
        }
        Ok(())
    }
}

fn write_filtered_topology_anchor(
    writer: &mut CqueryReceiptSection,
    retained: &GraphReceiptDigest,
    selected_configurations: &[Arc<[u8]>],
) -> ReceiptResult<()> {
    writer.record(4, |row| {
        // Bind the exact ordered row/edge coordinate domain. The complete
        // configuration section is independently required by the comparator.
        row.field(1, |value| value.bytes(&retained.sha256))?;
        row.field(2, |value| {
            value.sequence(selected_configurations.len(), |items| {
                for bytes in selected_configurations {
                    items.item(|value| write_configuration_bytes(value, bytes))?;
                }
                Ok(())
            })
        })
    })
}

fn selected_filtered_topology(
    evaluation: &CqueryCommandEvaluation,
    retained: &GraphReceiptDigest,
    selected_configurations: &[Arc<[u8]>],
) -> ReceiptResult<GraphReceiptDigest> {
    // The retained writer paid for every selected node and at least one visit
    // per raw edge, including invisible edges. Two header words per node and
    // one word per visible edge bound this stream and both occurrence scans.
    let chunks = (2 * retained.rows + retained.visits).div_ceil(FILTERED_TOPOLOGY_CHUNK_WORDS);
    let mut writer = CqueryReceiptSection::new(
        FILTERED_TOPOLOGY_SECTION,
        GraphReceiptLimits::new(
            chunks + 1,
            TOPOLOGY_VISITS - retained.visits,
            TOPOLOGY_BYTES - retained.encoded_bytes,
            20,
        ),
    )?;
    let mut words = FilteredTopologyWords::new();
    for (node, analysis) in evaluation.analyses().enumerate() {
        let occurrences = || evaluation.graph_occurrences(analysis);
        words.write_node(
            &mut writer,
            node,
            occurrences().count(),
            occurrences().map(|(ordinal, _, _)| ordinal),
        )?;
    }
    words.flush(&mut writer)?;
    write_filtered_topology_anchor(&mut writer, retained, selected_configurations)?;
    writer.finish()
}

fn write_output_group_roots(
    writer: &mut GraphReceiptWriter,
    artifacts: &mut ArtifactDepsets,
    node: u32,
    ordinal: u32,
    provider: &OutputGroupInfo,
) -> Result<bool, GraphReceiptError> {
    let mut complete = true;
    writer.record(1, |row| {
        row.field(1, |value| value.u32(node))?;
        row.field(2, |value| value.u32(ordinal))?;
        row.field(3, |value| {
            let groups = provider.groups();
            value.sequence(groups.len(), |items| {
                for (name, root) in groups {
                    let admitted = artifacts
                        .admit_native_roots([Some(root)])?
                        .map(|[root]| root.expect("admitted output group root"));
                    complete &= admitted.is_some();
                    items.item(|value| {
                        value.record(1, |group| {
                            group.field(1, |value| value.text(name))?;
                            group.field(2, |value| {
                                if let Some(root) = admitted {
                                    value.present(|value| value.u32(root))
                                } else {
                                    value.absent()
                                }
                            })
                        })
                    })?;
                }
                Ok(())
            })
        })
    })?;
    Ok(complete)
}

// The selected provider identities row owns the node and ordered slot.
fn write_run_environment_payload(
    writer: &mut GraphReceiptWriter,
    node: u32,
    slot: u32,
    info: &RunEnvironmentInfo,
) -> Result<(), GraphReceiptError> {
    writer.record(2, |row| {
        row.field(1, |value| value.u32(node))?;
        row.field(2, |value| value.u32(slot))?;
        row.field(3, |value| {
            let environment = info.environment();
            value.sequence(environment.len(), |entries| {
                for (name, value) in environment.iter() {
                    entries.item(|item| {
                        item.record(1, |entry| {
                            entry.field(1, |item| item.text(name))?;
                            entry.field(2, |item| item.text(value))
                        })
                    })?;
                }
                Ok(())
            })
        })?;
        row.field(4, |value| {
            let inherited = info.inherited_environment();
            value.sequence(inherited.len(), |entries| {
                for name in inherited {
                    entries.item(|value| value.text(name))?;
                }
                Ok(())
            })
        })
    })
}

#[cfg(test)]
pub(super) fn cc_info_receipt_for_test(
    providers: &[(u32, &ProviderOccurrence)],
    config: Option<&ConfiguredTargetKey>,
    budget: (usize, usize),
) -> ([GraphReceiptDigest; 2], Vec<Result<(), &'static str>>) {
    test_joint_payload_receipt(providers, config, budget, true, &[], &[], None)
}

#[cfg(test)]
pub(super) fn cquery_baseline_payload_receipt_for_test(
    providers: &[(u32, &ProviderOccurrence)],
    config: &ConfiguredTargetKey,
    budget: (usize, usize),
) -> ([GraphReceiptDigest; 2], Vec<Result<(), &'static str>>) {
    test_joint_payload_receipt(providers, Some(config), budget, false, &[], &[], None)
}

#[cfg(test)]
pub(super) fn cquery_late_build_infos_for_test(
    providers: &[(u32, &ProviderOccurrence)],
    late: &[(u32, &ProviderOccurrence)],
    config: &ConfiguredTargetKey,
    budget: (usize, usize),
    final_reference: Option<(usize, bool)>,
) -> ([GraphReceiptDigest; 2], Vec<Result<(), &'static str>>) {
    test_joint_payload_receipt(
        providers,
        Some(config),
        budget,
        true,
        late,
        &[],
        final_reference,
    )
}

#[cfg(test)]
pub(super) fn cquery_direct_crates_for_test(
    candidates: &[(u32, &ProviderOccurrence)],
    config: &ConfiguredTargetKey,
    budget: (usize, usize),
) -> ([GraphReceiptDigest; 2], Vec<Result<(), &'static str>>) {
    test_joint_payload_receipt(&[], Some(config), budget, true, &[], candidates, None)
}

#[cfg(test)]
pub(super) fn check_native_filegroup_source_target_for_test(
    evaluation: &CqueryCommandEvaluation,
    subject: &slug_analysis_v2::ConfiguredNodeResult,
    exact: &ProviderOccurrence,
    foreign: &ProviderOccurrence,
) {
    use sealed_crate_fields::SourceFieldAdmission;
    let topology = cquery_receipt(evaluation, &mut None,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        None,
    ).unwrap().topology;
    let mut configurations = ReceiptConfigurations::default();
    let mut artifacts = ArtifactDepsets::new().unwrap();
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Cquery,
        PROVIDER_IDENTITY_SECTION,
        GraphReceiptLimits::new(64, 8_192, 65_536, 20),
    )
    .unwrap();
    for (node, analysis) in evaluation.analyses().enumerate() {
        for (slot, (_, provider)) in analysis.providers().iter().enumerate() {
            if let ProviderValue::OutputGroupInfo(groups) = provider {
                assert!(
                    write_output_group_roots(
                        &mut writer,
                        &mut artifacts,
                        node as u32,
                        slot as u32,
                        groups,
                    )
                    .unwrap()
                );
            } else {
                native_payloads::write_empty_instrumented_files(
                    &mut writer,
                    node as u32,
                    slot,
                    provider,
                    &mut artifacts,
                )
                .unwrap();
            }
        }
    }
    let native = native_default::capture(
        evaluation,
        &mut configurations,
        &mut artifacts,
        8_192,
        65_536,
        &mut ProviderOmissions::default(),
    )
    .unwrap();
    let (artifacts, sources, artifact_work) = artifacts.seal(&mut configurations).unwrap();
    let mut context = sealed_crate_fields::NativeTargetContext {
        evaluation,
        sources: &sources,
        topology_digest: &topology.sha256,
        artifacts_digest: &artifacts.sha256,
        complete_native_default: None,
    };
    let mut fields = sealed_crate_fields::SealedCrateFields::default();
    fields.reserve_selected_rust_shape_work().unwrap();
    fields.prepare_extended_rust_for_test().unwrap();
    assert!(
        fields
            .begin_terminal_source_targets(artifact_work)
            .unwrap()
            .0
    );
    let node = evaluation.selected_node_index(subject.key()).unwrap() as u32;
    let slot = subject
        .providers()
        .iter()
        .position(|(id, _)| id == exact.identity())
        .unwrap() as u32;
    let before = writer.finished_usage().unwrap();
    let mut budget = (1_024, 8_192);
    {
        let mut write =
            |provider: &ProviderOccurrence,
             context: &sealed_crate_fields::NativeTargetContext<'_>| {
                fields
                    .write_native_target_field(
                        &mut writer,
                        &mut budget,
                        (node, slot),
                        provider,
                        subject,
                        context,
                    )
                    .unwrap()
            };
        assert!(matches!(
            write(exact, &context),
            SourceFieldAdmission::ShapeUnproved
        ));
        context.complete_native_default = Some(native.complete_digest().unwrap());
        assert!(matches!(
            write(foreign, &context),
            SourceFieldAdmission::ShapeUnproved
        ));
    }
    assert_eq!(writer.finished_usage().unwrap(), before);
    assert!(matches!(
        fields
            .write_native_target_field(
                &mut writer,
                &mut budget,
                (node, slot),
                exact,
                subject,
                &context,
            )
            .unwrap(),
        SourceFieldAdmission::Written
    ));
    assert!(writer.finished_usage().unwrap().1 > before.1);
}

#[cfg(test)]
fn test_joint_payload_receipt(
    providers: &[(u32, &ProviderOccurrence)],
    config: Option<&ConfiguredTargetKey>,
    mut budget: (usize, usize),
    allow_extended: bool,
    late_build_infos: &[(u32, &ProviderOccurrence)],
    direct_crates: &[(u32, &ProviderOccurrence)],
    final_reference: Option<(usize, bool)>,
) -> ([GraphReceiptDigest; 2], Vec<Result<(), &'static str>>) {
    let mut fields = sealed_crate_fields::SealedCrateFields::default();
    let mut configurations = ReceiptConfigurations::default();
    if let Some(config) = config {
        register_node_configuration(config, &mut configurations).unwrap();
    }
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Cquery,
        PROVIDER_IDENTITY_SECTION,
        GraphReceiptLimits::new(32, 8192, 65536, 12),
    )
    .unwrap();
    if providers.iter().any(|(_, provider)| {
        selected_rust_payload_kind(provider.identity()).is_some() && provider.original_origin().is_some()
    }) {
        fields.reserve_selected_rust_shape_work().unwrap();
        fields.release_selected_rust_shape_work();
        if allow_extended {
            fields.prepare_extended_rust_for_test().unwrap();
        }
    }
    let mut outcomes: Vec<_> = providers.iter().map(|&(node, provider)| {
        if provider.identity() == &rust_crate_info_identity() {
            return fields.write_committed_crate(&mut writer, &mut budget, (node, 2), provider).unwrap();
        }
        if is_build_info(provider.identity()) {
            let outcome = fields
                .write_selected_build_info(&mut writer, node, 2, provider, &mut configurations)
                .unwrap();
            if late_build_infos.iter().any(|&(late, item)| late == node && std::ptr::eq(item, provider)) {
                assert!(matches!(outcome, Err(refusal) if refusal.retry().is_some()));
            }
            return outcome.map_err(|_| "selected_build_info_unadmitted_payload");
        }
        fields.write_selected_link_payload(
            &mut writer, node, 2, provider, &mut configurations, &mut budget,
        ).unwrap()
    }).collect();
    let late_start = outcomes.len();
    let mut final_probe_work = final_reference.map(|(work, prepare_prefix)| {
        if prepare_prefix {
            // A wire-refused tag-11 body rolls back assigned ordinals but
            // keeps authenticated original prefixes for this selected view.
            let before = writer.finished_usage().unwrap();
            for &(node, provider) in late_build_infos {
                let result = fields
                    .write_late_build_info(
                        &mut writer,
                        &mut (5, 32),
                        (node, 2),
                        provider,
                        &mut configurations,
                    )
                    .unwrap();
                assert!(matches!(
                    result,
                    Err("selected_build_info_late_visit_limit"
                        | "selected_build_info_late_byte_limit")
                ));
            }
            assert_eq!(writer.finished_usage().unwrap(), before);
        }
        fields.exhaust_original_work_for_test();
        work
    });
    for &(node, provider) in late_build_infos {
        let outcome = if final_probe_work.is_some() {
            let outcome = fields
                .write_terminal_build_info_work(
                    &mut writer,
                    &mut budget,
                    (node, 2),
                    provider,
                    &mut configurations,
                )
                .unwrap();
            assert_eq!(outcome, Err(BuildInfoRefusal::OriginalWork.reason()));
            outcome
        } else {
            fields
                .write_late_build_info(
                    &mut writer,
                    &mut budget,
                    (node, 2),
                    provider,
                    &mut configurations,
                )
                .unwrap()
        };
        outcomes.push(outcome);
    }
    for &(node, provider) in direct_crates {
        outcomes.push(fields.write_direct_crate(
            &mut writer, &mut budget, (node, 2), provider, &mut configurations,
        ).unwrap());
    }
    for (index, &(node, provider)) in late_build_infos.iter().enumerate() {
        if outcomes[late_start + index].is_err()
            && fields
                .write_terminal_build_info_reference(
                    &mut writer,
                    &mut budget,
                    (node, 2),
                    provider,
                    final_probe_work.as_mut(),
                )
                .unwrap()
        {
            outcomes[late_start + index] = Ok(());
        }
    }
    ([
        writer.finish().unwrap(),
        configurations.finish(GraphReceiptVerb::Cquery).unwrap(),
    ], outcomes)
}

#[allow(clippy::too_many_arguments)]
fn write_pending_build_infos(
    pending: &mut PendingBuildInfos,
    pass: BuildInfoRetry,
    evaluation: &CqueryCommandEvaluation,
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    configurations: &mut ReceiptConfigurations,
    budget: &mut (usize, usize),
    unprojected: &mut usize,
    limit: &mut bool,
) -> ReceiptResult<()> {
    let invalid = || CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, PendingBuildInfos::INVALID);
    *limit |= fields.optional_writer_exhausted();
    let mut analyses = evaluation.analyses();
    let mut next = 0;
    for (&row, refusal) in pending.rows[..pending.len].iter().zip(&mut pending.refusals[..pending.len]) {
        if !PendingBuildInfos::is_standard_retry(row, *refusal, pass) {
            continue;
        }
        let node = usize::from(row & !BUILD_INFO_LATE_TAG);
        let analysis = analyses.nth(node.checked_sub(next).ok_or_else(invalid)?).ok_or_else(invalid)?;
        next = node + 1;
        let (slot, (_, provider)) = analysis.providers().iter()
            .enumerate()
            .find(|(_, (identity, _))| is_build_info(identity))
            .ok_or_else(invalid)?;
        let ProviderValue::Occurrence(provider) = provider else {
            return Err(invalid());
        };
        let result = if *limit {
            Err("selected_build_info_prior_optional_limit")
        } else {
            writer.write(|writer| fields.write_late_build_info(
                writer, budget, (node as u32, slot), provider, configurations,
            ))?
        };
        match result {
            Ok(()) => *unprojected = unprojected.checked_sub(1).ok_or_else(invalid)?,
            Err(reason) => {
                *limit |= matches!(reason,
                    "selected_build_info_late_row_limit"
                        | "selected_build_info_late_visit_limit"
                        | "selected_build_info_late_byte_limit"
                        | CC_INFO_CONFIGURATION_WORK_LIMIT
                );
                *refusal = build_info_refusal_code(reason).ok_or_else(invalid)?;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn finish_pending_build_infos(
    pending: &mut PendingBuildInfos,
    passes: &[TerminalBuildInfoPass],
    evaluation: &CqueryCommandEvaluation,
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    configurations: &mut ReceiptConfigurations,
    budget: &mut (usize, usize),
    omissions: &mut ProviderOmissions,
    unprojected: &mut usize,
) -> ReceiptResult<()> {
    let invalid = || CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, PendingBuildInfos::INVALID);
    for &pass in passes {
        if pass == TerminalBuildInfoPass::EarlyWork
            && pending.refusals[..pending.len].iter().any(|&code| code & BUILD_INFO_EARLY_WORK != 0)
        {
            fields.allow_terminal_original_ordinal_growth()
                .map_err(|cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause))?;
        }
        let mut probe_work = 0;
        if pass == TerminalBuildInfoPass::OriginalWorkReference
            && pending.refusals[..pending.len].contains(&BUILD_INFO_FINAL_REFERENCE)
        {
            // Preserve the provider writer's entire remaining visit window.
            // Only work beyond that window can pay for new body probes.
            let (wire, shape) =
                terminal_dep_info_visit_budget(budget.0, writer.writer.visit_usage());
            budget.0 = wire;
            probe_work = shape;
        }
        let mut analyses = evaluation.analyses();
        let mut next = 0;
        for (&row, refusal) in pending.rows[..pending.len].iter().zip(&mut pending.refusals[..pending.len]) {
            let Some(reason) = pass.reason(*refusal).map_err(|_| invalid())? else { continue };
            let node = usize::from(row & !BUILD_INFO_LATE_TAG);
            let analysis = analyses.nth(node.checked_sub(next).ok_or_else(invalid)?).ok_or_else(invalid)?;
            next = node + 1;
            let (slot, (identity, provider)) = analysis.providers().iter().enumerate()
                .find(|(_, (identity, _))| is_build_info(identity)).ok_or_else(invalid)?;
            let ProviderValue::Occurrence(provider) = provider else { return Err(invalid()) };
            let coordinate = (node as u32, slot);
            let result = if pass == TerminalBuildInfoPass::OriginalWorkReference {
                if let Some(left) = probe_work.checked_sub(1 + analysis.providers().len()) {
                    probe_work = left;
                    if writer.write(|writer| {
                        fields.write_terminal_build_info_reference(
                            writer,
                            budget,
                            coordinate,
                            provider,
                            Some(&mut probe_work),
                        )
                    })? {
                        Ok(())
                    } else {
                        Err(reason)
                    }
                } else {
                    Err(reason)
                }
            } else if pass != TerminalBuildInfoPass::Reference {
                let result = writer.write(|writer| fields.write_terminal_build_info_work(
                    writer, budget, coordinate, provider, configurations,
                ))?;
                if result == Err(BuildInfoRefusal::OriginalWork.reason()) {
                    *refusal = BUILD_INFO_FINAL_REFERENCE;
                    continue;
                }
                result
            } else if writer.write(|writer| fields.write_terminal_build_info_reference(
                writer, budget, coordinate, provider, None,
            ))? {
                Ok(())
            } else if BuildInfoRefusal::is_work_refusal(reason) {
                continue;
            } else {
                Err(reason)
            };
            match result {
                Ok(()) => *unprojected = unprojected.checked_sub(1).ok_or_else(invalid)?,
                Err(reason) if pass == TerminalBuildInfoPass::Reference => {
                    omissions.record(node, slot, identity, reason);
                }
                Err(reason) => omissions.record_build_info_attempt(node, slot, identity, reason, true),
            }
            *refusal = 0;
        }
        budget.0 += probe_work;
    }
    Ok(())
}

fn terminal_dep_info_visit_budget(remaining: usize, (used, limit): (usize, usize)) -> (usize, usize) {
    let wire = remaining.min(limit - used);
    (wire, remaining - wire)
}

#[allow(clippy::too_many_arguments)]
fn finish_terminal_shapes(
    pending: &TerminalShapes,
    family: usize,
    identity: &ProviderIdentity,
    evaluation: &CqueryCommandEvaluation,
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    configurations: &mut ReceiptConfigurations,
    budget: &mut (usize, usize),
    source_writer_exhausted: bool,
    omissions: &mut ProviderOmissions,
    unprojected: &mut usize,
) -> ReceiptResult<()> {
    if !pending.has_family(family) {
        return Ok(());
    }
    let wrap = |error| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, error);
    let mut progress = TerminalShapeProgress::default();
    let [before, capacity] = fields.terminal_shape_definitions();
    let work = with_terminal_provider_budget(writer, fields, budget, source_writer_exhausted, |writer, fields, wire_budget, opened| {
        progress.opened = opened;
        let mut ranks = pending.dense_count(family);
        let [baseline, primary, final_round] = pending.sparse_cohorts();
        let mut baseline = baseline.iter().rev().peekable();
        let mut primary = primary.iter().peekable();
        let mut final_round = final_round.iter().peekable();
        for (node, analysis) in evaluation.analyses().enumerate().rev() {
            let providers = analysis.providers();
            let prior = if ranks.is_some() {
                previous_terminal_rank(&mut ranks, || matches!(
                    providers.get(identity), Some(ProviderValue::Occurrence(_)),
                )).and_then(|rank| pending.dense_refusal(family, rank))
            } else {
                let matches = |&&row: &&u16| usize::from(row & !TerminalShapes::DEFINITION_REFUSAL) == node;
                baseline.next_if(matches)
                    .or_else(|| primary.next_if(matches))
                    .or_else(|| final_round.next_if(matches))
                    .map(|&row| if row & TerminalShapes::DEFINITION_REFUSAL == 0 {
                        SHAPE_WORK_LIMIT
                    } else {
                        DEFINITION_LIMIT
                    })
            };
            let Some(prior) = prior else { continue };
            let (slot, (identity, provider)) = providers.iter().enumerate()
                .find(|(_, (candidate, _))| *candidate == identity)
                .ok_or_else(|| wrap(GraphReceiptError::Unsupported("invalid terminal provider coordinate")))?;
            let ProviderValue::Occurrence(provider) = provider else {
                return Err(wrap(GraphReceiptError::Unsupported("invalid terminal provider original")));
            };
            let result = if opened {
                writer.write(|writer| fields.write_selected_link_payload(
                    writer, node as u32, slot, provider, configurations, wire_budget,
                ))?
            } else {
                Err(prior)
            };
            progress.candidates += 1;
            progress.attempted += u16::from(opened);
            progress.written += u16::from(result.is_ok());
            if family == 0 && opened && let Err(reason) = result {
                omissions.record_terminal_dep_info_other(reason);
            }
            omissions.record_terminal_outcome((node, slot), identity, result, unprojected);
        }
        if ranks.is_some_and(|remaining| remaining != 0) || baseline.next().is_some()
            || primary.next().is_some() || final_round.next().is_some()
        {
            return Err(wrap(GraphReceiptError::Unsupported("unresolved terminal provider coordinate")));
        }
        Ok(())
    })?;
    let [after, _] = fields.terminal_shape_definitions();
    progress.work = work;
    progress.definitions = [before, after, capacity];
    omissions.terminal_shapes[family] = Some(progress);
    Ok(())
}

fn with_terminal_provider_budget(
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    budget: &mut (usize, usize),
    source_writer_exhausted: bool,
    run: impl FnOnce(
        &mut CqueryReceiptSection,
        &mut sealed_crate_fields::SealedCrateFields,
        &mut (usize, usize),
        bool,
    ) -> ReceiptResult<()>,
) -> ReceiptResult<[u32; 2]> {
    let wrap = |error| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, error);
    let (_, bytes) = writer.writer.finished_usage().map_err(wrap)?;
    // Reserve every visit the provider wire section could still emit.
    // The transactional writer and the shape walk use disjoint residuals.
    let (wire, mut shape) = terminal_dep_info_visit_budget(budget.0, writer.writer.visit_usage());
    let (rows, row_limit) = writer.writer.row_usage();
    if source_writer_exhausted || budget.1 == 0 || wire == 0 || rows == row_limit
        || bytes == writer.writer.encoded_byte_usage().1
    {
        shape = 0;
    }
    let mut wire_budget = (wire, budget.1);
    let (result, shape_used) = fields.with_terminal_shape_work(shape, |fields, opened| {
        run(writer, fields, &mut wire_budget, opened)
    }).map_err(wrap)?;
    budget.0 -= shape_used + wire - wire_budget.0;
    budget.1 = wire_budget.1;
    result?;
    Ok([shape as u32, shape_used as u32])
}

#[allow(clippy::too_many_arguments)]
fn finish_terminal_crates(
    pending: &mut PendingProofs,
    shape_refusals: &PendingProofs,
    required_body_digest: &[u8; 32],
    required_links: &[CrateOverlayLinks],
    identity: &ProviderIdentity,
    evaluation: &CqueryCommandEvaluation,
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    configurations: &mut ReceiptConfigurations,
    budget: &mut (usize, usize),
    source_writer_exhausted: bool,
    omissions: &mut ProviderOmissions,
    unprojected: &mut usize,
) -> ReceiptResult<()> {
    if pending.iter().all(|&word| word == 0) {
        return Ok(());
    }
    with_terminal_provider_budget(
        writer,
        fields,
        budget,
        source_writer_exhausted,
        |writer, fields, wire_budget, opened| {
            // Preserve both established turns before using inherited proof links.
            // The same bitmap retains only eligible definition refusals.
            for (overlay, inherited) in [(false, false), (true, false), (true, true)] {
                if (overlay && !opened) || pending.iter().all(|&word| word == 0) {
                    break;
                }
                for (node, analysis) in evaluation.analyses().enumerate().rev() {
                    if !is_pending(pending, node) {
                        continue;
                    }
                    let Some((slot, (_, ProviderValue::Occurrence(provider)))) = analysis
                        .providers()
                        .iter()
                        .enumerate()
                        .find(|(_, (candidate, _))| *candidate == identity)
                    else {
                        return Err(CqueryReceiptFailure::section(
                            PROVIDER_IDENTITY_SECTION,
                            GraphReceiptError::Unsupported("invalid terminal CrateInfo coordinate"),
                        ));
                    };
                    let coordinate = (node as u32, slot);
                    let links = overlay
                        .then(|| required_links.get(node).copied())
                        .flatten()
                        .filter(|links| links.has_evidence());
                    let result = if overlay {
                        let selected_links = inherited.then(|| SelectedCrateLinks {
                            coordinate,
                            provider,
                            links: links.expect("pending inherited CrateInfo witness"),
                        });
                        writer.write(|writer| {
                            fields.write_required_crate_overlay(
                                writer,
                                wire_budget,
                                coordinate,
                                provider,
                                required_body_digest,
                                selected_links.as_ref(),
                            )
                        })?
                    } else if opened {
                        writer.write(|writer| {
                            fields.write_direct_crate(
                                writer,
                                wire_budget,
                                (node as u32, slot),
                                provider,
                                configurations,
                            )
                        })?
                    } else if is_pending(shape_refusals, node) {
                        Err(SHAPE_WORK_LIMIT)
                    } else {
                        Err(DEFINITION_LIMIT)
                    };
                    if opened
                        && result == Err(DEFINITION_LIMIT)
                        && (!overlay || (!inherited && links.is_some()))
                    {
                        continue;
                    }
                    // Keep only final definition refusals eligible for the paired field supplement.
                    if (opened && !inherited)
                        || !matches!(result, Err(DEFINITION_LIMIT | SHAPE_WORK_LIMIT))
                    {
                        clear_pending(pending, node);
                    }
                    omissions.record_terminal_outcome((node, slot), identity, result, unprojected);
                }
            }
            Ok(())
        },
    )
    .map(drop)
}

#[derive(Default)]
struct NativeTargetRetries {
    rows: Vec<u16>,
    refused: bool,
}

impl NativeTargetRetries {
    fn push(&mut self, node: usize) {
        let limit = sealed_crate_fields::NATIVE_TARGET_RETRY_ROWS;
        if self.refused || self.rows.len() == limit {
            return;
        }
        if self.rows.capacity() == 0 {
            self.refused =
                self.rows.try_reserve_exact(limit).is_err() || self.rows.capacity() != limit;
            if self.refused {
                self.rows = Vec::new();
                return;
            }
        }
        self.rows
            .push(u16::try_from(node).expect("admitted configured row"));
    }
}

// The earlier required CrateInfo turn already visited each pending node and
// exact provider slot. A compact ordered queue reuses the old bitmap's
// allocation and avoids a second provider-prefix walk per Source retry.
const SOURCE_RETRY_BYTES: usize = std::mem::size_of::<PendingProofs>();
const SOURCE_RETRY_COORDINATES: usize = SOURCE_RETRY_BYTES / std::mem::size_of::<[u16; 2]>();
const _: () = assert!(TOPOLOGY_NODES <= u16::MAX as usize + 1);

enum SourceRetries {
    Coordinates(Vec<[u16; 2]>),
    Bitmap(Vec<u64>),
}

impl SourceRetries {
    fn new(pending: usize, coordinates: bool) -> Option<Self> {
        if coordinates && pending <= SOURCE_RETRY_COORDINATES {
            let mut entries = Vec::new();
            if entries.try_reserve_exact(pending).is_err() || entries.capacity() != pending {
                return None;
            }
            return Some(Self::Coordinates(entries));
        }
        let count = TOPOLOGY_NODES.div_ceil(u64::BITS as usize);
        let mut bits = Vec::new();
        if bits.try_reserve_exact(count).is_err() || bits.capacity() != count {
            return None;
        }
        bits.resize(count, 0);
        Some(Self::Bitmap(bits))
    }

    fn push(&mut self, node: usize, slot: usize) -> Result<(), GraphReceiptError> {
        const INVALID: GraphReceiptError =
            GraphReceiptError::Unsupported("Source retry coordinate");
        if node >= TOPOLOGY_NODES {
            return Err(INVALID);
        }
        match self {
            Self::Coordinates(entries) => {
                let node = u16::try_from(node).map_err(|_| INVALID)?;
                let slot = u16::try_from(slot).map_err(|_| INVALID)?;
                if entries.len() == entries.capacity()
                    || entries.last().is_some_and(|row| row[0] >= node) {
                    return Err(INVALID);
                }
                entries.push([node, slot]);
            }
            Self::Bitmap(bits) => bits[node / 64] |= 1 << (node % 64),
        }
        Ok(())
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fn census(&self) -> [usize; 3] {
        match self {
            Self::Coordinates(entries) => [1, entries.len(), entries.capacity() * std::mem::size_of::<[u16; 2]>()],
            Self::Bitmap(bits) => [2, bits.iter().map(|word| word.count_ones() as usize).sum(), bits.capacity() * std::mem::size_of::<u64>()],
        }
    }
}

// The accepted evaluation and its provider collection remain immutably
// borrowed from the initial Source turn. A direct ordinal reads the exact
// original row, verifies its required identity, and never matches by body.
fn terminal_source_provider_at<'a>(
    providers: &'a ProviderCollection,
    identity: &ProviderIdentity,
    slot: usize,
    charge: impl FnOnce() -> bool,
) -> Result<Option<(usize, &'a ProviderValue)>, ()> {
    if !charge() {
        return Err(());
    }
    Ok(providers.get_index(slot).and_then(|(candidate, provider)|
        (candidate == identity).then_some((slot, provider))))
}

// The provider collection is ordered and immutable. The receipt needs the
// original slot as well as exact identity. Pay for each row before reading it;
// the suffix after the first exact match is outside this proof.
fn terminal_source_provider<'a>(
    providers: &'a ProviderCollection,
    identity: &ProviderIdentity,
    mut charge: impl FnMut() -> bool,
) -> Result<Option<(usize, &'a ProviderValue)>, ()> {
    let mut rows = providers.iter();
    for slot in 0..providers.len() {
        if !charge() {
            return Err(());
        }
        let (candidate, provider) = rows.next().expect("provider collection length");
        if candidate == identity {
            return Ok(Some((slot, provider)));
        }
    }
    Ok(None)
}

#[test]
fn terminal_source_provider_pays_only_through_the_exact_ordered_match() {
    let identity = |source| ProviderIdentity::user(ProviderId::new(source, "CrateInfo").unwrap());
    let required = identity("@@rules_rust//rust:providers.bzl");
    let absent = identity("@@other//rust:providers.bzl");
    let providers = ProviderCollection::from_values(
        [
            absent.clone(),
            ProviderIdentity::builtin("DefaultInfo"),
            required.clone(),
            ProviderIdentity::builtin("OutputGroupInfo"),
            ProviderIdentity::builtin("SuffixProvider"),
        ]
        .into_iter()
        .map(|identity| {
            ProviderValue::Occurrence(ProviderOccurrence::new(
                identity,
                std::iter::empty::<(&str, AnalysisValue)>(),
            ))
        })
        .collect(),
        false,
    )
    .unwrap();
    let probe = |identity: &ProviderIdentity, mut remaining: usize| {
        let found = terminal_source_provider(&providers, identity, || {
            let Some(next) = remaining.checked_sub(1) else {
                return false;
            };
            remaining = next;
            true
        });
        (found, remaining)
    };
    assert!(matches!(probe(&required, 2), (Err(()), 0)));
    let (Ok(Some((2, ProviderValue::Occurrence(found)))), 0) = probe(&required, 3) else {
        panic!("only the exact provider and its original slot should be selected");
    };
    assert_eq!(found.identity(), &required);
    let unlisted = identity("@@unlisted//rust:providers.bzl");
    assert!(matches!(probe(&unlisted, 4), (Err(()), 0)));
    assert!(matches!(probe(&unlisted, 5), (Ok(None), 0)));
    let (_, legacy) = terminal_source_provider(&providers, &required, || true).unwrap().unwrap();
    let mut charged = 0;
    let (slot, direct) = terminal_source_provider_at(&providers, &required, 2, || {
        charged += 1;
        true
    }).unwrap().unwrap();
    assert_eq!((slot, charged), (2, 1));
    assert!(std::ptr::eq(legacy, direct));
    assert!(matches!(terminal_source_provider_at(&providers, &required, 2, || false), Err(())));
    assert!(matches!(terminal_source_provider_at(&providers, &required, 1, || true), Ok(None)));
    assert!(matches!(terminal_source_provider_at(&providers, &absent, 2, || true), Ok(None)));
    let mut compact = SourceRetries::new(SOURCE_RETRY_COORDINATES, true).unwrap();
    let mut bitmap = SourceRetries::new(SOURCE_RETRY_COORDINATES, false).unwrap();
    let roster = [(2, 7), (63, 3), (64, 2), (TOPOLOGY_NODES - 1, 1)];
    let owners = roster.map(|(_, slot)| {
        let mut identities = (0..slot)
            .map(|index| ProviderIdentity::builtin(format!("padding_{index}")))
            .collect::<Vec<_>>();
        identities.push(required.clone());
        ProviderCollection::from_values(identities.into_iter().map(|identity|
            ProviderValue::Occurrence(ProviderOccurrence::new(identity,
                std::iter::empty::<(&str, AnalysisValue)>()))).collect(), false).unwrap()
    });
    for ((node, expected_slot), owner) in roster.iter().copied().zip(&owners) {
        let (slot, _) = terminal_source_provider(owner, &required, || true).unwrap().unwrap();
        assert_eq!(slot, expected_slot);
        compact.push(node, slot).unwrap();
        bitmap.push(node, slot).unwrap();
    }
    let SourceRetries::Coordinates(entries) = &compact else { panic!("compact queue not selected") };
    let SourceRetries::Bitmap(bits) = &bitmap else { panic!("bitmap not selected") };
    assert_eq!(entries.iter().map(|row| usize::from(row[0])).collect::<Vec<_>>(),
        (0..TOPOLOGY_NODES).filter(|&node| bits[node/64] & (1 << (node%64)) != 0).collect::<Vec<_>>());
    let mut legacy_writer = GraphReceiptWriter::new(GraphReceiptVerb::Cquery,
        "source_retry_coordinates", GraphReceiptLimits::new(roster.len(), 128, 4096, 16)).unwrap();
    let mut compact_writer = GraphReceiptWriter::new(GraphReceiptVerb::Cquery,
        "source_retry_coordinates", GraphReceiptLimits::new(roster.len(), 128, 4096, 16)).unwrap();
    let mut legacy_visits = 0;
    let mut compact_visits = 0;
    let mut rows = (0..TOPOLOGY_NODES)
        .filter(|&node| bits[node/64] & (1 << (node%64)) != 0);
    for ([node, slot], owner) in entries.iter().copied().zip(&owners) {
        let node = usize::from(node);
        assert_eq!(rows.next(), Some(node));
        let (prior_slot, prior) = terminal_source_provider(owner, &required, || {
            legacy_visits += 1;
            true
        }).unwrap().unwrap();
        let (direct_slot, direct) = terminal_source_provider_at(owner, &required, usize::from(slot), || {
            compact_visits += 1;
            true
        }).unwrap().unwrap();
        assert_eq!(prior_slot, direct_slot);
        assert!(std::ptr::eq(prior, direct));
        for (writer, slot, provider) in [(&mut legacy_writer, prior_slot, prior),
                (&mut compact_writer, direct_slot, direct)] {
            let ProviderValue::Occurrence(provider) = provider else { panic!("exact occurrence") };
            writer.record(16, |row| {
                row.field(1, |value| value.u32(node as u32))?;
                row.field(2, |value| value.u32(slot as u32))?;
                row.field(3, |value| write_provider_identity(value, provider.identity()))
            }).unwrap();
        }
        assert_eq!(legacy_writer.current_digest().unwrap(), compact_writer.current_digest().unwrap());
    }
    assert_eq!(rows.next(), None);
    assert_eq!(compact_visits, roster.len());
    assert_eq!(legacy_visits, roster.iter().map(|(_, slot)| slot + 1).sum::<usize>());
    assert!(compact_visits < legacy_visits);
    assert_eq!(legacy_writer.finish().unwrap(), compact_writer.finish().unwrap());
    assert_eq!(entries.capacity() * std::mem::size_of::<[u16; 2]>(), SOURCE_RETRY_BYTES);
    assert!(matches!(SourceRetries::new(SOURCE_RETRY_COORDINATES+1, true), Some(SourceRetries::Bitmap(_))));
    assert!(compact.push(TOPOLOGY_NODES-1, 1).is_err());
    assert!(compact.push(TOPOLOGY_NODES, 1).is_err());
}

#[allow(clippy::too_many_arguments)]
fn finish_terminal_source_targets(
    pending: Option<&SourceRetries>,
    native_pending: &[u16],
    artifact_work: artifact_depsets::SealedArtifactWork,
    context: &sealed_crate_fields::NativeTargetContext<'_>,
    identity: &ProviderIdentity,
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    budget: &mut (usize, usize),
    coverage: &mut SourceTargetFields,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    mut audit: Option<&mut SourceRetryAudit>,
) -> ReceiptResult<()> {
    let failure = |cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause);
    let evaluation = context.evaluation;
    let (ready, transfer) = fields
        .begin_terminal_source_targets(artifact_work)
        .map_err(failure)?;
    let frontier = fields.terminal_source_frontier();
    let wire = *budget;
    coverage.terminal = Some(frontier);
    coverage.terminal_work_transfer = Some(transfer);
    let mut retry = TerminalSourceRetry::default();
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(audit) = audit.as_deref_mut() {
        audit.queue = pending.map(SourceRetries::census);
        audit.before = writer.writer.current_digest().ok();
        audit.observe(
            coverage.proved,
            &writer.writer,
            fields.terminal_source_frontier()[2],
        );
    }
    let pending = if ready {
        pending
    } else {
        retry.stop = SourceRetryStop::Setup;
        None
    };
    let mut visit = |fields: &mut sealed_crate_fields::SealedCrateFields, node: usize, slot: Option<usize>|
        -> ReceiptResult<Option<SourceRetryStop>> {
        if !fields.charge_terminal_source_work(1) {
            return Ok(Some(SourceRetryStop::ScanWork));
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(audit) = audit.as_deref_mut() {
            audit.visited[0] += 1;
        }
        let analysis = evaluation.analysis_at(node).ok_or_else(|| {
            failure(GraphReceiptError::Unsupported("invalid terminal source target coordinate"))
        })?;
        let mut charge = || {
            let paid = fields.charge_terminal_source_work(1);
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if paid && let Some(audit) = audit.as_deref_mut() {
                audit.visited[1] += 1;
            }
            paid
        };
        let selected = if let Some(slot) = slot {
            terminal_source_provider_at(analysis.providers(), identity, slot, &mut charge)
        } else {
            terminal_source_provider(analysis.providers(), identity, &mut charge)
        };
        let Ok(selected) = selected else { return Ok(Some(SourceRetryStop::ScanWork)); };
        let Some((slot, ProviderValue::Occurrence(provider))) = selected else {
            return Err(failure(GraphReceiptError::Unsupported("missing terminal source target provider")));
        };
        let outcome = writer.write(|writer| {
            fields.write_selected_source_field(
                writer,
                budget,
                (node as u32, slot as u32),
                provider,
                context.sources,
                context.artifacts_digest,
                Some(&mut retry.originals),
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                audit.as_ref().is_some_and(|audit| audit.suffix_first),
            )
        })?;
        retry.observe(&outcome);
        let stop = match outcome {
            sealed_crate_fields::SourceFieldAdmission::Written => {
                coverage.proved += 1;
                coverage.origins[SourceOriginalGate::FrozenEntries as usize] -= 1;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(audit) = audit.as_deref_mut() {
                    audit.observe(
                        coverage.proved,
                        &writer.writer,
                        fields.terminal_source_frontier()[2],
                    );
                }
                None
            }
            sealed_crate_fields::SourceFieldAdmission::Limit => Some(SourceRetryStop::Writer),
            sealed_crate_fields::SourceFieldAdmission::OriginalUnproved(SourceOriginalGate::FrozenWork)
                => Some(SourceRetryStop::FrozenWork),
            _ => None,
        };
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if stop.is_some()
            && let Some(audit) = audit.as_deref_mut()
        {
            audit.stopped = Some([node, slot]);
        }
        Ok(stop)
    };
    let stop = (|| -> ReceiptResult<Option<SourceRetryStop>> {
        match pending {
            Some(SourceRetries::Coordinates(entries)) => {
                for &[node, slot] in entries {
                    if let Some(stop) = visit(fields, usize::from(node), Some(usize::from(slot)))? {
                        return Ok(Some(stop));
                    }
                }
            }
            Some(SourceRetries::Bitmap(bits)) => {
                for (block, mut bits) in bits.iter().copied().enumerate() {
                    if !fields.charge_terminal_source_work(1) {
                        return Ok(Some(SourceRetryStop::ScanWork));
                    }
                    while bits != 0 {
                        let node = block * 64 + bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        if let Some(stop) = visit(fields, node, None)? {
                            return Ok(Some(stop));
                        }
                    }
                }
            }
            None => {}
        }
        Ok(None)
    })()?;
    drop(visit);
    if let Some(stop) = stop {
        retry.stop = stop;
    }
    retry.spent = [
        frontier[2] - fields.terminal_source_frontier()[2],
        wire.0 - budget.0,
        wire.1 - budget.1,
    ];
    retry.depsets = fields.terminal_source_depset_frontier();
    let attempt_native = matches!(retry.stop, SourceRetryStop::Complete);
    coverage.terminal_retry = Some(retry);
    if attempt_native {
        // The legacy retry statistics finish before this separate cohort.
        // Each candidate's recorded first refusal is exactly ShapeUnproved.
        for &node in native_pending {
            if !fields.charge_terminal_source_work(1) {
                break;
            }
            let analysis = evaluation.analysis_at(node as usize).ok_or_else(|| {
                failure(GraphReceiptError::Unsupported(
                    "invalid native target coordinate",
                ))
            })?;
            let Ok(selected) = terminal_source_provider(analysis.providers(), identity, || {
                fields.charge_terminal_source_work(1)
            }) else {
                break;
            };
            let Some((slot, ProviderValue::Occurrence(provider))) = selected else {
                return Err(failure(GraphReceiptError::Unsupported(
                    "missing native target carrier",
                )));
            };
            use sealed_crate_fields::SourceFieldAdmission::*;
            match writer.write(|writer| {
                fields.write_native_target_field(
                    writer,
                    budget,
                    (node as u32, slot as u32),
                    provider,
                    analysis,
                    context,
                )
            })? {
                Written => {
                    coverage.proved += 1;
                    coverage.shape -= 1;
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if let Some(audit) = audit.as_deref_mut() {
                        audit.observe(
                            coverage.proved,
                            &writer.writer,
                            fields.terminal_source_frontier()[2],
                        );
                    }
                }
                Limit | OriginalUnproved(SourceOriginalGate::FrozenWork) => break,
                _ => {}
            }
        }
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(audit) = audit.as_deref_mut() {
        audit.after = writer.writer.current_digest().ok();
    }
    Ok(())
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
struct SourceRetryAudit {
    legacy: bool,
    suffix_first: bool,
    requested: Option<usize>,
    before: Option<GraphReceiptDigest>,
    prefix: Option<GraphReceiptDigest>,
    after: Option<GraphReceiptDigest>,
    queue: Option<[usize; 3]>,
    visited: [usize; 2],
    stopped: Option<[usize; 2]>,
    last_work: usize,
    prefix_work: Option<usize>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl SourceRetryAudit {
    fn observe(&mut self, proved: usize, writer: &GraphReceiptWriter, remaining: usize) {
        self.last_work = remaining;
        if self.requested == Some(proved) && self.prefix.is_none() {
            self.prefix_work = Some(remaining);
            self.prefix = writer.current_digest().ok();
        }
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
type PairPreparationCensus = ([usize; 6], Option<([Option<usize>; 2], usize, [usize; 2])>);

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct PairPreparationAudit {
    legacy: bool,
    unbatched: bool,
    source: SourceRetryAudit,
    preparation: Option<PairPreparationCensus>,
    // First uncommitted coordinate, phase, pair visit budget before and
    // after the attempt, then writer visit and byte headroom on entry.
    settlement_stop: Option<([u32; 4], &'static str, [usize; 4])>,
    primary: Option<GraphReceiptDigest>,
    rows: [Option<([u32; 4], GraphReceiptDigest)>; 32],
    visits: [usize; 32],
    len: usize,
    capture_refused: bool,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl PairPreparationAudit {
    fn new(legacy: bool) -> Self {
        Self {
            legacy,
            unbatched: legacy,
            source: SourceRetryAudit::default(),
            preparation: None,
            settlement_stop: None,
            primary: None,
            rows: [None; 32],
            visits: [0; 32],
            len: 0,
            capture_refused: false,
        }
    }

    fn record(
        &mut self,
        coordinate: [u32; 4],
        digest: Result<GraphReceiptDigest, GraphReceiptError>,
        visits: usize,
    ) {
        let (Some(slot), Ok(digest)) = (self.rows.get_mut(self.len), digest) else {
            self.capture_refused = true;
            return;
        };
        *slot = Some((coordinate, digest));
        self.visits[self.len] = visits;
        self.len += 1;
    }

    fn prefix_visits(&self, count: usize) -> Option<usize> {
        (count != 0 && count <= self.len).then(|| self.visits[..count].iter().sum())
    }

    fn last(&self, count: usize) -> Option<GraphReceiptDigest> {
        if count == 0 { self.primary }
        else { self.rows.get(count - 1).copied().flatten().map(|(_, digest)| digest) }
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
const CLEAN_SOURCE_FLOOR: usize = 171;

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl PairPreparationAudit {
    fn check_preparation(&self) -> Result<(), &'static str> {
        let ([offered, spent, capacity, prepared, checked, deferred], stop) =
            self.preparation.ok_or("missing_pair_preparation")?;
        if spent > offered || prepared > capacity || self.len > prepared {
            return Err("pair_preparation_bounds");
        }
        if self.len == 0 || self.settlement_stop.is_some() != (self.len < prepared) {
            return Err("pair_settlement_evidence");
        }
        let (observed, unexpected) = if self.legacy {
            (checked, deferred)
        } else {
            (deferred, checked)
        };
        // Once the sibling decision succeeds, phases 7 through 10 can
        // still refuse the one in-flight pair before it is staged.
        let in_flight = usize::from(matches!(stop, Some((_, 7..=10, _))));
        if unexpected != 0 || observed.checked_sub(prepared) != Some(in_flight) {
            return Err("pair_preparation_mode");
        }
        Ok(())
    }

    fn check_coverage(&self, source: usize) -> Result<(), &'static str> {
        if source < CLEAN_SOURCE_FLOOR {
            return Err("required_source_count");
        }
        if self.len < 12 {
            return Err("required_tag26_count");
        }
        self.check_preparation()
    }
}
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn clean_pair_gate_counts_commits_and_checks_preparation_mode() {
    let mut reference = PairPreparationAudit::new(true);
    reference.len = 5;
    reference.preparation = Some(([64, 64, 12, 6, 6, 0], None));
    assert_eq!(
        reference.check_preparation(),
        Err("pair_settlement_evidence")
    );
    let stopped = Some(([1, 2, 2, 3], "sibling", [3, 1, 64, 64]));
    reference.settlement_stop = stopped;
    assert_eq!(reference.check_preparation(), Ok(()));
    for committed in [0, 6] {
        reference.len = committed;
        assert_eq!(
            reference.check_preparation(),
            Err("pair_settlement_evidence")
        );
    }
    let mut candidate = PairPreparationAudit::new(false);
    candidate.len = 12;
    assert_eq!(
        candidate.check_coverage(171),
        Err("missing_pair_preparation")
    );
    candidate.preparation = Some(([64, 63, 16, 13, 0, 13], None));
    candidate.settlement_stop = stopped;
    assert_eq!(candidate.check_coverage(171), Ok(()));
    assert_eq!(candidate.check_coverage(170), Err("required_source_count"));
    candidate.len = 11;
    assert_eq!(candidate.check_coverage(171), Err("required_tag26_count"));
    candidate.len = 12;
    for rows in [
        [64, 65, 16, 13, 0, 13],
        [64, 63, 12, 13, 0, 13],
        [64, 63, 16, 11, 0, 13],
    ] {
        candidate.preparation = Some((rows, None));
        assert_eq!(
            candidate.check_coverage(171),
            Err("pair_preparation_bounds")
        );
    }
    candidate.preparation = Some((
        [64, 63, 16, 13, 0, 14],
        Some(([Some(1), Some(2)], 7, [2, 1])),
    ));
    assert_eq!(candidate.check_coverage(171), Ok(()));
    candidate.preparation = Some((
        [64, 63, 16, 13, 0, 14],
        Some(([Some(1), Some(2)], 5, [2, 1])),
    ));
    assert_eq!(candidate.check_coverage(171), Err("pair_preparation_mode"));
    for rows in [
        [64, 63, 16, 13, 1, 13],
        [64, 63, 16, 13, 0, 12],
        [64, 63, 16, 13, 0, 14],
    ] {
        candidate.preparation = Some((rows, None));
        assert_eq!(candidate.check_coverage(171), Err("pair_preparation_mode"));
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn check_clean_compile_data_pair_preparation(evaluation: &CqueryCommandEvaluation) {
    fn sections(r: &CqueryGraphReceipt) -> [GraphReceiptDigest; 7] {
        [r.configurations, r.topology, r.filtered_topology, r.crate_info_fields,
            r.output_group_roots, r.artifact_depsets, r.native_default.digest]
    }
    fn summary(r: &CqueryGraphReceipt, audit: &PairPreparationAudit) -> serde_json::Value {
        let source = &r.source_target_fields;
        let retry = source.terminal_retry.as_ref();
        serde_json::json!({
            "source": source.proved, "source_frontier": source.terminal, "source_transfer": source.terminal_work_transfer,
            "source_retry": retry.map(|r| [r.stop as usize, r.spent[0], r.spent[1], r.spent[2], r.depsets[0], r.depsets[1]]),
            "source_gates": retry.map(|r| r.gates),
            "source_original_work": retry.map(|r| [r.originals.members, r.originals.slot, r.originals.ordinal,
                r.originals.probes, r.originals.committed_hits, r.originals.depset]),
            "queue": audit.source.queue, "visited": audit.source.visited,
            "source_before": audit.source.before.map(|row| row.sha256),
            "source_prefix": audit.source.prefix.map(|row| row.sha256),
            "source_after": audit.source.after.map(|row| row.sha256),
            "source_stop": audit.source.stopped,
            "pair_preparation": audit.preparation,
            "settlement_stop": audit.settlement_stop,
        })
    }
    // Vary one decision at a time within the same accepted evaluation.
    // Each receipt retires its original proof state before the next starts.
    let mut source_old = PairPreparationAudit::new(true);
    source_old.source.legacy = true;
    source_old.source.suffix_first = true;
    let old = cquery_receipt(evaluation, &mut None, Some(&mut source_old));
    let mut compact = PairPreparationAudit::new(true);
    compact.source.suffix_first = true;
    compact.source.requested = old.as_ref().ok().map(|r| r.source_target_fields.proved);
    let previous = cquery_receipt(evaluation, &mut None, Some(&mut compact));
    let mut baseline = PairPreparationAudit::new(true);
    baseline.source.requested = previous
        .as_ref()
        .ok()
        .map(|r| r.source_target_fields.proved);
    let ordinary = cquery_receipt(evaluation, &mut None, Some(&mut baseline));
    let source_check = (|| {
        let old = old.as_ref().map_err(|_| "legacy_source_receipt")?;
        let prior = previous.as_ref().map_err(|_| "compact_source_receipt")?;
        let new = ordinary.as_ref().map_err(|_| "candidate_source_receipt")?;
        for (reference, before, after) in [
            (old, &source_old.source, &compact.source),
            (prior, &compact.source, &baseline.source),
        ] {
            if sections(reference) != sections(new)
                || reference.provider_payloads_unprojected != new.provider_payloads_unprojected
            {
                return Err("source_required_sections");
            }
            if before.before.is_none()
                || before.before != after.before
                || before.after.is_none()
                || before.after != after.prefix
            {
                return Err("source_old_prefix");
            }
        }
        // Compare work at the exact old boundary, before either lane
        // spends anything on the next (possibly refused) frame.
        if prior.source_target_fields.terminal != new.source_target_fields.terminal
            || baseline
                .source
                .prefix_work
                .is_none_or(|left| left <= compact.source.last_work)
        {
            return Err("source_prefix_work");
        }
        if compact.source.queue != baseline.source.queue {
            return Err("compact_source_queue");
        }
        let [_, old_rows, old_bytes] = source_old.source.queue.ok_or("source_queue")?;
        let [layout, new_rows, new_bytes] = baseline.source.queue.ok_or("source_queue")?;
        if old_rows != new_rows || old_bytes > SOURCE_RETRY_BYTES || new_bytes > SOURCE_RETRY_BYTES
            || layout != 1 || source_old.source.queue.is_none_or(|queue| queue[0] != 2)
        {
            return Err("source_queue");
        }
        if compact.source.visited[0] < source_old.source.visited[0]
            || compact.source.visited[1] > compact.source.visited[0]
            || source_old.source.visited[1] <= source_old.source.visited[0]
            || baseline.source.visited[1] > baseline.source.visited[0]
        {
            return Err("source_visit_savings");
        }
        if new.source_target_fields.proved < CLEAN_SOURCE_FLOOR
            || prior.source_target_fields.proved < old.source_target_fields.proved
            || new.source_target_fields.proved < prior.source_target_fields.proved
        {
            return Err("required_source_count");
        }
        Ok(())
    })();
    println!(
        "SLUG_INSTALLED_CLEAN_SOURCE_COORDINATES {}",
        serde_json::json!({
            "passed": source_check.is_ok(), "reason": source_check.as_ref().err(),
            "compact_prefix_remaining": [Some(compact.source.last_work), baseline.source.prefix_work],
            "compact_suffix_first": previous.as_ref().ok().map(|r| summary(r,&compact)),
            "lanes": [old.as_ref().ok().map(|r| summary(r,&source_old)),
                ordinary.as_ref().ok().map(|r| summary(r,&baseline))],
        })
    );
    drop(old);
    drop(previous);
    let mut unbatched = PairPreparationAudit::new(false);
    unbatched.unbatched = true;
    let scalar = cquery_receipt(evaluation, &mut None, Some(&mut unbatched));
    let mut candidate = PairPreparationAudit::new(false);
    candidate.source.requested = baseline.source.requested;
    let new = cquery_receipt(evaluation, &mut None, Some(&mut candidate));
    let mut source = None;
    let mut old_prefix = None;
    let prefix_visits = [
        unbatched.prefix_visits(unbatched.len),
        candidate.prefix_visits(unbatched.len),
    ];
    let compare = (|| {
        let old = ordinary.as_ref().map_err(|_| "legacy_receipt")?;
        let new = new.as_ref().map_err(|_| "candidate_receipt")?;
        source = Some([old.source_target_fields.proved, new.source_target_fields.proved]);
        old_prefix = candidate.last(baseline.len).map(|prefix| [old.provider_identities.sha256,prefix.sha256]);
        let scalar = scalar.as_ref().map_err(|_| "unbatched_receipt")?;
        if candidate.capture_refused
            || candidate.last(candidate.len) != Some(new.provider_identities)
        {
            return Err("candidate_tag26_capture");
        }
        for (reference, audit) in [(old, &baseline), (scalar, &unbatched)] {
            audit.check_preparation()?;
            if sections(reference) != sections(new)
                || reference.provider_payloads_unprojected != new.provider_payloads_unprojected
            {
                return Err("required_sections");
            }
            if audit.source.after.is_none()
                || audit.source.after != candidate.source.after
                || audit.primary.is_none()
                || audit.primary != candidate.primary
                || reference.source_target_fields.proved != new.source_target_fields.proved
            {
                return Err("required_source_and_tag24_prefix");
            }
            if audit.capture_refused
                || candidate.len < audit.len
                || audit.rows[..audit.len] != candidate.rows[..audit.len]
                || audit.last(audit.len) != Some(reference.provider_identities)
            {
                return Err("committed_tag26_prefix");
            }
        }
        if unbatched.preparation != candidate.preparation {
            return Err("changed_pair_preparation");
        }
        if !matches!(prefix_visits, [Some(old), Some(new)] if new < old) {
            return Err("pair_prefix_work");
        }
        candidate.check_coverage(new.source_target_fields.proved)
    })();
    println!(
        "SLUG_INSTALLED_CLEAN_COMPILE_DATA_PAIR {}",
        serde_json::json!({
            "passed": compare.is_ok(), "reason": compare.as_ref().err(), "source": source,
            "counts": [baseline.len, candidate.len],
            "tag24_prefix": [baseline.primary.map(|row| row.sha256), candidate.primary.map(|row| row.sha256)],
            "old_prefix": old_prefix,
            "unbatched_count": unbatched.len,
            "prefix_visits": prefix_visits,
            "unbatched_prefix": [unbatched.last(unbatched.len).map(|r| r.sha256),
                candidate.last(unbatched.len).map(|r| r.sha256)],
            "old_last": baseline.rows[..baseline.len].last().copied().flatten().map(|(coordinate, _)| coordinate),
            "new_last": candidate.rows[..candidate.len].last().copied().flatten().map(|(coordinate, _)| coordinate),
        })
    );
    println!(
        "SLUG_INSTALLED_CLEAN_PAIR_PREPARATION_CENSUS {}",
        serde_json::json!({
            "unbatched": scalar.as_ref().ok().map(|r| summary(r,&unbatched)),
            "lanes": [ordinary.as_ref().ok().map(|r| summary(r,&baseline)),
                new.as_ref().ok().map(|r| summary(r,&candidate))],
        })
    );
    // Emit all three observations even when either comparison refuses.
    source_check
        .and(compare)
        .expect("clean Cquery provider comparison");
}

fn cquery_receipt(
    evaluation: &CqueryCommandEvaluation,
    completed_shapes: &mut Option<CrateInfoShapes>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    mut pair_audit: Option<&mut PairPreparationAudit>,
) -> ReceiptResult<CqueryGraphReceipt> {
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let legacy_pair_prep = pair_audit.as_ref().is_some_and(|audit| audit.legacy);
    let mut configurations = ReceiptConfigurations::default();
    // Keep selected node configuration IDs ahead of retained-only endpoints.
    for (node, analysis) in evaluation.analyses().enumerate() {
        if node == TOPOLOGY_NODES {
            return Err(CqueryReceiptFailure::section(
                RETAINED_EDGES_SECTION,
                GraphReceiptError::Limit(GraphReceiptLimit::Rows),
            ));
        }
        if let Some(key) = analysis.key().configured_target() {
            register_node_configuration(key, &mut configurations)
                .map_err(|cause| CqueryReceiptFailure::section(FILTERED_TOPOLOGY_SECTION, cause))?;
        }
    }
    let selected_configurations = configurations.rows.len();
    let mut topology = CqueryReceiptSection::new(
        RETAINED_EDGES_SECTION,
        GraphReceiptLimits::new(TOPOLOGY_NODES, TOPOLOGY_VISITS, TOPOLOGY_BYTES, 20),
    )?;
    let mut provider_identities = CqueryReceiptSection::new(
        PROVIDER_IDENTITY_SECTION,
        GraphReceiptLimits::new(32_768, 440_000, 10 * 1024 * 1024, 12),
    )?;
    let mut crate_info_fields = CqueryReceiptSection::new(
        CRATE_INFO_FIELD_SECTION,
        GraphReceiptLimits::new(32_768, 100_000, 4 * 1024 * 1024, 12),
    )?;
    let mut output_group_roots = CqueryReceiptSection::new(
        OUTPUT_GROUP_ROOT_SECTION,
        GraphReceiptLimits::new(32_768, 80_000, 2 * 1024 * 1024, 12),
    )?;
    let mut artifact_depsets = ArtifactDepsets::new()
        .map_err(|cause| CqueryReceiptFailure::section(artifact_depsets::SECTION, cause))?;
    let crate_info_identity = rust_crate_info_identity();
    let (mut crate_collections, mut crate_schemas) = crate_receipt_memos()
        .map_err(|cause| CqueryReceiptFailure::section(CRATE_INFO_FIELD_SECTION, cause))?;
    let selected_nodes = evaluation.analyses().len();
    let mut crate_overlay_links = reserve_crate_overlay_links(selected_nodes);
    // Optional coordinates cannot reduce the existing required link table.
    let mut compile_data_roots = reserve_compile_data_roots(
        selected_nodes,
        crate_overlay_links.as_ref().map_or(0, Vec::capacity),
    );
    let mut crate_info_shapes = CrateInfoShapes::default();
    let mut provider_payloads_unprojected = 0usize;
    let mut sealed_crate_fields = sealed_crate_fields::SealedCrateFields::default();
    // Each selected node has at most one exact CrateInfo provider slot.
    let mut crate_pending = [0u64; TOPOLOGY_NODES.div_ceil(64)];
    let mut source_retry_slots_fit = true;
    let mut build_info_pending = PendingBuildInfos::new();
    let terminal_identities = [
        ProviderIdentity::user(
            ProviderId::new(build_info_shapes::PROVIDERS_SOURCE, "DepInfo").unwrap(),
        ),
        ProviderIdentity::user(
            ProviderId::new("@@rules_cc+//cc/private:cc_info.bzl", "CcInfo").unwrap(),
        ),
    ];
    let mut terminal_counts = [0u16; 2];
    let mut allocator_archive_pending = [0; TOPOLOGY_NODES.div_ceil(64)];
    let mut source_target_fields = SourceTargetFields::default();
    let mut has_sealed_rust_payload = false;
    let mut provider_omissions = ProviderOmissions::default();
    let mut native_payloads = native_payloads::NativePayloads::default();
    for (index, analysis) in evaluation.analyses().enumerate() {
        // One byte appended alongside each paid selected-node record.
        if let Some(links) = &mut crate_overlay_links {
            links.push(CrateOverlayLinks::default());
        }
        if let Some(roots) = &mut compile_data_roots {
            roots.push(RequiredCompileDataRoot::default());
        }
        let index = u32::try_from(index).map_err(|_| {
            CqueryReceiptFailure::section(
                RETAINED_EDGES_SECTION,
                GraphReceiptError::Limit(GraphReceiptLimit::Rows),
            )
        })?;
        topology.record(1, |row| {
            row.field(1, |value| value.u32(index))?;
            row.field(2, |value| {
                write_node_key(value, analysis.key(), &mut configurations)
            })?;
            row.field(3, |value| {
                write_node_key(value, analysis.actual_target(), &mut configurations)
            })?;
            row.field(4, |value| value.u32(node_kind(analysis.kind())))?;
            row.field(5, |value| match analysis.rule_capability() {
                Some(capability) => value.present(|value| value.text(&capability.rule_class)),
                None => value.absent(),
            })?;
            row.field(6, |value| {
                value.sequence(analysis.edges().len(), |items| {
                    for edge in analysis.edges() {
                        let endpoint = evaluation
                            .selected_node_index(edge.target())
                            .map(u32::try_from)
                            .transpose()
                            .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                        items.item(|value| {
                            write_edge(value, edge, endpoint, &mut configurations)
                        })?;
                    }
                    Ok(())
                })
            })
        })?;
        let providers = analysis.providers();
        provider_identities.record(1, |row| {
            row.field(1, |value| value.u32(index))?;
            row.field(2, |value| {
                value.sequence(providers.len(), |items| {
                    for (identity, _) in providers.iter() {
                        items.item(|value| write_provider_identity(value, identity))?;
                    }
                    Ok(())
                })
            })?;
            row.field(3, |value| value.u64(providers.len() as u64))
        })?;
        let mut unprojected = providers.len();
        for (ordinal, (identity, provider)) in providers.iter().enumerate() {
            if matches!(provider, ProviderValue::Occurrence(_))
                && let Some(family) = terminal_identities.iter().position(|known| known == identity)
            {
                terminal_counts[family] += 1;
            }
            if let ProviderValue::RunEnvironmentInfo(info) = provider {
                provider_identities.write(|writer| {
                    let slot = u32::try_from(ordinal)
                        .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                    write_run_environment_payload(writer, index, slot, info)
                })?;
                unprojected -= 1;
                continue;
            }
            // Admit this supplemental subgraph after the existing original
            // proofs have finished using the shared occurrence resolver.
            let rust_payload = selected_rust_payload_kind(identity).is_some();
            if let ProviderValue::Occurrence(provider) = provider
                && (rust_payload || sealed_crate_fields::is_selected_link_payload(identity))
            {
                has_sealed_rust_payload |= rust_payload && provider.original_origin().is_some();
                continue;
            }
            if let ProviderValue::Occurrence(provider) = provider
                && is_build_info(identity)
            {
                match provider_identities.write(|writer| {
                    sealed_crate_fields.write_selected_build_info(
                        writer, index, ordinal, provider, &mut configurations,
                    )
                })? {
                    Ok(()) => unprojected -= 1,
                    Err(refusal) => match refusal.retry() {
                        Some(retry) => build_info_pending.push(index, retry)
                            .map_err(|cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause))?,
                        None => {
                            let pending = build_info_pending.push_early_work(index, refusal)
                                .map_err(|cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause))?;
                            if !pending {
                                provider_omissions.record_build_info_attempt(
                                    index as usize, ordinal, identity, refusal.reason(), false,
                                );
                            }
                        }
                    },
                }
                continue;
            }
            let mut allocator_archive_refusal = None;
            if provider_identities
                .write(|writer| {
                    if let ProviderValue::Occurrence(provider) = provider {
                        if is_allocator_archive(identity) {
                            match sealed_crate_fields.capture_allocator_archive(provider)? {
                                Ok(archive) => {
                                    native_payloads::write_slot(writer, 10, index, ordinal, |value| {
                                        archive.write(value, &mut configurations)
                                    })?;
                                    return Ok(true);
                                }
                                Err(refusal) => allocator_archive_refusal = Some(refusal),
                            }
                        }
                    }
                    if native_payloads.write(writer, index, ordinal, provider)? {
                        return Ok(true);
                    }
                    native_payloads::write_empty_instrumented_files(
                        writer,
                        index,
                        ordinal,
                        provider,
                        &mut artifact_depsets,
                    )
                })
                .map_err(|error| artifact_depsets.registration_failure(error))?
            {
                unprojected -= 1;
                continue;
            }
            if let Some(refusal) = allocator_archive_refusal {
                if refusal == AllocatorArchiveRefusal::OrdinalEntries {
                    mark_pending(&mut allocator_archive_pending, index as usize);
                } else {
                    provider_omissions.record_allocator_archive(index as usize, ordinal, identity, refusal);
                }
                continue;
            }
            if let ProviderValue::OutputGroupInfo(provider) = provider {
                let complete = output_group_roots
                    .write(|writer| {
                        let slot = u32::try_from(ordinal)
                            .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                        write_output_group_roots(writer, &mut artifact_depsets, index, slot, provider)
                    })
                    .map_err(|error| artifact_depsets.registration_failure(error))?;
                if complete {
                    unprojected -= 1;
                } else {
                    provider_omissions.record(index as usize, ordinal, identity,
                                              "output_group_native_artifact_provenance");
                }
                continue;
            }
            if identity != &crate_info_identity {
                let reason = match provider {
                    ProviderValue::DefaultInfo(_) | ProviderValue::FilesToRunProvider(_) => None,
                    ProviderValue::Occurrence(_)
                        if identity.is_builtin("DefaultInfo") || identity.is_builtin("FilesToRunProvider") => None,
                    ProviderValue::Occurrence(_) if identity.is_builtin("OutputGroupInfo") => {
                        Some("output_group_wrapper")
                    }
                    ProviderValue::Occurrence(value) if value.original_origin().is_some() => {
                        Some("published_provider_codec_unavailable")
                    }
                    ProviderValue::Occurrence(_) => Some("provider_occurrence_codec_unavailable"),
                    ProviderValue::PackageSpecificationInfo(_) => {
                        Some("package_specification_dag_unprojected")
                    }
                    _ => Some("native_provider_codec_unavailable"),
                };
                if let Some(reason) = reason {
                    provider_omissions.record(index as usize, ordinal, identity, reason);
                }
                continue;
            }
            let ProviderValue::Occurrence(provider) = provider else {
                return Err(CqueryReceiptFailure::section(
                    CRATE_INFO_FIELD_SECTION,
                    GraphReceiptError::Unsupported("CrateInfo must be a provider occurrence"),
                ));
            };
            // Whole CrateInfo credit and its omission are decided after the
            // shared Rust descriptors and optional field rows have committed.
            let mut proof = RequiredCrateProof::default();
            crate_info_fields
                .record(1, |row| {
                    let ordinal = u32::try_from(ordinal)
                        .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                    row.field(1, |value| value.u32(index))?;
                    row.field(2, |value| value.u32(ordinal))?;
                    row.field(3, |value| write_provider_identity(value, identity))?;
                    row.field(4, |value| {
                        write_crate_info_fields(
                            value,
                            provider,
                            &mut configurations,
                            &mut artifact_depsets,
                            &mut crate_collections,
                            &mut crate_schemas,
                            &mut sealed_crate_fields,
                            &mut proof,
                        )
                    })
                })
                .map_err(|error| artifact_depsets.registration_failure(error))?;
            if let Some(links) = &mut crate_overlay_links {
                links[index as usize] = proof.links;
            }
            if let Some(roots) = &mut compile_data_roots {
                roots[index as usize] = proof.compile_data;
            }
            if proof.pending_source_targets {
                let node = index as usize;
                crate_pending[node / 64] |= 1 << (node % 64);
                source_target_fields.pending += 1;
                source_retry_slots_fit &= u16::try_from(ordinal).is_ok();
            }
            crate_info_shapes.record(provider);
        }
        provider_payloads_unprojected = provider_payloads_unprojected
            .checked_add(unprojected)
            .ok_or_else(|| {
                CqueryReceiptFailure::section(
                    PROVIDER_IDENTITY_SECTION,
                    GraphReceiptError::Limit(GraphReceiptLimit::Visits),
                )
            })?;
    }
    // Terminal proof controls may use the retired required-row memo space.
    drop((crate_collections, crate_schemas));
    let topology = topology.finish()?;
    let filtered_topology = selected_filtered_topology(
        evaluation,
        &topology,
        &configurations.rows[..selected_configurations],
    )?;
    let (provider_visits, provider_bytes) = provider_identities.writer.finished_usage()
        .map_err(|cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause)
            .with_visits("writer", provider_identities.writer.visit_usage()))?;
    let crate_info_fields = crate_info_shapes.seal(crate_info_fields, completed_shapes)?;
    let output_group_roots = output_group_roots.finish()?;
    let sealed = [
        topology,
        filtered_topology,
        crate_info_fields,
        output_group_roots,
    ];
    let visits = provider_visits + sealed.iter().map(|row| row.visits).sum::<usize>();
    let bytes = provider_bytes + sealed.iter().map(|row| row.encoded_bytes).sum::<usize>();
    // Keep room for the configuration and shared artifact tables, which are
    // sealed only after every native provider root has registered.
    let visit_limit = CQUERY_VISITS - CONFIGURATION_VISITS - artifact_depsets::MAX_ENCODED_VISITS;
    let native_visits = visit_limit.checked_sub(visits).ok_or_else(|| {
        CqueryReceiptFailure::section(
            native_default::SECTION,
            GraphReceiptError::Limit(GraphReceiptLimit::Visits),
        )
        .with_visits("sealed sections", (visits, visit_limit))
    })?;
    let native_bytes = (CQUERY_BYTES - CONFIGURATION_BYTES - artifact_depsets::MAX_ENCODED_BYTES)
        .checked_sub(bytes)
        .ok_or_else(|| {
            CqueryReceiptFailure::section(
                native_default::SECTION,
                GraphReceiptError::Limit(GraphReceiptLimit::Bytes),
            )
        })?;
    let native_default = native_default::capture(
        evaluation,
        &mut configurations,
        &mut artifact_depsets,
        native_visits,
        native_bytes,
        &mut provider_omissions,
    )?;
    let primary_control = sealed_crate_fields::PreparedCompileData::CONTROL_BYTES;
    let paired_control = sealed_crate_fields::PreparedCompileDataPair::CONTROL_BYTES
        + sealed_crate_fields::PreparedCrateCohort::minimum_storage_bytes();
    let retired_crate_bytes = crate_receipt_memo_bytes().unwrap_or_default();
    let selected_source_index_bytes = if source_target_fields.pending != 0 && compile_data_roots.is_some() {
        retired_crate_bytes.saturating_sub(primary_control + paired_control)
    } else {
        0
    };
    let (artifact_depsets, source_artifacts, artifact_work) =
        artifact_depsets.seal_with_selected_source_index(&mut configurations, selected_source_index_bytes)?;
    let mut source_artifacts = (source_target_fields.pending != 0).then_some(source_artifacts);
    let retired_crate_bytes = retired_crate_bytes.saturating_sub(
        source_artifacts.as_ref().map_or(0, |sources| sources.selected_index_bytes()),
    );
    let configuration_digest = configurations.finish(GraphReceiptVerb::Cquery)
        .map_err(|cause| CqueryReceiptFailure::section(CONFIGURATION_SECTION, cause))?;
    // Give the sealed link providers the actual joint slack after the required slices.
    // The provider section already includes its trailer in the base usage.
    let required_tail = [native_default.digest, artifact_depsets, configuration_digest];
    let mut link_payload_budget = (
        CQUERY_VISITS.saturating_sub(visits + required_tail.iter().map(|row| row.visits).sum::<usize>()),
        CQUERY_BYTES.saturating_sub(bytes + required_tail.iter().map(|row| row.encoded_bytes).sum::<usize>()),
    );
    if has_sealed_rust_payload {
        sealed_crate_fields
            .reserve_selected_rust_shape_work()
            .map_err(|cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause))?;
    }
    let mut terminal_shapes = TerminalShapes::new(terminal_counts);
    let mut proof_work = [[0; 3]; 3];
    let mut extended = [[0u64; TOPOLOGY_NODES.div_ceil(64)]; 2];
    let mut has_extended = false;
    for (checkpoint, dep_info) in [false, true].into_iter().enumerate() {
        if dep_info {
            sealed_crate_fields.release_selected_rust_shape_work();
        }
        proof_work[checkpoint] = sealed_crate_fields.proof_work();
        let mut ranks = [0; 2];
        for (node, analysis) in evaluation.analyses().enumerate() {
            for (slot, (identity, provider)) in analysis.providers().iter().enumerate() {
                let rust_kind = selected_rust_payload_kind(identity);
                let selected = if dep_info {
                    rust_kind.is_some()
                } else {
                    sealed_crate_fields::is_selected_link_payload(identity)
                };
                if !selected {
                    continue;
                }
                let ProviderValue::Occurrence(provider) = provider else {
                    continue;
                };
                let ranked = terminal_identities.iter().position(|known| known == identity)
                    .map(|family| {
                        let rank = ranks[family];
                        ranks[family] += 1;
                        (family, rank)
                    });
                match provider_identities.write(|writer| {
                    let node = u32::try_from(node)
                        .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                    sealed_crate_fields.write_selected_link_payload(
                        writer,
                        node,
                        slot,
                        provider,
                        &mut configurations,
                        &mut link_payload_budget,
                    )
                })? {
                    Ok(()) => provider_payloads_unprojected -= 1,
                    Err(reason) if dep_info && sealed_crate_fields::is_late_candidate(reason) => {
                        mark_pending(&mut extended[rust_kind.expect("selected Rust payload")], node);
                        has_extended = true;
                    }
                    Err(reason @ (DEFINITION_LIMIT | SHAPE_WORK_LIMIT))
                        if ranked.is_some_and(|(family, rank)| {
                            terminal_shapes.record(family, node, Some(rank), reason)
                        }) => {}
                    Err(reason) => provider_omissions.record(node, slot, identity, reason),
                }
            }
        }
    }
    terminal_shapes.end_baseline();
    let mut source_writer_exhausted = false;
    let mut source_retries = None;
    let mut native_target_retries = NativeTargetRetries::default();
    let mut source_retry_allocation_refused = false;
    if let Some(source_artifacts) = source_artifacts.as_ref()
        && !sealed_crate_fields.optional_writer_exhausted()
    {
        use sealed_crate_fields::SourceFieldAdmission;
        for (node, analysis) in evaluation.analyses().enumerate() {
            if !is_pending(&crate_pending, node) {
                continue;
            }
            let (slot, (_, provider)) = analysis.providers().iter().enumerate()
                .find(|(_, (id, _))| *id == &crate_info_identity)
                .expect("a pending field has an admitted CrateInfo row");
            let ProviderValue::Occurrence(provider) = provider else {
                unreachable!("a pending field belongs to a CrateInfo occurrence");
            };
            match provider_identities.write(|writer| {
                sealed_crate_fields.write_selected_source_field(
                    writer,
                    &mut link_payload_budget,
                    (node as u32, slot as u32),
                    provider,
                    source_artifacts,
                    &artifact_depsets.sha256,
                    None,
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    false,
                )
            })? {
                SourceFieldAdmission::Written => {
                    source_target_fields.proved += 1;
                    if let Some(links) = &mut crate_overlay_links {
                        links[node].source_written();
                    }
                }
                SourceFieldAdmission::OriginalUnproved(gate) => {
                    source_target_fields.origins[gate as usize] += 1;
                    if gate == SourceOriginalGate::FrozenEntries && !source_retry_allocation_refused {
                        if source_retries.is_none() {
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            let coordinates = source_retry_slots_fit
                                && !pair_audit.as_ref().is_some_and(|audit| audit.source.legacy);
                            #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
                            let coordinates = source_retry_slots_fit;
                            source_retries = SourceRetries::new(source_target_fields.pending, coordinates);
                            source_retry_allocation_refused = source_retries.is_none();
                        }
                        if let Some(pending) = &mut source_retries {
                            pending.push(node, slot).map_err(|cause|
                                CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause))?;
                        }
                    }
                }
                SourceFieldAdmission::ShapeUnproved => source_target_fields.shape += 1,
                SourceFieldAdmission::NativeCandidate => {
                    source_target_fields.shape += 1;
                    native_target_retries.push(node);
                }
                SourceFieldAdmission::SelectedFileUnproved => {
                    source_target_fields.selected_file += 1
                }
                SourceFieldAdmission::Limit => {
                    source_target_fields.writer_limit += 1;
                    source_writer_exhausted = true;
                    break;
                }
            }
        }
    }
    // Reuse the source-target bitmap for whole CrateInfo provider retries.
    crate_pending.fill(0);
    for (node, analysis) in evaluation.analyses().enumerate() {
        let Some((slot, (_, ProviderValue::Occurrence(provider)))) = analysis
            .providers()
            .iter()
            .enumerate()
            .find(|(_, (id, _))| *id == &crate_info_identity)
        else {
            continue;
        };
        let outcome = if source_writer_exhausted {
            Err("crate_info_prior_optional_limit")
        } else {
            provider_identities.write(|writer| {
                sealed_crate_fields.write_committed_crate(
                    writer,
                    &mut link_payload_budget,
                    (node as u32, slot),
                    provider,
                )
            })?
        };
        match outcome {
            Ok(()) => provider_payloads_unprojected -= 1,
            Err("crate_info_original_projection_partial") => {
                mark_pending(&mut crate_pending, node);
            }
            Err(reason) => provider_omissions.record(node, slot, &crate_info_identity, reason),
        }
    }
    // Keep the existing three-checkpoint diagnostic's original baseline domain.
    proof_work[2] = sealed_crate_fields.proof_work();
    if has_extended {
        if !source_writer_exhausted {
            sealed_crate_fields
                .begin_extended_rust()
                .map_err(|cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause))?;
        }
        // Prefer deeper BFS rows for optional admission. The original node
        // ordinals and exact sealed proofs remain the authority.
        let mut dep_ranks = terminal_shapes.dense_count(0);
        for (node, analysis) in evaluation.analyses().enumerate().rev() {
            let rank = previous_terminal_rank(&mut dep_ranks, || matches!(
                analysis.providers().get(&terminal_identities[0]), Some(ProviderValue::Occurrence(_)),
            ));
            if !extended.iter().any(|pending| is_pending(pending, node)) {
                continue;
            }
            for (slot, (identity, provider)) in analysis.providers().iter().enumerate() {
                let Some(kind) = selected_rust_payload_kind(identity) else {
                    continue;
                };
                if !is_pending(&extended[kind], node) {
                    continue;
                }
                let ProviderValue::Occurrence(provider) = provider else {
                    unreachable!("a pending proof belongs to an exact Rust occurrence");
                };
                let result = if source_writer_exhausted {
                    Err("rust_info_prior_source_optional_limit")
                } else {
                    provider_identities.write(|writer| {
                        sealed_crate_fields.write_selected_link_payload(
                            writer,
                            node as u32,
                            slot,
                            provider,
                            &mut configurations,
                            &mut link_payload_budget,
                        )
                    })?
                };
                if result == Err(DEFINITION_LIMIT) {
                    continue;
                }
                extended[kind][node / 64] &= !(1 << (node % 64));
                match result {
                    Ok(()) => provider_payloads_unprojected -= 1,
                    Err(SHAPE_WORK_LIMIT) if kind == 0
                        && terminal_shapes.record(0, node, rank, SHAPE_WORK_LIMIT) => {}
                    Err(reason) => provider_omissions.record(node, slot, identity, reason),
                }
            }
        }
        for (node, analysis) in evaluation.analyses().enumerate() {
            if !is_pending(&crate_pending, node) {
                continue;
            }
            let (slot, (_, provider)) = analysis.providers().iter().enumerate()
                .find(|(_, (id, _))| *id == &crate_info_identity)
                .expect("pending CrateInfo slot is unchanged");
            let ProviderValue::Occurrence(provider) = provider else {
                unreachable!("pending CrateInfo occurrence is unchanged");
            };
            match provider_identities.write(|writer| {
                sealed_crate_fields.write_committed_crate(
                    writer,
                    &mut link_payload_budget,
                    (node as u32, slot),
                    provider,
                )
            })? {
                Err("crate_info_original_projection_partial") => continue,
                outcome => {
                    crate_pending[node / 64] &= !(1 << (node % 64));
                    match outcome {
                        Ok(()) => provider_payloads_unprojected -= 1,
                        Err(reason) => provider_omissions.record(node, slot, &crate_info_identity, reason),
                    }
                }
            }
        }
    }
    terminal_shapes.end_primary();
    let mut build_info_writer_exhausted = source_writer_exhausted;
    write_pending_build_infos(
        &mut build_info_pending,
        BuildInfoRetry::Transitive,
        evaluation,
        &mut provider_identities,
        &mut sealed_crate_fields,
        &mut configurations,
        &mut link_payload_budget,
        &mut provider_payloads_unprojected,
        &mut build_info_writer_exhausted,
    )?;
    // A selected crate need not appear in any selected dependency provider.
    // Spend only the work and writer credit the other optional proofs left.
    for (node, analysis) in evaluation.analyses().enumerate().rev() {
        if !is_pending(&crate_pending, node) {
            continue;
        }
        let (slot, (_, provider)) = analysis.providers().iter().enumerate()
            .find(|(_, (id, _))| *id == &crate_info_identity)
            .expect("pending CrateInfo slot is unchanged");
        let ProviderValue::Occurrence(provider) = provider else {
            unreachable!("pending CrateInfo occurrence is unchanged");
        };
        let result = provider_identities.write(|writer| {
            sealed_crate_fields.write_direct_crate(
                writer,
                &mut link_payload_budget,
                (node as u32, slot),
                provider,
                &mut configurations,
            )
        })?;
        if has_extended && result == Err(DEFINITION_LIMIT) {
            continue;
        }
        crate_pending[node / 64] &= !(1 << (node % 64));
        match result {
            Ok(()) => provider_payloads_unprojected -= 1,
            Err(reason) => provider_omissions.record(node, slot, &crate_info_identity, reason),
        }
    }
    if allocator_archive_pending.iter().any(|&word| word != 0) {
        sealed_crate_fields.open_late_ordinals()
            .map_err(|cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause))?;
        for (node, analysis) in evaluation.analyses().enumerate() {
            if !is_pending(&allocator_archive_pending, node) {
                continue;
            }
            let (slot, (identity, provider)) = analysis.providers().iter().enumerate()
                .find(|(_, (identity, _))| is_allocator_archive(identity))
                .expect("pending allocator archive slot is unchanged");
            let ProviderValue::Occurrence(provider) = provider else {
                unreachable!("pending allocator archive occurrence is unchanged");
            };
            match provider_identities.write(|writer| {
                sealed_crate_fields.write_late_allocator_archive(
                    writer, &mut link_payload_budget, (node as u32, slot), provider, &mut configurations,
                )
            })? {
                Ok(()) => provider_payloads_unprojected -= 1,
                Err(refusal) => provider_omissions.record_allocator_archive(node, slot, identity, refusal),
            }
        }
    }
    // Only definition refusals survived the primary sweep. Use residual
    // credit after the other optional families have had their original turns.
    if extended.iter().flatten().chain(&crate_pending).any(|&word| word != 0) {
        let opened = !source_writer_exhausted
            && link_payload_budget.0 != 0
            && link_payload_budget.1 != 0
            && sealed_crate_fields.open_remaining_rust_definitions();
        let mut dep_ranks = terminal_shapes.dense_count(0);
        for (node, analysis) in evaluation.analyses().enumerate().rev() {
            let rank = previous_terminal_rank(&mut dep_ranks, || matches!(
                analysis.providers().get(&terminal_identities[0]), Some(ProviderValue::Occurrence(_)),
            ));
            let pending_crate = is_pending(&crate_pending, node);
            let pending_rust = extended.each_ref().map(|pending| is_pending(pending, node));
            // The original CrateGroupInfo turn uses the copied bit. Reuse its
            // storage for the final CrateInfo refusal after that coordinate.
            clear_pending(&mut extended[1], node);
            if !pending_crate && !pending_rust.into_iter().any(|pending| pending) {
                continue;
            }
            for (slot, (identity, provider)) in analysis.providers().iter().enumerate() {
                let crate_info = identity == &crate_info_identity;
                let retry = if crate_info {
                    pending_crate
                } else {
                    selected_rust_payload_kind(identity).is_some_and(|kind| pending_rust[kind])
                };
                if !retry {
                    continue;
                }
                let ProviderValue::Occurrence(provider) = provider else {
                    unreachable!("a pending proof belongs to an exact Rust occurrence");
                };
                let result = if !opened {
                    Err(DEFINITION_LIMIT)
                } else {
                    provider_identities.write(|writer| {
                        if crate_info {
                            sealed_crate_fields.write_direct_crate(
                                writer, &mut link_payload_budget, (node as u32, slot), provider,
                                &mut configurations,
                            )
                        } else {
                            sealed_crate_fields.write_selected_link_payload(
                                writer, node as u32, slot, provider, &mut configurations,
                                &mut link_payload_budget,
                            )
                        }
                    })?
                };
                if crate_info && retain_terminal_crate(&mut crate_pending, &mut extended[1], node, result) {
                    continue;
                }
                match result {
                    Ok(()) => provider_payloads_unprojected -= 1,
                    Err(reason @ (DEFINITION_LIMIT | SHAPE_WORK_LIMIT))
                        if selected_rust_payload_kind(identity) == Some(0)
                            && terminal_shapes.record(0, node, rank, reason) => {}
                    Err(reason) => provider_omissions.record(node, slot, identity, reason),
                }
            }
        }
    }
    // Ordinal-entry refusals may retry only after existing optional coverage.
    write_pending_build_infos(
        &mut build_info_pending,
        BuildInfoRetry::OrdinalEntries,
        evaluation,
        &mut provider_identities,
        &mut sealed_crate_fields,
        &mut configurations,
        &mut link_payload_budget,
        &mut provider_payloads_unprojected,
        &mut build_info_writer_exhausted,
    )?;
    finish_pending_build_infos(
        &mut build_info_pending,
        &[TerminalBuildInfoPass::Reference, TerminalBuildInfoPass::LateWork],
        evaluation,
        &mut provider_identities,
        &mut sealed_crate_fields,
        &mut configurations,
        &mut link_payload_budget,
        &mut provider_omissions,
        &mut provider_payloads_unprojected,
    )?;
    provider_omissions.late_rust_shape = sealed_crate_fields.late_rust_shape();
    finish_terminal_shapes(
        &terminal_shapes,
        0,
        &terminal_identities[0],
        evaluation,
        &mut provider_identities,
        &mut sealed_crate_fields,
        &mut configurations,
        &mut link_payload_budget,
        source_writer_exhausted,
        &mut provider_omissions,
        &mut provider_payloads_unprojected,
    )?;
    // The paid depset suffix may now admit new rows without changing any
    // of the legacy BuildInfo or DepInfo turns on the original frontier.
    sealed_crate_fields.allow_terminal_depsets();
    finish_terminal_shapes(
        &terminal_shapes,
        1,
        &terminal_identities[1],
        evaluation,
        &mut provider_identities,
        &mut sealed_crate_fields,
        &mut configurations,
        &mut link_payload_budget,
        source_writer_exhausted,
        &mut provider_omissions,
        &mut provider_payloads_unprojected,
    )?;
    finish_pending_build_infos(
        &mut build_info_pending,
        &[TerminalBuildInfoPass::EarlyWork],
        evaluation,
        &mut provider_identities,
        &mut sealed_crate_fields,
        &mut configurations,
        &mut link_payload_budget,
        &mut provider_omissions,
        &mut provider_payloads_unprojected,
    )?;
    finish_terminal_crates(
        &mut crate_pending,
        &extended[1],
        &crate_info_fields.sha256,
        crate_overlay_links.as_deref().unwrap_or_default(),
        &crate_info_identity,
        evaluation,
        &mut provider_identities,
        &mut sealed_crate_fields,
        &mut configurations,
        &mut link_payload_budget,
        source_writer_exhausted,
        &mut provider_omissions,
        &mut provider_payloads_unprojected,
    )?;
    finish_pending_build_infos(
        &mut build_info_pending,
        &[TerminalBuildInfoPass::OriginalWorkReference],
        evaluation,
        &mut provider_identities,
        &mut sealed_crate_fields,
        &mut configurations,
        &mut link_payload_budget,
        &mut provider_omissions,
        &mut provider_payloads_unprojected,
    )?;
    let source_candidates = if source_artifacts.is_some() {
        source_retries.as_ref().map_or(0, |_| {
            usize::from(source_target_fields.origins[SourceOriginalGate::FrozenEntries as usize])
        }) + native_target_retries.rows.len()
    } else {
        0
    };
    let source_reserve =
        sealed_crate_fields.terminal_source_wire_reserve(source_candidates, &artifact_work);
    let mut compile_data = None;
    if source_candidates != 0
        && !source_writer_exhausted
        && link_payload_budget.1 != 0
        && let Some(sources) = source_artifacts.as_ref()
        && let Some(required) = crate_overlay_links.as_deref()
        && let Some(roots) = compile_data_roots.as_deref()
        && retired_crate_bytes >= primary_control
    {
        let (visits, _) = provider_identities.write(|writer| writer.finished_usage())?;
        let limit = provider_identities.writer.visit_usage().1;
        let available = link_payload_budget
            .0
            .min(limit - visits)
            .saturating_sub(source_reserve.0);
        let mut work = available;
        compile_data = sealed_crate_fields.prepare_compile_data_supplement(
            evaluation,
            required,
            roots,
            &crate_info_identity,
            sources,
            if sources.selected_index_bytes() == 0 {
                0
            } else {
                retired_crate_bytes.saturating_sub(primary_control + paired_control)
            },
            &mut work,
        );
        link_payload_budget.0 -= available - work;
    }
    let mut compile_pairs = sealed_crate_fields::PreparedCrateCohort::default();
    if let Some(primary) = &compile_data
        && primary.frozen_prefix().is_some()
        && let Some(sources) = source_artifacts.as_mut()
        && let Some(required) = crate_overlay_links.as_deref()
        && let Some(roots) = compile_data_roots.as_deref()
    {
        let (visits, _) = provider_identities.write(|writer| writer.finished_usage())?;
        let source_work = sealed_crate_fields.terminal_source_frontier()[2] + artifact_work.remaining();
        let available = link_payload_budget.0
            .min(provider_identities.writer.visit_usage().1 - visits)
            .saturating_sub(source_reserve.0)
            .saturating_sub(primary.terminal_visit_reserve(source_work));
        let staged_bytes = retired_crate_bytes
            .saturating_sub(primary_control + sealed_crate_fields::PreparedCompileDataPair::CONTROL_BYTES)
            .saturating_sub(primary.prefix_bytes());
        let mut work = available;
        compile_pairs = sealed_crate_fields.prepare_compile_data_pairs(
            evaluation, &crate_pending, required, roots, &crate_info_identity, sources,
            staged_bytes, &mut work,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            legacy_pair_prep,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            pair_audit.as_deref_mut().map(|audit| &mut audit.preparation),
        );
        link_payload_budget.0 -= available - work;
    }
    drop(compile_data_roots);
    if let Some(sources) = source_artifacts
        && (source_retries.is_some() || !native_target_retries.rows.is_empty())
        && !source_writer_exhausted
        && link_payload_budget.0 != 0
        && link_payload_budget.1 != 0
    {
        finish_terminal_source_targets(
            source_retries.as_ref(),
            &native_target_retries.rows,
            artifact_work,
            &sealed_crate_fields::NativeTargetContext {
                evaluation,
                sources: &sources,
                topology_digest: &topology.sha256,
                artifacts_digest: &artifact_depsets.sha256,
                complete_native_default: native_default.complete_digest(),
            },
            &crate_info_identity,
            &mut provider_identities,
            &mut sealed_crate_fields,
            &mut link_payload_budget,
            &mut source_target_fields,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            pair_audit.as_deref_mut().map(|audit| &mut audit.source),
        )?;
    }
    if let Some(mut compile_data) = compile_data
        && source_target_fields.terminal_retry.is_some()
    {
        provider_identities.write(|writer| {
            let prefix = compile_data.take_prefix();
            let digests = [&crate_info_fields.sha256, &artifact_depsets.sha256];
            if sealed_crate_fields.write_compile_data_supplement(
                evaluation, writer, &mut link_payload_budget, digests, compile_data,
            )? && let Some(prefix) = &prefix
            {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(audit) = pair_audit.as_deref_mut() {
                    audit.primary = Some(writer.current_digest()?);
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let audited_pairs = pair_audit.as_deref_mut();
                sealed_crate_fields.write_compile_data_cohort(
                    evaluation, writer, &mut link_payload_budget, digests, compile_pairs, prefix,
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    audited_pairs,
                )?;
            }
            Ok(())
        })?;
    }
    let provider_identities = provider_identities.finish()?;
    provider_omissions.proof_work = Some(proof_work);
    Ok(CqueryGraphReceipt {
        configurations: configuration_digest,
        topology,
        filtered_topology,
        provider_identities,
        crate_info_fields,
        output_group_roots,
        artifact_depsets,
        provider_payloads_unprojected: provider_payloads_unprojected - native_default.projected,
        provider_omissions,
        native_default,
        source_target_fields,
    })
}

#[test]
fn required_compile_data_root_coordinate_fits_the_paid_row_bound() {
    assert_eq!(std::mem::size_of::<RequiredCompileDataRoot>(), 4);
    let links = reserve_crate_overlay_links(TOPOLOGY_NODES).unwrap();
    assert!(reserve_compile_data_roots(TOPOLOGY_NODES, links.capacity()).is_some());
    assert!(reserve_compile_data_roots(TOPOLOGY_NODES + 1, links.capacity()).is_none());
    assert_eq!(RequiredCompileDataRoot::default().coordinate(), None);
    assert_eq!(RequiredCompileDataRoot::new(0, 0).coordinate(), Some((0, 0)));
    let maximum = artifact_depsets::MAX_WORK as u32 / 2;
    assert_eq!(RequiredCompileDataRoot::new(63, maximum).coordinate(), Some((63, maximum)));
}

#[test]
fn terminal_crate_occurrences_keep_only_final_capacity_refusals() {
    let mut pending = [0; TOPOLOGY_NODES.div_ceil(64)];
    let mut group_rows = [0; TOPOLOGY_NODES.div_ceil(64)];
    for (node, result, eligible) in [
        (0, Err(DEFINITION_LIMIT), true),
        (63, Err(SHAPE_WORK_LIMIT), true),
        (64, Ok(()), false),
        (TOPOLOGY_NODES - 1, Err("crate_info_unadmitted_payload"), false),
    ] {
        mark_pending(&mut pending, node);
        mark_pending(&mut group_rows, node);
        clear_pending(&mut group_rows, node);
        assert_eq!(retain_terminal_crate(&mut pending, &mut group_rows, node, result), eligible);
        assert_eq!(is_pending(&pending, node), eligible);
        assert_eq!(is_pending(&group_rows, node), result == Err(SHAPE_WORK_LIMIT));
    }
}

#[test]
fn terminal_provider_census_keeps_the_final_refusal_and_omits_success() {
    let mut omissions = ProviderOmissions::default();
    let identity = rust_crate_info_identity();
    let mut unprojected = 3;
    let terminal_refusal = "cc_info_depset_occurrence_limit";
    // A prior definition refusal is only final if no terminal attempt ran.
    omissions.record_terminal_outcome((4, 0), &identity, Err(DEFINITION_LIMIT), &mut unprojected);
    omissions.record_terminal_outcome((3, 0), &identity, Err(terminal_refusal), &mut unprojected);
    omissions.record_terminal_outcome((2, 0), &identity, Ok(()), &mut unprojected);

    assert_eq!(unprojected, 2);
    assert_eq!(omissions.counts.get(&identity), Some(&2));
    assert!(
        omissions
            .samples
            .iter()
            .map(|sample| (sample.coordinate, sample.reason))
            .eq([((3, 0), terminal_refusal), ((4, 0), DEFINITION_LIMIT),])
    );
}

#[test]
fn cquery_late_receipt_error_preserves_only_finished_crate_info_census() {
    let mut stderr = String::new();
    let refusal = |completed: &mut Option<CrateInfoShapes>| {
        let mut section = CqueryReceiptSection::new(
            CRATE_INFO_FIELD_SECTION,
            GraphReceiptLimits::new(1, 3, 1024, 3),
        )?;
        section.record(1, |row| row.field(1, |value| value.u32(0)))?;
        let mut shapes = CrateInfoShapes::default();
        shapes.record(&ProviderOccurrence::empty(rust_crate_info_identity()));
        shapes.seal(section, completed)?;

        // Fail the following section at its actual header-admission boundary.
        CqueryReceiptSection::new(native_default::SECTION, GraphReceiptLimits::new(1, 1, 0, 3))?;
        unreachable!("the native-default section has no byte allowance")
    };
    let error = append_cquery_graph_receipt(&mut stderr, refusal).unwrap_err();
    let refusal = CqueryReceiptFailure::section(
        native_default::SECTION,
        GraphReceiptError::Limit(GraphReceiptLimit::Bytes),
    );
    assert_eq!(error, CqueryCommandError::infrastructure(refusal));
    assert_eq!(error.exit_code(), 2);
    let record: serde_json::Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(record["slug_graph_crate_info_shapes"]["native_carriers"], 1);
    assert_eq!(
        record["slug_graph_crate_info_shapes"]["build_info_frontier"]["sampled_roots"],
        0
    );
    assert_eq!(stderr.lines().count(), 1);

    let mut stderr = String::new();
    let early = append_cquery_graph_receipt(&mut stderr, |_| {
        CqueryReceiptSection::new(
            CRATE_INFO_FIELD_SECTION,
            GraphReceiptLimits::new(1, 1, 0, 3),
        )?;
        unreachable!("the CrateInfo section has no byte allowance")
    })
    .unwrap_err();
    let refusal = CqueryReceiptFailure::section(
        CRATE_INFO_FIELD_SECTION,
        GraphReceiptError::Limit(GraphReceiptLimit::Bytes),
    );
    assert_eq!(early, CqueryCommandError::infrastructure(refusal));
    assert!(stderr.is_empty());
}

#[test]
fn cquery_sidecar_reports_exact_visit_refusal_without_a_digest() {
    let stderr = cquery_graph_sidecar(|stderr| {
        append_cquery_graph_receipt(stderr, |_| {
            let mut edges = CqueryReceiptSection::new(
                RETAINED_EDGES_SECTION,
                GraphReceiptLimits::new(1, 2, 1024, 4),
            )?;
            edges.record(1, |row| row.field(1, |value| value.u32(0)))?;
            unreachable!("the scalar exceeds the writer visit allowance")
        })
    });
    let rows = stderr
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0]["slug_graph_coverage"]["configured_graph_receipt_unprojected"],
        1
    );
    assert_eq!(
        rows[1]["slug_graph_receipt_refusal"]["message"],
        format!(
            "cquery receipt {RETAINED_EDGES_SECTION}: graph receipt limit exceeded (Visits) (writer visits 2/2)"
        )
    );
}

#[test]
fn crate_info_shapes_distinguish_target_label_absent_and_empty_roots() {
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisTargetIdentity;
    use slug_build_api_v2::ConfiguredTargetValue;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::ProviderCollection;

    let label = CanonicalLabel::parse("@@//:data").unwrap();
    let target = AnalysisValue::configured_target(ConfiguredTargetValue::new(
        AnalysisTargetIdentity::null(label.clone()),
        ProviderCollection::from_values(Vec::new(), false).unwrap(),
    ));
    let root = |leaf| {
        AnalysisValue::depset(
            AnalysisDepset::new(DepsetOrder::Default, vec![leaf], Vec::new()).unwrap(),
        )
    };
    let first = ProviderOccurrence::new(
        rust_crate_info_identity(),
        [
            ("compile_data_targets", root(target)),
            ("aliases", AnalysisValue::dictionary([]).unwrap()),
            (
                "deps",
                AnalysisValue::depset(AnalysisDepset::empty(DepsetOrder::Default)),
            ),
        ],
    );
    let second = ProviderOccurrence::new(
        rust_crate_info_identity(),
        [("compile_data_targets", root(AnalysisValue::label(label)))],
    );
    let mut shapes = CrateInfoShapes::default();
    shapes.record(&first);
    shapes.record(&second);
    let mut stderr = String::new();
    shapes.write_stderr(&mut stderr);
    let json: serde_json::Value = serde_json::from_str(&stderr).unwrap();
    let census = &json["slug_graph_crate_info_shapes"];
    assert_eq!(census["native_carriers"], 2);
    assert_eq!(census["fields"]["compile_data_targets"]["target_depset"], 1);
    assert_eq!(census["fields"]["compile_data_targets"]["label_depset"], 1);
    assert_eq!(census["fields"]["aliases"]["native_empty_dict"], 1);
    assert_eq!(census["fields"]["deps"]["native_empty_depset"], 1);
    assert_eq!(census["fields"]["deps"]["absent"], 1);
    assert_eq!(census["fields"]["proc_macro_deps"]["absent"], 2);
    assert!(!stderr.contains("@@//:data"));
}

#[test]
fn terminal_shape_ranks_preserve_family_order_and_full_sparse_fallback() {
    let capacity = (TERMINAL_SHAPE_WORDS * TerminalShapes::PER_WORD) as u16;
    let mut dense = TerminalShapes::new([7, capacity - 7]);
    assert!(!dense.has_family(0));
    assert!(!dense.has_family(1));
    assert_eq!(dense.dense_count(0), Some(7));
    assert_eq!(dense.dense_count(1), Some(usize::from(capacity - 7)));
    for (family, rank, reason) in [
        (0, 6, SHAPE_WORK_LIMIT),
        (1, 0, DEFINITION_LIMIT),
        (1, 1, SHAPE_WORK_LIMIT),
        (1, usize::from(capacity - 8), DEFINITION_LIMIT),
    ] {
        assert!(dense.record(family, 9, Some(rank), reason));
        assert_eq!(dense.dense_refusal(family, rank), Some(reason));
    }
    assert_eq!(dense.dense_refusal(0, 0), None);
    assert_eq!(dense.dense_refusal(0, 6), Some(SHAPE_WORK_LIMIT));
    assert_eq!(dense.dense_refusal(1, 0), Some(DEFINITION_LIMIT));
    assert!(!dense.record(0, 4, Some(4), "cc_info_unadmitted_payload"));
    assert_eq!(dense.dense_refusal(0, 4), None);

    let legacy = TERMINAL_SHAPE_WORDS;
    let mut capped = TerminalShapes::new([(legacy + 1) as u16, 1]);
    // The old arrival cap is independent of replay's reverse rank order.
    for rank in (1..=legacy).rev() {
        assert!(capped.record(0, rank, Some(rank), SHAPE_WORK_LIMIT));
    }
    assert!(!capped.record(0, 0, Some(0), DEFINITION_LIMIT));
    assert_eq!(capped.dense_refusal(0, 0), None);
    assert!(capped.record(1, 0, Some(0), DEFINITION_LIMIT));
    assert!(capped.has_family(0));
    assert!(capped.has_family(1));

    let mut ranks = Some(2);
    assert_eq!(previous_terminal_rank(&mut ranks, || false), None);
    assert_eq!(previous_terminal_rank(&mut ranks, || true), Some(1));
    assert_eq!(previous_terminal_rank(&mut ranks, || false), None);
    assert_eq!(previous_terminal_rank(&mut ranks, || true), Some(0));
    assert_eq!(ranks, Some(0));

    let mut sparse = TerminalShapes::new([capacity, 1]);
    assert_eq!(sparse.dense_count(0), None);
    assert!(!sparse.record(1, 1, None, DEFINITION_LIMIT));
    let baseline = TERMINAL_SHAPE_WORDS - 2;
    for node in 0..baseline {
        assert!(sparse.record(0, node, None, SHAPE_WORK_LIMIT));
    }
    sparse.end_baseline();
    assert!(sparse.record(0, baseline, None, SHAPE_WORK_LIMIT));
    sparse.end_primary();
    let last = TOPOLOGY_NODES - 1;
    assert!(sparse.record(0, last, None, DEFINITION_LIMIT));
    assert!(!sparse.record(0, last - 1, None, DEFINITION_LIMIT));
    let [initial, primary, final_round] = sparse.sparse_cohorts();
    assert_eq!(initial.len(), baseline);
    assert_eq!(primary, [baseline as u16]);
    assert_eq!(final_round, [last as u16 | TerminalShapes::DEFINITION_REFUSAL]);
}

#[test]
fn pending_build_info_coordinates_keep_dag_priority_and_the_prepaid_bound() {
    use BuildInfoRetry::*;

    let mut pending = PendingBuildInfos::new();
    pending.push(0, OrdinalEntries).unwrap();
    assert!(pending.push_early_work(2, BuildInfoRefusal::CompileDataWork).unwrap());
    pending.push(3, Transitive).unwrap();
    pending.push(4, OrdinalEntries).unwrap();
    pending.push(6, Transitive).unwrap();
    assert!(pending.push_early_work(TOPOLOGY_NODES as u32 - 1, BuildInfoRefusal::ProviderWork).unwrap());
    assert!(pending.nodes(Transitive).eq([3, 6]));
    assert!(pending.nodes(OrdinalEntries).eq([0, 4]));
    pending.refusals[2] = build_info_refusal_code(BuildInfoRefusal::ProviderWork.reason()).unwrap();
    for (pass, expected) in [
        (TerminalBuildInfoPass::Reference, vec![(3, BuildInfoRefusal::ProviderWork)]),
        (TerminalBuildInfoPass::LateWork, vec![(3, BuildInfoRefusal::ProviderWork)]),
        (TerminalBuildInfoPass::EarlyWork, vec![
            (2, BuildInfoRefusal::CompileDataWork),
            (TOPOLOGY_NODES - 1, BuildInfoRefusal::ProviderWork),
        ]),
    ] {
        let selected = pending.rows[..pending.len].iter().zip(&pending.refusals[..pending.len])
            .filter_map(|(&row, &refusal)| pass.reason(refusal).unwrap()
                .map(|reason| (usize::from(row & !BUILD_INFO_LATE_TAG), reason)));
        assert!(selected.eq(expected.into_iter().map(|(node, refusal)| (node, refusal.reason()))));
    }
    assert_eq!(pending.push(TOPOLOGY_NODES as u32 - 1, OrdinalEntries), Err(PendingBuildInfos::INVALID));
    assert_eq!(pending.push(TOPOLOGY_NODES as u32, Transitive), Err(PendingBuildInfos::INVALID));

    let mut full = PendingBuildInfos::new();
    assert!(full.push_early_work(0, BuildInfoRefusal::CompileDataWork).unwrap());
    assert!(!full.push_early_work(1, BuildInfoRefusal::OptionalFile).unwrap());
    for node in 1..MAX_PENDING_BUILD_INFOS as u32 - 1 {
        full.push(node, OrdinalEntries).unwrap();
    }
    assert!(full.push_early_work(MAX_PENDING_BUILD_INFOS as u32 - 1, BuildInfoRefusal::ProviderWork).unwrap());
    assert!(!full.push_early_work(MAX_PENDING_BUILD_INFOS as u32, BuildInfoRefusal::ProviderWork).unwrap());
    assert_eq!(full.push(MAX_PENDING_BUILD_INFOS as u32, Transitive), Err(PendingBuildInfos::INVALID));
    assert_eq!(full.nodes(OrdinalEntries).count(), MAX_PENDING_BUILD_INFOS - 2);
}

#[test]
fn provider_omission_samples_keep_first_typed_identity_and_refusal() {
    let mut samples = ProviderOmissions::default();
    let first = ProviderIdentity::user(ProviderId::new("@@//:a.bzl", "Same").unwrap());
    let second = ProviderIdentity::user(ProviderId::new("@@//:b.bzl", "Same").unwrap());
    for index in 0..MAX_OMISSION_SAMPLES {
        samples.record(100 + index, 0, &ProviderIdentity::builtin(format!("late{index}")), "late");
    }
    samples.record(4, 0, &first, "missing_codec");
    samples.record(2, 1, &first, "missing_codec");
    samples.record(2, 2, &second, "missing_codec");
    samples.record(3, 0, &first, "native_wrapper");
    let oversized = "x".repeat(MAX_OMISSION_IDENTITY_BYTES + 1);
    samples.record(0, 0, &ProviderIdentity::builtin(oversized.as_str()), "oversize");
    let dep_info = ProviderIdentity::user(
        ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "DepInfo").unwrap(),
    );
    samples.record(900, 0, &dep_info, "dep_info_configured_target_payload");
    samples.record(901, 0, &dep_info, "cc_info_definition_limit");
    samples.record(902, 0, &dep_info, "rust_info_prior_source_optional_limit");
    for (coordinate, reason) in [
        (920, "cc_info_occurrence_work_limit"),
        (921, "dep_info_build_info_shape_or_proof_limit"),
        (922, "unlisted_reason"),
    ] {
        samples.record_terminal_dep_info_other(reason);
        samples.record(coordinate, 0, &dep_info, reason);
    }
    samples.record_terminal_dep_info_other(DEFINITION_LIMIT);
    let cc_info = ProviderIdentity::user(
        ProviderId::new("@@rules_cc+//cc/private:cc_info.bzl", "CcInfo").unwrap(),
    );
    let mut unprojected = 4;
    for (node, outcome) in [
        (912, Err(DEFINITION_LIMIT)),
        (913, Err("cc_info_depset_occurrence_limit")),
        (914, Err("unknown_codec_refusal")),
        (915, Ok(())),
    ] {
        samples.record_terminal_outcome((node, 0), &cc_info, outcome, &mut unprojected);
    }
    assert_eq!(unprojected, 3);
    let foreign_cc_info =
        ProviderIdentity::user(ProviderId::new("@@//:cc_info.bzl", "CcInfo").unwrap());
    samples.record(916, 0, &foreign_cc_info, DEFINITION_LIMIT);
    let allocator = ProviderIdentity::user(
        ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "AllocatorLibrariesImplInfo").unwrap(),
    );
    samples.record_allocator_archive(903, 0, &allocator, AllocatorArchiveRefusal::OrdinalBudget);
    samples.record_allocator_archive(904, 0, &allocator, AllocatorArchiveRefusal::OrdinalBudget);
    samples.record_allocator_archive(905, 0, &allocator, AllocatorArchiveRefusal::MissingOriginal);
    let build_info = ProviderIdentity::user(
        ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "BuildInfo").unwrap(),
    );
    samples.record(906, 0, &build_info, BuildInfoRefusal::CompileDataWork.reason());
    samples.record(907, 0, &build_info, "selected_build_info_late_row_limit");
    samples.record(908, 0, &build_info, "other_unmodeled");
    samples.record_build_info_attempt(909, 0, &build_info, BuildInfoRefusal::OriginalBytes.reason(), false);
    let late = BuildInfoRefusal::OriginalWork;
    assert!(late.retry().is_none());
    let code = build_info_refusal_code(late.reason()).unwrap();
    assert_eq!(TerminalBuildInfoPass::Reference.reason(code).unwrap(), Some(late.reason()));
    assert_eq!(TerminalBuildInfoPass::LateWork.reason(code).unwrap(), None);
    assert_eq!(
        TerminalBuildInfoPass::OriginalWorkReference
            .reason(code)
            .unwrap(),
        None
    );
    assert_eq!(
        TerminalBuildInfoPass::EarlyWork
            .reason(BUILD_INFO_FINAL_REFERENCE)
            .unwrap(),
        None
    );
    assert_eq!(
        TerminalBuildInfoPass::OriginalWorkReference
            .reason(BUILD_INFO_FINAL_REFERENCE)
            .unwrap(),
        Some(late.reason()),
    );
    samples.record(910, 0, &build_info, late.reason());
    samples.record_build_info_attempt(911, 0, &build_info, BuildInfoRefusal::OriginalSlots.reason(), true);
    for index in samples.counts.len()..MAX_OMISSION_COUNT_KINDS {
        samples.record(1_000 + index, 0, &ProviderIdentity::builtin(format!("filler{index}")), "late");
    }
    samples.record(2_000, 0, &ProviderIdentity::builtin("overflow"), "late");
    let structurally_equal = ProviderIdentity::user(ProviderId::new("@@//:a.bzl", "Same").unwrap());
    samples.record(2_001, 0, &structurally_equal, "late");
    samples.proof_work = Some([[11, 0, 0], [19, 6, 3], [23, 8, 4]]);
    let mut index = sealed_crate_fields::LateIndexWork {
        probe_work: 1,
        frame_work: [5, 3],
        ..Default::default()
    };
    index.failed_frames[2][1] = [2, 3, 2];
    samples.late_rust_shape = Some(([9, 4], index));
    samples.terminal_shapes = [
        Some(TerminalShapeProgress {
            opened: true,
            candidates: 6,
            attempted: 6,
            written: 2,
            work: [23, 23],
            definitions: [4, 7, 9],
        }),
        Some(TerminalShapeProgress {
            candidates: 7,
            definitions: [7, 7, 9],
            ..Default::default()
        }),
    ];
    let mut stderr = String::new();
    samples.write_stderr(&mut stderr);
    let envelope: serde_json::Value = serde_json::from_str(&stderr).unwrap();
    let diagnostic = &envelope["slug_graph_omissions"];
    assert_eq!(diagnostic["late_rust_shape"]["frame_work"], serde_json::json!([5, 3]));
    assert_eq!(diagnostic["late_rust_shape"]["probe_work"], 1);
    assert_eq!(diagnostic["late_rust_shape"]["failed_frames"], serde_json::json!({
        "dep_info": {"traversal_limit": [2, 3, 2]},
    }));
    assert_eq!(diagnostic["terminal_shapes"], serde_json::json!({
        "dep_info": {"opened": true, "candidates": 6, "attempted": 6, "written": 2,
            "work": [23, 23], "definitions": [4, 7, 9],
            "other_refusals": {"cc_info_occurrence_work_limit": 1,
                               "dep_info_build_info_shape_or_proof_limit": 1, "other": 1}},
        "cc_info": {"opened": false, "candidates": 7, "attempted": 0, "written": 0,
            "work": [0, 0], "definitions": [7, 7, 9]},
    }));
    let rows = diagnostic["samples"].as_array().unwrap();
    assert_eq!(rows.len(), MAX_OMISSION_SAMPLES);
    assert_eq!(rows[0]["node"], 2);
    assert_eq!(rows[0]["source"], "@@//:a.bzl");
    assert_eq!(rows[1]["source"], "@@//:b.bzl");
    assert_eq!(rows[2]["reason"], "native_wrapper");
    assert_eq!(diagnostic["oversize_identity_skipped"], true);
    assert_eq!(
        diagnostic["proof_work"],
        serde_json::json!({
            "before_cc": [11, 0, 0],
            "before_dep_info": [19, 6, 3],
            "after_source_targets": [23, 8, 4],
        })
    );
    assert_eq!(
        diagnostic["dep_info_refusals"],
        serde_json::json!({
            "dep_info_configured_target_payload": 1,
            "dep_info_unadmitted_schema": 0,
            "dep_info_unadmitted_child_role": 0,
            "cc_info_definition_limit": 1,
            "cc_info_occurrence_ordinal_limit": 0,
            "cc_info_traversal_work_limit": 0,
            "other": 4,
        })
    );
    assert_eq!(
        diagnostic["cc_info_refusals"],
        serde_json::json!({
            "cc_info_definition_limit": 1,
            "cc_info_depset_occurrence_limit": 1,
            "other": 1,
        }),
    );
    assert_eq!(
        diagnostic["allocator_archive_refusals"],
        serde_json::json!({
            "allocator_archive_schema": 0,
            "allocator_archive_missing_original": 1,
            "allocator_archive_native_file": 0,
            "allocator_archive_ordinal_budget": 2,
            "allocator_archive_ordinal_unavailable": 0,
            "allocator_archive_ordinal_entries": 0,
            "allocator_archive_late_configuration": 0,
            "allocator_archive_late_receipt_limit": 0,
        })
    );
    assert_eq!(
        diagnostic["build_info_refusals"],
        serde_json::json!({
            "build_info_compile_data_work": 1,
            "build_info_original_budget": 3,
            "selected_build_info_late_row_limit": 1,
            "other": 1,
        }),
    );
    assert_eq!(diagnostic["build_info_original_budget_causes"], serde_json::json!([1, 1, 1, 0, 1, 1]));
    let counts = &diagnostic["counts"];
    assert_eq!(counts["outside_slots"], 1);
    assert_eq!(counts["oversize"], 1);
    let counted = counts["rows"].as_array().unwrap();
    assert_eq!(counted.len(), MAX_OMISSION_COUNT_KINDS);
    assert_eq!(counted.iter().find(|row| row["source"] == "@@//:a.bzl").unwrap()["count"], 4);
    assert_eq!(counted.iter().find(|row| row["source"] == "@@//:b.bzl").unwrap()["count"], 1);
    assert_eq!(
        counted.iter().find(|row| row["name"] == "AllocatorLibrariesImplInfo").unwrap()["count"],
        3
    );
}

#[test]
fn configuration_receipt_reuses_only_equal_complete_bytes() {
    let mut configurations = ReceiptConfigurations::default();
    let first: Arc<[u8]> = Arc::from(b"opt".as_slice());
    let equal: Arc<[u8]> = Arc::from(b"opt".as_slice());
    let distinct: Arc<[u8]> = Arc::from(b"dbg".as_slice());
    assert!(!Arc::ptr_eq(&first, &equal));
    assert_eq!(configurations.register(&first).unwrap(), 0);
    let sealed = configurations.finish(GraphReceiptVerb::Cquery).unwrap();
    let same_backing: Arc<[u8]> = Arc::from(b"opt".as_slice());
    assert!(!Arc::ptr_eq(&same_backing, &first));
    assert_eq!(configurations.admitted_id(&same_backing).unwrap(), 0);
    assert_eq!(
        configurations.admitted_id(&distinct),
        Err(GraphReceiptError::Unsupported(CC_INFO_CONFIGURATION_UNAVAILABLE)),
    );
    assert_eq!(configurations.finish(GraphReceiptVerb::Cquery).unwrap(), sealed);
    let first_work = configurations.work_bytes;
    assert_eq!(configurations.register(&first).unwrap(), 0);
    assert_eq!(configurations.work_bytes, first_work);
    assert_eq!(configurations.register(&equal).unwrap(), 0);
    assert!(configurations.work_bytes > first_work);
    assert_eq!(configurations.register(&distinct).unwrap(), 1);
    assert_eq!(
        configurations
            .finish(GraphReceiptVerb::Cquery)
            .unwrap()
            .rows,
        2
    );
}

#[test]
fn cquery_section_refusal_retains_first_writer_visit_count() {
    let mut writer = CqueryReceiptSection::new(
        FILTERED_TOPOLOGY_SECTION,
        GraphReceiptLimits::new(2, 2, 4_096, 4),
    )
    .unwrap();
    let refusal = writer
        .record(1, |row| row.field(1, |value| value.u32(7)))
        .unwrap_err();
    assert_eq!(
        refusal.cause,
        GraphReceiptError::Limit(GraphReceiptLimit::Visits)
    );
    assert_eq!(refusal.visits, Some(("writer", 2, 2)));
    assert_eq!(
        writer.finish().unwrap_err().to_string(),
        refusal.to_string()
    );
}

#[test]
fn cquery_filtered_receipt_binds_raw_slots_and_the_retained_topology() {
    let capture = |nodes: &[(usize, &[usize])], retained_tag, config| {
        let limits = GraphReceiptLimits::new(4, 32, 4_096, 8);
        let mut retained =
            GraphReceiptWriter::new(GraphReceiptVerb::Cquery, RETAINED_EDGES_SECTION, limits)
                .unwrap();
        retained.record(retained_tag, |_| Ok(())).unwrap();
        let retained = retained.finish().unwrap();
        let mut filtered = CqueryReceiptSection::new(FILTERED_TOPOLOGY_SECTION, limits).unwrap();
        let mut words = FilteredTopologyWords::new();
        for &(node, ordinals) in nodes {
            words.write_node(&mut filtered, node, ordinals.len(), ordinals.iter().copied()).unwrap();
        }
        words.flush(&mut filtered).unwrap();
        write_filtered_topology_anchor(&mut filtered, &retained, &[Arc::from([config])]).unwrap();
        filtered.finish().unwrap()
    };
    let nodes = [(0, &[0, 3, 4][..]), (1, &[][..]), (2, &[3][..])];
    let small = capture(&nodes, 1, 7);
    for changed in [
        capture(&[(0, &[0, 3, 5]), nodes[1], nodes[2]], 1, 7),
        capture(&[(0, &[0, 4, 3]), nodes[1], nodes[2]], 1, 7),
        capture(&[(0, &[0, 3, 3, 4]), nodes[1], nodes[2]], 1, 7),
        capture(&[(3, &[0, 3, 4]), nodes[1], nodes[2]], 1, 7),
        capture(&[nodes[0], nodes[2]], 1, 7),
        capture(&[nodes[0], nodes[2], nodes[1]], 1, 7),
        capture(&nodes, 2, 7),
        capture(&nodes, 1, 8),
    ] {
        assert_ne!(small.sha256, changed.sha256);
    }

    // A fourth header word exactly finishes a chunk. One more edge in the
    // first node moves the next node's count into the second chunk.
    let mut ordinals: Vec<_> = (0..FILTERED_TOPOLOGY_CHUNK_WORDS - 4).collect();
    let full = capture(&[(0, &ordinals), (1, &[])], 1, 7);
    assert_eq!((full.rows, full.visits), (small.rows, small.visits));
    ordinals.push(FILTERED_TOPOLOGY_CHUNK_WORDS - 4);
    let split = capture(&[(0, &ordinals), (1, &[])], 1, 7);
    assert_eq!((split.rows, split.visits), (full.rows + 1, full.visits + 3));
    assert_eq!(split.encoded_bytes, full.encoded_bytes + 4 + 16);
    assert_ne!(full.sha256, split.sha256);
}

#[test]
fn cquery_packed_node_key_preserves_full_identity_under_the_visit_cap() {
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;

    let make_label = |spelling, mapping| {
        ApparentLabel::parse(spelling)
            .unwrap()
            .resolve(&RepositoryMapping::new(
                RepositoryMappingId::new(mapping).unwrap(),
            ))
    };
    let target = make_label("//pkg:node", "target");
    let platform = make_label("//platforms:exec", "one");
    let other = make_label("//platforms:exec", "two");
    let capture = |label: &CanonicalLabel, target, visits| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "packed_node_test",
            GraphReceiptLimits::new(1, visits, 4096, 12),
        )?;
        writer.record(1, |row| {
            row.field(1, |value| write_packed_node_key(value, label, target))
        })?;
        writer.finish()
    };
    let bare = capture(&target, Some((0, true, None)), 3).unwrap();
    assert_eq!(bare.visits, 3);
    for changed in [
        capture(&target, None, 3),
        capture(&target, Some((1, true, None)), 3),
        capture(&target, Some((0, false, None)), 3),
        capture(&make_label("//pkg:node", "other"), Some((0, true, None)), 3),
        capture(
            &make_label("//pkg:node2", "target"),
            Some((0, true, None)),
            3,
        ),
        capture(&target, Some((0, true, Some(&platform))), 7),
    ] {
        assert_ne!(changed.unwrap().sha256, bare.sha256);
    }
    assert_eq!(
        capture(&target, Some((0, true, None)), 2).unwrap_err(),
        GraphReceiptError::Limit(GraphReceiptLimit::Visits),
    );
    assert_ne!(
        capture(&target, Some((0, true, Some(&platform))), 7)
            .unwrap()
            .sha256,
        capture(&target, Some((0, true, Some(&other))), 7)
            .unwrap()
            .sha256,
    );
}

#[test]
fn cquery_edge_receipt_distinguishes_a_repeated_attribute_slot() {
    let digest = |index, target, endpoint, attribute: &str, hidden| {
        let mut configurations = ReceiptConfigurations::default();
        let target = ConfiguredNodeKey::null(CanonicalLabel::parse(target).unwrap());
        let edge = ConfiguredEdge::new(
            target,
            ConfiguredEdgeKind::Attribute {
                attribute: attribute.into(),
                index,
                hidden,
                dependency: ConfiguredAttributeDependency::Target,
            },
        );
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "edge_test",
            GraphReceiptLimits::new(1, 128, 4_096, 12),
        )
        .unwrap();
        writer
            .record(1, |row| {
                row.field(1, |value| write_edge(value, &edge, endpoint, &mut configurations))
            })
            .unwrap();
        writer.finish().unwrap()
    };
    let full = digest(1, "@@//:leaf", None, "deps", false);
    let selected = digest(1, "@@//:leaf", Some(0), "deps", false);
    assert_eq!(selected.visits, 3);
    assert!(selected.visits < full.visits);
    assert_ne!(selected.sha256, full.sha256);
    for changed in [
        digest(2, "@@//:leaf", Some(0), "deps", false),
        digest(1, "@@//:leaf", Some(1), "deps", false),
        digest(1, "@@//:leaf", Some(0), "deps", true),
        digest(1, "@@//:leaf", Some(0), "data", false),
    ] {
        assert_ne!(selected.sha256, changed.sha256);
    }
    assert_ne!(full.sha256, digest(1, "@@//:other", None, "deps", false).sha256);
}

#[test]
fn cquery_selected_edge_kinds_pack_one_value_without_merging_typed_fields() {
    use ConfiguredEdgeKind::*;
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;

    let capture = |kind, visits| {
        let target = ConfiguredNodeKey::null(CanonicalLabel::parse("@@//:leaf").unwrap());
        let edge = ConfiguredEdge::new(target, kind);
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "edge_test",
            GraphReceiptLimits::new(1, visits, 4_096, 12),
        )
        .unwrap();
        writer.record(1, |row| {
            row.field(1, |value| {
                write_edge(value, &edge, Some(0), &mut ReceiptConfigurations::default())
            })
        })?;
        writer.finish()
    };
    let attribute = |name: &str, index, hidden, dependency| Attribute {
        attribute: name.into(),
        index,
        hidden,
        dependency,
    };
    let exec = |name, index, hidden, group| {
        attribute(
            name,
            index,
            hidden,
            ConfiguredAttributeDependency::Exec(group),
        )
    };
    let label = CanonicalLabel::parse("@@//pkg:tool").unwrap();
    let mapped = ApparentLabel::parse("//pkg:tool")
        .unwrap()
        .resolve(&RepositoryMapping::new(
            RepositoryMappingId::new("map").unwrap(),
        ));
    assert_eq!(label.to_string(), mapped.to_string());
    let mut digests = std::collections::BTreeSet::new();
    for kind in [
        attribute("ab", 0, false, ConfiguredAttributeDependency::Target),
        AliasActual { rule_class: None },
        AliasActual {
            rule_class: Some("".into()),
        },
        GeneratedBy,
        Source,
        DeclaringVisibility,
        PackageDefaultVisibility,
        PackageGroupInclude { index: 0 },
        PackageGroupInclude { index: 1 },
        ToolchainRequirement,
        SelectedToolchainImplementation,
        CandidateExecutionPlatform { index: 0 },
        HostPlatform,
        PlatformConstraint { index: 0 },
        ConstraintSetting,
        FunctionTransitionAllowlist,
        SelectorCondition,
        exec("ab", 0, false, ConfiguredExecGroup::Default),
        exec("ab", 0, false, ConfiguredExecGroup::Named("".into())),
        exec("ab", 0, false, ConfiguredExecGroup::Named("c".into())),
        exec("a", 0, false, ConfiguredExecGroup::Named("bc".into())),
        exec("ab", 1, false, ConfiguredExecGroup::Named("c".into())),
        exec("ab", 0, true, ConfiguredExecGroup::Named("c".into())),
        exec(
            "ab",
            0,
            false,
            ConfiguredExecGroup::automatic(label.clone()),
        ),
        exec(
            "ab",
            0,
            false,
            ConfiguredExecGroup::automatic(mapped.clone()),
        ),
    ] {
        let digest = capture(kind, 3).unwrap();
        assert_eq!(digest.visits, 3);
        assert!(digests.insert(digest.sha256));
    }
    assert_eq!(
        capture(Source, 2).unwrap_err(),
        GraphReceiptError::Limit(GraphReceiptLimit::Visits),
    );

    let starlark = |outputs, exec_group| {
        attribute(
            "ab",
            0,
            false,
            ConfiguredAttributeDependency::Starlark {
                outputs,
                exec_group,
            },
        )
    };
    let ordered = Arc::from([label.clone(), mapped.clone()]);
    let retained = capture(starlark(Arc::clone(&ordered), None), 128).unwrap();
    assert!(retained.visits > 3);
    for kind in [
        starlark(Arc::from([mapped, label.clone()]), None),
        starlark(Arc::from([label.clone(), label]), None),
        starlark(ordered, Some(ConfiguredExecGroup::Default)),
    ] {
        assert_ne!(retained.sha256, capture(kind, 128).unwrap().sha256);
    }
}

#[test]
fn run_environment_receipt_preserves_native_order_and_inherited_multiplicity() {
    use compact_str::CompactString;

    let capture = |info: &RunEnvironmentInfo, slot| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            PROVIDER_IDENTITY_SECTION,
            GraphReceiptLimits::new(1, 128, 4096, 12),
        )
        .unwrap();
        write_run_environment_payload(&mut writer, 3, slot, info).unwrap();
        writer.finish().unwrap().sha256
    };
    let info = |pairs: [(&str, &str); 2], inherited: &[&str]| {
        RunEnvironmentInfo::new(
            pairs
                .into_iter()
                .map(|(key, value)| (CompactString::new(key), CompactString::new(value)))
                .collect(),
            inherited
                .iter()
                .map(|name| (*name).into())
                .collect::<Vec<_>>()
                .into(),
        )
    };
    let order = [("Z", "1"), ("A", "2")];
    let names = ["B", "A", "B"];
    let original = info(order, &names);
    let equal = info(order, &names);
    assert_eq!(original, equal);
    let digest = capture(&original, 7);
    assert_eq!(digest, capture(&equal, 7));
    assert_ne!(digest, capture(&equal, 8));
    for changed in [
        info([order[1], order[0]], &names),
        info(order, &["A", "B", "B"]),
        info(order, &["B", "A"]),
        info([("Z", "3"), order[1]], &names),
    ] {
        assert_ne!(original, changed);
        assert_ne!(digest, capture(&changed, 7));
    }
}

#[test]
fn output_group_receipt_credits_only_exact_native_roots() -> Result<(), GraphReceiptError> {
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::WorkspaceStatusArtifacts;
    use slug_workspace_v2::NormalizedAbsolutePath;

    let capture = |groups: OutputGroupInfo| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            OUTPUT_GROUP_ROOT_SECTION,
            GraphReceiptLimits::new(1, 128, 4_096, 12),
        )?;
        let mut artifacts = ArtifactDepsets::new()?;
        let complete = write_output_group_roots(&mut writer, &mut artifacts, 0, 0, &groups)?;
        Ok::<_, GraphReceiptError>((
            complete,
            writer.finish()?,
            artifacts
                .finish(&mut ReceiptConfigurations::default())
                .map_err(|failure| failure.cause)?,
        ))
    };
    let root = |files: Vec<_>| {
        AnalysisDepset::new(DepsetOrder::Default, files, Vec::new()).unwrap()
    };
    let source = |name| {
        AnalysisValue::artifact(AnalysisArtifact::Source(CanonicalLabel::parse(name).unwrap()))
    };
    let empty = AnalysisDepset::empty(DepsetOrder::Default);
    let (complete, _, artifact_rows) =
        capture(OutputGroupInfo::new(std::iter::empty::<(&str, AnalysisDepset)>()).unwrap())?;
    assert!(complete);
    assert_eq!(artifact_rows.rows, 0);

    let ordered = root(vec![source("@@//:a"), source("@@//:b")]);
    let reversed = root(vec![source("@@//:b"), source("@@//:a")]);
    let (complete, group_rows, artifact_rows) = capture(
        OutputGroupInfo::new([("files", ordered.clone()), ("empty", empty.clone())]).unwrap(),
    )?;
    assert!(complete);
    assert_eq!(artifact_rows.rows, 2);
    let (_, _, reversed_rows) =
        capture(OutputGroupInfo::new([("empty", empty), ("files", reversed)]).unwrap())?;
    assert_ne!(artifact_rows.sha256, reversed_rows.sha256);

    let status = WorkspaceStatusArtifacts::new(
        NormalizedAbsolutePath::new(std::env::current_dir().unwrap()).unwrap(),
    );
    let unsupported = root(vec![AnalysisValue::artifact(AnalysisArtifact::WorkspaceStatus(
        status.stable().clone(),
    ))]);
    let (complete, refused_rows, admitted_rows) =
        capture(OutputGroupInfo::new([("empty", unsupported), ("files", ordered)]).unwrap())?;
    assert!(!complete);
    assert_ne!(group_rows.sha256, refused_rows.sha256);
    assert_eq!(admitted_rows.rows, 1);
    Ok(())
}

#[test]
fn crate_receipt_shares_only_exact_ordered_schemas_and_collection_occurrences() {
    use slug_build_api_v2::published_value::PublishedNode;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;

    #[derive(Debug)]
    struct Originals;
    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn root_count(&self) -> usize {
            1
        }

        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
    }

    let ordered = [("owner", 0), ("name", 1)];
    let fields = |rows: [(&str, i64); 2]| {
        rows.into_iter()
            .map(|(name, number)| (CompactString::new(name), AnalysisValue::integer(number)))
            .collect::<SmallMap<_, _>>()
    };
    let first_fields = fields(ordered);
    let equal_fields = fields([("owner", 2), ("name", 3)]);
    let reversed_fields = fields([ordered[1], ordered[0]]);
    let (mut collections, mut schemas) = crate_receipt_memos().unwrap();
    let limits = GraphReceiptLimits::new(20, 256, 4_096, 10);
    let mut writer =
        GraphReceiptWriter::new(GraphReceiptVerb::Cquery, "crate_memo_test", limits).unwrap();
    let mut configs = ReceiptConfigurations::default();
    let list = AnalysisValue::list(vec![AnalysisValue::string("flag")]);
    let distinct = AnalysisValue::list(vec![AnalysisValue::string("flag")]);
    let empty = AnalysisValue::list(Vec::new());

    let mut builder = PublishedValueArenaBuilder::new();
    let root = builder.reserve().unwrap();
    let edges = builder.append_edges(&[]).unwrap();
    builder.set_node(root, PublishedNode::List(edges)).unwrap();
    builder
        .set_original_slot(root, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    let arena = builder.seal(Arc::new(Originals)).unwrap();
    let original_list = || {
        AnalysisValue::with_original_origin(
            AnalysisValue::list(Vec::new()),
            arena.value(root).unwrap(),
        )
        .unwrap()
    };
    let original_first = original_list();
    let original_second = original_list();
    let mut write_collection = |name, field| {
        let before = writer.visit_usage().0;
        writer
            .record(1, |row| {
                row.field(1, |value| {
                    write_crate_collection(value, name, field, &mut configs, &mut collections)
                })
            })
            .unwrap();
        writer.visit_usage().0 - before
    };
    let first = write_collection("cfgs", &list);
    assert!(write_collection("cfgs", &list) < first);
    assert_eq!(write_collection("cfgs", &distinct), first);
    let empty_definition = write_collection("cfgs", &empty);
    assert_eq!(write_collection("rustc_env_files", &empty), empty_definition);
    assert!(write_collection("rustc_env_files", &empty) < empty_definition);
    assert_eq!(write_collection("cfgs", &original_first), empty_definition);
    assert!(write_collection("cfgs", &original_second) < empty_definition);
    assert_eq!(collections.len(), 4);

    let mut write_schema = |fields, remaining| {
        let before = writer.visit_usage().0;
        writer
            .record(2, |row| {
                row.field(1, |value| {
                    write_crate_field_schema(value, CrateFieldSchema { fields, remaining }, &mut schemas)
                })
            })
            .unwrap();
        writer.visit_usage().0 - before
    };
    let definition = write_schema(&first_fields, 0);
    assert!(write_schema(&equal_fields, 0) < definition);
    assert_eq!(write_schema(&reversed_fields, 0), definition);
    assert_eq!(write_schema(&first_fields, 1), definition);
    assert_eq!(schemas.len(), 3);
}

#[test]
fn compact_crate_file_keeps_plain_and_original_roles_at_exact_visit_boundaries() {
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let configuration = SlugConfiguration::default_target(&host).unwrap();
    let root = DerivedArtifactRoot::bin(configuration.clone()).unwrap();
    let owner = AnalysisConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//pkg:rule").unwrap(),
        configuration.canonical_bytes_backing().clone(),
    );
    let make = |owner, kind| AnalysisArtifact::Derived {
        owner,
        output: ActionOutput::new(root.clone(), "pkg/out", kind),
    };
    let capture = |artifact, occurrence, visits| {
        let mut configs = ReceiptConfigurations::default();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "crate_file_test",
            GraphReceiptLimits::new(1, visits, 4096, 12),
        )?;
        writer.record(1, |row| {
            row.field(1, |value| {
                write_crate_artifact(value, artifact, &mut configs, occurrence)
            })
        })?;
        writer.finish()
    };
    let file = make(owner.clone(), ActionOutputKind::File);
    let plain = capture(&file, None, 3).unwrap();
    let original = capture(&file, Some(u32::MAX), 3).unwrap();
    assert_eq!(plain.visits, 3);
    assert_ne!(plain.sha256, original.sha256);
    assert_eq!(
        capture(&file, None, 2).unwrap_err(),
        GraphReceiptError::Limit(GraphReceiptLimit::Visits),
    );

    let platform_file = |mapping| {
        let mapping = RepositoryMapping::new(RepositoryMappingId::new(mapping).unwrap());
        let platform = ApparentLabel::parse("//tools:platform")
            .unwrap()
            .resolve(&mapping);
        make(
            owner
                .clone()
                .with_toolchain_execution_platform(Arc::new(platform)),
            ActionOutputKind::File,
        )
    };
    let left = platform_file("left");
    let right = platform_file("right");
    let with_platform = capture(&left, None, 5).unwrap();
    assert_eq!(with_platform.visits, 5);
    assert_ne!(plain.sha256, with_platform.sha256);
    assert_ne!(
        with_platform.sha256,
        capture(&right, None, 5).unwrap().sha256
    );
    assert_eq!(
        capture(&left, None, 4).unwrap_err(),
        GraphReceiptError::Limit(GraphReceiptLimit::Visits),
    );

    let src = AnalysisArtifact::Source(CanonicalLabel::parse("@@//pkg:out").unwrap());
    assert_eq!(capture(&src, None, 3).unwrap().visits, 3);
    assert_ne!(
        capture(&src, None, 3).unwrap().sha256,
        capture(&src, Some(u32::MAX), 3).unwrap().sha256,
    );
    let tree = make(owner, ActionOutputKind::Directory);
    assert!(matches!(
        capture(&tree, None, 3),
        Err(GraphReceiptError::Unsupported(_))
    ));
    assert!(capture(&tree, Some(u32::MAX), 3).is_ok());
}

#[test]
fn crate_info_receipt_distinguishes_edition_and_exact_output_owner() {
    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::DepsetOrder;
    use slug_build_api_v2::DerivedArtifactRoot;
    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let configuration = SlugConfiguration::default_target(&host).unwrap();
    let output = ActionOutput::new(
        DerivedArtifactRoot::bin(configuration.clone()).unwrap(),
        "pkg/probe",
        ActionOutputKind::File,
    );
    let digest = |edition: &str, output_owner: &str, data_path: &str, cfg: &str| {
        let data = AnalysisDepset::new(
            DepsetOrder::Default,
            vec![AnalysisValue::artifact(AnalysisArtifact::Source(
                CanonicalLabel::parse(data_path).unwrap(),
            ))],
            Vec::new(),
        )
        .unwrap();
        let provider = ProviderOccurrence::new(
            rust_crate_info_identity(),
            [
                (
                    "owner",
                    AnalysisValue::label(CanonicalLabel::parse("@@//pkg:probe").unwrap()),
                ),
                ("name", AnalysisValue::string("probe")),
                ("type", AnalysisValue::string("bin")),
                ("edition", AnalysisValue::string(edition)),
                (
                    "root",
                    AnalysisValue::artifact(AnalysisArtifact::Source(
                        CanonicalLabel::parse("@@//pkg:main.rs").unwrap(),
                    )),
                ),
                (
                    "output",
                    AnalysisValue::artifact(AnalysisArtifact::Derived {
                        owner: AnalysisConfiguredTargetKey::new(
                            CanonicalLabel::parse(output_owner).unwrap(),
                            configuration.canonical_bytes_backing().clone(),
                        ),
                        output: output.clone(),
                    }),
                ),
                ("data", AnalysisValue::depset(data)),
                (
                    "cfgs",
                    AnalysisValue::list(vec![AnalysisValue::string(cfg)]),
                ),
                ("metadata", AnalysisValue::none()),
                ("root_path", AnalysisValue::string("")),
                ("is_test", AnalysisValue::boolean(false)),
                (
                    "deps",
                    AnalysisValue::depset(AnalysisDepset::empty(DepsetOrder::Default)),
                ),
            ],
        );
        let mut configurations = ReceiptConfigurations::default();
        let mut artifact_depsets = ArtifactDepsets::new().unwrap();
        let (mut crate_collections, mut crate_schemas) = crate_receipt_memos().unwrap();
        let mut sealed_crate_fields = sealed_crate_fields::SealedCrateFields::default();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "crate_info_test",
            GraphReceiptLimits::new(1, 256, 4096, 12),
        )
        .unwrap();
        writer
            .record(1, |row| {
                row.field(1, |value| {
                    write_crate_info_fields(
                        value,
                        &provider,
                        &mut configurations,
                        &mut artifact_depsets,
                        &mut crate_collections,
                        &mut crate_schemas,
                        &mut sealed_crate_fields,
                        &mut RequiredCrateProof::default(),
                    )
                })
            })
            .unwrap();
        (
            writer.finish().unwrap().sha256,
            artifact_depsets.finish(&mut configurations).unwrap().sha256,
        )
    };
    let first = digest("2024", "@@//pkg:probe", "@@//pkg:data", "flag-a");
    assert_eq!(
        first,
        digest("2024", "@@//pkg:probe", "@@//pkg:data", "flag-a")
    );
    assert_ne!(
        first.0,
        digest("2021", "@@//pkg:probe", "@@//pkg:data", "flag-a").0
    );
    assert_ne!(
        first.0,
        digest("2024", "@@other+//pkg:probe", "@@//pkg:data", "flag-a").0
    );
    assert_ne!(
        first.1,
        digest("2024", "@@//pkg:probe", "@@//pkg:changed", "flag-a").1
    );
    assert_ne!(
        first.0,
        digest("2024", "@@//pkg:probe", "@@//pkg:data", "flag-b").0
    );
}
