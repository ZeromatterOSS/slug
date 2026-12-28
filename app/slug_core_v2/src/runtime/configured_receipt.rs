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
use sealed_crate_fields::MAX_PENDING_BUILD_INFOS;
use sealed_crate_fields::SHAPE_WORK_LIMIT;
use sealed_crate_fields::SourceOriginalGate;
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

fn selected_pending_blocks(pending: &PendingProofs, selected_nodes: usize) -> &[u64] {
    // Pending bits come from the admitted selected-node roster, in its order.
    &pending[..selected_nodes.div_ceil(u64::BITS as usize)]
}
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
    BUILD_INFO_LATE_REFUSALS
        .into_iter()
        .chain(BuildInfoRefusal::NAMES)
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
        self.rows[..self.len]
            .iter()
            .zip(&self.refusals[..self.len])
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
        let reason = build_info_pending_refusal_names()
            .nth(usize::from(code))
            .ok_or(PendingBuildInfos::INVALID)?;
        Ok(
            (self == Self::Reference || BuildInfoRefusal::is_work_refusal(reason))
                .then_some(reason),
        )
    }
}

// Keep the existing sparse DepInfo capacity when the actual selected
// provider ranks do not fit the shared BuildInfo pending quote.
const TERMINAL_SHAPE_WORDS: usize = (LATE_BUILD_INFO_PROOF_STORAGE
    - std::mem::size_of::<PendingBuildInfos>()
    - std::mem::size_of::<[usize; 3]>())
    / std::mem::size_of::<u16>();

#[derive(Clone, Copy)]
enum TerminalShapeMode {
    Dense {
        counts: [u16; 2],
        dep_rows: u16,
    },
    Sparse {
        len: u16,
        baseline_end: u16,
        primary_end: u16,
    },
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
            TerminalShapeMode::Dense {
                counts,
                dep_rows: 0,
            }
        } else {
            TerminalShapeMode::Sparse {
                len: 0,
                baseline_end: 0,
                primary_end: 0,
            }
        };
        Self {
            rows: [0; TERMINAL_SHAPE_WORDS],
            mode,
        }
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
        let index = if family == 0 {
            rank
        } else {
            usize::from(counts[0]) + rank
        };
        (index / Self::PER_WORD, 2 * (index % Self::PER_WORD))
    }

    fn dense_refusal(&self, family: usize, rank: usize) -> Option<&'static str> {
        let TerminalShapeMode::Dense { counts, .. } = self.mode else {
            return None;
        };
        let (word, shift) = Self::dense_position(counts, family, rank);
        match (self.rows[word] >> shift) & 3 {
            0 => None,
            1 => Some(SHAPE_WORK_LIMIT),
            2 => Some(DEFINITION_LIMIT),
            3 if family == 0 => Some(sealed_crate_fields::TERMINAL_DEP_INFO_DEPSET_REASONS[0]),
            _ => unreachable!("invalid terminal refusal"),
        }
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fn retain_final_refusal(&mut self, family: usize, rank: usize, result: Result<(), &'static str>) {
        let TerminalShapeMode::Dense { counts, ref mut dep_rows } = self.mode else {
            return;
        };
        let (word, shift) = Self::dense_position(counts, family, rank);
        debug_assert_ne!((self.rows[word] >> shift) & 3, 0);
        let code = match result {
            Err(SHAPE_WORK_LIMIT) => 1,
            Err(DEFINITION_LIMIT) => 2,
            Err(reason) if family == 0
                && reason == sealed_crate_fields::TERMINAL_DEP_INFO_DEPSET_REASONS[0] => 3,
            _ => 0,
        };
        self.rows[word] = (self.rows[word] & !(3 << shift)) | (code << shift);
        if family == 0 && code == 0 {
            *dep_rows -= 1;
        }
    }

    fn record(
        &mut self,
        family: usize,
        node: usize,
        rank: Option<usize>,
        reason: &'static str,
    ) -> bool {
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
                let (word, shift) =
                    Self::dense_position(*counts, family, rank.expect("selected provider rank"));
                debug_assert_eq!((self.rows[word] >> shift) & 3, 0);
                self.rows[word] |= state << shift;
            }
            TerminalShapeMode::Sparse { len, .. } if family == 0 => {
                let Some(row) = self.rows.get_mut(usize::from(*len)) else {
                    return false;
                };
                debug_assert!(node < TOPOLOGY_NODES);
                *row = node as u16
                    | if state == 2 {
                        Self::DEFINITION_REFUSAL
                    } else {
                        0
                    };
                *len += 1;
            }
            TerminalShapeMode::Sparse { .. } => return false,
        }
        true
    }

    fn end_baseline(&mut self) {
        if let TerminalShapeMode::Sparse {
            len, baseline_end, ..
        } = &mut self.mode
        {
            *baseline_end = *len;
        }
    }

    fn end_primary(&mut self) {
        if let TerminalShapeMode::Sparse {
            len, primary_end, ..
        } = &mut self.mode
        {
            *primary_end = *len;
        }
    }

    fn sparse_ranges(&self) -> [std::ops::Range<usize>; 3] {
        let TerminalShapeMode::Sparse { len, baseline_end, primary_end } = self.mode else {
            return [0..0, 0..0, 0..0];
        };
        let [len, baseline_end, primary_end] = [len, baseline_end, primary_end].map(usize::from);
        [0..baseline_end, baseline_end..primary_end, primary_end..len]
    }

    #[cfg(test)]
    fn sparse_cohorts(&self) -> [&[u16]; 3] {
        self.sparse_ranges().map(|range| &self.rows[range])
    }
}

fn previous_terminal_rank(
    remaining: &mut Option<usize>,
    occurs: impl FnOnce() -> bool,
) -> Option<usize> {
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
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    first_tail_refusal: Option<&'static str>,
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
    let groups: [&[&str]; 2] = [
        &sealed_crate_fields::CC_INFO_REFUSALS,
        &DEP_INFO_OTHER_REASONS,
    ];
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

const DEP_INFO_DEPSET_LOG_BYTES: usize =
    r#","depset_ordinal_causes":{"legacy_full":65535,"prefix_append_work":65535,"prefix_append_index":65535}"#.len();

fn dep_info_other_reasons() -> impl Iterator<Item = &'static str> {
    sealed_crate_fields::CC_INFO_REFUSALS
        .into_iter()
        .chain(DEP_INFO_OTHER_REASONS)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct BuildInfoReferenceProgress {
    eligible: usize,
    attempted: usize,
    written: usize,
    exact_descriptor_hits: usize,
    exact_descriptor_refusals: usize,
    work: [usize; 2],
}

impl BuildInfoReferenceProgress {
    fn write_stderr(&self, stderr: &mut String, [before, after]: [usize; 2]) {
        let [offered, charged] = self.work;
        write!(
            stderr,
            concat!(
                r#"{{"eligible":{},"attempted":{},"written":{},"exact_descriptor_hits":{},"#,
                r#""exact_descriptor_refusals":{},"work":[{},{}],"first_refused_body_work":[{},{}]}}"#,
            ),
            self.eligible, self.attempted, self.written, self.exact_descriptor_hits,
            self.exact_descriptor_refusals, offered, charged, before, after,
        ).unwrap();
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
#[repr(usize)]
enum CutoffMembershipKind {
    DepInfo,
    CcInfo,
    BuildInfo,
    CrateInfo,
    SourceOriginal,
    SourceNative,
    CompilePair,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Debug)]
struct InstalledCutoffMembership {
    rows: Box<[u64]>,
    start_unprojected: usize,
    start_source_proved: usize,
    primary: Option<[u32; 3]>,
    pair_rows: usize,
    valid: bool,
    budget_before: (usize, usize),
    extra_visits: usize,
    budget_after: (usize, usize),
    retained_suffix: Option<InstalledRetainedSuffix>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Debug)]
struct InstalledRetainedSuffix {
    prefix: GraphReceiptDigest,
    before_budget: (usize, usize),
    work: [usize; 2],
    opened: bool,
    rows: [[u16; 2]; 3],
    definitions: [[u16; 2]; 2],
    frozen: [[usize; 4]; 2],
    depsets: [[usize; 2]; 2],
    first_refusal: [Option<&'static str>; 3],
    // Existing index bytes, actual indexed alias attempts and all their
    // paid raw/lookup work (including refusals).
    frozen_prefix: [usize; 3],
    // Roster/binding visits and exact local body debits. Each family's
    // lease row counts retries, paid visits, largest offer, and the largest
    // successful/refused debit.
    roster_work: usize,
    leases: [[usize; 5]; 3],
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl InstalledCutoffMembership {
    const KINDS: usize = 7;
    const WORDS: usize = TOPOLOGY_NODES.div_ceil(u64::BITS as usize);

    fn new(start_unprojected: usize, start_source_proved: usize) -> ReceiptResult<Self> {
        let count = Self::KINDS * Self::WORDS;
        let mut rows = Vec::new();
        let limit = || CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION,
            GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        rows.try_reserve_exact(count).map_err(|_| limit())?;
        if rows.capacity() != count {
            return Err(limit());
        }
        rows.resize(count, 0);
        Ok(Self {
            rows: rows.into_boxed_slice(),
            start_unprojected,
            start_source_proved,
            primary: None,
            pair_rows: 0,
            valid: true,
            budget_before: (0, 0),
            extra_visits: 0,
            budget_after: (0, 0),
            retained_suffix: None,
        })
    }

    // The nominal provider at each selected node has a unique slot.
    // With one immutable accepted evaluation, the same family/node and
    // field role name the same selected descriptor and occurrence keys.
    // Only actual committed writers mark that coordinate.
    fn mark(&mut self, kind: CutoffMembershipKind, node: usize) {
        if node >= TOPOLOGY_NODES {
            self.valid = false;
            return;
        }
        let word = kind as usize * Self::WORDS + node / u64::BITS as usize;
        let bit = 1u64 << (node % u64::BITS as usize);
        if self.rows[word] & bit != 0 {
            self.valid = false;
        }
        self.rows[word] |= bit;
    }

    fn mark_provider(&mut self, node: usize, identity: &ProviderIdentity) {
        use CutoffMembershipKind::*;
        let kind = if selected_rust_payload_kind(identity) == Some(0) {
            DepInfo
        } else if sealed_crate_fields::is_cc_info(identity) {
            CcInfo
        } else if is_build_info(identity) {
            BuildInfo
        } else if identity.user_id().is_some_and(|id| {
            id.source_label() == "@@rules_rust+//rust/private:providers.bzl" && id.exported_name() == "CrateInfo"
        }) {
            CrateInfo
        } else {
            self.valid = false;
            return;
        };
        self.mark(kind, node);
    }

    fn counts(&self) -> [usize; Self::KINDS] {
        std::array::from_fn(|kind| {
            self.rows[kind * Self::WORDS..(kind + 1) * Self::WORDS]
                .iter().map(|word| word.count_ones() as usize).sum()
        })
    }

    fn lost(&self, next: &Self) -> [usize; Self::KINDS] {
        std::array::from_fn(|kind| {
            let range = kind * Self::WORDS..(kind + 1) * Self::WORDS;
            self.rows[range.clone()].iter().zip(&next.rows[range])
                .map(|(old, new)| (*old & !*new).count_ones() as usize).sum()
        })
    }

    fn conserved(&self, receipt: &CqueryGraphReceipt) -> bool {
        let counts = self.counts();
        let final_unprojected = receipt.provider_payloads_unprojected + receipt.native_default.projected;
        self.valid
            && self.start_unprojected.checked_sub(final_unprojected) == Some(counts[..4].iter().sum())
            && receipt.source_target_fields.proved.checked_sub(self.start_source_proved) == Some(counts[4] + counts[5])
            && self.pair_rows == counts[6]
    }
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
    terminal_dep_info_depset_causes:
        [u16; sealed_crate_fields::TERMINAL_DEP_INFO_DEPSET_REASONS.len()],
    dep_info_refusals: [u32; sealed_crate_fields::DEP_INFO_REFUSALS.len()],
    cc_info_refusals: [u32; sealed_crate_fields::CC_INFO_REFUSALS.len()],
    allocator_archive_refusals: [u32; AllocatorArchiveRefusal::NAMES.len()],
    build_info_refusals: [u32; BUILD_INFO_REFUSAL_COUNT],
    // Work, bytes, slots, arenas, initial selected capture, and terminal work.
    build_info_original_budget_causes: [u32; 6],
    build_info_first_terminal_body_work: Option<[usize; 2]>,
    build_info_terminal_reference: Option<BuildInfoReferenceProgress>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    cutoff_membership: Option<InstalledCutoffMembership>,
}

impl ProviderOmissions {
    fn build_info_reference(&self) -> Option<(&BuildInfoReferenceProgress, [usize; 2])> {
        self.build_info_terminal_reference.as_ref().zip(self.build_info_first_terminal_body_work)
    }

    fn record_terminal_dep_info_other(&mut self, reason: &'static str) -> &'static str {
        let reason = match sealed_crate_fields::TERMINAL_DEP_INFO_DEPSET_REASONS
            .iter()
            .position(|&candidate| candidate == reason)
        {
            Some(index) => {
                self.terminal_dep_info_depset_causes[index] += 1;
                sealed_crate_fields::DEPSET_OCCURRENCE_LIMIT
            }
            None => reason,
        };
        let reasons = &sealed_crate_fields::DEP_INFO_REFUSALS;
        if !reasons[..reasons.len() - 1].contains(&reason) {
            let fallback = sealed_crate_fields::CC_INFO_REFUSALS.len() - 1;
            let index = dep_info_other_reasons()
                .position(|name| name == reason)
                .unwrap_or(fallback);
            self.terminal_dep_info_other[index] += 1;
        }
        reason
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fn terminal_dep_info_occurrence_partition(&self, total: u32) -> Option<([u16; 8], [u16; 3])> {
        // The occurrence bin contains these seven counted reasons plus
        // ordinal entries. The latter is a first-class DepInfo refusal,
        // so record_terminal_dep_info_other deliberately omits it.
        const COUNTED: [&str; 7] = [
            "cc_info_occurrence_work_limit",
            "cc_info_occurrence_byte_limit",
            "cc_info_occurrence_arena_limit",
            "cc_info_occurrence_slot_limit",
            "cc_info_occurrence_table_limit",
            "cc_info_synthetic_ordinal_limit",
            sealed_crate_fields::DEPSET_OCCURRENCE_LIMIT,
        ];
        let mut occurrences = [0; 8];
        let mut remaining = total;
        for (count, reason) in occurrences[1..].iter_mut().zip(COUNTED) {
            let slot = dep_info_other_reasons().position(|name| name == reason)?;
            *count = self.terminal_dep_info_other[slot];
            remaining = remaining.checked_sub(u32::from(*count))?;
        }
        occurrences[0] = u16::try_from(remaining).ok()?;
        let depsets = self.terminal_dep_info_depset_causes;
        let subtotal = depsets.into_iter().map(u32::from).sum::<u32>();
        (subtotal <= u32::from(occurrences[7])).then_some((occurrences, depsets))
    }

    fn reserve_terminal_omission_identity(&mut self, identity: &ProviderIdentity) -> bool {
        // Preserve the earlier count-table position even though the actual
        // omissions are decided after the last provider proof turn.
        if self.counts.contains_key(identity) {
            return true;
        }
        if self.counts.len() == MAX_OMISSION_COUNT_KINDS {
            return false;
        }
        self.counts.insert(identity.clone(), 0);
        true
    }

    fn record_terminal_outcome(
        &mut self,
        (node, slot): (usize, usize),
        identity: &ProviderIdentity,
        result: Result<(), &'static str>,
        unprojected: &mut usize,
    ) {
        match result {
            Ok(()) => {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(membership) = &mut self.cutoff_membership {
                    membership.mark_provider(node, identity);
                }
                *unprojected -= 1;
            }
            Err(reason) => self.record(node, slot, identity, reason),
        }
    }

    fn record(
        &mut self,
        node: usize,
        slot: usize,
        identity: &ProviderIdentity,
        mut reason: &'static str,
    ) {
        let coordinate = (node, slot);
        // The ordered baseline and late passes record only terminal omissions.
        if selected_rust_payload_kind(identity) == Some(0) {
            let reasons = sealed_crate_fields::DEP_INFO_REFUSALS;
            let bucket = reasons
                .iter()
                .position(|&name| name == reason)
                .unwrap_or(reasons.len() - 1);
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
                .iter()
                .position(|&name| name == reason)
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
            ProviderIdentity::User(id) => id
                .source_label()
                .len()
                .saturating_add(id.exported_name().len()),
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
            && self
                .samples
                .last()
                .is_some_and(|sample| sample.coordinate <= coordinate)
        {
            return;
        }
        if let Some(index) = self
            .samples
            .iter()
            .position(|sample| &sample.identity == identity && sample.reason == reason)
        {
            if self.samples[index].coordinate <= coordinate {
                return;
            }
            self.samples.remove(index);
        }
        if self.samples.len() == MAX_OMISSION_SAMPLES {
            self.samples.pop();
        }
        let index = self
            .samples
            .partition_point(|sample| sample.coordinate < coordinate);
        self.samples.insert(
            index,
            OmissionSample {
                coordinate,
                identity: identity.clone(),
                reason,
            },
        );
    }

    fn record_build_info_attempt(
        &mut self,
        node: usize,
        slot: usize,
        identity: &ProviderIdentity,
        reason: &'static str,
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

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    fn remove_recovered_terminal(
        &mut self, coordinate: (usize, usize), identity: &ProviderIdentity,
        family: usize, reason: &'static str,
    ) {
        if family == 0 {
            let reason = if reason == sealed_crate_fields::TERMINAL_DEP_INFO_DEPSET_REASONS[0] {
                self.terminal_dep_info_depset_causes[0] -= 1;
                let normalized = sealed_crate_fields::DEPSET_OCCURRENCE_LIMIT;
                let index = dep_info_other_reasons().position(|name| name == normalized)
                    .expect("counted terminal depset occurrence");
                self.terminal_dep_info_other[index] -= 1;
                normalized
            } else {
                reason
            };
            let reasons = sealed_crate_fields::DEP_INFO_REFUSALS;
            let bucket = reasons.iter().position(|&name| name == reason).unwrap_or(reasons.len() - 1);
            self.dep_info_refusals[bucket] -= 1;
        } else {
            let bucket = sealed_crate_fields::CC_INFO_REFUSALS.iter()
                .position(|&name| name == reason).expect("retained Cc refusal");
            self.cc_info_refusals[bucket] -= 1;
        }
        self.remove_recovered_crate(coordinate, identity);
    }

    // A successful final proof removes only its own old omission. Refused
    // retries leave the original records and all remaining sample order intact.
    fn remove_recovered_crate(&mut self, coordinate: (usize, usize), identity: &ProviderIdentity) {
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(membership) = &mut self.cutoff_membership {
            membership.mark_provider(coordinate.0, identity);
        }
        if let Some(count) = self.counts.get_mut(identity) {
            *count -= 1;
            if *count == 0 {
                self.counts.shift_remove(identity);
            }
        } else {
            self.outside_count_slots -= 1;
        }
        self.samples
            .retain(|sample| sample.coordinate != coordinate || &sample.identity != identity);
    }

    fn write_stderr(&self, stderr: &mut String) {
        if self.samples.is_empty()
            && self.counts.is_empty()
            && self.outside_count_slots == 0
            && self.oversize_identities == 0
        {
            return;
        }
        let start = stderr.len();
        write!(
            stderr,
            r#"{{"slug_graph_omissions":{{"version":{},"verb":"cquery","samples":["#,
            GRAPH_RECEIPT_VERSION
        )
        .unwrap();
        for (index, sample) in self.samples.iter().enumerate() {
            if index != 0 {
                stderr.push(',');
            }
            let (node, slot) = sample.coordinate;
            write!(
                stderr,
                r#"{{"node":{node},"slot":{slot},"reason":"{}","#,
                sample.reason
            )
            .unwrap();
            Self::write_identity(stderr, &sample.identity);
            stderr.push('}');
        }
        write!(
            stderr,
            r#"],"oversize_identity_skipped":{},"counts":{{"rows":["#,
            self.oversize_identities != 0
        )
        .unwrap();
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
                work,
                definitions,
                index.rebuilt,
                index.charged,
                index.refused,
                index.probe_work,
                index.frame_work[0],
                index.frame_work[1],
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
            (
                "dep_info_refusals",
                &sealed_crate_fields::DEP_INFO_REFUSALS[..],
                &self.dep_info_refusals[..],
            ),
            (
                "allocator_archive_refusals",
                &AllocatorArchiveRefusal::NAMES[..],
                &self.allocator_archive_refusals[..],
            ),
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
        const DETAIL_MAX: usize = r#","build_info_original_budget_causes":[,,,,,]"#.len() + 6 * 10; // Maximum decimal widths of the six u32 counters.
        let [work, bytes, slots, arenas, selected, terminal] =
            self.build_info_original_budget_causes;
        if self
            .build_info_original_budget_causes
            .iter()
            .any(|&count| count != 0)
            && stderr.len() - start <= (48 << 10) - DETAIL_MAX - "}}\n".len()
        {
            write!(
                stderr,
                concat!(
                    r#","build_info_original_budget_causes":["#,
                    "{},{},{},{},{},{}]",
                ),
                work, bytes, slots, arenas, selected, terminal
            )
            .unwrap();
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
            let detail_room =
                (48 << 10) - TERMINAL_SHAPES_MAX - DEP_INFO_OTHER_LOG_BYTES - "}}\n".len();
            let detail_fits = stderr.len() - start <= detail_room;
            let depset_detail_fits =
                stderr.len() - start <= detail_room - DEP_INFO_DEPSET_LOG_BYTES;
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
                if family == "dep_info"
                    && detail_fits
                    && self.terminal_dep_info_other.iter().any(|&count| count != 0)
                {
                    stderr.push_str(r#","other_refusals":{"#);
                    let mut separator = "";
                    for (name, count) in dep_info_other_reasons().zip(self.terminal_dep_info_other)
                    {
                        if count != 0 {
                            write!(stderr, r#"{separator}"{name}":{count}"#).unwrap();
                            separator = ",";
                        }
                    }
                    stderr.push('}');
                    let [full, append_work, append_index] = self.terminal_dep_info_depset_causes;
                    if depset_detail_fits && (full != 0 || append_work != 0 || append_index != 0) {
                        write!(stderr, concat!(
                            r#","depset_ordinal_causes":{{"legacy_full":{},"prefix_append_work":{},"#,
                            r#""prefix_append_index":{}}}"#,
                        ), full, append_work, append_index).unwrap();
                    }
                }
                stderr.push('}');
                separator = ",";
            }
            stderr.push('}');
        }
        const BUILD_INFO_REFERENCE_MAX: usize = 224;
        if let Some((progress, first)) = self.build_info_reference()
            && stderr.len() - start <= (48 << 10) - BUILD_INFO_REFERENCE_MAX - "}}\n".len()
        {
            stderr.push_str(r#","build_info_terminal_reference":"#);
            progress.write_stderr(stderr, first);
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
                write!(
                    stderr,
                    r#""kind":"user","name":"{}","source":"{}""#,
                    json_escape(id.exported_name()),
                    json_escape(id.source_label())
                )
                .unwrap();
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
        let digest = self
            .configuration_digest(bytes)
            .map_err(|_| GraphReceiptError::Unsupported(CC_INFO_CONFIGURATION_WORK_LIMIT))?;
        let Some(&id) = self.by_digest.get(&digest) else {
            return Err(GraphReceiptError::Unsupported(
                CC_INFO_CONFIGURATION_UNAVAILABLE,
            ));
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
            return Err(GraphReceiptError::Unsupported(
                "ambiguous configuration digest",
            ));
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

pub(super) fn write_exec_group(
    value: GraphReceiptValue<'_>,
    group: &ConfiguredExecGroup,
) -> Written {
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

pub(super) fn write_provider_identity(
    value: GraphReceiptValue<'_>,
    identity: &ProviderIdentity,
) -> Written {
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
    write_crate_artifact_with(value, artifact, occurrence, |bytes| {
        configurations.register(bytes)
    })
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
        row.field(2, |value| {
            value.boolean(matches!(key, CrateCollection::Original(_)))
        })?;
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
            GRAPH_RECEIPT_VERSION, self.original_carriers, self.native_carriers,
        )
        .unwrap();
        for (index, (name, counts)) in PENDING_CRATE_FIELDS
            .into_iter()
            .zip(&self.fields)
            .enumerate()
        {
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
    const REQUIRED_CFGS: u8 = 1 << 7;

    fn cfgs(self) -> bool {
        self.0 & Self::REQUIRED_CFGS != 0
    }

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
    // The successful required row wrote this exact typed collection.
    if proof.links.has_evidence()
        && fields
            .get("cfgs")
            .is_some_and(|field| field.original_origin().is_some())
    {
        proof.links.0 |= CrateOverlayLinks::REQUIRED_CFGS;
    }
    Ok(written)
}

#[cfg_attr(
    all(test, feature = "installed-cquery-diagnostic"),
    derive(Eq, PartialEq)
)]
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

#[cfg_attr(
    all(test, feature = "installed-cquery-diagnostic"),
    derive(Eq, PartialEq)
)]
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

#[cfg_attr(
    all(test, feature = "installed-cquery-diagnostic"),
    derive(Eq, PartialEq)
)]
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
#[cfg_attr(
    all(test, feature = "installed-cquery-diagnostic"),
    derive(Eq, PartialEq)
)]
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
        write!(
            output,
            "],{stop},{original},{visits},{bytes},{depsets},{state}]"
        )
        .unwrap();
    }
}

/// Retained edges cover each selected configured node's ordered edge records,
/// including implicit edges and endpoints outside the selected result set.
/// CrateInfo has partial field coverage. Effective native OutputGroupInfo
/// receives full coverage when all named roots have exact native artifact DAGs.
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy, Debug)]
struct InstalledDepInfoRootCutoff {
    before: GraphReceiptDigest,
    after: GraphReceiptDigest,
    budget: (usize, usize),
    proof_work: [usize; 3],
    configuration_work: usize,
    withheld: usize,
}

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
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    dormant_cc_reference: Option<(GraphReceiptDigest, (usize, usize), (usize, usize))>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    dep_info_root_cutoff: InstalledDepInfoRootCutoff,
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
                GRAPH_RECEIPT_VERSION,
                no_config.projection(),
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
        append_cquery_graph_receipt(stderr, |completed| cquery_receipt(self, completed))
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
                write!(
                    stderr,
                    r#","terminal_frontier":[{used},{entries},{work},{bytes}]"#
                )
                .unwrap();
            }
            if let Some([original, artifact]) = terminal_work_transfer {
                let before_transfer = stderr.len();
                write!(
                    stderr,
                    r#","terminal_work_transfer":[{original},{artifact}]"#
                )
                .unwrap();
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
            CqueryReceiptFailure::section(
                FILTERED_TOPOLOGY_SECTION,
                GraphReceiptError::SequenceLength,
            )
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
            writer.record(5, |row| {
                row.field(1, |value| value.bytes(&self.bytes[..self.len]))
            })?;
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
    let topology = cquery_receipt(evaluation, &mut None).unwrap().topology;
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
            .begin_terminal_source_targets(artifact_work, false)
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
        selected_rust_payload_kind(provider.identity()).is_some()
            && provider.original_origin().is_some()
    }) {
        fields.reserve_selected_rust_shape_work().unwrap();
        fields.release_selected_rust_shape_work();
        if allow_extended {
            fields.prepare_extended_rust_for_test().unwrap();
        }
    }
    let mut outcomes: Vec<_> = providers
        .iter()
        .map(|&(node, provider)| {
            if provider.identity() == &rust_crate_info_identity() {
                return fields
                    .write_committed_crate(&mut writer, &mut budget, (node, 2), provider)
                    .unwrap();
            }
            if is_build_info(provider.identity()) {
                let outcome = fields
                    .write_selected_build_info(&mut writer, node, 2, provider, &mut configurations)
                    .unwrap();
                if late_build_infos
                    .iter()
                    .any(|&(late, item)| late == node && std::ptr::eq(item, provider))
                {
                    assert!(matches!(outcome, Err(refusal) if refusal.retry().is_some()));
                }
                return outcome.map_err(|_| "selected_build_info_unadmitted_payload");
            }
            fields
                .write_selected_link_payload(
                    &mut writer,
                    node,
                    2,
                    provider,
                    &mut configurations,
                    &mut budget,
                )
                .unwrap()
        })
        .collect();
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
        outcomes.push(
            fields
                .write_direct_crate(
                    &mut writer,
                    &mut budget,
                    (node, 2),
                    provider,
                    &mut configurations,
                )
                .unwrap(),
        );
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
                    None,
                )
                .unwrap()
        {
            outcomes[late_start + index] = Ok(());
        }
    }
    (
        [
            writer.finish().unwrap(),
            configurations.finish(GraphReceiptVerb::Cquery).unwrap(),
        ],
        outcomes,
    )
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
    let invalid =
        || CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, PendingBuildInfos::INVALID);
    *limit |= fields.optional_writer_exhausted();
    let mut analyses = evaluation.analyses();
    let mut next = 0;
    for (&row, refusal) in pending.rows[..pending.len]
        .iter()
        .zip(&mut pending.refusals[..pending.len])
    {
        if !PendingBuildInfos::is_standard_retry(row, *refusal, pass) {
            continue;
        }
        let node = usize::from(row & !BUILD_INFO_LATE_TAG);
        let analysis = analyses
            .nth(node.checked_sub(next).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        next = node + 1;
        let (slot, (_, provider)) = analysis
            .providers()
            .iter()
            .enumerate()
            .find(|(_, (identity, _))| is_build_info(identity))
            .ok_or_else(invalid)?;
        let ProviderValue::Occurrence(provider) = provider else {
            return Err(invalid());
        };
        let result = if *limit {
            Err("selected_build_info_prior_optional_limit")
        } else {
            writer.write(|writer| {
                fields.write_late_build_info(
                    writer,
                    budget,
                    (node as u32, slot),
                    provider,
                    configurations,
                )
            })?
        };
        match result {
            Ok(()) => *unprojected = unprojected.checked_sub(1).ok_or_else(invalid)?,
            Err(reason) => {
                *limit |= matches!(
                    reason,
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
    let invalid =
        || CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, PendingBuildInfos::INVALID);
    for &pass in passes {
        if pass == TerminalBuildInfoPass::EarlyWork
            && pending.refusals[..pending.len]
                .iter()
                .any(|&code| code & BUILD_INFO_EARLY_WORK != 0)
        {
            fields
                .allow_terminal_original_ordinal_growth()
                .map_err(|cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause))?;
        }
        let mut probe_work = 0;
        let mut reference = BuildInfoReferenceProgress::default();
        if pass == TerminalBuildInfoPass::OriginalWorkReference
            && pending.refusals[..pending.len].contains(&BUILD_INFO_FINAL_REFERENCE)
        {
            // Preserve the provider writer's entire remaining visit window.
            // Only work beyond that window can pay for new body probes.
            let (wire, shape) =
                terminal_dep_info_visit_budget(budget.0, writer.writer.visit_usage());
            budget.0 = wire;
            probe_work = shape;
            reference.work[0] = shape;
        }
        let mut analyses = evaluation.analyses();
        let mut next = 0;
        for (&row, refusal) in pending.rows[..pending.len]
            .iter()
            .zip(&mut pending.refusals[..pending.len])
        {
            let Some(reason) = pass.reason(*refusal).map_err(|_| invalid())? else {
                continue;
            };
            let node = usize::from(row & !BUILD_INFO_LATE_TAG);
            let analysis = analyses
                .nth(node.checked_sub(next).ok_or_else(invalid)?)
                .ok_or_else(invalid)?;
            next = node + 1;
            let (slot, (identity, provider)) = analysis
                .providers()
                .iter()
                .enumerate()
                .find(|(_, (identity, _))| is_build_info(identity))
                .ok_or_else(invalid)?;
            let ProviderValue::Occurrence(provider) = provider else {
                return Err(invalid());
            };
            let coordinate = (node as u32, slot);
            let result = if pass == TerminalBuildInfoPass::OriginalWorkReference {
                reference.eligible += 1;
                if let Some(left) = probe_work.checked_sub(1 + analysis.providers().len()) {
                    probe_work = left;
                    reference.attempted += 1;
                    let mut exact_descriptor_hit = false;
                    let written = writer.write(|writer| {
                        fields.write_terminal_build_info_reference(
                            writer,
                            budget,
                            coordinate,
                            provider,
                            Some(&mut probe_work),
                            Some(&mut exact_descriptor_hit),
                        )
                    })?;
                    reference.exact_descriptor_hits += usize::from(exact_descriptor_hit);
                    reference.exact_descriptor_refusals += usize::from(exact_descriptor_hit && !written);
                    reference.written += usize::from(written);
                    if written { Ok(()) } else { Err(reason) }
                } else {
                    Err(reason)
                }
            } else if pass != TerminalBuildInfoPass::Reference {
                let original_before = omissions
                    .build_info_first_terminal_body_work
                    .is_none()
                    .then(|| fields.build_info_original_work_remaining());
                let result = writer.write(|writer| {
                    fields.write_terminal_build_info_work(
                        writer,
                        budget,
                        coordinate,
                        provider,
                        configurations,
                    )
                })?;
                if result == Err(BuildInfoRefusal::OriginalWork.reason()) {
                    if let Some(before) = original_before {
                        omissions.build_info_first_terminal_body_work =
                            Some([before, fields.build_info_original_work_remaining()]);
                    }
                    *refusal = BUILD_INFO_FINAL_REFERENCE;
                    continue;
                }
                result
            } else if writer.write(|writer| {
                fields
                    .write_terminal_build_info_reference(writer, budget, coordinate, provider, None, None)
            })? {
                Ok(())
            } else if BuildInfoRefusal::is_work_refusal(reason) {
                continue;
            } else {
                Err(reason)
            };
            match result {
                Ok(()) => {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if let Some(membership) = &mut omissions.cutoff_membership {
                        membership.mark_provider(node, identity);
                    }
                    *unprojected = unprojected.checked_sub(1).ok_or_else(invalid)?;
                }
                Err(reason) if pass == TerminalBuildInfoPass::Reference => {
                    omissions.record(node, slot, identity, reason);
                }
                Err(reason) => {
                    omissions.record_build_info_attempt(node, slot, identity, reason, true)
                }
            }
            *refusal = 0;
        }
        if reference.eligible != 0 {
            reference.work[1] = reference.work[0] - probe_work;
            omissions.build_info_terminal_reference = Some(reference);
        }
        budget.0 += probe_work;
    }
    Ok(())
}

fn terminal_dep_info_visit_budget(
    remaining: usize,
    (used, limit): (usize, usize),
) -> (usize, usize) {
    let wire = remaining.min(limit - used);
    (wire, remaining - wire)
}

#[derive(Clone, Copy)]
enum TerminalProviderPledge {
    WholeSection,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    CcResidual,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    CcCpuShelf(usize),
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn cc_cpu_shelf(selected: u16) -> usize {
    (usize::from(selected) * 256).min(262_144)
}

impl TerminalProviderPledge {
    fn independent_shape(self) -> bool {
        match self {
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            Self::CcCpuShelf(_) => true,
            _ => false,
        }
    }

    fn split(self, aggregate: usize, section: (usize, usize)) -> (usize, usize) {
        match self {
            Self::WholeSection => terminal_dep_info_visit_budget(aggregate, section),
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            Self::CcResidual => {
                // Serialization still performs shape work. The final owner
                // gives the writer and shape walk disjoint allowances.
                let (used, limit) = section;
                let wire = aggregate.div_ceil(2).min(limit - used);
                (wire, aggregate - wire)
            }
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            Self::CcCpuShelf(fuel) => {
                let (used, limit) = section;
                (aggregate.min(limit - used), fuel)
            }
        }
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn final_cc_provider_pledge_is_disjoint_and_uses_only_the_residue() {
    use TerminalProviderPledge::CcCpuShelf;
    use TerminalProviderPledge::CcResidual;
    use TerminalProviderPledge::WholeSection;
    assert_eq!(cc_cpu_shelf(0), 0);
    assert_eq!(cc_cpu_shelf(815), 208_640);
    assert_eq!(cc_cpu_shelf(32_768), 262_144);
    assert_eq!(CcCpuShelf(208_640).split(10, (19, 22)), (3, 208_640));

    for (aggregate, section, legacy, residual) in [
        (0, (2, 22), (0, 0), (0, 0)),
        (1, (2, 22), (1, 0), (1, 0)),
        (9, (2, 22), (9, 0), (5, 4)),
        (10, (2, 22), (10, 0), (5, 5)),
        (10, (19, 22), (3, 7), (3, 7)),
        (
            usize::MAX,
            (0, usize::MAX),
            (usize::MAX, 0),
            (usize::MAX / 2 + 1, usize::MAX / 2),
        ),
    ] {
        assert_eq!(WholeSection.split(aggregate, section), legacy);
        assert_eq!(CcResidual.split(aggregate, section), residual);
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_terminal_shapes(
    pending: &mut TerminalShapes,
    family: usize,
    pledge: TerminalProviderPledge,
    identity: &ProviderIdentity,
    evaluation: &CqueryCommandEvaluation,
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    configurations: &mut ReceiptConfigurations,
    budget: &mut (usize, usize),
    source_writer_exhausted: bool,
    omissions: &mut ProviderOmissions,
    unprojected: &mut usize,
    deferred_definitions: Option<[u16; 2]>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] retain_suffix_ranks: bool,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] budget_receipt: Option<
        &mut Option<InstalledTerminalProviderBudget>,
    >,
) -> ReceiptResult<()> {
    if !pending.has_family(family) {
        return Ok(());
    }
    let wrap = |error| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, error);
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let balance = budget_receipt
        .as_ref()
        .map(|_| installed_terminal_provider_balance(writer, *budget))
        .transpose()?;
    let mut progress = TerminalShapeProgress::default();
    let [before, capacity] = deferred_definitions.unwrap_or_else(|| fields.terminal_shape_definitions());
    let mut visit_pending =
        |writer: &mut CqueryReceiptSection,
         fields: &mut sealed_crate_fields::SealedCrateFields,
         wire_budget: &mut (usize, usize),
         opened| -> ReceiptResult<()> {
            progress.opened = opened;
            let mut ranks = pending.dense_count(family);
            let [baseline, primary, final_round] = pending.sparse_ranges();
            let mut baseline = baseline.rev().peekable();
            let mut primary = primary.peekable();
            let mut final_round = final_round.peekable();
            for (node, analysis) in evaluation.analyses().enumerate().rev() {
                let providers = analysis.providers();
                let rank = previous_terminal_rank(&mut ranks, || {
                    matches!(providers.get(identity), Some(ProviderValue::Occurrence(_)),)
                });
                let prior = if ranks.is_some() {
                    rank.and_then(|rank| pending.dense_refusal(family, rank))
                } else {
                    let matches = |&index: &usize| {
                        usize::from(pending.rows[index] & !TerminalShapes::DEFINITION_REFUSAL) == node
                    };
                    baseline
                        .next_if(matches)
                        .or_else(|| primary.next_if(matches))
                        .or_else(|| final_round.next_if(matches))
                        .map(|index| {
                            let row = pending.rows[index];
                            if row & TerminalShapes::DEFINITION_REFUSAL == 0 {
                                SHAPE_WORK_LIMIT
                            } else {
                                DEFINITION_LIMIT
                            }
                        })
                };
                let Some(prior) = prior else { continue };
                let (slot, (identity, provider)) = providers
                    .iter()
                    .enumerate()
                    .find(|(_, (candidate, _))| *candidate == identity)
                    .ok_or_else(|| {
                        wrap(GraphReceiptError::Unsupported(
                            "invalid terminal provider coordinate",
                        ))
                    })?;
                let ProviderValue::Occurrence(provider) = provider else {
                    return Err(wrap(GraphReceiptError::Unsupported(
                        "invalid terminal provider original",
                    )));
                };
                let result = if deferred_definitions.is_some() && !source_writer_exhausted {
                    if writer.write(|writer| {
                        fields.write_committed_provider_reference(
                            writer, wire_budget, (node as u32, slot), provider,
                        )
                    })? {
                        Ok(())
                    } else {
                        Err(prior)
                    }
                } else if opened {
                    writer.write(|writer| {
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        if pledge.independent_shape() {
                            return fields.write_retained_cc_link_payload(
                                writer,
                                node as u32,
                                slot,
                                provider,
                                configurations,
                                wire_budget,
                            );
                        }
                        fields.write_selected_link_payload(
                            writer,
                            node as u32,
                            slot,
                            provider,
                            configurations,
                            wire_budget,
                        )
                    })?
                } else {
                    Err(prior)
                };
                progress.candidates += 1;
                progress.attempted += u16::from(opened);
                progress.written += u16::from(opened && result.is_ok());
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let result = if matches!(
                    pledge,
                    TerminalProviderPledge::CcResidual | TerminalProviderPledge::CcCpuShelf(_)
                ) {
                    result.map_err(|reason| {
                        if opened && progress.first_tail_refusal.is_none() {
                            progress.first_tail_refusal = Some(reason);
                        }
                        prior
                    })
                } else {
                    result
                };
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if retain_suffix_ranks && let Some(rank) = rank {
                    pending.retain_final_refusal(family, rank, result);
                }
                let result = if family == 0 && opened {
                    result.map_err(|reason| omissions.record_terminal_dep_info_other(reason))
                } else {
                    result
                };
                omissions.record_terminal_outcome((node, slot), identity, result, unprojected);
            }
            if ranks.is_some_and(|remaining| remaining != 0)
                || baseline.next().is_some()
                || primary.next().is_some()
                || final_round.next().is_some()
            {
                return Err(wrap(GraphReceiptError::Unsupported(
                    "unresolved terminal provider coordinate",
                )));
            }
            Ok(())
        };
    let (work, after) = if deferred_definitions.is_some() {
        // The original shape pass stayed closed. Settle reference probes and
        // bytes only against the residual after all earlier proof turns.
        visit_pending(writer, fields, budget, false)?;
        if omissions.counts.get(identity) == Some(&0) {
            omissions.counts.shift_remove(identity);
        }
        ([0, 0], before)
    } else {
        let work = with_terminal_provider_budget(
            writer, fields, budget, source_writer_exhausted, pledge, visit_pending,
        )?;
        (work, fields.terminal_shape_definitions()[0])
    };
    progress.work = work;
    progress.definitions = [before, after, capacity];
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some((receipt, before)) = budget_receipt.zip(balance) {
        let dep_info_work = if family == 0 && progress.opened {
            omissions.late_rust_shape.as_ref().zip(fields.late_rust_shape())
                .map(|((_, before), (_, after))| {
                    InstalledTerminalDepInfoWork::between(
                        before, &after, &progress, fields.dep_info_depset_cutoff(),
                    )
                })
        } else {
            None
        };
        *receipt = Some(InstalledTerminalProviderBudget {
            source_writer_exhausted,
            before,
            after: installed_terminal_provider_balance(writer, *budget)?,
            dep_info_work,
        });
    }
    omissions.terminal_shapes[family] = Some(progress);
    Ok(())
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn retained_suffix_prior(
    pending: &TerminalShapes,
    ranks: &mut [Option<usize>; 2],
    family: usize,
    occurrence: bool,
    crate_pending: bool,
) -> Option<&'static str> {
    if family == 2 {
        crate_pending.then_some(DEFINITION_LIMIT)
    } else {
        previous_terminal_rank(&mut ranks[family], || occurrence)
            .and_then(|rank| pending.dense_refusal(family, rank))
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
struct RetainedSuffixCandidate<'a> {
    coordinate: (u32, usize),
    provider: &'a ProviderOccurrence,
    prior: &'static str,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn retained_body_offer(remaining: usize, live: usize, previous: usize) -> usize {
    let desired = if previous == 0 {
        sealed_crate_fields::SealedCrateFields::RETAINED_BODY_INITIAL_WORK
    } else {
        previous.saturating_mul(2)
    };
    // Each live cursor can still have a body to prove. Return the exact
    // unused part after every trial, including failed trials.
    (remaining / live).min(desired)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[allow(clippy::too_many_arguments)]
fn next_retained_suffix_candidate<'a>(
    evaluation: &'a CqueryCommandEvaluation,
    pending: &TerminalShapes,
    crate_pending: &PendingProofs,
    identity: &ProviderIdentity,
    family: usize,
    next: &mut usize,
    ranks: &mut [Option<usize>; 2],
    fields: &sealed_crate_fields::SealedCrateFields,
    roster_work: &mut usize,
) -> ReceiptResult<Option<RetainedSuffixCandidate<'a>>> {
    let invalid = |reason| CqueryReceiptFailure::section(
        PROVIDER_IDENTITY_SECTION, GraphReceiptError::Unsupported(reason),
    );
    while *next != 0 {
        let node = *next - 1;
        if !fields.charge_retained_suffix(1) {
            *next = 0;
            return Ok(None);
        }
        *roster_work += 1;
        *next -= 1;
        let crate_pending_here = family == 2 && is_pending(crate_pending, node);
        if family == 2 && !crate_pending_here {
            continue;
        }
        let analysis = evaluation.analysis_at(node)
            .ok_or_else(|| invalid("invalid retained suffix analysis"))?;
        let providers = analysis.providers();
        if !fields.charge_retained_suffix(providers.len()) {
            *next = 0;
            return Ok(None);
        }
        *roster_work += providers.len();
        let Some((slot, (_, value))) = providers.iter().enumerate()
            .find(|(_, (candidate, _))| *candidate == identity)
        else {
            if crate_pending_here {
                return Err(invalid("invalid retained suffix provider"));
            }
            continue;
        };
        let occurrence = matches!(value, ProviderValue::Occurrence(_));
        let Some(prior) = retained_suffix_prior(
            pending, ranks, family, occurrence, crate_pending_here,
        ) else {
            continue;
        };
        let ProviderValue::Occurrence(provider) = value else {
            return Err(invalid("invalid retained suffix original"));
        };
        if *next == 0 && family < 2 && ranks[family].is_some_and(|remaining| remaining != 0) {
            return Err(invalid("invalid retained suffix rank"));
        }
        return Ok(Some(RetainedSuffixCandidate {
            coordinate: (node as u32, slot), provider, prior,
        }));
    }
    if family < 2 && ranks[family].is_some_and(|remaining| remaining != 0) {
        return Err(invalid("invalid retained suffix rank"));
    }
    Ok(None)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[allow(clippy::too_many_arguments)]
fn finish_retained_provider_suffix(
    pending: &TerminalShapes,
    crate_pending: &mut PendingProofs,
    identities: [&ProviderIdentity; 3],
    evaluation: &CqueryCommandEvaluation,
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    configurations: &mut ReceiptConfigurations,
    budget: &mut (usize, usize),
    extra_visits: usize,
    keep_pair_definitions: bool,
    frozen_prefix: Option<&slug_build_api_v2::published_value::PreparedFrozenPrefixIndex>,
    omissions: &mut ProviderOmissions,
    unprojected: &mut usize,
) -> ReceiptResult<InstalledRetainedSuffix> {
    let wrap = |cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause);
    let prefix = writer.write(|writer| writer.current_digest())?;
    let before_budget = *budget;
    budget.0 = budget.0.checked_add(extra_visits)
        .filter(|&visits| visits <= 4 * CQUERY_VISITS)
        .ok_or_else(|| wrap(GraphReceiptError::Limit(GraphReceiptLimit::Visits)))?;
    let (wire, shape) = terminal_dep_info_visit_budget(budget.0, writer.writer.visit_usage());
    let mut wire_budget = (wire, budget.1);
    let mut report = InstalledRetainedSuffix {
        prefix, before_budget, work: [shape, 0], opened: false, rows: [[0; 2]; 3],
        definitions: [fields.terminal_shape_definitions(); 2],
        frozen: [if keep_pair_definitions { fields.terminal_source_frontier() } else { [0; 4] }; 2],
        depsets: [if keep_pair_definitions { fields.terminal_source_depset_frontier() } else { [0; 2] }; 2],
        first_refusal: [None; 3],
        frozen_prefix: [0; 3],
        roster_work: 0, leases: [[0; 5]; 3],
    };
    // The ordinary pair path retained this exact definition owner through
    // Source. A missing owner cannot reopen its old scratch after retirement.
    if !keep_pair_definitions || wire == 0 || budget.1 == 0 {
        return Ok(report);
    }
    let prefix = frozen_prefix.filter(|prefix| fields.retained_frozen_prefix_ready(prefix))
        .map(|index| sealed_crate_fields::RetainedSuffixPrefix {
            index, attempts: std::cell::Cell::new(0), work: std::cell::Cell::new(0),
        });
    let (result, charged) = fields.with_retained_suffix_shape_work(shape, |fields, opened| {
        report.opened = opened;
        if !opened {
            return Ok(());
        }
        let mut ranks = [pending.dense_count(0), pending.dense_count(1)];
        let nodes = evaluation.analyses().len();
        let mut next = [ranks[0].map_or(0, |_| nodes), ranks[1].map_or(0, |_| nodes), nodes];
        // One borrowed, immutable candidate per cursor is enough to retry
        // an actual work refusal with a larger payable lease. No accepted
        // coordinate is visited again, and no new ordinal/rank table is needed.
        let mut deferred: [Option<(RetainedSuffixCandidate<'_>, usize)>; 3] = [None; 3];
        'turns: while (0..3).any(|family| next[family] != 0 || deferred[family].is_some()) {
            for family in 0..3 {
                if fields.retained_suffix_work() == 0 {
                    break 'turns;
                }
                if next[family] == 0 && deferred[family].is_none() {
                    continue;
                }
                let live = 1 + (0..3).filter(|&other| {
                    other != family && (next[other] != 0 || deferred[other].is_some())
                }).count();
                let retry = match deferred[family].take() {
                    Some(retry) if retained_body_offer(fields.retained_suffix_work(), live, retry.1) > retry.1 => Some(retry),
                    Some(_) => {
                        report.first_refusal[family].get_or_insert(SHAPE_WORK_LIMIT);
                        None
                    }
                    None => None,
                };
                let (candidate, prior_offer) = if let Some(retry) = retry {
                    retry
                } else {
                    let Some(candidate) = next_retained_suffix_candidate(
                        evaluation, pending, crate_pending, identities[family], family,
                        &mut next[family], &mut ranks, fields, &mut report.roster_work,
                    )? else {
                        continue;
                    };
                    (candidate, 0)
                };
                if !fields.charge_retained_suffix(1) {
                    if prior_offer != 0 {
                        report.first_refusal[family].get_or_insert(SHAPE_WORK_LIMIT);
                    }
                    break 'turns;
                }
                report.roster_work += 1;
                let remaining = fields.retained_suffix_work();
                let offer = retained_body_offer(remaining, live, prior_offer);
                if offer == 0 || (prior_offer != 0 && offer <= prior_offer) {
                    // The binding visit above stays charged; no unaffordable
                    // frame or equal-sized retry is attempted.
                    if prior_offer != 0 {
                        report.first_refusal[family].get_or_insert(SHAPE_WORK_LIMIT);
                    }
                    continue;
                }
                if prior_offer == 0 {
                    report.rows[family][0] += 1;
                } else {
                    report.leases[family][0] += 1;
                }
                let coordinate = candidate.coordinate;
                let (result, spent) = fields.with_retained_body_work(offer, |fields| {
                    writer.write(|writer| {
                        if family == 2 {
                            // Pay the existing committed-root encounter within
                            // the same trial as the fresh shape fallback.
                            if !fields.charge_retained_suffix(1) {
                                return Ok(Err(SHAPE_WORK_LIMIT));
                            }
                            let result = fields.write_committed_crate(
                                writer, &mut wire_budget, coordinate, candidate.provider,
                            )?;
                            if result != Err("crate_info_original_projection_partial") {
                                return Ok(result);
                            }
                        }
                        fields.write_retained_suffix(
                            writer, coordinate, candidate.provider, configurations, &mut wire_budget,
                            prefix.as_ref(),
                        )
                    })
                });
                let result = result?;
                let lease = &mut report.leases[family];
                lease[1] += spent;
                lease[2] = lease[2].max(offer);
                if result.is_ok() {
                    lease[3] = lease[3].max(spent);
                    report.rows[family][1] += 1;
                    let omission_coordinate = (coordinate.0 as usize, coordinate.1);
                    if family == 2 {
                        clear_pending(crate_pending, omission_coordinate.0);
                        omissions.remove_recovered_crate(omission_coordinate, identities[family]);
                    } else {
                        omissions.remove_recovered_terminal(
                            omission_coordinate, identities[family], family, candidate.prior,
                        );
                    }
                    *unprojected = unprojected.checked_sub(1)
                        .ok_or_else(|| wrap(GraphReceiptError::Unsupported("invalid retained suffix count")))?;
                } else if let Err(reason) = result {
                    lease[4] = lease[4].max(spent);
                    // Only retry a work refusal, after every other live cursor
                    // had a turn, and only with a strictly larger paid offer.
                    // The normal writer already rolled back all uncommitted
                    // ordinals/definitions; validated cursor progress stays paid.
                    if reason == SHAPE_WORK_LIMIT && offer < remaining {
                        deferred[family] = Some((candidate, offer));
                    } else {
                        report.first_refusal[family].get_or_insert(reason);
                    }
                }
            }
        }
        for (family, retry) in deferred.iter().enumerate() {
            if retry.is_some() {
                report.first_refusal[family].get_or_insert(SHAPE_WORK_LIMIT);
            }
        }
        Ok(())
    });
    result?;
    report.work[1] = charged;
    if let Some(prefix) = &prefix {
        report.frozen_prefix = [prefix.index.reserved_bytes(), prefix.attempts.get(), prefix.work.get()];
        assert!(report.frozen_prefix[2] <= charged);
    }
    assert_eq!(charged, report.roster_work + report.leases.iter().map(|row| row[1]).sum::<usize>());
    report.definitions[1] = fields.terminal_shape_definitions();
    report.frozen[1] = fields.terminal_source_frontier();
    report.depsets[1] = fields.terminal_source_depset_frontier();
    budget.0 -= charged + (wire - wire_budget.0);
    budget.1 = wire_budget.1;
    Ok(report)
}

fn with_terminal_provider_budget(
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    budget: &mut (usize, usize),
    source_writer_exhausted: bool,
    pledge: TerminalProviderPledge,
    run: impl FnOnce(
        &mut CqueryReceiptSection,
        &mut sealed_crate_fields::SealedCrateFields,
        &mut (usize, usize),
        bool,
    ) -> ReceiptResult<()>,
) -> ReceiptResult<[u32; 2]> {
    let wrap = |error| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, error);
    let (_, bytes) = writer.writer.finished_usage().map_err(wrap)?;
    // The transactional writer and shape walk use disjoint allowances.
    let (wire, mut shape) = pledge.split(budget.0, writer.writer.visit_usage());
    let (rows, row_limit) = writer.writer.row_usage();
    if source_writer_exhausted
        || budget.1 == 0
        || wire == 0
        || rows == row_limit
        || bytes == writer.writer.encoded_byte_usage().1
    {
        shape = 0;
    }
    let mut wire_budget = (wire, budget.1);
    let attempt = |fields: &mut sealed_crate_fields::SealedCrateFields, opened| {
        run(writer, fields, &mut wire_budget, opened)
    };
    let (result, shape_used) = match pledge {
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        TerminalProviderPledge::CcCpuShelf(_) => fields.with_retained_cc_shape_work(shape, attempt),
        _ => fields
            .with_terminal_shape_work(shape, attempt)
            .map_err(wrap)?,
    };
    budget.0 -= wire - wire_budget.0;
    if !pledge.independent_shape() {
        budget.0 -= shape_used;
    }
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
) -> ReceiptResult<Option<bool>> {
    if pending.iter().all(|&word| word == 0) {
        return Ok(None);
    }
    let mut dormant = false;
    with_terminal_provider_budget(
        writer,
        fields,
        budget,
        source_writer_exhausted,
        TerminalProviderPledge::WholeSection,
        |writer, fields, wire_budget, opened| {
            // Preserve both established turns before using inherited proof links.
            // The same bitmap retains only eligible definition refusals.
            dormant = !opened;
            for (overlay, inherited) in [(false, false), (true, false), (true, true)] {
                // A closed loan records the original omissions and leaves
                // their existing bits available to the final hit-only turn.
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
                    if opened {
                        clear_pending(pending, node);
                    }
                    omissions.record_terminal_outcome((node, slot), identity, result, unprojected);
                }
            }
            Ok(())
        },
    )
    .map(|_| Some(dormant))
}

#[allow(clippy::too_many_arguments)]
fn finish_inherited_crate_fallback(
    pending: &mut PendingProofs,
    required_body_digest: &[u8; 32],
    required_links: &[CrateOverlayLinks],
    identity: &ProviderIdentity,
    evaluation: &CqueryCommandEvaluation,
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    budget: &mut (usize, usize),
    source_reserve: (usize, usize),
    frozen_prefix: Option<&slug_build_api_v2::published_value::PreparedFrozenPrefixIndex>,
    omissions: &mut ProviderOmissions,
    unprojected: &mut usize,
    #[cfg(all(
        test,
        feature = "installed-cquery-diagnostic",
        feature = "native-probe-observer"
    ))]
    compile_data_inputs: Option<(
        &[RequiredCompileDataRoot],
        &artifact_depsets::SealedSourceArtifacts,
    )>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] mut fixture: Option<
        &mut InstalledInheritedCrateTurn,
    >,
) -> ReceiptResult<()> {
    let mut residual = (
        budget.0.saturating_sub(source_reserve.0),
        budget.1.saturating_sub(source_reserve.1),
    );
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(fixture) = fixture.as_deref_mut() {
        fixture.stop = if required_links.is_empty() {
            4
        } else if fields.optional_writer_exhausted() {
            5
        } else if residual.0 == 0 {
            6
        } else if residual.1 == 0 {
            7
        } else {
            8
        };
    }
    if required_links.is_empty()
        || fields.optional_writer_exhausted()
        || residual.0 == 0
        || residual.1 == 0
    {
        return Ok(());
    }
    let (visits, bytes) = writer.write(|writer| writer.finished_usage())?;
    if writer.writer.visit_usage().1 - visits <= source_reserve.0
        || writer.writer.encoded_byte_usage().1 - bytes <= source_reserve.1
    {
        return Ok(());
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(fixture) = fixture.as_deref_mut() {
        fixture.stop = 9;
    }
    let initial = residual;
    let invalid = || {
        CqueryReceiptFailure::section(
            PROVIDER_IDENTITY_SECTION,
            GraphReceiptError::Unsupported("invalid inherited CrateInfo coordinate"),
        )
    };
    let blocks = selected_pending_blocks(pending, evaluation.analyses().len()).len();
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let mut scan = InstalledInheritedScan::Complete;
    let result = fields
        .with_inherited_crate(
            &mut residual, frozen_prefix, sealed_crate_fields::InheritedDefinitionPass::BeforeSource,
            |mut inherited, residual| {
            'blocks: for block in (0..blocks).rev() {
                let mut bits = pending[block];
                let Some(work) = residual.0.checked_sub(1) else {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    { scan = InstalledInheritedScan::BlockWork; }
                    break;
                };
                residual.0 = work;
                while bits != 0 {
                    let Some(work) = residual.0.checked_sub(1) else {
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        { scan = InstalledInheritedScan::RowWork; }
                        break 'blocks;
                    };
                    residual.0 = work;
                    let bit = u64::BITS - 1 - bits.leading_zeros();
                    let node = block * 64 + bit as usize;
                    bits &= !(1 << bit);
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if let Some(fixture) = fixture.as_deref_mut() {
                        fixture.pending_seen += 1;
                    }
                    let Some(links) = required_links
                        .get(node)
                        .copied()
                        .filter(|links| links.has_evidence())
                    else {
                        continue;
                    };
                    let analysis = evaluation.analysis_at(node).ok_or_else(invalid)?;
                    let Some(work) = residual.0.checked_sub(analysis.providers().len()) else {
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        { scan = InstalledInheritedScan::ProviderWork; }
                        break 'blocks;
                    };
                    residual.0 = work;
                    let Some((slot, (_, ProviderValue::Occurrence(provider)))) = analysis
                        .providers()
                        .iter()
                        .enumerate()
                        .find(|(_, (candidate, _))| *candidate == identity)
                    else {
                        return Err(invalid());
                    };
                    let selected = SelectedCrateLinks {
                        coordinate: (node as u32, slot),
                        provider,
                        links,
                    };
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    let before = residual.0;
                    #[cfg(all(
                        test,
                        feature = "installed-cquery-diagnostic",
                        feature = "native-probe-observer"
                    ))]
                    let mut continuation = compile_data_inputs.and_then(|(roots, artifacts)| {
                        if slot >= 64
                            || fixture
                                .as_ref()?
                                .overlay_census
                                .first_compile_data_miss
                                .is_some()
                        {
                            return None;
                        }
                        Some(sealed_crate_fields::ConfirmedCompileData::new(
                            *roots.get(node)?,
                            artifacts,
                        ))
                    });
                    let outcome = writer.write(|writer| {
                        inherited.write_from_residual(
                            writer,
                            residual,
                            source_reserve,
                            required_body_digest,
                            &selected,
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            fixture
                                .as_deref_mut()
                                .map(|fixture| &mut fixture.overlay_census),
                            #[cfg(all(
                                test,
                                feature = "installed-cquery-diagnostic",
                                feature = "native-probe-observer"
                            ))]
                            continuation.as_mut(),
                        )
                    })?;
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if let Some(fixture) = fixture.as_deref_mut() {
                        fixture.record_frame_attempt((node, slot), before - residual.0, outcome);
                    }
                    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
                    if let Some(fixture) = fixture.as_deref_mut()
                        && slot < 64
                        && fixture.overlay_census.first_compile_data_miss == Some((node as u32, slot))
                    {
                        if let Some(probe) = continuation {
                            fixture.compile_data_continuation = probe.report;
                            fixture.compile_data_target_preview = probe.source_preview;
                        }
                        // Keep the independent full-prefix census and its original quote.
                        let (visits, _) = writer.write(|writer| writer.finished_usage())?;
                        let section = (writer.writer.visit_usage().1 - visits).saturating_sub(source_reserve.0);
                        let available = residual.0.min(section);
                        let mut work = available;
                        fixture.compile_data_prefix = inherited.capture_compile_data_prefix(provider, &mut work)
                            .map(|proof| ((node as u32, slot), proof));
                        residual.0 -= available - work;
                    }
                    if outcome.is_ok() {
                        clear_pending(pending, node);
                        omissions.remove_recovered_crate((node, slot), identity);
                        *unprojected -= 1;
                    }
                }
            }
            Ok(())
        });
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(fixture) = fixture.as_deref_mut() {
        use sealed_crate_fields::InheritedCrateUnavailable;
        fixture.inherited_scan = match &result {
            Ok(_) => scan,
            Err(InheritedCrateUnavailable::Originals) => InstalledInheritedScan::NoOriginals,
            Err(InheritedCrateUnavailable::Definitions) => InstalledInheritedScan::NoDefinitions,
            Err(InheritedCrateUnavailable::Prefix) => InstalledInheritedScan::PrefixChanged,
        };
    }
    budget.0 -= initial.0 - residual.0;
    budget.1 -= initial.1 - residual.1;
    result.unwrap_or(Ok(()))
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

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct InstalledSourceWatch {
    coordinate: (usize, usize),
    prior: bool,
    // Bit 0 is the legacy bitmap; bit 1 is the native retry queue.
    eligibility: u8,
    // An actual writer attempt in that lane, with the terminal disposition.
    attempt: Option<[u8; 2]>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl InstalledSourceWatch {
    fn observe(
        &mut self,
        lane: usize,
        coordinate: (usize, usize),
        outcome: &sealed_crate_fields::SourceFieldAdmission,
    ) {
        use sealed_crate_fields::SourceFieldAdmission::*;

        if self.coordinate != coordinate {
            return;
        }
        assert_ne!(self.eligibility & (1 << lane), 0);
        assert!(self.attempt.is_none(), "one Source writer at the watched coordinate");
        let code = match outcome {
            Written => 0,
            Limit => 1,
            OriginalUnproved(gate) => 2 + *gate as u8,
            ShapeUnproved => 9,
            NativeCandidate => 10,
            SelectedFileUnproved => 11,
        };
        self.attempt = Some([lane as u8, code]);
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn installed_source_watch_distinguishes_same_coordinate_from_nearby_writer_outcomes() {
    use sealed_crate_fields::SourceFieldAdmission::*;

    let mut watch = InstalledSourceWatch {
        coordinate: (9, 2),
        prior: false,
        eligibility: 2,
        attempt: None,
    };
    watch.observe(1, (9, 1), &Written);
    watch.observe(1, (8, 2), &Written);
    assert_eq!(watch.attempt, None);
    watch.observe(1, (9, 2), &OriginalUnproved(SourceOriginalGate::FrozenWork));
    assert_eq!(watch.attempt, Some([1, 2 + SourceOriginalGate::FrozenWork as u8]));
}

// Fixed diagnostic state belongs to the installed fixture, outside the
// receipt's Source scratch records and writer allowance.
#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
struct InstalledSourceCutoff {
    // Previously proved fields, pending original-entry refusals, then
    // absolute ordinal checkpoint/cap, proof work/bytes, local and common
    // writer allowances.
    entry: Option<[usize; 10]>,
    // Legacy and native, respectively. Each frame is node, provider slot,
    // settled ordinal checkpoint, original work, and writer work.
    last_written: [Option<[usize; 5]>; 2],
    // The same frame, preceded by the first non-stopping entry/other limit
    // (2 or 4), or the hard writer/work cutoff (1 or 3).
    first_limit: [Option<[usize; 6]>; 2],
    hard_limit: [Option<[usize; 6]>; 2],
    // Failed scan charge: coordinate, block/coordinate/providers (1..=3).
    scan_limit: [Option<[usize; 2]>; 2],
    exit: Option<[usize; 4]>,
    // Legacy FrozenWork only. Stage (member debit/root lookup/target lookup),
    // 1-based member (0 at root), work before, then charged slot/ordinal/probes.
    legacy_frozen_stop: Option<[usize; 6]>,
    watched: Option<InstalledSourceWatch>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl InstalledSourceCutoff {
    fn assert_same_proof(&self, other: &Self) {
        assert_eq!(
            self.entry.as_ref().map(|entry| &entry[..6]),
            other.entry.as_ref().map(|entry| &entry[..6]),
        );
        let last_written = |rows: [Option<[usize; 5]>; 2]| {
            rows.map(|row| row.map(|[node, slot, checkpoint, work, _]| {
                [node, slot, checkpoint, work]
            }))
        };
        let limits = |rows: [Option<[usize; 6]>; 2]| {
            rows.map(|row| row.map(|[code, node, slot, checkpoint, work, _]| {
                [code, node, slot, checkpoint, work]
            }))
        };
        assert_eq!(last_written(self.last_written), last_written(other.last_written));
        assert_eq!(limits(self.first_limit), limits(other.first_limit));
        assert_eq!(limits(self.hard_limit), limits(other.hard_limit));
        assert_eq!(self.scan_limit, other.scan_limit);
        assert_eq!(self.exit, other.exit);
    }

    fn observe(
        &mut self,
        lane: usize,
        (node, slot): (usize, usize),
        outcome: &sealed_crate_fields::SourceFieldAdmission,
        fields: &sealed_crate_fields::SealedCrateFields,
        writer_work: usize,
    ) {
        use sealed_crate_fields::SourceFieldAdmission::*;
        if let Some(watch) = &mut self.watched {
            watch.observe(lane, (node, slot), outcome);
        }
        let code = match outcome {
            Written => 0,
            Limit => 1,
            OriginalUnproved(SourceOriginalGate::FrozenEntries) => 2,
            OriginalUnproved(SourceOriginalGate::FrozenWork) => 3,
            OriginalUnproved(SourceOriginalGate::FrozenOtherLimit) => 4,
            _ => return,
        };
        let [checkpoint, _, work, _] = fields.terminal_source_frontier();
        if code == 0 {
            self.last_written[lane] = Some([node, slot, checkpoint, work, writer_work]);
        } else if matches!(code, 1 | 3) {
            self.hard_limit[lane] = Some([code, node, slot, checkpoint, work, writer_work]);
        } else if self.first_limit[lane].is_none() {
            self.first_limit[lane] = Some([code, node, slot, checkpoint, work, writer_work]);
        }
    }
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
}

#[allow(clippy::too_many_arguments)]
fn finish_terminal_source_targets(
    pending: &[u64],
    native_pending: &[u16],
    artifact_work: artifact_depsets::SealedArtifactWork,
    context: &sealed_crate_fields::NativeTargetContext<'_>,
    identity: &ProviderIdentity,
    writer: &mut CqueryReceiptSection,
    fields: &mut sealed_crate_fields::SealedCrateFields,
    budget: &mut (usize, usize),
    coverage: &mut SourceTargetFields,
    keep_pair_definitions: bool,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    mut cutoff: Option<&mut InstalledSourceCutoff>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    mut membership: Option<&mut InstalledCutoffMembership>,
) -> ReceiptResult<()> {
    let failure = |cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause);
    let evaluation = context.evaluation;
    let (ready, transfer) = fields
        .begin_terminal_source_targets(artifact_work, keep_pair_definitions)
        .map_err(failure)?;
    let frontier = fields.terminal_source_frontier();
    let wire = *budget;
    coverage.terminal = Some(frontier);
    coverage.terminal_work_transfer = Some(transfer);
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(cutoff) = cutoff.as_deref_mut() {
        let [checkpoint, limit, work, bytes] = frontier;
        let visits = writer.writer.visit_usage();
        let encoded = writer.writer.encoded_byte_usage();
        cutoff.entry = Some([
            coverage.proved,
            usize::from(coverage.origins[SourceOriginalGate::FrozenEntries as usize]),
            checkpoint,
            limit,
            work,
            bytes,
            wire.0,
            wire.1,
            visits.1 - visits.0,
            encoded.1 - encoded.0,
        ]);
    }
    let mut retry = TerminalSourceRetry::default();
    let pending = if ready {
        pending
    } else {
        retry.stop = SourceRetryStop::Setup;
        &[]
    };
    'scan: for (block, mut bits) in pending.iter().copied().enumerate() {
        if !fields.charge_terminal_source_work(1) {
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(cutoff) = cutoff.as_deref_mut() {
                cutoff.scan_limit[0] = Some([block * 64, 1]);
            }
            retry.stop = SourceRetryStop::ScanWork;
            break 'scan;
        }
        while bits != 0 {
            let node = block * 64 + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if !fields.charge_terminal_source_work(1) {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(cutoff) = cutoff.as_deref_mut() {
                    cutoff.scan_limit[0] = Some([node, 2]);
                }
                retry.stop = SourceRetryStop::ScanWork;
                break 'scan;
            }
            let analysis = evaluation.analysis_at(node).ok_or_else(|| {
                failure(GraphReceiptError::Unsupported(
                    "invalid terminal source target coordinate",
                ))
            })?;
            let Ok(selected) = terminal_source_provider(analysis.providers(), identity, || {
                fields.charge_terminal_source_work(1)
            }) else {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(cutoff) = cutoff.as_deref_mut() {
                    cutoff.scan_limit[0] = Some([node, 3]);
                }
                retry.stop = SourceRetryStop::ScanWork;
                break 'scan;
            };
            let Some((slot, ProviderValue::Occurrence(provider))) = selected else {
                return Err(failure(GraphReceiptError::Unsupported(
                    "missing terminal source target provider",
                )));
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
                    cutoff.as_deref_mut().map(|cutoff| &mut cutoff.legacy_frozen_stop),
                )
            })?;
            retry.observe(&outcome);
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(cutoff) = cutoff.as_deref_mut() {
                cutoff.observe(0, (node, slot), &outcome, fields, budget.0);
            }
            match outcome {
                sealed_crate_fields::SourceFieldAdmission::Written => {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if let Some(membership) = membership.as_deref_mut() {
                        membership.mark(CutoffMembershipKind::SourceOriginal, node);
                    }
                    coverage.proved += 1;
                    coverage.origins[SourceOriginalGate::FrozenEntries as usize] -= 1;
                }
                sealed_crate_fields::SourceFieldAdmission::Limit => {
                    retry.stop = SourceRetryStop::Writer;
                    break 'scan;
                }
                sealed_crate_fields::SourceFieldAdmission::OriginalUnproved(
                    SourceOriginalGate::FrozenWork,
                ) => {
                    retry.stop = SourceRetryStop::FrozenWork;
                    break 'scan;
                }
                _ => {}
            }
        }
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
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(cutoff) = cutoff.as_deref_mut() {
                    cutoff.scan_limit[1] = Some([usize::from(node), 2]);
                }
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
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(cutoff) = cutoff.as_deref_mut() {
                    cutoff.scan_limit[1] = Some([usize::from(node), 3]);
                }
                break;
            };
            let Some((slot, ProviderValue::Occurrence(provider))) = selected else {
                return Err(failure(GraphReceiptError::Unsupported(
                    "missing native target carrier",
                )));
            };
            use sealed_crate_fields::SourceFieldAdmission::*;
            let outcome = writer.write(|writer| {
                fields.write_native_target_field(
                    writer,
                    budget,
                    (node as u32, slot as u32),
                    provider,
                    analysis,
                    context,
                )
            })?;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let Some(cutoff) = cutoff.as_deref_mut() {
                cutoff.observe(1, (usize::from(node), slot), &outcome, fields, budget.0);
            }
            match outcome {
                Written => {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if let Some(membership) = membership.as_deref_mut() {
                        membership.mark(CutoffMembershipKind::SourceNative, usize::from(node));
                    }
                    coverage.proved += 1;
                    coverage.shape -= 1;
                }
                Limit | OriginalUnproved(SourceOriginalGate::FrozenWork) => break,
                _ => {}
            }
        }
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(cutoff) = cutoff {
        cutoff.exit = Some(fields.terminal_source_frontier());
    }
    Ok(())
}

fn cquery_receipt(
    evaluation: &CqueryCommandEvaluation,
    completed_shapes: &mut Option<CrateInfoShapes>,
) -> ReceiptResult<CqueryGraphReceipt> {
    cquery_receipt_with_fixture(
        evaluation,
        completed_shapes,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        None,
    )
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum InstalledInheritedScan {
    #[default]
    NotOffered,
    NoOriginals,
    NoDefinitions,
    PrefixChanged,
    BlockWork,
    RowWork,
    ProviderWork,
    Complete,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
struct InstalledInheritedCrateTurn {
    skip: bool,
    skip_compile_data: bool,
    before_wire: (usize, usize),
    written_wire: (usize, usize),
    charged_visits: usize,
    frame_calls: usize,
    frame_visits: usize,
    frames_visited: usize,
    frames_written: usize,
    inherited_scan: InstalledInheritedScan,
    // Skipped, no pending rows, primary open, Source writer refused, no links,
    // prior writer refused, aggregate visits, aggregate bytes, writer quote, scan.
    stop: u8,
    offer: [usize; 6],
    pending_seen: usize,
    refusals: [u16; sealed_crate_fields::CrateOverlayRefusal::Writer as usize + 1],
    first_refusal: Option<[usize; 3]>,
    overlay_census: sealed_crate_fields::CrateOverlayCensus,
    after_source: Option<[usize; 5]>,
    source_cutoff: InstalledSourceCutoff,
    compile_data_donor: Option<serde_json::Value>,
    #[cfg(feature = "native-probe-observer")]
    compile_data_raw: Option<serde_json::Value>,
    #[cfg(feature = "native-probe-observer")]
    compile_data_alias_batch: Option<serde_json::Value>,
    #[cfg(feature = "native-probe-observer")]
    compile_data_prefix: Option<((u32, usize), sealed_crate_fields::CompileDataPrefix)>,
    #[cfg(feature = "native-probe-observer")]
    compile_data_prefix_report: Option<serde_json::Value>,
    compile_data_field_prepared: bool,
    compile_data_field_written: bool,
    compile_data_commit_coordinate: Option<[u32; 3]>,
    pair_prepared: Option<[u32; 4]>,
    pair_committed: Option<[u32; 4]>,
    pair_missing_siblings: u32,
    pairs_prepared: usize,
    pairs_committed: usize,
    first_uncommitted_pair: Option<sealed_crate_fields::RefusedCompilePair>,
    pair_preparation: Option<sealed_crate_fields::InstalledPairPreparation>,
    pair_alias_comparison: Option<sealed_crate_fields::InstalledPairAliasComparison>,
    terminal_provider_budget: [Option<InstalledTerminalProviderBudget>; 2],
    compare_cc_residue: bool,
    compare_cc_cpu_shelf: bool,
    cc_cpu_shelf_ranks: Option<u16>,
    cc_residue_prefix: Option<GraphReceiptDigest>,
    cc_residue_deferred: bool,
    whole_crate_commits: Option<InstalledWholeCrateCommits>,
    pairs_completed: usize,
    pair_complete: Option<[u32; 2]>,
    paired_wire: (usize, usize),
    whole_crate_wire: (usize, usize),
    complete_crate_attempt: Option<InstalledPairedCompletion>,
    capture_pair_cpu_prefix: bool,
    compare_pair_cpu_shelf: bool,
    pair_cpu_prefix: Option<GraphReceiptDigest>,
    pair_cpu_wide_env: [usize; 4],
    shared_crate_definitions: [usize; 3],
    compile_data_continuation: Option<[usize; 7]>,
    compile_data_target_preview: Option<[[usize; 4]; 3]>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
struct InstalledWholeCrateCommits {
    before: [usize; 2],
    after: [usize; 2],
    first: [u32; 4],
    last: [u32; 4],
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn installed_crate_omission_counts(
    omissions: &ProviderOmissions,
    crate_info: &ProviderIdentity,
    total: usize,
) -> [usize; 2] {
    [
        omissions.counts.get(crate_info).copied().unwrap_or(0) as usize,
        total,
    ]
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
struct InstalledPairedCompletion {
    // Aggregate and section balances at entry. Only committed wire uses
    // section headroom; the aggregate also pays refused optional attempts.
    offered: [usize; 4],
    counts: [usize; 3], // examined, body attempts, prepared
    spent: [usize; 4], // setup and body/scan work, attempted wire visits and bytes
    first: Option<(Option<[u32; 2]>, u8, u8, Option<[u8; 2]>, u8)>,
    environment_alias: Option<[u32; 4]>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn paired_cpu_shelf_shape(pairs: usize) -> usize {
    // A bounded diagnostic grant of one baseline definition bank per paid
    // pair. This is an effort limit rather than a quote for the row's shape.
    (pairs * 4_096).min(65_536)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn paired_cpu_shelf_funds_only_committed_ticket_shape() {
    assert_eq!(paired_cpu_shelf_shape(0), 0);
    assert_eq!(paired_cpu_shelf_shape(11), 45_056);
    assert_eq!(paired_cpu_shelf_shape(32_768), 65_536);
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl InstalledPairedCompletion {
    fn refuse(
        &mut self,
        row: Option<[u32; 2]>,
        phase: u8,
        reason: u8,
        field: Option<[u8; 2]>,
        raw_alias: u8,
    ) {
        self.first.get_or_insert((row, phase, reason, field, raw_alias));
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl InstalledInheritedCrateTurn {
    fn record_frame_attempt(
        &mut self,
        (node, slot): (usize, usize),
        visits: usize,
        outcome: Result<(), sealed_crate_fields::CrateOverlayRefusal>,
    ) {
        self.frame_calls += 1;
        self.frame_visits += visits;
        self.frames_visited += usize::from(visits != 0);
        match outcome {
            Err(refusal) => {
                self.refusals[refusal as usize] += 1;
                self.first_refusal.get_or_insert([node, slot, refusal as usize]);
            }
            Ok(()) => {
                assert!(visits != 0, "an inherited CrateInfo commitment must charge frame work");
                self.frames_written += 1;
            }
        }
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn installed_inherited_preflight_refusal_counts_without_a_visited_frame() {
    use sealed_crate_fields::CrateOverlayRefusal::{ByteQuote, VisitQuote};

    let mut turn = InstalledInheritedCrateTurn::default();
    turn.record_frame_attempt((3, 2), 0, Err(VisitQuote));
    assert_eq!((turn.frame_calls, turn.frames_visited, turn.frame_visits), (1, 0, 0));
    assert_eq!(turn.frames_written, 0);
    assert_eq!(turn.refusals[VisitQuote as usize], 1);
    assert_eq!(turn.first_refusal, Some([3, 2, VisitQuote as usize]));

    turn.record_frame_attempt((4, 2), 2, Err(ByteQuote));
    turn.record_frame_attempt((5, 2), 6, Ok(()));
    assert_eq!((turn.frame_calls, turn.frames_visited, turn.frame_visits), (3, 2, 8));
    assert_eq!(turn.frames_written, 1);
    assert_eq!(turn.refusals[ByteQuote as usize], 1);
    assert_eq!(turn.first_refusal, Some([3, 2, VisitQuote as usize]));
}

fn cquery_receipt_with_fixture(
    evaluation: &CqueryCommandEvaluation,
    completed_shapes: &mut Option<CrateInfoShapes>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] fixture: Option<
        &mut InstalledInheritedCrateTurn,
    >,
) -> ReceiptResult<CqueryGraphReceipt> {
    cquery_receipt_inner(
        evaluation,
        completed_shapes,
        true,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        false,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        false,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        0,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        fixture,
    )
}

fn cquery_receipt_inner(
    evaluation: &CqueryCommandEvaluation,
    completed_shapes: &mut Option<CrateInfoShapes>,
    use_dormant_cc_references: bool,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    use_dep_info_root_cutoff: bool,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    observe_cutoff_membership: bool,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    extra_terminal_visits: usize,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] mut fixture: Option<
        &mut InstalledInheritedCrateTurn,
    >,
) -> ReceiptResult<CqueryGraphReceipt> {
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
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let capture_compile_data = fixture.as_ref().is_none_or(|fixture| !fixture.skip_compile_data);
    #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
    let capture_compile_data = true;
    let mut compile_data_roots = capture_compile_data
        .then(|| {
            reserve_compile_data_roots(
                selected_nodes,
                crate_overlay_links.as_ref().map_or(0, Vec::capacity),
            )
        })
        .flatten();
    let mut crate_info_shapes = CrateInfoShapes::default();
    let mut provider_payloads_unprojected = 0usize;
    let mut sealed_crate_fields = sealed_crate_fields::SealedCrateFields::default();
    // Each selected node has at most one exact CrateInfo provider slot.
    let mut crate_pending = [0u64; TOPOLOGY_NODES.div_ceil(64)];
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
                        items
                            .item(|value| write_edge(value, edge, endpoint, &mut configurations))?;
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
                && let Some(family) = terminal_identities
                    .iter()
                    .position(|known| known == identity)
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
                        writer,
                        index,
                        ordinal,
                        provider,
                        &mut configurations,
                    )
                })? {
                    Ok(()) => unprojected -= 1,
                    Err(refusal) => match refusal.retry() {
                        Some(retry) => build_info_pending.push(index, retry).map_err(|cause| {
                            CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause)
                        })?,
                        None => {
                            let pending = build_info_pending
                                .push_early_work(index, refusal)
                                .map_err(|cause| {
                                    CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause)
                                })?;
                            if !pending {
                                provider_omissions.record_build_info_attempt(
                                    index as usize,
                                    ordinal,
                                    identity,
                                    refusal.reason(),
                                    false,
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
                                    native_payloads::write_slot(
                                        writer,
                                        10,
                                        index,
                                        ordinal,
                                        |value| archive.write(value, &mut configurations),
                                    )?;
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
                    provider_omissions.record_allocator_archive(
                        index as usize,
                        ordinal,
                        identity,
                        refusal,
                    );
                }
                continue;
            }
            if let ProviderValue::OutputGroupInfo(provider) = provider {
                let complete = output_group_roots
                    .write(|writer| {
                        let slot = u32::try_from(ordinal)
                            .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Rows))?;
                        write_output_group_roots(
                            writer,
                            &mut artifact_depsets,
                            index,
                            slot,
                            provider,
                        )
                    })
                    .map_err(|error| artifact_depsets.registration_failure(error))?;
                if complete {
                    unprojected -= 1;
                } else {
                    provider_omissions.record(
                        index as usize,
                        ordinal,
                        identity,
                        "output_group_native_artifact_provenance",
                    );
                }
                continue;
            }
            if identity != &crate_info_identity {
                let reason = match provider {
                    ProviderValue::DefaultInfo(_) | ProviderValue::FilesToRunProvider(_) => None,
                    ProviderValue::Occurrence(_)
                        if identity.is_builtin("DefaultInfo")
                            || identity.is_builtin("FilesToRunProvider") =>
                    {
                        None
                    }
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
    // Optional terminal controls reuse this retired stack/heap allowance.
    drop((crate_collections, crate_schemas));
    let topology = topology.finish()?;
    let filtered_topology = selected_filtered_topology(
        evaluation,
        &topology,
        &configurations.rows[..selected_configurations],
    )?;
    let (provider_visits, provider_bytes) =
        provider_identities
            .writer
            .finished_usage()
            .map_err(|cause| {
                CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause)
                    .with_visits("writer", provider_identities.writer.visit_usage())
            })?;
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
    let selected_source_index_bytes = if source_target_fields.pending != 0 && compile_data_roots.is_some() {
        crate_receipt_memo_bytes().unwrap_or_default().saturating_sub(
            sealed_crate_fields::PreparedCompileData::CONTROL_BYTES
                + sealed_crate_fields::PreparedCompileDataPair::CONTROL_BYTES
                + sealed_crate_fields::PreparedCrateCohort::minimum_storage_bytes()
                + sealed_crate_fields::PreparedCompleteCrate::CONTROL_BYTES,
        )
    } else {
        0
    };
    let (artifact_depsets, source_artifacts, artifact_work) = artifact_depsets
        .seal_with_selected_source_index(&mut configurations, selected_source_index_bytes)?;
    let retired_crate_bytes = crate_receipt_memo_bytes()
        .and_then(|retired| retired.checked_sub(source_artifacts.selected_index_bytes()));
    let mut source_artifacts = (source_target_fields.pending != 0).then_some(source_artifacts);
    let configuration_digest = configurations
        .finish(GraphReceiptVerb::Cquery)
        .map_err(|cause| CqueryReceiptFailure::section(CONFIGURATION_SECTION, cause))?;
    // Give the sealed link providers the actual joint slack after the required slices.
    // The provider section already includes its trailer in the base usage.
    let required_tail = [
        native_default.digest,
        artifact_depsets,
        configuration_digest,
    ];
    let mut link_payload_budget = (
        CQUERY_VISITS
            .saturating_sub(visits + required_tail.iter().map(|row| row.visits).sum::<usize>()),
        CQUERY_BYTES.saturating_sub(
            bytes
                + required_tail
                    .iter()
                    .map(|row| row.encoded_bytes)
                    .sum::<usize>(),
        ),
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
                let ranked = terminal_identities
                    .iter()
                    .position(|known| known == identity)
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
                        mark_pending(
                            &mut extended[rust_kind.expect("selected Rust payload")],
                            node,
                        );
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
            let (slot, (_, provider)) = analysis
                .providers()
                .iter()
                .enumerate()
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
                    None,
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
                    if gate == SourceOriginalGate::FrozenEntries && !source_retry_allocation_refused
                    {
                        let pending = source_retries.get_or_insert_with(Vec::new);
                        let slots = TOPOLOGY_NODES.div_ceil(64);
                        if pending.is_empty() {
                            source_retry_allocation_refused =
                                pending.try_reserve_exact(slots).is_err()
                                    || pending.capacity() != slots;
                            if source_retry_allocation_refused {
                                source_retries = None;
                                continue;
                            }
                            pending.resize(slots, 0u64);
                        }
                        pending[node / 64] |= 1 << (node % 64);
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
            let rank = previous_terminal_rank(&mut dep_ranks, || {
                matches!(
                    analysis.providers().get(&terminal_identities[0]),
                    Some(ProviderValue::Occurrence(_)),
                )
            });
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
                    Err(SHAPE_WORK_LIMIT)
                        if kind == 0 && terminal_shapes.record(0, node, rank, SHAPE_WORK_LIMIT) => {
                    }
                    Err(reason) => provider_omissions.record(node, slot, identity, reason),
                }
            }
        }
        for (node, analysis) in evaluation.analyses().enumerate() {
            if !is_pending(&crate_pending, node) {
                continue;
            }
            let (slot, (_, provider)) = analysis
                .providers()
                .iter()
                .enumerate()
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
                        Err(reason) => {
                            provider_omissions.record(node, slot, &crate_info_identity, reason)
                        }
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
        let (slot, (_, provider)) = analysis
            .providers()
            .iter()
            .enumerate()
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
        sealed_crate_fields
            .open_late_ordinals()
            .map_err(|cause| CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION, cause))?;
        for (node, analysis) in evaluation.analyses().enumerate() {
            if !is_pending(&allocator_archive_pending, node) {
                continue;
            }
            let (slot, (identity, provider)) = analysis
                .providers()
                .iter()
                .enumerate()
                .find(|(_, (identity, _))| is_allocator_archive(identity))
                .expect("pending allocator archive slot is unchanged");
            let ProviderValue::Occurrence(provider) = provider else {
                unreachable!("pending allocator archive occurrence is unchanged");
            };
            match provider_identities.write(|writer| {
                sealed_crate_fields.write_late_allocator_archive(
                    writer,
                    &mut link_payload_budget,
                    (node as u32, slot),
                    provider,
                    &mut configurations,
                )
            })? {
                Ok(()) => provider_payloads_unprojected -= 1,
                Err(refusal) => {
                    provider_omissions.record_allocator_archive(node, slot, identity, refusal)
                }
            }
        }
    }
    // Only definition refusals survived the primary sweep. Use residual
    // credit after the other optional families have had their original turns.
    if extended
        .iter()
        .flatten()
        .chain(&crate_pending)
        .any(|&word| word != 0)
    {
        let opened = !source_writer_exhausted
            && link_payload_budget.0 != 0
            && link_payload_budget.1 != 0
            && sealed_crate_fields.open_remaining_rust_definitions();
        let mut dep_ranks = terminal_shapes.dense_count(0);
        for (node, analysis) in evaluation.analyses().enumerate().rev() {
            let rank = previous_terminal_rank(&mut dep_ranks, || {
                matches!(
                    analysis.providers().get(&terminal_identities[0]),
                    Some(ProviderValue::Occurrence(_)),
                )
            });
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
                                writer,
                                &mut link_payload_budget,
                                (node as u32, slot),
                                provider,
                                &mut configurations,
                            )
                        } else {
                            sealed_crate_fields.write_selected_link_payload(
                                writer,
                                node as u32,
                                slot,
                                provider,
                                &mut configurations,
                                &mut link_payload_budget,
                            )
                        }
                    })?
                };
                if crate_info
                    && retain_terminal_crate(&mut crate_pending, &mut extended[1], node, result)
                {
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
        &[
            TerminalBuildInfoPass::Reference,
            TerminalBuildInfoPass::LateWork,
        ],
        evaluation,
        &mut provider_identities,
        &mut sealed_crate_fields,
        &mut configurations,
        &mut link_payload_budget,
        &mut provider_omissions,
        &mut provider_payloads_unprojected,
    )?;
    provider_omissions.late_rust_shape = sealed_crate_fields.late_rust_shape();
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let before_dep_info = provider_identities.write(|writer| writer.current_digest())?;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let retain_terminal_suffix = extra_terminal_visits != 0;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if observe_cutoff_membership {
        let mut membership = InstalledCutoffMembership::new(
            provider_payloads_unprojected, source_target_fields.proved,
        )?;
        membership.budget_before = link_payload_budget;
        membership.extra_visits = extra_terminal_visits;
        provider_omissions.cutoff_membership = Some(membership);
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if extra_terminal_visits != 0 {
        // Validate the opt-in here. Additional visits are unavailable to
        // every existing turn, including the complete Source/pair prefix.
        if extra_terminal_visits != 3 * CQUERY_VISITS || !observe_cutoff_membership
            || use_dep_info_root_cutoff
        {
            return Err(CqueryReceiptFailure::section(PROVIDER_IDENTITY_SECTION,
                GraphReceiptError::Unsupported("invalid expanded terminal probe")));
        }
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if use_dep_info_root_cutoff {
        sealed_crate_fields.enable_dep_info_root_cutoff();
    }
    finish_terminal_shapes(
        &mut terminal_shapes,
        0,
        TerminalProviderPledge::WholeSection,
        &terminal_identities[0],
        evaluation,
        &mut provider_identities,
        &mut sealed_crate_fields,
        &mut configurations,
        &mut link_payload_budget,
        source_writer_exhausted,
        &mut provider_omissions,
        &mut provider_payloads_unprojected,
        None,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        retain_terminal_suffix,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        fixture.as_deref_mut().map(|fixture| &mut fixture.terminal_provider_budget[0]),
    )?;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let saved_dep_info_work = if sealed_crate_fields.used_dep_info_root_cutoff() {
        let invalid = || CqueryReceiptFailure::section(
            PROVIDER_IDENTITY_SECTION, GraphReceiptError::Unsupported("invalid DepInfo cutoff balance"),
        );
        let [offered, used] = provider_omissions.terminal_shapes[0].ok_or_else(invalid)?.work;
        let saved = offered.checked_sub(used).ok_or_else(invalid)? as usize;
        let (_, remaining_shape) = terminal_dep_info_visit_budget(
            link_payload_budget.0, provider_identities.writer.visit_usage(),
        );
        if saved != remaining_shape {
            return Err(invalid());
        }
        saved
    } else {
        0
    };
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let dep_info_root_cutoff = InstalledDepInfoRootCutoff {
        before: before_dep_info,
        after: provider_identities.write(|writer| writer.current_digest())?,
        budget: link_payload_budget,
        proof_work: sealed_crate_fields.proof_work(),
        configuration_work: configurations.work_bytes,
        withheld: saved_dep_info_work,
    };
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    {
        // The existing shape loan's actual unused visits remain disjoint
        // from wire. Hold just that residual across the older proof turns.
        link_payload_budget.0 -= saved_dep_info_work;
    }
    // The paid depset suffix may now admit new rows without changing any
    // of the legacy BuildInfo or DepInfo turns on the original frontier.
    sealed_crate_fields.allow_terminal_depsets();
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let defer_cc = fixture
        .as_ref()
        .is_some_and(|fixture| fixture.compare_cc_residue)
        && terminal_shapes.has_family(1)
        && !source_writer_exhausted
        && terminal_dep_info_visit_budget(
            link_payload_budget.0,
            provider_identities.writer.visit_usage(),
        )
        .1 == 0;
    #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
    let defer_cc = false;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let legacy_fixture_turn = fixture.is_some();
    #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
    let legacy_fixture_turn = false;
    if !defer_cc
        && !legacy_fixture_turn
        && !source_writer_exhausted
        && terminal_dep_info_visit_budget(
            link_payload_budget.0,
            provider_identities.writer.visit_usage(),
        ).1 == 0
        && terminal_shapes.has_family(1)
        && provider_omissions.reserve_terminal_omission_identity(&terminal_identities[1])
    {
        let [before, capacity] = sealed_crate_fields.terminal_shape_definitions();
        // A completed turn has a nonempty candidate count. Reuse its report
        // row to remember this closed turn's frontier until final settlement.
        provider_omissions.terminal_shapes[1] = Some(TerminalShapeProgress {
            definitions: [before, before, capacity],
            ..Default::default()
        });
    } else if !defer_cc {
        finish_terminal_shapes(
            &mut terminal_shapes,
            1,
            TerminalProviderPledge::WholeSection,
            &terminal_identities[1],
            evaluation,
            &mut provider_identities,
            &mut sealed_crate_fields,
            &mut configurations,
            &mut link_payload_budget,
            source_writer_exhausted,
            &mut provider_omissions,
            &mut provider_payloads_unprojected,
            None,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            retain_terminal_suffix,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            fixture.as_deref_mut().map(|fixture| &mut fixture.terminal_provider_budget[1]),
        )?;
    }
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
    let dormant_crate_proofs = finish_terminal_crates(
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
    #[cfg(all(
        test,
        feature = "installed-cquery-diagnostic",
        feature = "native-probe-observer"
    ))]
    let compile_data_diagnostic_bytes = if fixture.is_some() {
        sealed_crate_fields::ConfirmedCompileData::CONTROL_BYTES
    } else {
        0
    };
    #[cfg(not(all(
        test,
        feature = "installed-cquery-diagnostic",
        feature = "native-probe-observer"
    )))]
    let compile_data_diagnostic_bytes = 0;
    if source_candidates != 0
        && !source_writer_exhausted
        && link_payload_budget.1 != 0
        && let Some(sources) = source_artifacts.as_ref()
        && let Some(required) = crate_overlay_links.as_deref()
        && let Some(roots) = compile_data_roots.as_deref()
        && retired_crate_bytes.is_some_and(|retired| {
            retired >= sealed_crate_fields::PreparedCompileData::CONTROL_BYTES
        })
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
            retired_crate_bytes.unwrap_or_default().saturating_sub(
                sealed_crate_fields::PreparedCompileData::CONTROL_BYTES
                    + sealed_crate_fields::PreparedCompileDataPair::CONTROL_BYTES
                    + sealed_crate_fields::PreparedCrateCohort::minimum_storage_bytes()
                    + sealed_crate_fields::PreparedCompleteCrate::CONTROL_BYTES
                    + compile_data_diagnostic_bytes,
            ),
            &mut work,
        );
        link_payload_budget.0 -= available - work;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(fixture) = fixture.as_deref_mut() {
            fixture.compile_data_field_prepared = compile_data.is_some();
        }
    }
    let mut compile_pairs = sealed_crate_fields::PreparedCrateCohort::default();
    let mut primary_reserve = 0;
    let mut pair_missing_siblings = 0;
    if let Some(primary) = &compile_data
        && let Some(sources) = source_artifacts.as_mut()
        && let Some(required) = crate_overlay_links.as_deref()
        && let Some(roots) = compile_data_roots.as_deref()
        && retired_crate_bytes.is_some_and(|retired| {
            retired >= sealed_crate_fields::PreparedCompileData::CONTROL_BYTES
                + sealed_crate_fields::PreparedCompileDataPair::CONTROL_BYTES
        })
    {
        let prior_replay = sealed_crate_fields.terminal_source_frontier()[2];
        primary_reserve = primary.terminal_visit_reserve(prior_replay + artifact_work.remaining());
        let (visits, _) = provider_identities.write(|writer| writer.finished_usage())?;
        let available = link_payload_budget.0
            .min(provider_identities.writer.visit_usage().1 - visits)
            .saturating_sub(source_reserve.0)
            .saturating_sub(primary_reserve);
        let mut work = available;
        let staged_bytes = retired_crate_bytes.unwrap_or_default().saturating_sub(
            sealed_crate_fields::PreparedCompileData::CONTROL_BYTES
                + sealed_crate_fields::PreparedCompileDataPair::CONTROL_BYTES
                + primary.prefix_bytes()
                + compile_data_diagnostic_bytes
                + sealed_crate_fields::PreparedCompleteCrate::CONTROL_BYTES,
        );
        compile_pairs = sealed_crate_fields.prepare_compile_data_pairs(
            evaluation,
            &crate_pending,
            required,
            roots,
            &crate_info_identity,
            sources,
            primary,
            staged_bytes,
            &mut pair_missing_siblings,
            &mut work,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            fixture.as_deref_mut().map(|fixture| &mut fixture.pair_preparation),
        );
        link_payload_budget.0 -= available - work;
    }
    // CcInfos keeps its separate paid definition scratch through Source.
    // The retired crate memo pays only the indexed cohort and one packed row.
    let keep_pair_definitions = !compile_pairs.is_empty();
    if compile_pairs.len() >= 2 && !source_writer_exhausted {
        let (visits, _) = provider_identities.write(|writer| writer.finished_usage())?;
        let protected = source_reserve.0 + primary_reserve;
        let available = link_payload_budget.0
            .min(provider_identities.writer.visit_usage().1 - visits)
            .saturating_sub(protected);
        let mut work = available;
        sealed_crate_fields.prepare_shared_definition_index(&mut work);
        let spent = available - work;
        link_payload_budget.0 -= spent;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(fixture) = fixture.as_deref_mut() {
            fixture.shared_crate_definitions[0] = spent;
        }
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(fixture) = fixture.as_deref_mut() {
        fixture.pair_prepared = compile_pairs.first_coordinate();
        fixture.pairs_prepared = compile_pairs.len();
        fixture.pair_missing_siblings = pair_missing_siblings;
    }
    #[cfg(not(all(
        test,
        feature = "installed-cquery-diagnostic",
        feature = "native-probe-observer"
    )))]
    drop(compile_data_roots);
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let (run_inherited_crates, before) = match fixture.as_ref() {
        Some(fixture) => (
            !fixture.skip,
            Some((
                provider_identities.write(|writer| writer.finished_usage())?,
                link_payload_budget.0,
            )),
        ),
        None => (false, None),
    };
    #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
    let run_inherited_crates = false;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(fixture) = fixture.as_deref_mut() {
        fixture.stop = match dormant_crate_proofs {
            _ if !run_inherited_crates => 0,
            None => 1,
            Some(false) => 2,
            Some(true) => 3,
        };
    }
    if run_inherited_crates && dormant_crate_proofs == Some(true) && !source_writer_exhausted {
        // The earlier source census upper-bounds the actual retry bitmap.
        // Give the hit-only turn only the writer headroom Source cannot use.
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let (Some(fixture), Some(((visits, bytes), _))) = (fixture.as_deref_mut(), before) {
            fixture.offer = [
                link_payload_budget.0,
                link_payload_budget.1,
                provider_identities.writer.visit_usage().1 - visits,
                provider_identities.writer.encoded_byte_usage().1 - bytes,
                source_reserve.0,
                source_reserve.1,
            ];
        }
        finish_inherited_crate_fallback(
            &mut crate_pending,
            &crate_info_fields.sha256,
            crate_overlay_links.as_deref().unwrap_or_default(),
            &crate_info_identity,
            evaluation,
            &mut provider_identities,
            &mut sealed_crate_fields,
            &mut link_payload_budget,
            (
                source_reserve.0 + if compile_pairs.is_empty() { 0 } else { primary_reserve },
                source_reserve.1,
            ),
            compile_data.as_ref().and_then(|primary| primary.frozen_prefix()),
            &mut provider_omissions,
            &mut provider_payloads_unprojected,
            #[cfg(all(
                test,
                feature = "installed-cquery-diagnostic",
                feature = "native-probe-observer"
            ))]
            compile_data_roots
                .as_deref()
                .zip(source_artifacts.as_ref())
                .filter(|_| {
                    retired_crate_bytes.is_some_and(|retired| {
                        retired
                            >= sealed_crate_fields::PreparedCompileData::CONTROL_BYTES
                                + sealed_crate_fields::ConfirmedCompileData::CONTROL_BYTES
                                + compile_data.as_ref().map_or(0, |primary| primary.prefix_bytes())
                                + compile_pairs.storage_bytes()
                                + if keep_pair_definitions {
                                    sealed_crate_fields::PreparedCompleteCrate::CONTROL_BYTES
                                } else {
                                    0
                                }
                                + if compile_pairs.is_empty() {
                                    0
                                } else {
                                    sealed_crate_fields::PreparedCompileDataPair::CONTROL_BYTES
                                }
                    })
                }),
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            fixture.as_deref_mut(),
        )?;
    }
    #[cfg(all(
        test,
        feature = "installed-cquery-diagnostic",
        feature = "native-probe-observer"
    ))]
    drop(compile_data_roots);
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let (Some(fixture), Some((wire, visits))) = (fixture.as_deref_mut(), before) {
        let after = provider_identities.write(|writer| writer.finished_usage())?;
        fixture.before_wire = wire;
        fixture.written_wire = (after.0 - wire.0, after.1 - wire.1);
        fixture.charged_visits = visits - link_payload_budget.0;
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(fixture) = fixture.as_deref_mut()
        // Pinned CrateInfo schema field 2 is compile_data. Class 1 is a sealed
        // artifact depset, distinct from the "native atom" shape.
        && fixture.overlay_census.cfgs_root_definition_missing == Some([2, 1])
        && let Some([node, slot, _, _]) = fixture.overlay_census.cfgs_root_followup
    {
        let donor = (|| {
            let analysis = evaluation.analysis_at(node)?;
            // The probe already validated this coordinate. Bound the read even
            // if the selected fixture's provider shape changes independently.
            if slot >= 64 {
                return None;
            }
            let (identity, value) = analysis.providers().iter().nth(slot)?;
            let ProviderValue::Occurrence(provider) = value else {
                return None;
            };
            if identity != &crate_info_identity {
                return None;
            }
            sealed_crate_fields.compile_data_donor_probe(provider, source_artifacts.as_ref())
        })();
        fixture.compile_data_donor = Some(serde_json::json!({"row": [node, slot], "probe": donor}));
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
    if let Some((_, prefix)) = fixture.as_deref_mut().and_then(|turn| turn.compile_data_prefix.as_mut()) {
        prefix.at_source_entry = sealed_crate_fields.compile_data_prefix_still_live(prefix);
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(turn) = fixture.as_deref_mut()
        && let Some([node, slot, 1, 3, 2, guard, _]) = turn.compile_data_continuation
        && guard == sealed_crate_fields::CrateOverlayRefusal::DefinitionMissing as usize
    {
        // The completed preview already selected this exact live CrateInfo
        // coordinate. Its field is the schema's sealed Target depset.
        let prior = crate_overlay_links.as_ref().is_some_and(|links| {
            links.get(node).is_some_and(|links| {
                matches!(
                    links.field("compile_data_targets"),
                    Some(CratePriorField::SelectedSource)
                )
            })
        });
        let legacy = source_retries
            .as_ref()
            .and_then(|rows| rows.get(node / u64::BITS as usize))
            .is_some_and(|row| row & (1 << (node % u64::BITS as usize)) != 0);
        // Candidates are queued once in ascending selected node order.
        let native = u16::try_from(node)
            .is_ok_and(|node| native_target_retries.rows.binary_search(&node).is_ok());
        turn.source_cutoff.watched = Some(InstalledSourceWatch {
            coordinate: (node, slot),
            prior,
            eligibility: u8::from(legacy) | (u8::from(native) << 1),
            attempt: None,
        });
    }
    if let Some(sources) = source_artifacts
        && (source_retries.is_some() || !native_target_retries.rows.is_empty())
        && !source_writer_exhausted
        && link_payload_budget.0 != 0
        && link_payload_budget.1 != 0
    {
        finish_terminal_source_targets(
            source_retries.as_deref().unwrap_or_default(),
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
            keep_pair_definitions,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            fixture.as_deref_mut().map(|fixture| &mut fixture.source_cutoff),
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            provider_omissions.cutoff_membership.as_mut(),
        )?;
    }
    #[cfg(all(
        test,
        feature = "installed-cquery-diagnostic",
        feature = "native-probe-observer"
    ))]
    if let Some(fixture) = fixture.as_deref_mut() {
        use slug_build_api_v2::published_value::PublishedValueError;

        let census = &fixture.overlay_census;
        let coordinate = census
            .first_compile_data_miss
            .map(|row| (0, row))
            .or_else(|| {
                (census.cfgs_root_definition_missing == Some([2, 1])).then_some(())?;
                let [node, slot, ..] = census.cfgs_root_followup?;
                Some((1, (u32::try_from(node).ok()?, slot)))
            });
        if let Some((trigger, (node, slot))) = coordinate.filter(|(_, (_, slot))| *slot < 64) {
            let (visits, _) = provider_identities.write(|writer| writer.finished_usage())?;
            let available = link_payload_budget
                .0
                .min(provider_identities.writer.visit_usage().1 - visits);
            let probe = (|| {
                let (identity, value) = evaluation
                    .analysis_at(node as usize)?
                    .providers()
                    .iter()
                    .nth(slot)?;
                let ProviderValue::Occurrence(provider) = value else {
                    return None;
                };
                if identity != &crate_info_identity {
                    return None;
                }
                let root = provider.original_origin()?;
                let field = provider.field("compile_data")?.original_origin()?;
                let anchors = [root, field].map(|value| match value.original_slot() {
                    None => 0,
                    Some(slot)
                        if value
                            .arena()
                            .originals()
                            .anchored_occurrence(slot)
                            .is_none() =>
                    {
                        1
                    }
                    _ => 2,
                });
                let (status, raw) = match slug_analysis_v2::receipt_direct_file_occurrences(
                    root,
                    "compile_data",
                    field,
                ) {
                    Ok(Some(probe)) => {
                        // Model an allowance after paying the frozen carrier walk.
                        // This observer leaves the writer and ordinal banks intact.
                        if let Some(mut work) = available.checked_sub(probe.work) {
                            let initial = work;
                            let mut covered = false;
                            if source_target_fields.terminal_retry.is_some()
                                && let Some((coordinate, prefix)) = &fixture.compile_data_prefix
                                && *coordinate == (node, slot)
                                && let Some((counts, result)) = sealed_crate_fields
                                    .probe_compile_data_carried_tail(
                                        prefix,
                                        root,
                                        probe.frozen_keys(),
                                        &mut work,
                                    )
                            {
                                covered = result.is_ok();
                                let (status, ordinals) = match result {
                                    Ok(keys) => (0, Some(serde_json::json!(&keys[..=probe.count]))),
                                    Err(PublishedValueError::Limit(_)) => (1, None),
                                    Err(_) => (2, None),
                                };
                                fixture.compile_data_prefix_report = Some(serde_json::json!({
                                    "row": [node, slot],
                                    "early": prefix.work,
                                    "late": [available, probe.work, initial - work],
                                    "counts": [prefix.counts, counts],
                                    "status": status,
                                    "ordinals": ordinals,
                                }));
                            }
                            if !covered
                                && let Some((counts, result)) = sealed_crate_fields
                                    .probe_compile_data_frozen_batch(probe.frozen_keys(), &mut work)
                            {
                                let (status, ordinals) = match result {
                                    Ok(keys) => (0, Some(serde_json::json!(&keys[..=probe.count]))),
                                    Err(PublishedValueError::Limit(
                                        "receipt original occurrence work",
                                    )) => (1, None),
                                    Err(PublishedValueError::Limit(_)) => (2, None),
                                    Err(_) => (3, None),
                                };
                                fixture.compile_data_alias_batch = Some(serde_json::json!({
                                    "row": [node, slot],
                                    "work": [available, probe.work, initial - work],
                                    "counts": counts,
                                    "status": status,
                                    "ordinals": ordinals,
                                }));
                            }
                        }
                        (
                            0,
                            Some(serde_json::json!([
                                probe.route,
                                probe.work,
                                &probe.slots[..probe.count]
                            ])),
                        )
                    }
                    Ok(None) => (1, None),
                    Err(PublishedValueError::Unsupported(_)) => (2, None),
                    Err(PublishedValueError::Limit(_)) => (3, None),
                    Err(_) => (4, None),
                };
                Some(serde_json::json!([anchors, status, raw]))
            })();
            fixture.compile_data_raw =
                Some(serde_json::json!({"row": [node, slot], "trigger": trigger, "probe": probe}));
        }
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(fixture) = fixture.as_deref_mut()
        && source_target_fields.terminal_retry.is_some()
    {
        // Observe existing frontier headroom after all Source attempts have retired.
        let [used, limit, work, bytes] = sealed_crate_fields.terminal_source_frontier();
        let (wire_visits, wire_bytes) =
            provider_identities.write(|writer| writer.finished_usage())?;
        fixture.after_source = Some([
            limit - used,
            work,
            bytes,
            link_payload_budget
                .0
                .min(provider_identities.writer.visit_usage().1 - wire_visits),
            link_payload_budget
                .1
                .min(provider_identities.writer.encoded_byte_usage().1 - wire_bytes),
        ]);
    }
    let mut frozen_prefix = None;
    if let Some(mut compile_data) = compile_data
        && source_target_fields.terminal_retry.is_some()
    {
        frozen_prefix = compile_data.take_prefix();
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let coordinate = compile_data.receipt_coordinate();
        let written = provider_identities.write(|writer| {
            sealed_crate_fields.write_compile_data_supplement(
                evaluation,
                writer,
                &mut link_payload_budget,
                [&crate_info_fields.sha256, &artifact_depsets.sha256],
                compile_data,
            )
        })?;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(fixture) = fixture.as_deref_mut() {
            fixture.compile_data_field_written = written;
            fixture.compile_data_commit_coordinate = written.then_some(coordinate);
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if written && let Some(membership) = &mut provider_omissions.cutoff_membership {
            membership.primary = Some(coordinate);
        }
        if written && !compile_pairs.is_empty() {
            provider_identities.write(|writer| {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let before_pairs = writer.finished_usage()?;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let (refusal, alias_comparison) = if let Some(fixture) = fixture.as_deref_mut() {
                    (Some(&mut fixture.first_uncommitted_pair), fixture.pair_alias_comparison.as_mut())
                } else {
                    (None, None)
                };
                let mut committed = sealed_crate_fields.write_compile_data_cohort(
                    evaluation,
                    writer,
                    &mut link_payload_budget,
                    [&crate_info_fields.sha256, &artifact_depsets.sha256],
                    compile_pairs,
                    frozen_prefix.as_ref(),
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    refusal,
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    alias_comparison,
                )?;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let after_pairs = committed.finished_usage()?;
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(membership) = &mut provider_omissions.cutoff_membership {
                    membership.pair_rows = committed.len();
                    for coordinate in committed.committed_coordinates() {
                        membership.mark(CutoffMembershipKind::CompilePair, coordinate[0] as usize);
                    }
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(fixture) = fixture.as_deref_mut() {
                    fixture.pair_committed = committed.first_coordinate();
                    fixture.pairs_committed = committed.len();
                    fixture.paired_wire = installed_writer_delta(before_pairs, after_pairs);
                    if fixture.capture_pair_cpu_prefix {
                        fixture.pair_cpu_prefix = Some(committed.current_digest()?);
                    }
                }
                if committed.is_empty() {
                    return Ok(());
                }
                let (visits, bytes) = committed.writer_headroom()?;
                let wire_offer = (link_payload_budget.0.min(visits), link_payload_budget.1.min(bytes));
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let shape_shelf = fixture.as_ref().and_then(|fixture| {
                    fixture.compare_pair_cpu_shelf.then(|| paired_cpu_shelf_shape(committed.len()))
                });
                #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
                let shape_shelf: Option<usize> = None;
                let mut shelf_wire = wire_offer;
                let mut residual = (shape_shelf.unwrap_or(wire_offer.0), wire_offer.1);
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                let mut attempt = InstalledPairedCompletion {
                    offered: [link_payload_budget.0, link_payload_budget.1, visits, bytes],
                    ..Default::default()
                };
                let minimum = sealed_crate_fields::PreparedCompleteCrate::minimum_wire(REQUIRED_CRATE_FIELDS.len());
                let visit_refused = if shape_shelf.is_some() {
                    wire_offer.0 < minimum.0
                } else {
                    residual.0 <= minimum.0
                };
                if visit_refused || residual.1 < minimum.1 {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if let Some(fixture) = fixture.as_deref_mut() {
                        let bound = u8::from(visit_refused) + 2 * u8::from(residual.1 < minimum.1);
                        attempt.refuse(None, 1, bound, None, 0);
                        fixture.complete_crate_attempt = Some(attempt);
                    }
                    return Ok(());
                }
                let initial = residual;
                let result = sealed_crate_fields.with_paired_crates(
                    &mut residual,
                    frozen_prefix.as_ref(),
                    |mut inherited, residual| -> Result<(), GraphReceiptError> {
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        {
                            attempt.spent[0] = initial.0 - residual.0;
                        }
                        while let Some(ticket) = committed.next() {
                            let row = ticket.row();
                            let [node, slot, _, _] = row.coordinate;
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            {
                                attempt.counts[0] += 1;
                            }
                            let Some(work) = residual.0.checked_sub(1) else {
                                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                attempt.refuse(Some([node, slot]), 4, 1, None, 0);
                                break;
                            };
                            residual.0 = work;
                            if !is_pending(&crate_pending, node as usize) {
                                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                attempt.refuse(Some([node, slot]), 3, 1, None, 0);
                                continue;
                            }
                            let Some(links) = crate_overlay_links.as_ref()
                                .and_then(|links| links.get(node as usize)).copied()
                            else {
                                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                attempt.refuse(Some([node, slot]), 3, 2, None, 0);
                                continue;
                            };
                            let (visits, bytes) = ticket.writer_headroom()?;
                            let minimum = sealed_crate_fields::PreparedCompleteCrate::minimum_wire(
                                row.provider.fields().len(),
                            );
                            let (shape, wire_visits, wire_bytes) = if shape_shelf.is_some() {
                                (residual.0, shelf_wire.0, shelf_wire.1)
                            } else {
                                (residual.0.min(visits).saturating_sub(minimum.0), residual.0, residual.1)
                            };
                            let mut work = (shape, wire_bytes.min(bytes));
                            let visit_refused = work.0 == 0 || wire_visits.min(visits) < minimum.0;
                            if visit_refused || work.1 < minimum.1 {
                                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                {
                                    let bound = u8::from(visit_refused) + 2 * u8::from(work.1 < minimum.1);
                                    attempt.refuse(Some([node, slot]), 4, bound, None, 0);
                                }
                                break;
                            }
                            let offered = work.0;
                            let selected = SelectedCrateLinks {
                                coordinate: (node, slot as usize),
                                provider: row.provider,
                                links,
                            };
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            let mut probe = sealed_crate_fields::PairedCrateProbe::default();
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            {
                                attempt.counts[1] += 1;
                            }
                            let mut env = sealed_crate_fields::TerminalEnvOrdinals::default();
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            let definition_probes = inherited.shared_definition_probes();
                            let prepared = inherited.prepare_complete_crate(
                                &mut work, row, &selected, &crate_info_fields.sha256, &mut env,
                                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                &mut probe,
                            );
                            residual.0 -= offered - work.0;
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            if let Some(fixture) = fixture.as_deref_mut() {
                                let probes = inherited.shared_definition_probes() - definition_probes;
                                fixture.shared_crate_definitions[1] += usize::from(probes != 0);
                                fixture.shared_crate_definitions[2] += probes;
                            }
                            let prepared = match prepared? {
                                Ok(prepared) => prepared,
                                Err(refusal) => {
                                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                    {
                                        if probe.field == Some([17, 6]) && probe.raw_alias != 0
                                            && let Some(location) = probe.env_slot
                                        {
                                            attempt.environment_alias.get_or_insert([
                                                node, slot, u32::from(location), u32::from(probe.raw_alias),
                                            ]);
                                        }
                                        use sealed_crate_fields::CrateOverlayRefusal::{
                                            AliasMissing, SyntheticAliasUnchecked,
                                        };
                                        let alias = if matches!(refusal, AliasMissing | SyntheticAliasUnchecked) {
                                            probe.raw_alias
                                        } else {
                                            0
                                        };
                                        attempt.refuse(Some([node, slot]), 5, refusal as u8, probe.field, alias);
                                    }
                                    #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
                                    let _ = refusal;
                                    continue;
                                }
                            };
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            let wide = shape_shelf.is_some() && prepared.has_deferred_environment();
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            if let Some(fixture) = fixture.as_deref_mut().filter(|_| wide) {
                                fixture.pair_cpu_wide_env[0] += 1;
                            }
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            let audited = fixture.as_ref().map(|_| {
                                (
                                    prepared.coordinate_for_installed_test(),
                                    installed_crate_omission_counts(
                                        &provider_omissions, &crate_info_identity,
                                        provider_payloads_unprojected,
                                    ),
                                )
                            });
                            let mut transaction_work = if shape_shelf.is_some() {
                                residual.0
                            } else {
                                residual.0.saturating_sub(minimum.0)
                            };
                            let offered_transaction = transaction_work;
                            let wire_budget = if shape_shelf.is_some() {
                                &mut shelf_wire
                            } else {
                                &mut *residual
                            };
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            let before_wire = {
                                attempt.counts[2] += 1;
                                probe.field = None;
                                probe.raw_alias = 0;
                                *wire_budget
                            };
                            let written = inherited.write_complete_crate(
                                prepared, ticket, wire_budget, &mut transaction_work, env,
                                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                &mut probe,
                            )?;
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            {
                                attempt.spent[2] += before_wire.0 - wire_budget.0;
                                attempt.spent[3] += before_wire.1 - wire_budget.1;
                                if let Some(fixture) = fixture.as_deref_mut().filter(|_| wide) {
                                    let spent = offered_transaction - transaction_work;
                                    fixture.pair_cpu_wide_env[1] += usize::from(spent != 0);
                                    fixture.pair_cpu_wide_env[2] += usize::from(written);
                                    fixture.pair_cpu_wide_env[3] += spent;
                                }
                                if !written {
                                    attempt.refuse(Some([node, slot]), 6, probe.raw_alias, probe.field, 0);
                                }
                            }
                            residual.0 -= offered_transaction - transaction_work;
                            if written {
                                clear_pending(&mut crate_pending, node as usize);
                                provider_omissions.remove_recovered_crate(
                                    (node as usize, slot as usize), &crate_info_identity,
                                );
                                provider_payloads_unprojected -= 1;
                            }
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            if let Some((fixture, (coordinate, before))) =
                                fixture.as_deref_mut().zip(audited)
                            {
                                let after = installed_crate_omission_counts(
                                    &provider_omissions, &crate_info_identity,
                                    provider_payloads_unprojected,
                                );
                                let remaining = committed.writer_headroom()?;
                                assert_eq!(is_pending(&crate_pending, node as usize), !written);
                                if written {
                                    assert_eq!(coordinate, row.coordinate);
                                    assert_eq!(visits.checked_sub(remaining.0), Some(6));
                                    assert!(remaining.1 < bytes);
                                    for (before, after) in before.into_iter().zip(after) {
                                        assert_eq!(before.checked_sub(1), Some(after));
                                    }
                                    let commits = fixture.whole_crate_commits.get_or_insert(
                                        InstalledWholeCrateCommits {
                                            before, after: before, first: coordinate, last: coordinate,
                                        },
                                    );
                                    assert_eq!(commits.after, before);
                                    commits.after = after;
                                    commits.last = coordinate;
                                    fixture.pairs_completed += 1;
                                    fixture.pair_complete.get_or_insert([node, slot]);
                                } else {
                                    assert_eq!(remaining, (visits, bytes));
                                    assert_eq!(after, before);
                                }
                            }
                        }
                        Ok(())
                    },
                );
                let wire_left = if shape_shelf.is_some() { shelf_wire } else { residual };
                if shape_shelf.is_some() {
                    link_payload_budget.0 -= wire_offer.0 - wire_left.0;
                } else {
                    link_payload_budget.0 -= initial.0 - residual.0;
                }
                link_payload_budget.1 -= wire_offer.1 - wire_left.1;
                match result {
                    Ok(result) => result?,
                    Err(unavailable) => {
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        {
                            use sealed_crate_fields::InheritedCrateUnavailable::*;
                            let reason = match unavailable {
                                Originals => 1,
                                Definitions => 2,
                                Prefix => 3,
                            };
                            attempt.refuse(None, 2, reason, None, 0);
                        }
                        #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
                        let _ = unavailable;
                    }
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(fixture) = fixture.as_deref_mut() {
                    fixture.whole_crate_wire =
                        installed_writer_delta(after_pairs, committed.finished_usage()?);
                    let charged_wire = if shape_shelf.is_some() { 0 } else { attempt.spent[2] };
                    attempt.spent[1] = initial.0 - residual.0 - attempt.spent[0] - charged_wire;
                    debug_assert_eq!(attempt.spent[3], wire_offer.1 - wire_left.1);
                    if shape_shelf.is_some() {
                        assert_eq!(attempt.spent[2], wire_offer.0 - wire_left.0);
                    }
                    fixture.complete_crate_attempt = Some(attempt);
                }
                Ok(())
            })?;
        }
    }
    // The existing crate memo paid this exact prefix through the paired
    // writer. Only the diagnostic retained suffix borrows it beyond that
    // boundary; every ordinary path retires it at the same point as before.
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if !retain_terminal_suffix {
        drop(frozen_prefix.take());
    }
    #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
    drop(frozen_prefix);
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(fixture) = fixture.as_deref_mut().filter(|fixture| fixture.compare_cc_residue) {
        fixture.cc_residue_prefix = Some(provider_identities.write(|writer| writer.current_digest())?);
        fixture.cc_residue_deferred = defer_cc;
        if fixture.compare_cc_cpu_shelf {
            fixture.cc_cpu_shelf_ranks = Some(terminal_counts[1]);
        }
        if defer_cc {
            // Eligibility only carries custody already kept for actual pairs.
            let owner_live = keep_pair_definitions && source_target_fields.terminal_retry.is_some();
            if owner_live {
                sealed_crate_fields.retire_shared_definition_index();
            }
            let mut shelf_wire;
            let (pledge, allowance) = if let Some(ranks) = fixture.cc_cpu_shelf_ranks {
                let prefix = fixture.cc_residue_prefix.expect("live provider prefix");
                let sealed = sealed.iter().chain(&required_tail)
                    .map(|section| section.visits).sum::<usize>();
                let wire = CQUERY_VISITS.checked_sub(sealed + prefix.visits)
                    .expect("settled Cquery wire is within the aggregate");
                // Keep the previously paid byte balance. The final shape
                // shelf uses independent work without spending receipt visits.
                shelf_wire = (wire, link_payload_budget.1);
                (TerminalProviderPledge::CcCpuShelf(cc_cpu_shelf(ranks)), &mut shelf_wire)
            } else {
                (TerminalProviderPledge::CcResidual, &mut link_payload_budget)
            };
            finish_terminal_shapes(
                &mut terminal_shapes,
                1,
                pledge,
                &terminal_identities[1],
                evaluation,
                &mut provider_identities,
                &mut sealed_crate_fields,
                &mut configurations,
                allowance,
                source_writer_exhausted || !owner_live,
                &mut provider_omissions,
                &mut provider_payloads_unprojected,
                None,
                false,
                Some(&mut fixture.terminal_provider_budget[1]),
            )?;
        }
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    let mut dormant_cc_reference = None;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    {
        // This saved allowance was withheld from all previous writer and
        // shape loans. It cannot overlap the earlier proof's charges.
        link_payload_budget.0 = link_payload_budget.0.checked_add(saved_dep_info_work)
            .ok_or_else(|| CqueryReceiptFailure::section(
                PROVIDER_IDENTITY_SECTION, GraphReceiptError::Limit(GraphReceiptLimit::Visits),
            ))?;
    }
    if let Some(TerminalShapeProgress {
        candidates: 0,
        definitions: [before, _, capacity],
        ..
    }) = provider_omissions.terminal_shapes[1]
    {
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let prefix = provider_identities.write(|writer| writer.current_digest())?;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let offered = link_payload_budget;
        finish_terminal_shapes(
            &mut terminal_shapes,
            1,
            TerminalProviderPledge::WholeSection,
            &terminal_identities[1],
            evaluation,
            &mut provider_identities,
            &mut sealed_crate_fields,
            &mut configurations,
            &mut link_payload_budget,
            source_writer_exhausted || !keep_pair_definitions || !use_dormant_cc_references,
            &mut provider_omissions,
            &mut provider_payloads_unprojected,
            Some([before, capacity]),
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            retain_terminal_suffix,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            None,
        )?;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        {
            dormant_cc_reference = Some((prefix, offered, link_payload_budget));
        }
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if extra_terminal_visits != 0 {
        let retained = keep_pair_definitions && provider_omissions.cutoff_membership.as_ref()
            .is_some_and(|membership| membership.pair_rows != 0);
        let report = finish_retained_provider_suffix(
            &terminal_shapes, &mut crate_pending,
            [&terminal_identities[0], &terminal_identities[1], &crate_info_identity],
            evaluation, &mut provider_identities, &mut sealed_crate_fields, &mut configurations,
            &mut link_payload_budget, extra_terminal_visits, retained,
            frozen_prefix.as_ref(),
            &mut provider_omissions, &mut provider_payloads_unprojected,
        )?;
        provider_omissions.cutoff_membership.as_mut()
            .expect("retained suffix qualification").retained_suffix = Some(report);
    }
    if keep_pair_definitions {
        sealed_crate_fields.retire_pair_definitions();
    }
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    if let Some(membership) = &mut provider_omissions.cutoff_membership {
        membership.budget_after = link_payload_budget;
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
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        dormant_cc_reference,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        dep_info_root_cutoff,
    })
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
struct InstalledTerminalProviderBudget {
    source_writer_exhausted: bool,
    before: [usize; 5],
    after: [usize; 5],
    dep_info_work: Option<InstalledTerminalDepInfoWork>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy)]
struct InstalledTerminalDepInfoWork {
    frame_work: [u32; 2],
    late_index_work: usize,
    definition_fit_hits: [u32; 2],
    prefix_link_reuse: [u32; 2],
    failed_frame_work: [[u32; 2]; 6],
    depset_cutoff: Option<sealed_crate_fields::DepInfoDepsetCutoffRows>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl InstalledTerminalDepInfoWork {
    fn between(
        before: &sealed_crate_fields::LateIndexWork,
        after: &sealed_crate_fields::LateIndexWork,
        progress: &TerminalShapeProgress,
        depset_cutoff: Option<sealed_crate_fields::DepInfoDepsetCutoffRows>,
    ) -> Self {
        let delta = |before: [u32; 2], after: [u32; 2]| [after[0] - before[0], after[1] - before[1]];
        let old_failures = before.dep_info_failed_frame_work();
        let new_failures = after.dep_info_failed_frame_work();
        let work = Self {
            frame_work: delta(before.frame_work, after.frame_work),
            late_index_work: after.probe_work - before.probe_work,
            definition_fit_hits: delta(before.definition_fit_hits, after.definition_fit_hits),
            prefix_link_reuse: delta(before.prefix_link_reuse, after.prefix_link_reuse),
            failed_frame_work: std::array::from_fn(|index| delta(old_failures[index], new_failures[index])),
            depset_cutoff,
        };
        assert_eq!(work.frame_work.into_iter().sum::<u32>(), progress.work[1]);
        assert_eq!(
            work.failed_frame_work.iter().map(|&[_, spent]| spent).sum::<u32>(),
            work.frame_work[1],
        );
        assert!(
            work.failed_frame_work.iter().map(|&[count, _]| count).sum::<u32>()
                <= u32::from(progress.attempted - progress.written)
        );
        assert!(work.late_index_work <= progress.work[1] as usize);
        work
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn installed_terminal_provider_balance(
    writer: &mut CqueryReceiptSection,
    (aggregate_visits, aggregate_bytes): (usize, usize),
) -> ReceiptResult<[usize; 5]> {
    let (visits, bytes) = writer.write(|writer| writer.finished_usage())?;
    let (rows, row_limit) = writer.writer.row_usage();
    Ok([
        aggregate_visits,
        aggregate_bytes,
        writer.writer.visit_usage().1 - visits,
        writer.writer.encoded_byte_usage().1 - bytes,
        row_limit - rows,
    ])
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn installed_writer_delta(before: (usize, usize), after: (usize, usize)) -> (usize, usize) {
    (after.0.checked_sub(before.0).unwrap(), after.1.checked_sub(before.1).unwrap())
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn installed_source_frontier_key(key: &ConfiguredNodeKey) -> Option<String> {
    let target = key.configured_target();
    let configuration = match target {
        Some(target) => Some(target.configuration().slug_configuration()?),
        None => None,
    };
    // Use the same label, transition and execution-platform codec as the
    // topology. Bind the configuration by its already-owned native digest
    // rather than a receipt-local table ordinal or the configuration text.
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Cquery,
        "installed-source-frontier-key",
        GraphReceiptLimits::new(1, 32, 8 << 10, 8),
    )
    .ok()?;
    writer
        .record(1, |row| {
            row.field(1, |value| {
                write_packed_node_key(
                    value,
                    key.label(),
                    target.map(|target| {
                        (
                            0,
                            target.should_apply_rule_transition(),
                            target.toolchain_execution_platform().map(Arc::as_ref),
                        )
                    }),
                )
            })?;
            row.field(2, |value| {
                let Some(configuration) = configuration else {
                    return value.absent();
                };
                let length = u64::try_from(configuration.canonical_bytes().len())
                    .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
                value.bytes_parts([
                    &length.to_be_bytes()[..],
                    &configuration.projection().as_bytes()[..],
                ])
            })?;
            Ok(())
        })
        .ok()?;
    Some(hex::encode(writer.finish().ok()?.sha256))
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn print_installed_source_cutoff(
    marker: &str,
    lane: &str,
    fixture: &InstalledInheritedCrateTurn,
    coverage: &SourceTargetFields,
    evaluation: &CqueryCommandEvaluation,
) {
    let cutoff = &fixture.source_cutoff;
    let report = serde_json::json!([
        coverage.proved,
        coverage.terminal_work_transfer,
        coverage
            .terminal_retry
            .as_ref()
            .map(|retry| retry.stop as u8),
        cutoff.entry,
        cutoff.last_written,
        cutoff.first_limit,
        cutoff.hard_limit,
        cutoff.scan_limit,
        cutoff.exit,
    ])
    .to_string();
    assert!(
        report.len() <= 768,
        "installed source cutoff diagnostic bound"
    );
    println!("{marker} {lane} {report}");

    let owner = |node| {
        evaluation
            .analysis_at(node)
            .and_then(|analysis| installed_source_frontier_key(analysis.key()))
    };
    let refused = |point: [usize; 6]| {
        let [reason, node, slot, ..] = point;
        serde_json::json!([reason, node, slot, owner(node)])
    };
    let rows = [0, 1].map(|kind| {
        let written = cutoff.last_written[kind]
            .map(|[node, slot, ..]| serde_json::json!([node, slot, owner(node)]));
        serde_json::json!([
            written,
            cutoff.first_limit[kind].map(refused),
            cutoff.hard_limit[kind].map(refused),
        ])
    });
    let report = serde_json::json!([rows, cutoff.legacy_frozen_stop]).to_string();
    assert!(
        report.len() <= 768,
        "installed source frontier identity diagnostic bound"
    );
    println!("SLUG_CQUERY_SOURCE_FRONTIER_IDENTITY {lane} {report}");
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn installed_required_sections(receipt: &CqueryGraphReceipt) -> [GraphReceiptDigest; 7] {
    [
        receipt.configurations,
        receipt.topology,
        receipt.filtered_topology,
        receipt.crate_info_fields,
        receipt.output_group_roots,
        receipt.artifact_depsets,
        receipt.native_default.digest,
    ]
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn installed_native_omissions(receipt: &CqueryGraphReceipt) -> [usize; 4] {
    let native = &receipt.native_default;
    [
        native.projected,
        native.auxiliary_unprojected,
        native.artifact_provenance_unprojected,
        native.wrappers_unprojected,
    ]
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn check_installed_pair_alias_batch(
    scalar_receipt: &CqueryGraphReceipt,
    scalar_turn: &InstalledInheritedCrateTurn,
    baseline: &CqueryGraphReceipt,
    skipped: &InstalledInheritedCrateTurn,
) {
    let batch = skipped.pair_alias_comparison.as_ref().unwrap();
    let scalar = scalar_turn.pair_alias_comparison.as_ref().unwrap();
    let digest = |digest: Option<GraphReceiptDigest>| {
        digest.map(|digest| (digest.rows, digest.visits, digest.encoded_bytes,
            hex::encode(digest.sha256)))
    };
    let report = serde_json::json!([
        [scalar.cohort_rows, batch.cohort_rows, batch.prefix_rows],
        [digest(scalar.before), digest(scalar.after), digest(batch.before), digest(batch.after)],
        [scalar.prefix_visits, batch.prefix_visits],
    ]).to_string();
    assert!(report.len() <= 512, "tag26 alias batch diagnostic bound");
    println!("SLUG_CQUERY_TAG26_ALIAS_BATCH {report}");

    assert_eq!(installed_required_sections(baseline), installed_required_sections(scalar_receipt));
    assert_eq!(installed_native_omissions(baseline), installed_native_omissions(scalar_receipt));
    assert_eq!(baseline.source_target_fields, scalar_receipt.source_target_fields);
    skipped.source_cutoff.assert_same_proof(&scalar_turn.source_cutoff);
    assert_eq!(skipped.compile_data_commit_coordinate, scalar_turn.compile_data_commit_coordinate);
    assert_eq!(scalar.cohort_rows, scalar_turn.pairs_committed);
    assert_eq!(batch.cohort_rows, skipped.pairs_committed);
    assert!((1..=TOPOLOGY_NODES).contains(&scalar.cohort_rows));
    assert_eq!(scalar.prefix_rows, scalar.cohort_rows);
    assert_eq!(batch.prefix_rows, scalar.cohort_rows);
    assert!(batch.cohort_rows >= scalar.cohort_rows);
    // The complete writer prefix commits every exact ordered tag26 row.
    // Extra successful batched rows can only follow the scalar prefix.
    assert!(scalar.before.is_some() && scalar.after.is_some());
    assert_eq!(scalar.before, batch.before);
    assert_eq!(scalar.after, batch.after);
    assert!(batch.prefix_visits < scalar.prefix_visits);
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn installed_pair_projection(
    evaluation: &CqueryCommandEvaluation,
    prefix_limit: Option<usize>,
) -> (CqueryGraphReceipt, InstalledInheritedCrateTurn) {
    let mut fixture = InstalledInheritedCrateTurn {
        skip: true,
        pair_alias_comparison: Some(sealed_crate_fields::InstalledPairAliasComparison {
            prefix_limit,
            ..Default::default()
        }),
        ..Default::default()
    };
    let receipt = cquery_receipt_with_fixture(evaluation, &mut None, Some(&mut fixture)).unwrap();
    (receipt, fixture)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn check_clean_pair_coverage(
    source: usize,
    scalar: &InstalledInheritedCrateTurn,
    batch: &InstalledInheritedCrateTurn,
) -> Result<(), &'static str> {
    // These floors belong to the pinned clean workspace only. Count committed
    // tag26 rows, even when additional rows reached preparation.
    if source < 171 {
        return Err("required_source_count");
    }
    if batch.pairs_committed < 12 {
        return Err("required_tag26_count");
    }
    for lane in [scalar, batch] {
        let ([offered, spent, capacity, prepared], _) =
            lane.pair_preparation.ok_or("missing_pair_preparation")?;
        if spent > offered || prepared > capacity || prepared != lane.pairs_prepared
            || lane.pairs_committed > prepared
        {
            return Err("pair_preparation_bounds");
        }
        if lane.pairs_committed == 0
            || lane.first_uncommitted_pair.is_some() != (lane.pairs_committed < prepared)
        {
            return Err("pair_settlement_evidence");
        }
    }
    if scalar.pair_preparation != batch.pair_preparation {
        return Err("changed_pair_preparation");
    }
    Ok(())
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn clean_pair_gate_counts_commits_and_checks_preparation_bounds() {
    let lane = |committed| InstalledInheritedCrateTurn {
        pairs_committed: committed,
        pairs_prepared: 13,
        pair_preparation: Some(([64, 63, 16, 13], None)),
        first_uncommitted_pair: Some(([1, 2, 2, 3], 1, [64, 64], [3, 1, 4])),
        ..Default::default()
    };
    let scalar = lane(11);
    let mut batch = lane(12);
    let check = |source, batch: &InstalledInheritedCrateTurn| {
        check_clean_pair_coverage(source, &scalar, batch)
    };
    assert_eq!(check(171, &batch), Ok(()));
    assert_eq!(check(170, &batch), Err("required_source_count"));
    assert_eq!(check(171, &lane(11)), Err("required_tag26_count"));
    batch.first_uncommitted_pair = None;
    assert_eq!(check(171, &batch), Err("pair_settlement_evidence"));
    batch.pairs_committed = 13;
    assert_eq!(check(171, &batch), Ok(()));
    batch.pair_preparation = Some(([64, 65, 16, 13], None));
    assert_eq!(check(171, &batch), Err("pair_preparation_bounds"));
    batch.pair_preparation = Some(([64, 62, 16, 13], None));
    assert_eq!(check(171, &batch), Err("changed_pair_preparation"));
    batch.pair_preparation = None;
    assert_eq!(check(171, &batch), Err("missing_pair_preparation"));
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn check_clean_compile_data_pair_preparation(evaluation: &CqueryCommandEvaluation) {
    let (reference, scalar) = installed_pair_projection(evaluation, None);
    let (candidate, batch) = installed_pair_projection(evaluation, Some(scalar.pairs_committed));
    check_installed_pair_alias_batch(&reference, &scalar, &candidate, &batch);
    let source = candidate.source_target_fields.proved;
    let coverage = check_clean_pair_coverage(source, &scalar, &batch);
    println!(
        "SLUG_INSTALLED_CLEAN_COMPILE_DATA_PAIR {}",
        serde_json::json!({
            "passed": coverage.is_ok(), "reason": coverage.as_ref().err(),
            "source": [reference.source_target_fields.proved, source],
            "counts": [scalar.pairs_committed, batch.pairs_committed],
            "pair_preparation": [scalar.pair_preparation, batch.pair_preparation],
        })
    );
    coverage.expect("clean Cquery provider comparison");
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(super) fn check_installed_inherited_crate_turn(evaluation: &CqueryCommandEvaluation) {
    let check_dormant_cc = std::env::var_os("SLUG_CQUERY_DORMANT_CC_REFERENCE").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    let check_root_cutoff = std::env::var_os("SLUG_CQUERY_LEGACY_FULL_ROOT_CUTOFF").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    let check_semantic_cutoff = std::env::var_os("SLUG_CQUERY_LEGACY_FULL_ROOT_CUTOFF_SEMANTIC").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    let check_expanded_terminal = std::env::var_os("SLUG_CQUERY_EXPANDED_TERMINAL_MEMBERSHIP").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    if check_dormant_cc || check_root_cutoff || check_semantic_cutoff || check_expanded_terminal {
        let observe = check_semantic_cutoff || check_expanded_terminal;
        let ordinary = if check_dormant_cc {
            check_installed_dormant_cc_references(evaluation, observe)
        } else {
            cquery_receipt_inner(evaluation, &mut None, true, false, observe, 0, None).unwrap()
        };
        if check_root_cutoff || check_semantic_cutoff {
            check_installed_dep_info_root_cutoff(evaluation, &ordinary, check_root_cutoff, check_semantic_cutoff);
        }
        if check_expanded_terminal {
            match cquery_receipt_inner(
                evaluation, &mut None, true, false, true, 3 * CQUERY_VISITS, None,
            ) {
                Ok(expanded) => report_semantic_dep_info_root_cutoff(&ordinary, &expanded, true),
                Err(_) => println!("SLUG_CQUERY_EXPANDED_TERMINAL_MEMBERSHIP_REFUSAL capture"),
            }
        }
    }
    let check_pair_cpu_shelf = std::env::var_os("SLUG_CQUERY_PAIRED_CPU_SHELF").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    assert!(!check_pair_cpu_shelf || std::env::var_os("SLUG_CQUERY_CC_RESIDUE").as_deref()
        != Some(std::ffi::OsStr::new("1")));
    let check_alias_batch = std::env::var_os("SLUG_CQUERY_TAG26_ALIAS_BATCH").as_deref()
        == Some(std::ffi::OsStr::new("1"));
    let scalar_pair_projection = check_alias_batch.then(|| installed_pair_projection(evaluation, None));
    let mut skipped = InstalledInheritedCrateTurn {
        skip: true,
        capture_pair_cpu_prefix: check_pair_cpu_shelf,
        pair_alias_comparison: scalar_pair_projection.as_ref().map(|(_, scalar)| {
            sealed_crate_fields::InstalledPairAliasComparison {
                prefix_limit: Some(scalar.pairs_committed),
                ..Default::default()
            }
        }),
        ..Default::default()
    };
    let mut turn = InstalledInheritedCrateTurn::default();
    let baseline = cquery_receipt_with_fixture(evaluation, &mut None, Some(&mut skipped)).unwrap();
    let candidate = cquery_receipt_with_fixture(evaluation, &mut None, Some(&mut turn)).unwrap();
    let crate_info = rust_crate_info_identity();
    let omitted = |receipt: &CqueryGraphReceipt| {
        receipt
            .provider_omissions
            .counts
            .get(&crate_info)
            .copied()
            .unwrap_or(0)
    };
    // The ordinary path skips the earlier inherited diagnostic. Each lane's
    // later cohort independently uses that lane's remaining link allowance.
    let change = |ordinary: usize, diagnostic: usize| {
        i64::try_from(diagnostic).unwrap() - i64::try_from(ordinary).unwrap()
    };
    let whole_change = change(skipped.pairs_completed, turn.pairs_completed);
    let late_wire = |fixture: &InstalledInheritedCrateTurn| {
        (
            fixture.paired_wire.0 + fixture.whole_crate_wire.0,
            fixture.paired_wire.1 + fixture.whole_crate_wire.1,
        )
    };
    let (ordinary_late, diagnostic_late) = (late_wire(&skipped), late_wire(&turn));
    let late_wire_change = (
        change(ordinary_late.0, diagnostic_late.0),
        change(ordinary_late.1, diagnostic_late.1),
    );
    let all_recovered = i64::try_from(turn.frames_written).unwrap() + whole_change;
    skipped.source_cutoff.assert_same_proof(&turn.source_cutoff);

    // This lane is the ordinary projection of the same accepted evaluation.
    let provider_budgets = [0, 1].map(|family| {
        let receipt = skipped.terminal_provider_budget[family]?;
        let progress = baseline.provider_omissions.terminal_shapes[family]
            .expect("admitted terminal provider budget");
        Some(serde_json::json!([
            receipt.source_writer_exhausted,
            receipt.before,
            receipt.after,
            progress.work,
            [progress.candidates, progress.attempted, progress.written],
        ]))
    });
    if provider_budgets.iter().any(Option::is_some) {
        let report = serde_json::to_string(&provider_budgets).unwrap();
        assert!(report.len() <= 288, "terminal provider budget diagnostic bound");
        println!("SLUG_CQUERY_TERMINAL_PROVIDER_BUDGET {report}");
    }
    if let Some(work) = skipped.terminal_provider_budget[0].and_then(|receipt| receipt.dep_info_work) {
        let progress = baseline.provider_omissions.terminal_shapes[0].expect("terminal DepInfo work");
        let row = serde_json::json!([
            work.frame_work, work.late_index_work, work.definition_fit_hits,
            work.prefix_link_reuse, work.failed_frame_work, progress.definitions,
            baseline.provider_omissions.terminal_dep_info_occurrence_partition(
                work.failed_frame_work[3][0],
            ),
        ]);
        let report = serde_json::to_string(&row).unwrap();
        assert!(report.len() <= 256, "terminal DepInfo work diagnostic bound");
        println!("SLUG_CQUERY_TERMINAL_DEP_INFO_WORK {report}");
        if let Some((counts, samples, discovery)) = work.depset_cutoff {
            let report = serde_json::to_string(&(counts, samples)).unwrap();
            assert!(report.len() <= 128, "terminal DepInfo depset cutoff diagnostic bound");
            println!("SLUG_CQUERY_TERMINAL_DEP_INFO_DEPSET_CUTOFF {report}");
            if discovery[0] + discovery[1] != 0 {
                let report = serde_json::to_string(&discovery).unwrap();
                assert!(report.len() <= 96, "terminal DepInfo depset discovery bound");
                println!("SLUG_CQUERY_TERMINAL_DEP_INFO_DEPSET_DISCOVERY {report}");
            }
        }
    }

    for (lane, fixture, coverage) in [
        ("skipped", &skipped, &baseline.source_target_fields),
        ("candidate", &turn, &candidate.source_target_fields),
    ] {
        print_installed_source_cutoff("SLUG_CQUERY_SOURCE_CUTOFF", lane, fixture, coverage, evaluation);
    }

    println!(
        concat!(
            "SLUG_CQUERY_INHERITED_CRATE baseline={} candidate={} source={} ",
            "visited={} frame_calls={} frame_visits={} frames_written={} wire={:?} ",
            "census=[{},{},{:?},{:?},{:?},{:?},{:?}]"
        ),
        omitted(&baseline),
        omitted(&candidate),
        candidate.source_target_fields.proved,
        turn.charged_visits,
        turn.frame_calls,
        turn.frame_visits,
        turn.frames_written,
        turn.written_wire,
        turn.stop,
        turn.pending_seen,
        turn.offer,
        turn.refusals,
        turn.first_refusal.unwrap_or([TOPOLOGY_NODES, 0, 0]),
        turn.overlay_census.definition_misses,
        turn.overlay_census.cfgs_alias_missing,
    );
    let probe = turn.overlay_census.cfgs_root_followup;
    let definition_missing = turn.overlay_census.cfgs_root_definition_missing;
    let root_slot = turn.overlay_census.cfgs_root_slot.as_ref().map(|slot| {
        serde_json::json!({
            "members": slot.members,
            "slot": slot.slot,
            "committed_empty_list": slot.committed_empty_list,
            "work": slot.work,
        })
    });
    assert_eq!(root_slot.is_some(), probe.is_some());
    let root_report = serde_json::json!({
        "probe": probe,
        "after_source": turn.after_source,
        "definition_missing": definition_missing,
        "root_slot": root_slot,
    })
    .to_string();
    assert!(
        root_report.len() <= 256,
        "cfgs root follow-up diagnostic bound"
    );
    println!("SLUG_CQUERY_CFGS_ROOT_FOLLOWUP {root_report}");
    assert_eq!(
        definition_missing.is_some(),
        probe.is_some_and(|[_, _, _, guard]| guard
            == sealed_crate_fields::CrateOverlayRefusal::DefinitionMissing as usize),
    );
    if let Some(donor) = &turn.compile_data_donor {
        let report = donor.to_string();
        assert!(report.len() <= 256, "compile_data donor diagnostic bound");
        println!("SLUG_CQUERY_COMPILE_DATA_DONOR {report}");
    }
    #[cfg(feature = "native-probe-observer")]
    if let Some(raw) = &turn.compile_data_raw {
        let report = raw.to_string();
        assert!(report.len() <= 256, "compile_data raw diagnostic bound");
        println!("SLUG_CQUERY_COMPILE_DATA_RAW {report}");
    }
    #[cfg(feature = "native-probe-observer")]
    if let Some(batch) = &turn.compile_data_alias_batch {
        let report = batch.to_string();
        assert!(report.len() <= 256, "compile_data alias batch diagnostic bound");
        println!("SLUG_CQUERY_COMPILE_DATA_ALIAS_BATCH {report}");
    }
    #[cfg(feature = "native-probe-observer")]
    if let Some(prefix) = &turn.compile_data_prefix_report {
        let report = prefix.to_string();
        assert!(report.len() <= 256, "compile_data prefix diagnostic bound");
        println!("SLUG_CQUERY_COMPILE_DATA_PREFIX {report}");
    }
    assert_eq!(
        probe.is_some(),
        turn.overlay_census.cfgs_alias_missing[0] > 0
    );
    if let Some([node, _, work, guard]) = probe {
        assert!(node < TOPOLOGY_NODES);
        assert!(work <= turn.frame_visits);
        assert!(guard <= sealed_crate_fields::CrateOverlayRefusal::OtherFieldsProved as usize + 1);
    }
    assert!(omitted(&baseline) > 0);
    assert!(baseline.source_target_fields.proved > 0);
    println!(
        "SLUG_CQUERY_COMPILE_DATA_FIELD {} {}",
        u8::from(turn.compile_data_field_prepared),
        u8::from(turn.compile_data_field_written),
    );
    let pair = serde_json::to_string(&(
        turn.pair_prepared,
        turn.pair_committed,
        turn.pair_missing_siblings,
    )).unwrap();
    assert!(pair.len() <= 96, "compile_data pair diagnostic bound");
    println!("SLUG_CQUERY_COMPILE_DATA_PAIR {pair}");
    for lane in [&skipped, &turn] {
        assert!(lane.pair_missing_siblings as usize <= TOPOLOGY_NODES);
        assert!(lane.pairs_completed <= lane.pairs_committed);
        assert!(lane.pairs_committed <= lane.pairs_prepared && lane.pairs_prepared <= TOPOLOGY_NODES);
        assert_eq!(lane.pair_prepared.is_some(), lane.pairs_prepared != 0);
        assert_eq!(lane.pair_committed.is_some(), lane.pairs_committed != 0);
        assert_eq!(lane.pair_complete.is_some(), lane.pairs_completed != 0);
        assert_eq!(lane.paired_wire.0 != 0, lane.pairs_committed != 0);
        assert_eq!(lane.paired_wire.1 != 0, lane.pairs_committed != 0);
        assert_eq!(
            lane.whole_crate_wire.0,
            lane.pairs_completed * sealed_crate_fields::PreparedCompleteCrate::minimum_wire(0).0,
        );
        assert_eq!(lane.whole_crate_wire.1 != 0, lane.pairs_completed != 0);
        if let Some(first) = lane.pair_committed {
            assert!(lane.compile_data_field_written);
            assert_eq!(lane.pair_prepared, Some(first));
        }
    }
    let whole_crate_commits = [&skipped, &turn].map(|lane| {
        assert_eq!(lane.whole_crate_commits.is_some(), lane.pairs_completed != 0);
        lane.whole_crate_commits.as_ref().map(|commits| {
            for (before, after) in commits.before.into_iter().zip(commits.after) {
                assert_eq!(before.checked_sub(after), Some(lane.pairs_completed));
            }
            assert_eq!(lane.pair_complete, Some([commits.first[0], commits.first[1]]));
            serde_json::json!([commits.before, commits.after, commits.first, commits.last])
        })
    });
    let whole_crate_commits = serde_json::to_string(&whole_crate_commits).unwrap();
    assert!(whole_crate_commits.len() <= 256, "CrateInfo commit diagnostic bound");
    println!("SLUG_CQUERY_CRATE_COMPLETION_COMMITS {whole_crate_commits}");
    let cohort_lane = |lane: &InstalledInheritedCrateTurn, omissions: usize| serde_json::json!([
        omissions, [lane.pairs_prepared, lane.pairs_committed, lane.pairs_completed],
        lane.paired_wire, lane.whole_crate_wire, lane.pair_committed, lane.pair_complete,
    ]);
    let mut cohort = serde_json::json!({
        "ordinary_path": cohort_lane(&skipped, omitted(&baseline)),
        "inherited_diagnostic": cohort_lane(&turn, omitted(&candidate)),
        "diagnostic_minus_ordinary": [whole_change, late_wire_change.0, late_wire_change.1],
    });
    let refused = [skipped.first_uncommitted_pair, turn.first_uncommitted_pair];
    let cap = if refused.iter().any(Option::is_some) {
        cohort["first_uncommitted_pair"] = serde_json::json!(refused);
        512
    } else {
        384
    };
    let cohort = cohort.to_string();
    assert!(cohort.len() <= cap, "CrateInfo cohort diagnostic bound");
    println!("SLUG_CQUERY_CRATE_COMPLETION_COHORT {cohort}");
    let intake = [skipped.pair_preparation, turn.pair_preparation];
    if intake.iter().any(Option::is_some) {
        let payload = serde_json::to_string(&intake).unwrap();
        assert!(payload.len() <= 256, "CrateInfo pair preparation diagnostic bound");
        println!("SLUG_CQUERY_PAIR_PREPARATION {payload}");
    }
    let attempt = |lane: &InstalledInheritedCrateTurn| lane.complete_crate_attempt.as_ref().map(|attempt| {
        serde_json::json!([attempt.offered, attempt.counts, attempt.spent, attempt.first])
    });
    let attempts = serde_json::to_string(&[attempt(&skipped), attempt(&turn)]).unwrap();
    assert!(attempts.len() <= 384, "CrateInfo completion attempt bound");
    println!("SLUG_CQUERY_CRATE_COMPLETION_ATTEMPTS {attempts}");
    if skipped.shared_crate_definitions[0] != 0 || turn.shared_crate_definitions[0] != 0 {
        let shared_definitions = serde_json::json!([
            skipped.shared_crate_definitions,
            turn.shared_crate_definitions,
        ]);
        println!("SLUG_CQUERY_CRATE_DEFINITION_REUSE {shared_definitions}");
    }
    let environment = [skipped.complete_crate_attempt.as_ref(), turn.complete_crate_attempt.as_ref()]
        .map(|lane| lane.and_then(|attempt| attempt.environment_alias));
    if environment.iter().any(Option::is_some) {
        let payload = serde_json::to_string(&environment).unwrap();
        assert!(payload.len() <= 96, "CrateInfo environment alias diagnostic bound");
        println!("SLUG_CQUERY_CRATE_ENV_ALIAS {payload}");
    }
    if let Some(probe) = turn.compile_data_continuation {
        #[cfg(feature = "native-probe-observer")]
        assert_eq!(
            turn.overlay_census.first_compile_data_miss,
            Some((probe[0] as u32, probe[1])),
        );
        let report = serde_json::to_string(&probe).unwrap();
        assert!(report.len() <= 96, "compile_data continuation diagnostic bound");
        println!("SLUG_CQUERY_COMPILE_DATA_NEXT {report}");
    }
    if let Some(preview) = turn.compile_data_target_preview {
        assert!(turn.compile_data_continuation.is_some_and(|[node, slot, entered, field, kind, guard, _]| {
            [node, slot] == preview[0][..2]
                && [entered, field, kind, guard] == [1, 3, 2, 4]
        }));
        let report = serde_json::to_string(&preview).unwrap();
        assert!(report.len() <= 96, "compile_data Target preview diagnostic bound");
        println!("SLUG_CQUERY_COMPILE_DATA_TARGET_PREVIEW {report}");
    }
    if let Some(watch) = &turn.source_cutoff.watched {
        let (node, slot) = watch.coordinate;
        // A prior Source link would have skipped the observed field miss.
        assert!(!watch.prior);
        assert_eq!(turn.compile_data_commit_coordinate.is_some(), turn.compile_data_field_written);
        let report = serde_json::to_string(&(
            node,
            slot,
            watch.prior,
            watch.eligibility,
            watch.attempt,
            turn.compile_data_commit_coordinate,
        ))
        .unwrap();
        assert!(report.len() <= 64, "compile_data Source watch diagnostic bound");
        println!("SLUG_CQUERY_COMPILE_DATA_TARGET_SOURCE {report}");
    }
    assert_eq!(skipped.compile_data_field_prepared, turn.compile_data_field_prepared);
    assert_eq!(skipped.compile_data_field_written, turn.compile_data_field_written);
    assert_eq!(skipped.pair_prepared, turn.pair_prepared);
    assert_eq!(skipped.pairs_prepared, turn.pairs_prepared);
    assert_eq!(skipped.pair_missing_siblings, turn.pair_missing_siblings);
    assert_eq!(skipped.before_wire, turn.before_wire);
    assert_eq!(skipped.charged_visits, 0);
    assert_eq!(skipped.frame_calls, 0);
    let scan = serde_json::to_string(&(
        match turn.inherited_scan {
            InstalledInheritedScan::NotOffered => "not_offered",
            InstalledInheritedScan::NoOriginals => "no_originals",
            InstalledInheritedScan::NoDefinitions => "no_definitions",
            InstalledInheritedScan::PrefixChanged => "prefix_changed",
            InstalledInheritedScan::BlockWork => "block_work",
            InstalledInheritedScan::RowWork => "row_work",
            InstalledInheritedScan::ProviderWork => "provider_work",
            InstalledInheritedScan::Complete if turn.frame_calls == 0 => "no_eligible_rows",
            InstalledInheritedScan::Complete if turn.frames_visited == 0 => "unvisited_attempts",
            InstalledInheritedScan::Complete => "complete",
        },
        turn.pending_seen, turn.frame_calls, turn.frames_visited, turn.frame_visits,
    )).unwrap();
    assert!(scan.len() <= 64, "inherited CrateInfo scan diagnostic bound");
    println!("SLUG_CQUERY_INHERITED_SCAN {scan}");
    assert_eq!(skipped.inherited_scan, InstalledInheritedScan::NotOffered);
    assert!(turn.frames_written <= turn.frames_visited);
    assert!(turn.frames_visited <= turn.frame_calls);
    assert!(turn.frames_visited <= turn.frame_visits);
    assert_eq!(turn.frames_visited != 0, turn.frame_visits != 0);
    if matches!(
        turn.inherited_scan,
        InstalledInheritedScan::NotOffered
            | InstalledInheritedScan::NoOriginals
            | InstalledInheritedScan::NoDefinitions
            | InstalledInheritedScan::PrefixChanged
    ) {
        assert_eq!(turn.frame_calls, 0);
        assert_eq!(turn.pending_seen, 0);
    }
    assert_eq!(skipped.frames_written, 0);
    assert_eq!(change(omitted(&baseline), omitted(&candidate)), -all_recovered);
    assert!(turn.pending_seen >= turn.frame_calls);
    assert_eq!(
        turn.refusals.into_iter().map(usize::from).sum::<usize>() + turn.frames_written,
        turn.frame_calls,
    );
    assert_eq!(
        turn.overlay_census
            .definition_misses
            .iter()
            .flatten()
            .copied()
            .map(usize::from)
            .sum::<usize>(),
        usize::from(
            turn.refusals[sealed_crate_fields::CrateOverlayRefusal::DefinitionMissing as usize]
        ),
    );
    assert!(
        turn.overlay_census
            .cfgs_alias_missing
            .into_iter()
            .map(usize::from)
            .sum::<usize>()
            <= usize::from(
                turn.refusals[sealed_crate_fields::CrateOverlayRefusal::AliasMissing as usize]
            ),
    );
    assert!(turn.written_wire.0 <= turn.frame_visits);
    assert!(turn.frame_visits <= turn.charged_visits);
    assert_eq!(
        change(baseline.provider_payloads_unprojected, candidate.provider_payloads_unprojected),
        -all_recovered,
    );
    assert_eq!(
        baseline.source_target_fields,
        candidate.source_target_fields
    );
    assert_eq!(
        baseline.provider_identities.rows,
        candidate.provider_identities.rows
    );
    assert_eq!(
        (
            change(baseline.provider_identities.visits, candidate.provider_identities.visits),
            change(
                baseline.provider_identities.encoded_bytes,
                candidate.provider_identities.encoded_bytes,
            ),
        ),
        (
            i64::try_from(turn.written_wire.0).unwrap() + late_wire_change.0,
            i64::try_from(turn.written_wire.1).unwrap() + late_wire_change.1,
        ),
    );
    if turn.frames_written == 0 && skipped.pairs_committed == 0 && turn.pairs_committed == 0 {
        assert_eq!(baseline.provider_identities, candidate.provider_identities);
    }
    assert_eq!(turn.written_wire.0 != 0, turn.frames_written != 0);
    assert_eq!(turn.written_wire.1 != 0, turn.frames_written != 0);
    let required = installed_required_sections;
    let required_sections = required(&baseline);
    assert_eq!(required_sections, required(&candidate));
    let native_omissions = installed_native_omissions;
    assert_eq!(native_omissions(&baseline), native_omissions(&candidate));
    if let Some((scalar_receipt, scalar_turn)) = &scalar_pair_projection {
        check_installed_pair_alias_batch(scalar_receipt, scalar_turn, &baseline, &skipped);
    }
    if check_pair_cpu_shelf {
        let mut shelf = InstalledInheritedCrateTurn {
            skip: true,
            capture_pair_cpu_prefix: true,
            compare_pair_cpu_shelf: true,
            ..Default::default()
        };
        let result = cquery_receipt_with_fixture(evaluation, &mut None, Some(&mut shelf)).unwrap();
        assert_eq!(required_sections, required(&result));
        assert_eq!(native_omissions(&baseline), native_omissions(&result));
        assert_eq!(baseline.source_target_fields, result.source_target_fields);
        skipped.source_cutoff.assert_same_proof(&shelf.source_cutoff);
        assert_eq!(skipped.compile_data_commit_coordinate, shelf.compile_data_commit_coordinate);
        assert_eq!(skipped.pair_committed, shelf.pair_committed);
        assert_eq!(skipped.pairs_committed, shelf.pairs_committed);
        assert_eq!(skipped.paired_wire, shelf.paired_wire);
        assert_eq!(skipped.pair_cpu_prefix, shelf.pair_cpu_prefix);

        let left = &baseline.provider_omissions;
        let right = &result.provider_omissions;
        assert!(left.counts.iter().filter(|(id, _)| *id != &crate_info)
            .eq(right.counts.iter().filter(|(id, _)| *id != &crate_info)));
        assert_eq!(left.outside_count_slots, right.outside_count_slots);
        assert_eq!(left.oversize_identities, right.oversize_identities);
        assert_eq!(left.dep_info_refusals, right.dep_info_refusals);
        assert_eq!(left.cc_info_refusals, right.cc_info_refusals);
        assert_eq!(left.build_info_refusals, right.build_info_refusals);
        assert_eq!(left.build_info_original_budget_causes, right.build_info_original_budget_causes);

        let report = shelf.pair_cpu_prefix.zip(shelf.complete_crate_attempt.as_ref())
            .map(|(prefix, attempt)| {
                let mut before = installed_crate_omission_counts(
                    left, &crate_info, baseline.provider_payloads_unprojected,
                );
                before.iter_mut().for_each(|count| *count += skipped.pairs_completed);
                let after = installed_crate_omission_counts(
                    right, &crate_info, result.provider_payloads_unprojected,
                );
                assert!(before.into_iter().zip(after).all(|(before, after)|
                    before.checked_sub(after) == Some(shelf.pairs_completed)));
                if let Some(commits) = &shelf.whole_crate_commits {
                    assert_eq!((commits.before, commits.after), (before, after));
                }
                assert_eq!(shelf.whole_crate_commits.is_some(), shelf.pairs_completed != 0);
                assert_eq!(shelf.whole_crate_wire.0, shelf.pairs_completed * 6);
                assert_eq!(prefix.rows, result.provider_identities.rows);
                assert_eq!(shelf.whole_crate_wire, installed_writer_delta(
                    (prefix.visits, prefix.encoded_bytes),
                    (result.provider_identities.visits, result.provider_identities.encoded_bytes),
                ));
                let enrolled = shelf.pairs_committed;
                let [wide_prepared, wide_visited, wide_written, wide_work] = shelf.pair_cpu_wide_env;
                let shape_used = attempt.spent[0] + attempt.spent[1];
                assert!(wide_written <= wide_visited && wide_visited <= wide_prepared);
                assert!(wide_prepared <= attempt.counts[2] && wide_written <= shelf.pairs_completed);
                assert!(wide_visited <= wide_work && wide_work <= shape_used);
                serde_json::json!([
                    enrolled, attempt.counts, shelf.pairs_completed,
                    shelf.pair_cpu_wide_env,
                    [paired_cpu_shelf_shape(enrolled), shape_used],
                    [[attempt.offered[0].min(attempt.offered[2]),
                      attempt.offered[1].min(attempt.offered[3])],
                     [attempt.spent[2], attempt.spent[3]], [shelf.whole_crate_wire.0, shelf.whole_crate_wire.1]],
                    [before, after], attempt.first,
                ])
            });
        let report = serde_json::to_string(&report).unwrap();
        assert!(report.len() <= 384, "paired CrateInfo CPU shelf diagnostic bound");
        println!("SLUG_CQUERY_PAIRED_CPU_SHELF {report}");
    }
    if std::env::var_os("SLUG_CQUERY_CC_RESIDUE").as_deref()
        == Some(std::ffi::OsStr::new("1"))
    {
        let mut tail = InstalledInheritedCrateTurn {
            skip: true,
            compare_cc_residue: true,
            compare_cc_cpu_shelf: std::env::var_os("SLUG_CQUERY_CC_CPU_SHELF").as_deref()
                == Some(std::ffi::OsStr::new("1")),
            ..Default::default()
        };
        let result = cquery_receipt_with_fixture(evaluation, &mut None, Some(&mut tail)).unwrap();
        assert_eq!(required_sections, required(&result));
        assert_eq!(native_omissions(&baseline), native_omissions(&result));
        assert_eq!(baseline.source_target_fields, result.source_target_fields);
        skipped.source_cutoff.assert_same_proof(&tail.source_cutoff);
        assert_eq!(skipped.compile_data_commit_coordinate, tail.compile_data_commit_coordinate);
        assert_eq!(skipped.pair_committed, tail.pair_committed);
        assert_eq!(skipped.pairs_committed, tail.pairs_committed);
        assert_eq!(skipped.pair_complete, tail.pair_complete);
        assert_eq!(skipped.pairs_completed, tail.pairs_completed);

        // Equality commits exact earlier provider rows and ordered bytes,
        // including DepInfo and the Source, tag24, tag26, and tag27 proofs.
        let prefix = tail.cc_residue_prefix.unwrap();
        assert_eq!(baseline.provider_identities, prefix);
        let cc = ProviderIdentity::user(
            ProviderId::new("@@rules_cc+//cc/private:cc_info.bzl", "CcInfo").unwrap(),
        );
        let progress = result.provider_omissions.terminal_shapes[1].unwrap_or_default();
        let written = usize::from(progress.written) * usize::from(tail.cc_residue_deferred);
        assert_eq!(retained_cquery_cc_omission_delta(&baseline, &result, &cc), written);
        assert_eq!(result.provider_identities.rows - prefix.rows, written);
        assert_eq!(baseline.provider_payloads_unprojected - result.provider_payloads_unprojected,
            written);
        let wire = installed_writer_delta(
            (prefix.visits, prefix.encoded_bytes),
            (result.provider_identities.visits, result.provider_identities.encoded_bytes),
        );
        assert_eq!(wire.0 != 0, written != 0);
        assert_eq!(wire.1 != 0, written != 0);
        let budget = tail.terminal_provider_budget[1];
        if tail.cc_residue_deferred && let Some(budget) = budget {
            assert_eq!(budget.before[0] - budget.after[0],
                usize::from(!tail.compare_cc_cpu_shelf) * progress.work[1] as usize + wire.0);
            assert_eq!(budget.before[1] - budget.after[1], wire.1);
        }
        let balances = budget.map(|budget| [budget.before, budget.after]);
        let mut report = serde_json::json!([
            tail.cc_residue_deferred, balances, [progress.candidates, progress.attempted, written],
            progress.work, [wire.0, wire.1], progress.first_tail_refusal,
        ]);
        if let Some(ranks) = tail.cc_cpu_shelf_ranks {
            report.as_array_mut().unwrap().push(serde_json::json!(ranks));
        }
        let report = report.to_string();
        assert!(report.len() <= 352, "terminal Cc residue diagnostic bound");
        println!("SLUG_CQUERY_TERMINAL_CC_RESIDUE {report}");
    }
    let left = baseline.provider_omissions;
    let right = candidate.provider_omissions;
    assert!(
        left.counts
            .iter()
            .filter(|(id, _)| *id != &crate_info)
            .eq(right.counts.iter().filter(|(id, _)| *id != &crate_info))
    );
    assert_eq!(left.outside_count_slots, right.outside_count_slots);
    assert_eq!(left.oversize_identities, right.oversize_identities);
    assert_eq!(left.cc_info_refusals, right.cc_info_refusals);
    assert_eq!(left.dep_info_refusals, right.dep_info_refusals);
    assert_eq!(left.build_info_refusals, right.build_info_refusals);
    assert_eq!(
        left.build_info_original_budget_causes,
        right.build_info_original_budget_causes
    );

    if std::env::var_os("SLUG_CQUERY_SOURCE_REFERENCE").as_deref()
        == Some(std::ffi::OsStr::new("1"))
    {
        let before_wire = skipped.before_wire;
        drop((left, right, skipped, turn));
        let mut reference = InstalledInheritedCrateTurn {
            skip: true,
            skip_compile_data: true,
            ..Default::default()
        };
        // Replay only the receipt over the accepted immutable evaluation.
        let result = cquery_receipt_with_fixture(evaluation, &mut None, Some(&mut reference)).unwrap();
        assert_eq!(required_sections, required(&result));
        assert_eq!(before_wire, reference.before_wire);
        assert!(!reference.compile_data_field_prepared && !reference.compile_data_field_written);
        assert_eq!(reference.frame_calls, 0);
        print_installed_source_cutoff(
            "SLUG_CQUERY_SOURCE_REFERENCE",
            "reference",
            &reference,
            &result.source_target_fields,
            evaluation,
        );
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn dep_info_root_cutoff_refusal(
    reason: &'static str,
    baseline: &CqueryGraphReceipt,
    cutoff: Option<&CqueryGraphReceipt>,
) {
    let summary = |receipt: &CqueryGraphReceipt| {
        let digest = receipt.provider_identities;
        serde_json::json!([
            digest.rows, digest.visits, digest.encoded_bytes, receipt.provider_payloads_unprojected,
            receipt.dep_info_root_cutoff.withheld, hex::encode(digest.sha256),
        ])
    };
    // Each summary contains five bounded counters and one exact SHA256.
    let report = serde_json::json!([reason, summary(baseline), cutoff.map(summary)]).to_string();
    println!("SLUG_CQUERY_LEGACY_FULL_ROOT_CUTOFF_REFUSAL {report}");
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn check_installed_dep_info_root_cutoff(
    evaluation: &CqueryCommandEvaluation,
    baseline: &CqueryGraphReceipt,
    check_exact: bool,
    check_semantic: bool,
) {
    let exact_premise = match baseline.dormant_cc_reference {
        None => Err("legacy_not_dormant"),
        Some((prefix, _, _)) if prefix != baseline.provider_identities => Err("legacy_existing_references"),
        Some((prefix, offered, _)) => Ok((prefix, offered)),
    };
    if check_exact && let Err(reason) = exact_premise {
        dep_info_root_cutoff_refusal(reason, baseline, None);
    }
    if exact_premise.is_err() && !check_semantic {
        return;
    }
    let cutoff = match cquery_receipt_inner(evaluation, &mut None, true, true, check_semantic, 0, None) {
        Ok(receipt) => receipt,
        Err(_) => {
            if check_exact && exact_premise.is_ok() {
                dep_info_root_cutoff_refusal("cutoff_capture", baseline, None);
            }
            if check_semantic {
                println!("SLUG_CQUERY_LEGACY_FULL_ROOT_CUTOFF_SEMANTIC_REFUSAL cutoff_capture");
            }
            return;
        }
    };
    if check_exact && let Ok((prefix, offered)) = exact_premise {
        match compare_installed_dep_info_root_cutoff(baseline, &cutoff, prefix, offered) {
            Ok(report) => println!("SLUG_CQUERY_LEGACY_FULL_ROOT_CUTOFF {report}"),
            Err(reason) => dep_info_root_cutoff_refusal(reason, baseline, Some(&cutoff)),
        }
    }
    if check_semantic {
        report_semantic_dep_info_root_cutoff(baseline, &cutoff, false);
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn report_semantic_dep_info_root_cutoff(
    baseline: &CqueryGraphReceipt,
    candidate: &CqueryGraphReceipt,
    expanded: bool,
) {
    let marker = if expanded { "SLUG_CQUERY_EXPANDED_TERMINAL_MEMBERSHIP" }
        else { "SLUG_CQUERY_LEGACY_FULL_ROOT_CUTOFF_SEMANTIC" };
    let old = baseline.dep_info_root_cutoff;
    let new = candidate.dep_info_root_cutoff;
    let (Some(before), Some(after)) = (
        baseline.provider_omissions.cutoff_membership.as_ref(),
        candidate.provider_omissions.cutoff_membership.as_ref(),
    ) else {
        println!("{marker}_REFUSAL membership_unavailable");
        return;
    };
    let before_counts = before.counts();
    let after_counts = after.counts();
    let lost = before.lost(after);
    let sections = |receipt: &CqueryGraphReceipt| [
        receipt.configurations, receipt.topology, receipt.filtered_topology,
        receipt.crate_info_fields, receipt.output_group_roots, receipt.artifact_depsets,
        receipt.native_default.digest,
    ];
    let reason = if old.before != new.before || sections(baseline) != sections(candidate)
        || baseline.native_default.projected != candidate.native_default.projected
    {
        Some("unchanged_prefix")
    } else if expanded && after.retained_suffix.as_ref().is_none_or(|suffix| {
        suffix.prefix != baseline.provider_identities
            || suffix.before_budget != before.budget_after
            || (0..2).any(|family| {
                baseline.provider_omissions.terminal_shapes[family].map(|row| row.work)
                    != candidate.provider_omissions.terminal_shapes[family].map(|row| row.work)
            })
            || suffix.definitions[0][1] != suffix.definitions[1][1]
            || suffix.definitions[0][0] > suffix.definitions[1][0]
            || suffix.frozen.iter().any(|row| row[0] > row[1])
            || suffix.frozen[0][0] > suffix.frozen[1][0]
            || suffix.frozen[0][1..3] != suffix.frozen[1][1..3]
            || suffix.frozen[0][3] < suffix.frozen[1][3]
            || suffix.depsets[0][1] != suffix.depsets[1][1]
            || suffix.depsets[0][0] > suffix.depsets[1][0]
            || suffix.work[1] > suffix.work[0]
            || suffix.rows.iter().any(|[attempted, written]| written > attempted)
            || candidate.provider_identities.rows.checked_sub(suffix.prefix.rows)
                != Some(suffix.rows.iter().map(|row| usize::from(row[1])).sum())
    }) {
        Some("retained_suffix_prefix")
    } else if before.start_unprojected != after.start_unprojected
        || before.start_source_proved != after.start_source_proved
        || !before.conserved(baseline) || !after.conserved(candidate)
    {
        Some("membership_conservation")
    } else if lost[..4].iter().any(|&count| count != 0) {
        Some("provider_membership")
    } else if lost[4..6].iter().any(|&count| count != 0) {
        Some("source_membership")
    } else if before.primary.is_some() && before.primary != after.primary {
        Some("primary_compile_data")
    } else if lost[6] != 0 {
        Some("paired_compile_data")
    } else if before.budget_before != after.budget_before
        || before.extra_visits != 0
        || after.extra_visits != if expanded { 3 * CQUERY_VISITS } else { 0 }
        || before.budget_before.0 < before.budget_after.0
        || before.budget_before.1 < before.budget_after.1
        || after.budget_before.0.checked_add(after.extra_visits).is_none_or(|offered| offered < after.budget_after.0)
        || after.budget_before.1 < after.budget_after.1
    {
        Some("aggregate_balance")
    } else if old.withheld != 0 || if expanded { new.withheld != 0 } else { new.withheld == 0 } {
        Some("cutoff_work")
    } else if baseline.provider_payloads_unprojected.checked_sub(candidate.provider_payloads_unprojected)
        != after_counts[..4].iter().sum::<usize>().checked_sub(before_counts[..4].iter().sum())
        || baseline.provider_payloads_unprojected <= candidate.provider_payloads_unprojected
    {
        Some("whole_provider_delta")
    } else {
        None
    };
    let summary = |receipt: &CqueryGraphReceipt| {
        let digest = receipt.provider_identities;
        serde_json::json!([digest.rows, digest.visits, digest.encoded_bytes,
            receipt.provider_payloads_unprojected, receipt.dep_info_root_cutoff.withheld,
            hex::encode(digest.sha256)])
    };
    let mut report = serde_json::json!([
        reason, summary(baseline), summary(candidate), before_counts, after_counts, lost,
        [before.primary, after.primary], hex::encode(old.before.sha256),
    ]);
    if expanded {
        let shape_work = |receipt: &CqueryGraphReceipt| receipt.provider_omissions.terminal_shapes
            .map(|turn| turn.map(|progress| progress.work));
        report.as_array_mut().expect("fixed semantic array").push(serde_json::json!([
            after.extra_visits,
            [before.budget_before, before.budget_after],
            [after.budget_before, after.budget_after],
            shape_work(baseline), shape_work(candidate),
        ]));
        if let Some(suffix) = &after.retained_suffix {
            let prefix = suffix.prefix;
            println!("SLUG_CQUERY_RETAINED_SUFFIX {}", serde_json::json!([
                [prefix.rows, prefix.visits, prefix.encoded_bytes, hex::encode(prefix.sha256)],
                suffix.before_budget, suffix.work, suffix.opened, suffix.rows,
                suffix.definitions, suffix.frozen, suffix.depsets, suffix.first_refusal,
            ]));
            println!("SLUG_CQUERY_RETAINED_SUFFIX_LEASES {}", serde_json::json!([
                suffix.roster_work, suffix.leases,
            ]));
            println!("SLUG_CQUERY_RETAINED_FROZEN_PREFIX {}", serde_json::json!(suffix.frozen_prefix));
        }
    }
    let report = report.to_string();
    if report.len() > 1024 {
        println!("{marker}_REFUSAL report_bound");
    } else {
        println!("{marker} {report}");
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn retained_suffix_body_offer_only_enlarges_an_actual_retry_when_payable() {
    let quantum = sealed_crate_fields::SealedCrateFields::RETAINED_BODY_INITIAL_WORK;
    assert_eq!(retained_body_offer(3 * quantum, 3, 0), quantum);
    assert_eq!(retained_body_offer(9 * quantum, 3, quantum), 2 * quantum);
    assert_eq!(retained_body_offer(3 * quantum + 2, 3, quantum), quantum);
    assert_eq!(retained_body_offer(3 * quantum + 3, 3, quantum), quantum + 1);
    assert_eq!(retained_body_offer(2, 3, 0), 0);
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn retained_suffix_ranks_settle_only_actual_legacy_refusals() {
    let mut rows = TerminalShapes::new([3, 2]);
    for (family, rank) in [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1)] {
        assert!(rows.record(family, rank, Some(rank), DEFINITION_LIMIT));
    }
    rows.retain_final_refusal(0, 0, Ok(()));
    let legacy_full = sealed_crate_fields::TERMINAL_DEP_INFO_DEPSET_REASONS[0];
    rows.retain_final_refusal(0, 1, Err(legacy_full));
    rows.retain_final_refusal(0, 2, Err("cc_info_occurrence_byte_limit"));
    rows.retain_final_refusal(1, 0, Err(SHAPE_WORK_LIMIT));
    rows.retain_final_refusal(1, 1, Ok(()));
    assert_eq!(rows.dense_refusal(0, 0), None);
    assert_eq!(rows.dense_refusal(0, 1), Some(legacy_full));
    assert_eq!(rows.dense_refusal(0, 2), None);
    assert_eq!(rows.dense_refusal(1, 0), Some(SHAPE_WORK_LIMIT));
    assert_eq!(rows.dense_refusal(1, 1), None);
    let mut ranks = [rows.dense_count(0), rows.dense_count(1)];
    // Different provider kinds in one reverse-node scan. A non-occurrence
    // does not consume its dense rank, and Crate never touches either rank.
    assert_eq!(retained_suffix_prior(&rows, &mut ranks, 1, true, false), None);
    assert_eq!(retained_suffix_prior(&rows, &mut ranks, 2, true, true), Some(DEFINITION_LIMIT));
    assert_eq!(retained_suffix_prior(&rows, &mut ranks, 0, false, false), None);
    assert_eq!(retained_suffix_prior(&rows, &mut ranks, 0, true, false), None);
    assert_eq!(retained_suffix_prior(&rows, &mut ranks, 2, true, false), None);
    assert_eq!(retained_suffix_prior(&rows, &mut ranks, 1, true, false), Some(SHAPE_WORK_LIMIT));
    assert_eq!(retained_suffix_prior(&rows, &mut ranks, 0, true, false), Some(legacy_full));
    assert_eq!(retained_suffix_prior(&rows, &mut ranks, 0, true, false), None);
    assert_eq!(ranks, [Some(0), Some(0)]);
    assert!(rows.has_family(0) && rows.has_family(1));
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn cutoff_membership_preserves_individual_committed_coordinates() {
    use CutoffMembershipKind::*;
    let mut old = InstalledCutoffMembership::new(10, 3).unwrap();
    let mut new = InstalledCutoffMembership::new(10, 3).unwrap();
    for (kind, node) in [(DepInfo, 1), (SourceOriginal, 2), (CompilePair, 3)] {
        old.mark(kind, node);
        new.mark(kind, node);
    }
    new.mark(DepInfo, TOPOLOGY_NODES - 1);
    assert_eq!(old.lost(&new), [0; 7]);
    assert_eq!(new.counts(), [2, 0, 0, 0, 1, 0, 1]);
    let mut foreign = InstalledCutoffMembership::new(10, 3).unwrap();
    foreign.mark(DepInfo, 1);
    foreign.mark(SourceNative, 2);
    foreign.mark(CompilePair, 4);
    assert_eq!(old.lost(&foreign), [0, 0, 0, 0, 1, 0, 1]);
    new.mark(CompilePair, 3);
    assert!(!new.valid);
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn compare_installed_dep_info_root_cutoff(
    baseline: &CqueryGraphReceipt,
    cutoff: &CqueryGraphReceipt,
    prefix: GraphReceiptDigest,
    offered: (usize, usize),
) -> Result<String, &'static str> {
    let legacy = baseline.dep_info_root_cutoff;
    let next = cutoff.dep_info_root_cutoff;
    if legacy.before != next.before {
        return Err("before_dep_info_prefix");
    }
    if legacy.after != next.after {
        return Err("after_dep_info_prefix");
    }
    if legacy.proof_work != next.proof_work {
        return Err("dep_info_proof_work");
    }
    if legacy.configuration_work != next.configuration_work {
        return Err("configuration_work");
    }
    if legacy.budget.1 != next.budget.1 || legacy.withheld != 0
        || next.budget.0.checked_sub(next.withheld) != Some(legacy.budget.0)
    {
        return Err("dep_info_budget");
    }
    let sections = |receipt: &CqueryGraphReceipt| [
        receipt.configurations, receipt.topology, receipt.filtered_topology,
        receipt.crate_info_fields, receipt.output_group_roots, receipt.artifact_depsets,
        receipt.native_default.digest,
    ];
    if sections(baseline) != sections(cutoff) {
        return Err("required_sections");
    }
    if baseline.source_target_fields != cutoff.source_target_fields {
        return Err("source_fields");
    }
    let (cutoff_prefix, cutoff_offered, left) = cutoff.dormant_cc_reference
        .ok_or("cutoff_not_dormant")?;
    // Includes every ordered existing provider frame, Source, tag24 and
    // tag26. No aggregate-count substitute can authorize a changed prefix.
    if prefix != cutoff_prefix {
        return Err("provider_prefix");
    }
    let saved = next.withheld;
    if saved == 0 {
        return Err("no_saved_work");
    }
    if offered.0.checked_add(saved) != Some(cutoff_offered.0) || offered.1 != cutoff_offered.1 {
        return Err("cutoff_offer");
    }
    let cc = ProviderIdentity::user(
        ProviderId::new("@@rules_cc+//cc/private:cc_info.bzl", "CcInfo").unwrap(),
    );
    let written = checked_retained_cquery_cc_omission_delta(baseline, cutoff, &cc)?;
    let digest = cutoff.provider_identities;
    let wire = (
        digest.visits.checked_sub(prefix.visits).ok_or("wire_delta")?,
        digest.encoded_bytes.checked_sub(prefix.encoded_bytes).ok_or("wire_delta")?,
    );
    if written.checked_mul(9) != Some(wire.0)
        || written.checked_mul(51) != Some(wire.1)
        || digest.rows.checked_sub(prefix.rows) != Some(written)
        || baseline.provider_payloads_unprojected.checked_sub(cutoff.provider_payloads_unprojected)
            != Some(written)
    {
        return Err("wire_delta");
    }
    if cutoff_offered.1.checked_sub(left.1) != Some(wire.1) {
        return Err("wire_byte_balance");
    }
    let probes = cutoff_offered.0.checked_sub(left.0)
        .and_then(|used| used.checked_sub(wire.0)).ok_or("probe_balance")?;
    if probes < written {
        return Err("probe_balance");
    }
    let report = serde_json::json!([saved, written, offered, cutoff_offered, probes, wire,
        hex::encode(prefix.sha256)]).to_string();
    if report.len() > 256 {
        return Err("report_bound");
    }
    Ok(report)
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn check_installed_dormant_cc_references(
    evaluation: &CqueryCommandEvaluation,
    observe_membership: bool,
) -> CqueryGraphReceipt {
    let baseline = cquery_receipt_inner(evaluation, &mut None, false, false, false, 0, None).unwrap();
    let ordinary = cquery_receipt_inner(evaluation, &mut None, true, false, observe_membership, 0, None).unwrap();
    let sections = |receipt: &CqueryGraphReceipt| [
        receipt.configurations, receipt.topology, receipt.filtered_topology,
        receipt.crate_info_fields, receipt.output_group_roots, receipt.artifact_depsets,
        receipt.native_default.digest,
    ];
    assert_eq!(sections(&baseline), sections(&ordinary));
    assert_eq!(baseline.source_target_fields, ordinary.source_target_fields);
    let cc = ProviderIdentity::user(
        ProviderId::new("@@rules_cc+//cc/private:cc_info.bzl", "CcInfo").unwrap(),
    );
    let written = retained_cquery_cc_omission_delta(&baseline, &ordinary, &cc);
    assert_eq!(baseline.provider_payloads_unprojected - ordinary.provider_payloads_unprojected, written);
    assert_eq!(ordinary.provider_identities.rows - baseline.provider_identities.rows, written);
    let wire = installed_writer_delta(
        (baseline.provider_identities.visits, baseline.provider_identities.encoded_bytes),
        (ordinary.provider_identities.visits, ordinary.provider_identities.encoded_bytes),
    );
    assert_eq!(wire, (9 * written, 51 * written));
    if written == 0 {
        assert_eq!(baseline.provider_identities, ordinary.provider_identities);
    }
    let report = match (baseline.dormant_cc_reference, ordinary.dormant_cc_reference) {
        (Some((prefix, offered, baseline_left)), Some((ordinary_prefix, ordinary_offered, left))) => {
            assert_eq!(prefix, baseline.provider_identities);
            assert_eq!(prefix, ordinary_prefix);
            assert_eq!(offered, ordinary_offered);
            assert_eq!(baseline_left, offered);
            assert_eq!(offered.1 - left.1, wire.1);
            let probes = offered.0 - left.0 - wire.0;
            assert!(probes >= written);
            let eligible = ordinary.provider_omissions.terminal_shapes[1].unwrap().candidates;
            serde_json::json!([eligible, written, offered, probes, wire, hex::encode(prefix.sha256)])
        }
        (None, None) => {
            assert_eq!(written, 0);
            serde_json::Value::Null
        }
        _ => panic!("ordinary Cquery changed its dormant CcInfo schedule"),
    }.to_string();
    assert!(report.len() <= 256, "dormant CcInfo reference diagnostic bound");
    println!("SLUG_CQUERY_DORMANT_CC_REFERENCE {report}");
    let summary = ordinary.provider_omissions.build_info_reference();
    assert_eq!(summary, baseline.provider_omissions.build_info_reference());
    let mut report = String::new();
    if let Some((progress, first)) = summary {
        let bucket = BUILD_INFO_LATE_REFUSALS.len() + BuildInfoRefusal::OriginalBudget as usize;
        let omitted = ordinary.provider_omissions.build_info_refusals[bucket];
        assert!(progress.eligible - progress.written <= omitted as usize);
        write!(&mut report, "[{omitted},").unwrap();
        progress.write_stderr(&mut report, first);
        report.push(']');
    } else {
        report.push_str("null");
    }
    assert!(report.len() <= 224, "ordinary BuildInfo reference diagnostic bound");
    println!("SLUG_CQUERY_BUILD_INFO_TERMINAL_REFERENCE {report}");
    ordinary
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn retained_cquery_cc_omission_delta(
    before: &CqueryGraphReceipt,
    after: &CqueryGraphReceipt,
    cc: &ProviderIdentity,
) -> usize {
    checked_retained_cquery_cc_omission_delta(before, after, cc)
        .expect("only retained CcInfo omissions may change")
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn checked_retained_cquery_cc_omission_delta(
    before: &CqueryGraphReceipt,
    after: &CqueryGraphReceipt,
    cc: &ProviderIdentity,
) -> Result<usize, &'static str> {
    let before = &before.provider_omissions;
    let after = &after.provider_omissions;
    if !before.counts.iter().filter(|(identity, _)| *identity != cc).eq(
        after.counts.iter().filter(|(identity, _)| *identity != cc)
    ) || before.outside_count_slots != after.outside_count_slots
        || before.oversize_identities != after.oversize_identities
        || before.dep_info_refusals != after.dep_info_refusals
        || before.build_info_refusals != after.build_info_refusals
    {
        return Err("other_omissions");
    }
    let cc_count = |omissions: &ProviderOmissions| omissions.counts.get(cc).copied().unwrap_or(0);
    cc_count(before).checked_sub(cc_count(after)).ok_or("cc_omissions")
}

#[test]
fn pending_crate_scan_uses_exact_selected_row_span() {
    let mut pending = [0; TOPOLOGY_NODES.div_ceil(64)];
    mark_pending(&mut pending, 63);
    mark_pending(&mut pending, 64);
    assert!(selected_pending_blocks(&pending, 0).is_empty());
    assert_eq!(selected_pending_blocks(&pending, 64), &[1u64 << 63]);
    assert_eq!(selected_pending_blocks(&pending, 65), &[1u64 << 63, 1]);
    assert_eq!(
        selected_pending_blocks(&pending, TOPOLOGY_NODES).len(),
        TOPOLOGY_NODES.div_ceil(64),
    );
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
        (
            TOPOLOGY_NODES - 1,
            Err("crate_info_unadmitted_payload"),
            false,
        ),
    ] {
        mark_pending(&mut pending, node);
        mark_pending(&mut group_rows, node);
        clear_pending(&mut group_rows, node);
        assert_eq!(
            retain_terminal_crate(&mut pending, &mut group_rows, node, result),
            eligible
        );
        assert_eq!(is_pending(&pending, node), eligible);
        assert_eq!(
            is_pending(&group_rows, node),
            result == Err(SHAPE_WORK_LIMIT)
        );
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

    let other = ProviderIdentity::builtin("OtherProvider");
    omissions.record(5, 1, &other, terminal_refusal);
    assert_eq!(unprojected, 2);
    assert_eq!(omissions.counts.get(&identity), Some(&2));
    assert!(
        omissions
            .samples
            .iter()
            .map(|sample| (sample.coordinate, sample.reason))
            .eq([
                ((3, 0), terminal_refusal),
                ((4, 0), DEFINITION_LIMIT),
                ((5, 1), terminal_refusal)
            ])
    );
    omissions.remove_recovered_crate((4, 0), &identity);
    assert_eq!(omissions.counts.get(&identity), Some(&1));
    assert_eq!(omissions.counts.get(&other), Some(&1));
    assert!(
        omissions
            .samples
            .iter()
            .map(|sample| (sample.coordinate, sample.reason))
            .eq([((3, 0), terminal_refusal), ((5, 1), terminal_refusal)])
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
    assert_eq!(
        final_round,
        [last as u16 | TerminalShapes::DEFINITION_REFUSAL]
    );
}

#[test]
fn pending_build_info_coordinates_keep_dag_priority_and_the_prepaid_bound() {
    use BuildInfoRetry::*;

    let mut pending = PendingBuildInfos::new();
    pending.push(0, OrdinalEntries).unwrap();
    assert!(
        pending
            .push_early_work(2, BuildInfoRefusal::CompileDataWork)
            .unwrap()
    );
    pending.push(3, Transitive).unwrap();
    pending.push(4, OrdinalEntries).unwrap();
    pending.push(6, Transitive).unwrap();
    assert!(
        pending
            .push_early_work(TOPOLOGY_NODES as u32 - 1, BuildInfoRefusal::ProviderWork)
            .unwrap()
    );
    assert!(pending.nodes(Transitive).eq([3, 6]));
    assert!(pending.nodes(OrdinalEntries).eq([0, 4]));
    pending.refusals[2] = build_info_refusal_code(BuildInfoRefusal::ProviderWork.reason()).unwrap();
    for (pass, expected) in [
        (
            TerminalBuildInfoPass::Reference,
            vec![(3, BuildInfoRefusal::ProviderWork)],
        ),
        (
            TerminalBuildInfoPass::LateWork,
            vec![(3, BuildInfoRefusal::ProviderWork)],
        ),
        (
            TerminalBuildInfoPass::EarlyWork,
            vec![
                (2, BuildInfoRefusal::CompileDataWork),
                (TOPOLOGY_NODES - 1, BuildInfoRefusal::ProviderWork),
            ],
        ),
    ] {
        let selected = pending.rows[..pending.len]
            .iter()
            .zip(&pending.refusals[..pending.len])
            .filter_map(|(&row, &refusal)| {
                pass.reason(refusal)
                    .unwrap()
                    .map(|reason| (usize::from(row & !BUILD_INFO_LATE_TAG), reason))
            });
        assert!(
            selected.eq(expected
                .into_iter()
                .map(|(node, refusal)| (node, refusal.reason())))
        );
    }
    assert_eq!(
        pending.push(TOPOLOGY_NODES as u32 - 1, OrdinalEntries),
        Err(PendingBuildInfos::INVALID)
    );
    assert_eq!(
        pending.push(TOPOLOGY_NODES as u32, Transitive),
        Err(PendingBuildInfos::INVALID)
    );

    let mut full = PendingBuildInfos::new();
    assert!(
        full.push_early_work(0, BuildInfoRefusal::CompileDataWork)
            .unwrap()
    );
    assert!(
        !full
            .push_early_work(1, BuildInfoRefusal::OptionalFile)
            .unwrap()
    );
    for node in 1..MAX_PENDING_BUILD_INFOS as u32 - 1 {
        full.push(node, OrdinalEntries).unwrap();
    }
    assert!(
        full.push_early_work(
            MAX_PENDING_BUILD_INFOS as u32 - 1,
            BuildInfoRefusal::ProviderWork
        )
        .unwrap()
    );
    assert!(
        !full
            .push_early_work(
                MAX_PENDING_BUILD_INFOS as u32,
                BuildInfoRefusal::ProviderWork
            )
            .unwrap()
    );
    assert_eq!(
        full.push(MAX_PENDING_BUILD_INFOS as u32, Transitive),
        Err(PendingBuildInfos::INVALID)
    );
    assert_eq!(
        full.nodes(OrdinalEntries).count(),
        MAX_PENDING_BUILD_INFOS - 2
    );
}

#[test]
fn provider_omission_samples_keep_first_typed_identity_and_refusal() {
    let mut samples = ProviderOmissions::default();
    let first = ProviderIdentity::user(ProviderId::new("@@//:a.bzl", "Same").unwrap());
    let second = ProviderIdentity::user(ProviderId::new("@@//:b.bzl", "Same").unwrap());
    for index in 0..MAX_OMISSION_SAMPLES {
        samples.record(
            100 + index,
            0,
            &ProviderIdentity::builtin(format!("late{index}")),
            "late",
        );
    }
    samples.record(4, 0, &first, "missing_codec");
    samples.record(2, 1, &first, "missing_codec");
    samples.record(2, 2, &second, "missing_codec");
    samples.record(3, 0, &first, "native_wrapper");
    let oversized = "x".repeat(MAX_OMISSION_IDENTITY_BYTES + 1);
    samples.record(
        0,
        0,
        &ProviderIdentity::builtin(oversized.as_str()),
        "oversize",
    );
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
        (
            923,
            sealed_crate_fields::TERMINAL_DEP_INFO_DEPSET_REASONS[0],
        ),
        (
            924,
            sealed_crate_fields::TERMINAL_DEP_INFO_DEPSET_REASONS[1],
        ),
    ] {
        let reason = samples.record_terminal_dep_info_other(reason);
        samples.record(coordinate, 0, &dep_info, reason);
    }
    samples.record_terminal_dep_info_other(DEFINITION_LIMIT);
    #[cfg(feature = "installed-cquery-diagnostic")]
    {
        assert!(samples.terminal_dep_info_occurrence_partition(2).is_none());
        let reason = "cc_info_occurrence_ordinal_limit";
        assert_eq!(samples.record_terminal_dep_info_other(reason), reason);
        assert_eq!(
            samples.terminal_dep_info_occurrence_partition(4),
            Some(([1, 1, 0, 0, 0, 0, 0, 2], [1, 1, 0])),
        );
    }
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
        ProviderId::new(
            "@@rules_rust+//rust/private:providers.bzl",
            "AllocatorLibrariesImplInfo",
        )
        .unwrap(),
    );
    samples.record_allocator_archive(903, 0, &allocator, AllocatorArchiveRefusal::OrdinalBudget);
    samples.record_allocator_archive(904, 0, &allocator, AllocatorArchiveRefusal::OrdinalBudget);
    samples.record_allocator_archive(905, 0, &allocator, AllocatorArchiveRefusal::MissingOriginal);
    let build_info = ProviderIdentity::user(
        ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "BuildInfo").unwrap(),
    );
    samples.record(
        906,
        0,
        &build_info,
        BuildInfoRefusal::CompileDataWork.reason(),
    );
    samples.record(907, 0, &build_info, "selected_build_info_late_row_limit");
    samples.record(908, 0, &build_info, "other_unmodeled");
    samples.record_build_info_attempt(
        909,
        0,
        &build_info,
        BuildInfoRefusal::OriginalBytes.reason(),
        false,
    );
    let late = BuildInfoRefusal::OriginalWork;
    assert!(late.retry().is_none());
    let code = build_info_refusal_code(late.reason()).unwrap();
    assert_eq!(
        TerminalBuildInfoPass::Reference.reason(code).unwrap(),
        Some(late.reason())
    );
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
    samples.record_build_info_attempt(
        911,
        0,
        &build_info,
        BuildInfoRefusal::OriginalSlots.reason(),
        true,
    );
    for index in samples.counts.len()..MAX_OMISSION_COUNT_KINDS {
        samples.record(
            1_000 + index,
            0,
            &ProviderIdentity::builtin(format!("filler{index}")),
            "late",
        );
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
            candidates: 7,
            attempted: 7,
            written: 2,
            work: [23, 23],
            definitions: [4, 7, 9],
            ..Default::default()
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
    assert_eq!(
        diagnostic["late_rust_shape"]["frame_work"],
        serde_json::json!([5, 3])
    );
    assert_eq!(diagnostic["late_rust_shape"]["probe_work"], 1);
    assert_eq!(
        diagnostic["late_rust_shape"]["failed_frames"],
        serde_json::json!({
            "dep_info": {"traversal_limit": [2, 3, 2]},
        })
    );
    assert_eq!(
        diagnostic["terminal_shapes"],
        serde_json::json!({
            "dep_info": {"opened": true, "candidates": 7, "attempted": 7, "written": 2,
                "work": [23, 23], "definitions": [4, 7, 9],
                "other_refusals": {"cc_info_occurrence_work_limit": 1,
                                   "dep_info_build_info_shape_or_proof_limit": 1,
                                   "cc_info_depset_occurrence_limit": 2, "other": 1},
                "depset_ordinal_causes": {"legacy_full": 1, "prefix_append_work": 1, "prefix_append_index": 0}},
            "cc_info": {"opened": false, "candidates": 7, "attempted": 0, "written": 0,
                "work": [0, 0], "definitions": [7, 7, 9]},
        })
    );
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
            "other": 6,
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
    assert_eq!(
        diagnostic["build_info_original_budget_causes"],
        serde_json::json!([1, 1, 1, 0, 1, 1])
    );
    let counts = &diagnostic["counts"];
    assert_eq!(counts["outside_slots"], 1);
    assert_eq!(counts["oversize"], 1);
    let counted = counts["rows"].as_array().unwrap();
    assert_eq!(counted.len(), MAX_OMISSION_COUNT_KINDS);
    assert_eq!(
        counted
            .iter()
            .find(|row| row["source"] == "@@//:a.bzl")
            .unwrap()["count"],
        4
    );
    assert_eq!(
        counted
            .iter()
            .find(|row| row["source"] == "@@//:b.bzl")
            .unwrap()["count"],
        1
    );
    assert_eq!(
        counted
            .iter()
            .find(|row| row["name"] == "AllocatorLibrariesImplInfo")
            .unwrap()["count"],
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
        Err(GraphReceiptError::Unsupported(
            CC_INFO_CONFIGURATION_UNAVAILABLE
        )),
    );
    assert_eq!(
        configurations.finish(GraphReceiptVerb::Cquery).unwrap(),
        sealed
    );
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
            words
                .write_node(
                    &mut filtered,
                    node,
                    ordinals.len(),
                    ordinals.iter().copied(),
                )
                .unwrap();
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
                row.field(1, |value| {
                    write_edge(value, &edge, endpoint, &mut configurations)
                })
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
    assert_ne!(
        full.sha256,
        digest(1, "@@//:other", None, "deps", false).sha256
    );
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
    let root =
        |files: Vec<_>| AnalysisDepset::new(DepsetOrder::Default, files, Vec::new()).unwrap();
    let source = |name| {
        AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse(name).unwrap(),
        ))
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
    let unsupported = root(vec![AnalysisValue::artifact(
        AnalysisArtifact::WorkspaceStatus(status.stable().clone()),
    )]);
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
    assert_eq!(
        write_collection("rustc_env_files", &empty),
        empty_definition
    );
    assert!(write_collection("rustc_env_files", &empty) < empty_definition);
    assert_eq!(write_collection("cfgs", &original_first), empty_definition);
    assert!(write_collection("cfgs", &original_second) < empty_definition);
    assert_eq!(collections.len(), 4);

    let mut write_schema = |fields, remaining| {
        let before = writer.visit_usage().0;
        writer
            .record(2, |row| {
                row.field(1, |value| {
                    write_crate_field_schema(
                        value,
                        CrateFieldSchema { fields, remaining },
                        &mut schemas,
                    )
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
