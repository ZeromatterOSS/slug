//! Complete bounded C++ and Rust frames from sealed provider closures.

use std::cell::Cell;
use std::mem::size_of;
use std::num::NonZeroUsize;
use std::ops::Range;

use sha2::Digest;
use sha2::Sha256;
use slug_analysis_v2::ReceiptStringDictionaryOccurrences;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::CcHeaderInfo;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::ProviderOccurrence;
use slug_build_api_v2::published_value::IndexedFrozenOrdinalTrial;
use slug_build_api_v2::published_value::InheritedFrozenAliases;
use slug_build_api_v2::published_value::PreparedFrozenOrdinals;
use slug_build_api_v2::published_value::PreparedFrozenPrefixIndex;
use slug_build_api_v2::published_value::PublishedDepset;
use slug_build_api_v2::published_value::PublishedEdgeRange;
use slug_build_api_v2::published_value::PublishedEdges;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedTargetIdentityRef;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::SealedOccurrenceOrdinal;
use slug_build_api_v2::published_value::SealedOccurrenceResolver;
use slug_identity_v2::CanonicalLabel;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptSequence;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptWriter;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::super::CC_INFO_CONFIGURATION_UNAVAILABLE;
use super::super::CC_INFO_CONFIGURATION_WORK_LIMIT;
use super::super::CrateOverlayLinks;
use super::super::CratePriorField;
use super::super::REQUIRED_CRATE_FIELDS;
use super::super::RequiredCrateLeaf;
use super::super::SelectedCrateLinks;
use super::super::build_info_shapes::BUILD_INFO_FIELDS;
use super::super::build_info_shapes::PROVIDERS_SOURCE;
use super::super::native_payloads::write_slot_fields;
use super::super::required_crate_leaf;
use super::super::write_artifact_with;
use super::super::write_crate_label;
use super::CC_ORIGINALS;
use super::DEPSET_OCCURRENCE_LIMIT;
use super::MAX_DEPSET_OCCURRENCES;
use super::Originals;
use super::ReceiptConfigurations;
use super::Written;
use super::build_info::AdmittedBuildInfoBody;
use super::build_info::BuildInfoRefusal;
use super::build_info::MAX_SYNTHETIC;
use super::build_info::SYNTHETIC_ORIGINAL_BIT;
use super::build_info::original_ordinal;
use super::source_target_parts;

#[path = "sealed_definition_tail.rs"]
mod late_definitions;
use late_definitions::LateDefinitions;
use late_definitions::MAX_CAPACITY as MAX_DEFINITION_ROWS;
use late_definitions::Probe;

pub(super) const MAX_NODES: usize = 4096;
// Existing proofs keep their baseline and primary late definition limits.
const PRIMARY_LATE_DEFINITIONS: usize = MAX_NODES + 2048;
const LEGACY_LATE_DEFINITIONS: usize = 7168;
pub(super) const RUST_ORIGINAL_SUFFIX: usize = 2048;
const MAX_WORK: usize = 65_536;
const MAX_SCRATCH: usize = 1 << 20;
const INVALID: GraphReceiptError = GraphReceiptError::Unsupported("invalid sealed CcInfo");
const UNADMITTED: &str = "cc_info_unadmitted_payload";
pub(in crate::runtime::configured_receipt) const WALK_WORK: &str = "cc_info_traversal_work_limit";
const PROVED_NO_FIT: &str = "sealed definition frontier already proved";
pub(in crate::runtime::configured_receipt) const DEFINITION_LIMIT: &str =
    "cc_info_definition_limit";
const OCCURRENCE_LIMIT: &str = "cc_info_occurrence_ordinal_limit";
const RICH_SHAPE: &str = "dep_info_extended_shape_deferred";
const DEP_INFO_TARGET: &str = "dep_info_configured_target_payload";
const DEP_INFO_SCHEMA: &str = "dep_info_unadmitted_schema";
const DEP_INFO_ROLE: &str = "dep_info_unadmitted_child_role";

pub(in crate::runtime::configured_receipt) const DEP_INFO_REFUSALS: [&str; 7] = [
    DEP_INFO_TARGET,
    DEP_INFO_SCHEMA,
    DEP_INFO_ROLE,
    DEFINITION_LIMIT,
    OCCURRENCE_LIMIT,
    WALK_WORK,
    "other",
];

pub(in crate::runtime::configured_receipt) const CC_INFO_REFUSALS: [&str; 20] = [
    DEFINITION_LIMIT,
    WALK_WORK,
    OCCURRENCE_LIMIT,
    "cc_info_occurrence_work_limit",
    "cc_info_occurrence_byte_limit",
    "cc_info_occurrence_arena_limit",
    "cc_info_occurrence_slot_limit",
    "cc_info_occurrence_table_limit",
    "cc_info_depset_occurrence_limit",
    "cc_info_synthetic_ordinal_limit",
    "cc_info_original_unavailable",
    "cc_info_occurrence_unavailable",
    UNADMITTED,
    CC_INFO_CONFIGURATION_UNAVAILABLE,
    CC_INFO_CONFIGURATION_WORK_LIMIT,
    "cc_info_receipt_row_limit",
    "cc_info_receipt_visit_limit",
    "cc_info_receipt_byte_limit",
    "cc_info_receipt_depth_limit",
    "other",
];

/// A baseline refusal that can change under the extended Rust vocabulary or limits.
pub(in crate::runtime::configured_receipt) fn is_late_candidate(reason: &'static str) -> bool {
    matches!(reason, RICH_SHAPE | DEFINITION_LIMIT | OCCURRENCE_LIMIT)
}

const ALLOCATOR_LIBRARIES: u16 = 40;
const ALLOCATOR_IMPL: u16 = 41;
const RUST_DEP_INFO: u16 = 42;
const RUST_ALIAS: u16 = 43;
const RUST_VARIANT: u16 = 44;
const RUST_CRATE: u16 = 45;
const COMMITTED_CRATE_FRAME: u16 = 17;
const DIRECT_CRATE_FRAME: u16 = 18;
const REQUIRED_CRATE_OVERLAY: u16 = 21;
const INHERITED_CRATE_OVERLAY: u16 = 22;
const PACKED_INHERITED_CRATE_OVERLAY: u16 = 25;
const PACKED_PAIRED_CRATE_OVERLAY: u16 = 27;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(in crate::runtime::configured_receipt) enum CrateOverlayRefusal {
    Evidence,
    Schema,
    Field,
    ShapeWork,
    DefinitionMissing,
    BaselineDefinitionWork,
    LateDefinitionWork,
    AliasMissing,
    SyntheticAliasUnchecked,
    AliasWork,
    VisitQuote,
    ByteQuote,
    Writer,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    OtherFieldsProved,
}

type OverlayAdmission<T = ()> = Result<Result<T, CrateOverlayRefusal>, GraphReceiptError>;

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
pub(in crate::runtime::configured_receipt) struct PairedCrateProbe {
    pub(in crate::runtime::configured_receipt) field: Option<[u8; 2]>,
    pub(in crate::runtime::configured_receipt) raw_alias: u8,
    // 0 is the wrapper, odd slots are keys, and positive even slots are values.
    pub(in crate::runtime::configured_receipt) env_slot: Option<u16>,
}

enum CrateOverlayOutput<'a> {
    Writer(&'a mut GraphReceiptWriter),
    PackedInherited(&'a mut GraphReceiptWriter),
    PreparePair {
        coordinate: [u32; 4],
        output: &'a mut Option<PackedCrateShape>,
        env: Option<&'a mut TerminalEnvOrdinals>,
        allow_streamed_env: bool,
        allow_streamed_file_list: bool,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        probe: &'a mut PairedCrateProbe,
    },
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    Discard,
}

#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    feature = "native-probe-observer"
))]
pub(in crate::runtime::configured_receipt) struct ConfirmedCompileData<'a> {
    required: super::super::RequiredCompileDataRoot,
    artifacts: &'a super::super::artifact_depsets::SealedSourceArtifacts,
    meter: Option<ConfirmedCompileDataMeter>,
    pub(in crate::runtime::configured_receipt) report: Option<[usize; 7]>,
    pub(in crate::runtime::configured_receipt) source_preview: Option<[[usize; 4]; 3]>,
}

#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    feature = "native-probe-observer"
))]
struct ConfirmedCompileDataMeter {
    ordinary: usize,
    offered: usize,
    original_frontier: (usize, usize),
    refusal: Option<CrateOverlayRefusal>,
    next: Option<[usize; 2]>,
    files: Option<[usize; 2]>,
    source_preview: Option<[usize; 8]>,
}

#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    feature = "native-probe-observer"
))]
impl<'a> ConfirmedCompileData<'a> {
    // Only the fixed 8-File verifier and indexed lookups coexist with this
    // observer. The retired crate memo funds the optional test scratch.
    pub(in crate::runtime::configured_receipt) const CONTROL_BYTES: usize =
        size_of::<Option<Self>>() + 2048;

    pub(in crate::runtime::configured_receipt) fn new(
        required: super::super::RequiredCompileDataRoot,
        artifacts: &'a super::super::artifact_depsets::SealedSourceArtifacts,
    ) -> Self {
        Self {
            required,
            artifacts,
            meter: None,
            report: None,
            source_preview: None,
        }
    }

    fn enter(
        &mut self,
        position: usize,
        owner: &PublishedValueRef,
        value: &AnalysisValue,
        original: &PublishedValueRef,
        frozen: &InheritedFrozenAliases<'_>,
        work: &Cell<usize>,
    ) -> bool {
        use CrateOverlayRefusal::*;

        let ordinary = work.get();
        let offered = ordinary.min(4096);
        work.set(offered);
        let result = (|| {
            take_work(work, 1).map_err(|_| ShapeWork)?;
            let (field, root) = self.required.coordinate().ok_or(Evidence)?;
            let AnalysisValueKind::Depset(projected) = value.kind() else {
                return Err(Evidence);
            };
            if field != position
                || !value
                    .original_origin()
                    .is_some_and(|prior| prior.same_original(original))
                || self.artifacts.committed_root_at(root, projected).is_none()
            {
                return Err(Evidence);
            }
            const RAW_WORK: usize = slug_analysis_v2::ReceiptDirectFileOccurrences::WORK_LIMIT;
            take_work(work, RAW_WORK).map_err(|_| ShapeWork)?;
            let raw = match slug_analysis_v2::verified_direct_file_occurrences(
                owner,
                "compile_data",
                original,
                projected,
            ) {
                Ok(Some(raw)) => raw,
                Err(PublishedValueError::Limit(_)) => return Err(ShapeWork),
                _ => return Err(Evidence),
            };
            work.set(work.get() + (RAW_WORK - raw.work));
            let mut balance = work.get();
            let aliases = frozen.probe_committed_frozen_batch(raw.frozen_keys(), &mut balance);
            work.set(balance);
            match aliases {
                Ok(aliases) => Ok([
                    raw.count,
                    aliases[..=raw.count].iter().flatten().count(),
                ]),
                Err(PublishedValueError::Limit(_)) => Err(AliasWork),
                Err(_) => Err(Evidence),
            }
        })();
        let entered = result.is_ok();
        let resolver = frozen.resolver();
        self.meter = Some(ConfirmedCompileDataMeter {
            ordinary,
            offered,
            original_frontier: (resolver.ordinal_checkpoint(), resolver.remaining_work()),
            files: result.as_ref().ok().copied(),
            refusal: result.err(),
            next: None,
            source_preview: None,
        });
        entered
    }

    fn continued(&mut self) -> Option<&mut ConfirmedCompileDataMeter> {
        self.meter.as_mut().filter(|meter| meter.refusal.is_none())
    }

    fn preview_source_targets(
        &mut self,
        field: &AnalysisValue,
        root: &PublishedValueRef,
        frozen: &InheritedFrozenAliases<'_>,
        work: &Cell<usize>,
    ) {
        let Some(meter) = self.meter.as_mut().filter(|meter| {
            meter.files.is_some() && meter.next == Some([3, 2])
        }) else {
            return;
        };
        let mut balance = work.get();
        meter.source_preview = Some(super::source_targets::preview_legacy_source_targets(
            field,
            root,
            frozen,
            self.artifacts,
            &mut balance,
        ));
        work.set(balance);
    }
}

const UNPROVED_CRATE_OVERLAY: GraphReceiptError =
    GraphReceiptError::Unsupported("unproved CrateInfo overlay field");
const RUST_BUILD_INFO: u16 = 46;
const RUST_CRATE_GROUP: u16 = 47;
const RUST_SOURCE_TARGET: u16 = 48;
const RUST_ENV_MAP: u16 = 49;
const DEP_INFO_FRAME: u16 = 14;
const CRATE_GROUP_FRAME: u16 = 15;
const VARIANT_WITHOUT_GROUP: u32 = 0b11011;
const UNPROVED_BUILD_INFO: &str = "dep_info_build_info_shape_or_proof_limit";

// The pinned CrateInfo constructor can omit these declarations. Preserve
// exactly which fields it populated by their position in this sorted schema.
const RUST_CRATE_FIELDS: &[&str] = &[
    "aliases",
    "cfgs",
    "compile_data",
    "compile_data_targets",
    "data",
    "deps",
    "edition",
    "extra_named_deps",
    "is_test",
    "metadata",
    "metadata_supports_pipelining",
    "name",
    "output",
    "owner",
    "proc_macro_deps",
    "root",
    "root_path",
    "rustc_env",
    "rustc_env_files",
    "rustc_output",
    "rustc_rmeta_output",
    "srcs",
    "std_dylib",
    "type",
    "wrapped_crate_type",
];

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Default)]
pub(in crate::runtime::configured_receipt) struct CrateOverlayCensus {
    pub(in crate::runtime::configured_receipt) definition_misses:
        [[u16; 10]; RUST_CRATE_FIELDS.len()],
    // First missing frozen alias in a cfgs proof, ordered [list root, member].
    pub(in crate::runtime::configured_receipt) cfgs_alias_missing: [u16; 2],
    // Selected node, provider slot, work after the root miss, and refusal or proof code.
    pub(in crate::runtime::configured_receipt) cfgs_root_followup: Option<[usize; 4]>,
    pub(in crate::runtime::configured_receipt) cfgs_root_definition_missing: Option<[usize; 2]>,
    pub(in crate::runtime::configured_receipt) cfgs_root_slot: Option<CfgsRootSlotDiagnostic>,
    #[cfg(feature = "native-probe-observer")]
    pub(in crate::runtime::configured_receipt) first_compile_data_miss: Option<(u32, usize)>,
    cfgs_root_probe: Option<((u32, usize), usize)>,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime::configured_receipt) struct CfgsRootSlotDiagnostic {
    pub(in crate::runtime::configured_receipt) members: usize,
    pub(in crate::runtime::configured_receipt) slot: &'static str,
    pub(in crate::runtime::configured_receipt) committed_empty_list: Option<u32>,
    pub(in crate::runtime::configured_receipt) work: usize,
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn inspect_cfgs_root(
    resolver: &SealedOccurrenceResolver,
    value: &PublishedValueRef,
    members: usize,
) -> CfgsRootSlotDiagnostic {
    const BUDGET: usize = 16_384;
    let mut left = BUDGET;
    let singleton = starlark::values::FrozenValue::new_empty_list().occurrence_key();
    let (slot, committed) =
        match resolver.probe_frozen_slot_with_work(value, singleton, |work| {
                left = left
                    .checked_sub(work)
                    .ok_or(PublishedValueError::Limit("cfgs root diagnostic"))?;
                Ok(())
            }) {
            Ok((matches, committed)) => {
                let slot = match matches {
                    Some(true) => "resolved_empty_singleton",
                    Some(false) => "resolved_other",
                    None if value.original_slot().is_none() => "no_slot",
                    None => "unresolved",
                };
                (slot, committed.map(|ordinal| ordinal.ordinal()))
            }
            Err(PublishedValueError::Limit(_)) => ("work_limit", None),
            Err(_) => ("invalid", None),
        };
    CfgsRootSlotDiagnostic {
        members,
        slot,
        committed_empty_list: committed,
        work: BUDGET - left,
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
// Each u16 uses at most five digits plus its separator. Leave a KiB for
// the existing prefix and census, inside the installed reader's 4 KiB.
const _: () = assert!(RUST_CRATE_FIELDS.len() * (4 + 10 * 7) + 1024 + 16 < 4096);

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn crate_field_location(name: &str, node: &PublishedNode) -> [usize; 2] {
    let field = RUST_CRATE_FIELDS
        .binary_search(&name)
        .expect("proved CrateInfo schema");
    // The sealed arena requires an original slot for all row kinds except
    // Code and Cell. Their slot status is unknown here; no slot lookup runs.
    [field, crate_node_class(node) as usize]
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn crate_node_class(node: &PublishedNode) -> u8 {
    match node {
        PublishedNode::Depset(set) => match set.element_type {
            AnalysisValueType::Empty => 0,
            AnalysisValueType::Artifact => 1,
            AnalysisValueType::ConfiguredTarget => 2,
            AnalysisValueType::Label => 3,
            _ => 4,
        },
        PublishedNode::Native(atom)
            if matches!(atom.value().kind(), AnalysisValueKind::Depset(_)) =>
        {
            5
        }
        PublishedNode::Dictionary(_) => 6,
        PublishedNode::List(_) => 7,
        PublishedNode::Code(_) | PublishedNode::Cell { .. } => 9,
        _ => 8,
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
fn record_definition_miss(census: &mut CrateOverlayCensus, name: &str, node: &PublishedNode) {
    let [field, class] = crate_field_location(name, node);
    if census.cfgs_root_probe.is_some() {
        census.cfgs_root_definition_missing = Some([field, class]);
    } else {
        census.definition_misses[field][class] += 1;
    }
}

fn selected_tag(identity: &ProviderIdentity) -> Option<u16> {
    match schema(identity)?.0 {
        32 => Some(12),
        ALLOCATOR_LIBRARIES => Some(13),
        RUST_DEP_INFO => Some(DEP_INFO_FRAME),
        RUST_CRATE_GROUP => Some(CRATE_GROUP_FRAME),
        RUST_CRATE => Some(DIRECT_CRATE_FRAME),
        _ => None,
    }
}

pub(in crate::runtime::configured_receipt) fn is_cc_info(identity: &ProviderIdentity) -> bool {
    selected_tag(identity) == Some(12)
}

pub(in crate::runtime::configured_receipt) fn is_selected_link_payload(
    identity: &ProviderIdentity,
) -> bool {
    matches!(selected_tag(identity), Some(12 | 13))
}

pub(in crate::runtime::configured_receipt) fn selected_rust_payload_kind(
    identity: &ProviderIdentity,
) -> Option<usize> {
    match selected_tag(identity) {
        Some(DEP_INFO_FRAME) => Some(0),
        Some(CRATE_GROUP_FRAME) => Some(1),
        _ => None,
    }
}

fn schema(identity: &ProviderIdentity) -> Option<(u16, &'static [&'static str])> {
    let id = identity.user_id()?;
    Some(match (id.source_label(), id.exported_name()) {
        ("@@rules_cc+//cc/private:cc_info.bzl", "CcInfo") => (
            32,
            &[
                "_debug_context",
                "_legacy_transitive_native_libraries",
                "compilation_context",
                "linking_context",
            ],
        ),
        ("@@rules_cc+//cc/private:cc_info.bzl", "CcCompilationContextInfo") => (
            33,
            &[
                "_direct_module_maps",
                "_exporting_module_map_files",
                "_exporting_module_maps",
                "_header_info",
                "_module_files",
                "_module_map",
                "_modules_info_files",
                "_non_code_inputs",
                "_pic_module_files",
                "_pic_modules_info_files",
                "_transitive_modules",
                "_transitive_pic_modules",
                "_virtual_to_original_headers",
                "defines",
                "direct_headers",
                "direct_private_headers",
                "direct_public_headers",
                "direct_textual_headers",
                "external_includes",
                "framework_includes",
                "headers",
                "includes",
                "local_defines",
                "quote_includes",
                "system_includes",
                "validation_artifacts",
            ],
        ),
        ("@@rules_cc+//cc/private:cc_info.bzl", "CcLinkingContextInfo") => {
            (34, &["_extra_link_time_libraries", "linker_inputs"])
        }
        ("@@rules_cc+//cc/private:cc_info.bzl", "CcDebugContextInfo") => {
            (35, &["files", "pic_files"])
        }
        ("@@rules_cc+//cc/private/link:create_library_to_link.bzl", "LibraryToLinkInfo") => (
            36,
            &[
                "_contains_objects",
                "_disable_whole_archive",
                "_library_identifier",
                "_lto_compilation_context",
                "_must_keep_debug",
                "_pic_lto_compilation_context",
                "_pic_shared_non_lto_backends",
                "_shared_non_lto_backends",
                "alwayslink",
                "dynamic_library",
                "interface_library",
                "lto_bitcode_files",
                "objects",
                "pic_lto_bitcode_files",
                "pic_objects",
                "pic_static_library",
                "resolved_symlink_dynamic_library",
                "resolved_symlink_interface_library",
                "static_library",
            ],
        ),
        ("@@rules_cc+//cc/private/link:create_linker_input.bzl", "_LinkerInputInfo") => (
            37,
            &[
                "additional_inputs",
                "libraries",
                "linkstamps",
                "owner",
                "user_link_flags",
            ],
        ),
        (
            "@@rules_cc+//cc/private/link:create_extra_link_time_library.bzl",
            "ExtraLinkTimeLibrariesInfo",
        ) => (38, &["libraries"]),
        (
            "@@rules_cc+//cc/private/compile:lto_compilation_context.bzl",
            "LtoCompilationContextInfo",
        ) => (39, &["lto_bitcode_inputs"]),
        (PROVIDERS_SOURCE, "AllocatorLibrariesInfo") => (
            ALLOCATOR_LIBRARIES,
            &[
                "allocator_library",
                "global_allocator_library",
                "libstd_and_allocator_ccinfo",
                "libstd_and_global_allocator_ccinfo",
                "nostd_and_global_allocator_ccinfo",
            ],
        ),
        (PROVIDERS_SOURCE, "AllocatorLibrariesImplInfo") => (ALLOCATOR_IMPL, &["static_archive"]),
        (PROVIDERS_SOURCE, "DepInfo") => (
            RUST_DEP_INFO,
            &[
                "dep_env",
                "direct_crates",
                "link_search_path_files",
                "transitive_build_infos",
                "transitive_crate_outputs",
                "transitive_crates",
                "transitive_data",
                "transitive_metadata_outputs",
                "transitive_noncrates",
                "transitive_proc_macro_data",
            ],
        ),
        ("@@rules_rust+//rust/private:rustc.bzl", "AliasableDepInfo") => {
            (RUST_ALIAS, &["dep", "name"])
        }
        (PROVIDERS_SOURCE, "DepVariantInfo") => (
            RUST_VARIANT,
            &[
                "build_info",
                "cc_info",
                "crate_group_info",
                "crate_info",
                "dep_info",
            ],
        ),
        (PROVIDERS_SOURCE, "CrateInfo") => (RUST_CRATE, RUST_CRATE_FIELDS),
        (PROVIDERS_SOURCE, "BuildInfo") => (RUST_BUILD_INFO, &BUILD_INFO_FIELDS),
        (PROVIDERS_SOURCE, "CrateGroupInfo") => (RUST_CRATE_GROUP, &["dep_variant_infos"]),
        _ => return None,
    })
}

// The key itself owns the exact backing used by the definition writer.
#[derive(Clone, Eq, Hash, PartialEq)]
enum Node {
    Sealed(PublishedValueIdentity),
    NativeSet(AnalysisDepsetNodeIdentity),
    Header(CcHeaderInfo),
}

enum Scalar<'a> {
    Literal(PublishedScalar<'a>),
    Label(&'a CanonicalLabel),
    File(&'a AnalysisArtifact),
}

fn plain(value: &AnalysisValue) -> Option<Scalar<'_>> {
    if value.original_origin().is_some() {
        return None;
    }
    Some(match value.kind() {
        AnalysisValueKind::None => Scalar::Literal(PublishedScalar::None),
        AnalysisValueKind::Boolean(value) => Scalar::Literal(PublishedScalar::Boolean(value)),
        AnalysisValueKind::String(value) => Scalar::Literal(PublishedScalar::String(value)),
        AnalysisValueKind::Label(label) => Scalar::Label(label),
        AnalysisValueKind::Artifact(file)
            if !matches!(file, AnalysisArtifact::WorkspaceStatus(_)) =>
        {
            Scalar::File(file)
        }
        _ => return None,
    })
}

impl<'a> Scalar<'a> {
    fn required_crate_leaf(self) -> Option<RequiredCrateLeaf<'a>> {
        use RequiredCrateLeaf as Leaf;

        Some(match self {
            Self::Literal(PublishedScalar::None) => Leaf::None,
            Self::Literal(PublishedScalar::Boolean(value)) => Leaf::Boolean(value),
            Self::Literal(PublishedScalar::String(value)) => Leaf::Text(value),
            Self::Label(value) => Leaf::Label(value),
            Self::File(value) => Leaf::File(value),
            _ => return None,
        })
    }

    fn write(self, value: GraphReceiptValue<'_>, configs: &mut ReceiptConfigurations) -> Written {
        match self {
            Self::Literal(PublishedScalar::None) => value.absent(),
            Self::Literal(PublishedScalar::Boolean(boolean)) => value.boolean(boolean),
            Self::Literal(PublishedScalar::String(text)) => value.text(text),
            Self::Label(label) => value.record(1, |row| {
                row.field(1, |value| write_crate_label(value, label))
            }),
            Self::File(file) => value.record(2, |row| {
                row.field(1, |value| write_admitted_artifact(value, file, configs))
            }),
        }
    }
}

// Store each ordered field reference in its wire format as it is proved.
type CrateFieldReference = [u8; 5];
const REQUIRED_LEAF: u8 = 0;
const INHERITED_LEAF: u8 = 1;
const COMMITTED_DEFINITION: u8 = 2;
const REQUIRED_ORIGINAL: u8 = 3;
const SELECTED_SOURCE: u8 = 4;
const INHERITED_CFGS: u8 = 5;
const PAIRED_FILE: u8 = 7;
const PAIRED_TARGET: u8 = 8;
const INHERITED_RUSTC_ENV: u8 = 9;
const INHERITED_RUSTC_ENV_FILES: u8 = 10;
const INHERITED_SRCS: u8 = 11;
const DEFERRED_SCALAR: u8 = u8::MAX;
const DEFERRED_RESOLVED_SCALAR: u8 = u8::MAX - 1;

#[derive(Clone, Copy)]
enum DeferredScalarSlot {
    Omitted(u16),
    Resolved,
}

impl DeferredScalarSlot {
    fn reference(self, schema: u8) -> CrateFieldReference {
        match self {
            Self::Omitted(hint) => {
                let [high, low] = hint.to_be_bytes();
                [DEFERRED_SCALAR, 0, schema, high, low]
            }
            Self::Resolved => [DEFERRED_RESOLVED_SCALAR, 0, schema, 0, 0],
        }
    }

    fn decode(tag: u8, high: u8, low: u8) -> Result<Self, GraphReceiptError> {
        match tag {
            DEFERRED_SCALAR => Ok(Self::Omitted(u16::from_be_bytes([high, low]))),
            DEFERRED_RESOLVED_SCALAR if high == 0 && low == 0 => Ok(Self::Resolved),
            _ => Err(INVALID),
        }
    }
}
#[cfg(all(
    test,
    feature = "installed-cquery-diagnostic",
    feature = "native-probe-observer"
))]
const COMPILE_DATA_PREVIEW: u8 = 6;

#[derive(Clone, Copy)]
enum DeferredCrateRole {
    Environment,
    EnvironmentFiles,
    Sources,
}

impl DeferredCrateRole {
    const ORDERED: [Self; 3] = [Self::Environment, Self::EnvironmentFiles, Self::Sources];

    fn field_name(self) -> &'static str {
        match self {
            Self::Environment => "rustc_env",
            Self::EnvironmentFiles => "rustc_env_files",
            Self::Sources => "srcs",
        }
    }

    fn for_field(name: &str) -> Option<Self> {
        match name {
            "rustc_env" => Some(Self::Environment),
            "rustc_env_files" => Some(Self::EnvironmentFiles),
            "srcs" => Some(Self::Sources),
            _ => None,
        }
    }

    fn schema_index(self) -> usize {
        match self {
            Self::Environment => 17,
            Self::EnvironmentFiles => 18,
            Self::Sources => 21,
        }
    }

    fn field_position(self, populated: u32) -> Result<usize, GraphReceiptError> {
        let bit = 1u32 << self.schema_index();
        if populated & bit == 0 {
            return Err(INVALID);
        }
        Ok((populated & (bit - 1)).count_ones() as usize)
    }
}

#[derive(Clone, Copy, Default)]
#[repr(transparent)]
struct DeferredCrateCollections(u8);

impl DeferredCrateCollections {
    const PROVIDER_SHELL: u8 = 1 << 3;
    const SCALARS: u8 = 1 << 4;

    fn defer_scalars(&mut self) {
        self.0 |= Self::SCALARS;
    }

    fn has_scalars(self) -> bool {
        self.0 & Self::SCALARS != 0
    }

    fn finish_scalars(&mut self) {
        self.0 &= !Self::SCALARS;
    }

    fn defer_shell(&mut self) {
        self.0 |= Self::PROVIDER_SHELL;
    }

    fn has_shell(self) -> bool {
        self.0 & Self::PROVIDER_SHELL != 0
    }

    fn has_collections(self) -> bool {
        self.0 & !(Self::PROVIDER_SHELL | Self::SCALARS) != 0
    }

    fn finish_shell(&mut self) {
        self.0 &= !Self::PROVIDER_SHELL;
    }

    fn insert(&mut self, role: DeferredCrateRole) {
        self.0 |= 1 << role as u8;
    }

    fn remove(&mut self, role: DeferredCrateRole) {
        self.0 &= !(1 << role as u8);
    }

    fn contains(self, role: DeferredCrateRole) -> bool {
        self.0 & (1 << role as u8) != 0
    }

    fn is_empty(self) -> bool {
        self.0 == 0
    }
}

#[repr(C)]
struct PackedCrateShape {
    header: [u32; 3],
    fields: [CrateFieldReference; RUST_CRATE_FIELDS.len()],
    collection_aliases: Option<[u8; 32]>,
    deferred_collections: DeferredCrateCollections,
    // One-based field position; deferred scalar references form an ordered
    // chain in existing field cells and cannot be written to the receipt.
    deferred_scalar_head: u8,
}

impl PackedCrateShape {
    fn write(
        self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        tag: u16,
        [node, slot]: [u32; 2],
        required_digest: &[u8; 32],
    ) -> Result<Result<(), GraphReceiptError>, GraphReceiptError> {
        if !self.deferred_collections.is_empty() || self.deferred_scalar_head != 0 {
            return Err(INVALID);
        }
        let fields = &self.fields[..self.header[2] as usize];
        let header = self.header.map(u32::to_be_bytes);
        let collection_aliases: &[u8] = self.collection_aliases.as_ref().map_or(&[], |digest| digest);
        writer.try_supplement_within(tag, budget, |row| {
            write_slot_fields(row, node, slot, |value| {
                value.bytes_parts([
                    required_digest,
                    header.as_flattened(),
                    fields.as_flattened(),
                    collection_aliases,
                ])
            })
        })
    }
}

fn required_plain_leaf_matches(
    body: &RequiredCrateLeaf<'_>,
    child: &PublishedValueRef,
) -> Result<bool, GraphReceiptError> {
    let Some(Form::Plain(actual)) = form(child)? else {
        return Ok(false);
    };
    Ok(actual.required_crate_leaf().as_ref() == Some(body))
}

const ENV_KEYS: usize = ReceiptStringDictionaryOccurrences::CAPACITY;
const _: () = assert!(ENV_KEYS <= SealedOccurrenceResolver::MAX_FROZEN_BATCH);

pub(in crate::runtime::configured_receipt) struct TerminalEnvOrdinals(TerminalCrateOrdinals);

enum TerminalCrateOrdinals {
    Environment(PendingEnvOrdinals),
    Shell(DeferredCrateShell),
}

enum DeferredInheritedAlias<'a> {
    None,
    Shell(&'a mut TerminalEnvOrdinals),
    Scalar(&'a mut Option<DeferredScalarSlot>),
}

struct DeferredCrateShell {
    owner: PublishedValueIdentity,
    key: NonZeroUsize,
}

struct PendingEnvOrdinals {
    keys: [NonZeroUsize; ENV_KEYS],
    first: u32,
    len: u8,
}

const _: () = assert!(
    size_of::<TerminalEnvOrdinals>() <= size_of::<([NonZeroUsize; ENV_KEYS], usize, u32)>()
);

impl Default for TerminalEnvOrdinals {
    fn default() -> Self {
        Self(TerminalCrateOrdinals::Environment(PendingEnvOrdinals {
            keys: [NonZeroUsize::MIN; ENV_KEYS], len: 0, first: 0,
        }))
    }
}

impl TerminalEnvOrdinals {
    pub(super) fn is_empty(&self) -> bool {
        matches!(&self.0, TerminalCrateOrdinals::Environment(env) if env.len == 0)
    }

    fn defer_shell(&mut self, root: &PublishedValueRef, key: NonZeroUsize) -> bool {
        // The small environment path may have already embedded predicted
        // ordinals in its digest. Preserve those assignments and precedence.
        if !self.is_empty() {
            return false;
        }
        self.0 = TerminalCrateOrdinals::Shell(DeferredCrateShell { owner: root.identity(), key });
        true
    }
}

impl PendingEnvOrdinals {
    fn keys(&self) -> &[NonZeroUsize] {
        &self.keys[..usize::from(self.len)]
    }

    fn proposed(&mut self, key: NonZeroUsize, work: &Cell<usize>) -> Result<u32, CrateOverlayRefusal> {
        // The fixed row is in ordered first-occurrence order. Charge each
        // equality before reusing or proposing an ordinal.
        for (index, prior) in self.keys().iter().enumerate() {
            take_work(work, 1).map_err(|_| CrateOverlayRefusal::AliasWork)?;
            if *prior == key {
                return Ok(self.first + index as u32);
            }
        }
        take_work(work, 1).map_err(|_| CrateOverlayRefusal::AliasWork)?;
        let next = self.keys.get_mut(usize::from(self.len)).ok_or(CrateOverlayRefusal::AliasWork)?;
        *next = key;
        let result = self.first.checked_add(u32::from(self.len)).ok_or(CrateOverlayRefusal::AliasWork)?;
        self.len += 1;
        Ok(result)
    }

    fn append_in(
        &self,
        trial: &mut IndexedFrozenOrdinalTrial<'_>,
        work: &mut usize,
    ) -> Result<(), GraphReceiptError> {
        for (index, &key) in self.keys().iter().enumerate() {
            let ordinal = trial.admit_verified_key(key, work).map_err(|error| match error {
                PublishedValueError::Limit(_) => GraphReceiptError::Limit(GraphReceiptLimit::Visits),
                error => super::descriptor_error(error),
            })?;
            if self.first.checked_add(index as u32) != Some(ordinal.ordinal()) {
                return Err(STREAMED_ENVIRONMENT_UNAVAILABLE);
            }
        }
        Ok(())
    }
}

pub(in crate::runtime::configured_receipt) struct PreparedCompleteCrate<'a> {
    pair: super::CompilePairRow<'a>,
    required_digest: [u8; 32],
    body: PackedCrateShape,
}

// Keep the original single-row staging envelope for the small dictionary path.
const _: () = assert!(RUST_CRATE_FIELDS.len() <= u8::MAX as usize);
type LegacyPackedCrateStorage = ([u32; 3], [CrateFieldReference; RUST_CRATE_FIELDS.len()], Option<[u8; 32]>);
const _: () = assert!(size_of::<PackedCrateShape>() <= size_of::<LegacyPackedCrateStorage>());
const _: () = assert!(
    size_of::<Option<PreparedCompleteCrate<'static>>>()
        <= size_of::<Option<(super::CompilePairRow<'static>, [u8; 32], LegacyPackedCrateStorage)>>()
);

impl PreparedCompleteCrate<'_> {
    pub(in crate::runtime::configured_receipt) const CONTROL_BYTES: usize =
        2 * size_of::<Option<Self>>() + size_of::<super::CommittedCompilePair<'static, 'static>>();

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime::configured_receipt) fn coordinate_for_installed_test(&self) -> [u32; 4] {
        self.pair.coordinate
    }

    pub(in crate::runtime::configured_receipt) fn minimum_wire(field_count: usize) -> (usize, usize) {
        (6, 81 + 5 * field_count)
    }

    pub(in crate::runtime::configured_receipt) fn write(
        self,
        committed: super::CommittedCompilePair<'_, '_>,
        budget: &mut (usize, usize),
    ) -> Result<bool, GraphReceiptError> {
        let Some(writer) = committed.into_writer(self.pair, &self.required_digest) else {
            return Ok(false);
        };
        match self.write_body(writer, budget)? {
            Ok(()) => Ok(true),
            Err(GraphReceiptError::Limit(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }


    fn write_body(
        self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
    ) -> Result<Result<(), GraphReceiptError>, GraphReceiptError> {
        let [node, slot, _, _] = self.pair.coordinate;
        self.body.write(
            writer, budget, PACKED_PAIRED_CRATE_OVERLAY, [node, slot], &self.required_digest,
        )
    }

    pub(in crate::runtime::configured_receipt) fn has_deferred_environment(&self) -> bool {
        self.body.deferred_collections.contains(DeferredCrateRole::Environment)
    }

    pub(in crate::runtime::configured_receipt) fn has_deferred_aliases(&self) -> bool {
        !self.body.deferred_collections.is_empty()
    }

    fn streamed_collections_fit(
        writer: &GraphReceiptWriter,
        budget: (usize, usize),
        fields: usize,
        has_collection_digest: bool,
    ) -> Result<bool, GraphReceiptError> {
        let (visits, bytes) = writer.finished_usage()?;
        let (wire_visits, wire_bytes) = Self::minimum_wire(fields);
        let visit_headroom = writer.visit_usage().1 - visits;
        let byte_headroom = writer.encoded_byte_usage().1 - bytes;
        Ok(wire_visits <= budget.0.min(visit_headroom)
            && wire_bytes + 32 * usize::from(has_collection_digest) <= budget.1.min(byte_headroom))
    }

    pub(super) fn write_with_streamed_collections(
        self,
        committed: super::CommittedCompilePair<'_, '_>,
        budget: &mut (usize, usize),
        work: &mut usize,
        resolver: &mut SealedOccurrenceResolver,
        prefix: &PreparedFrozenPrefixIndex,
        env: TerminalEnvOrdinals,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] probe: &mut PairedCrateProbe,
    ) -> Result<bool, GraphReceiptError> {
        let Some(writer) = committed.into_writer(self.pair, &self.required_digest) else {
            return Ok(false);
        };
        let shape = self.body;
        let deferred = shape.deferred_collections;
        let has_collection_digest = shape.collection_aliases.is_some() || deferred.has_collections();
        if !Self::streamed_collections_fit(
            writer, *budget, shape.header[2] as usize, has_collection_digest,
        )? {
            return Ok(false);
        }
        if deferred.is_empty() {
            return Err(INVALID);
        }
        let provider = self.pair.provider;
        let root = provider.original_origin().ok_or(INVALID)?;
        match &env.0 {
            TerminalCrateOrdinals::Environment(plan) if plan.len != 0 => {
                let [base, suffix, tail] = resolver.committed_frozen_counts();
                if deferred.contains(DeferredCrateRole::Environment)
                    || plan.first as usize != base + suffix + tail
                {
                    return Ok(false);
                }
            }
            _ => {}
        }
        let [node, slot, _, _] = self.pair.coordinate;
        shape.write_streamed_collections(resolver, prefix, writer, budget, [node, slot], &self.required_digest,
            |shape, trial| {
                match &env.0 {
                    TerminalCrateOrdinals::Shell(shell) => shape.admit_shell(root, shell, trial, work)?,
                    TerminalCrateOrdinals::Environment(plan) => {
                        if deferred.has_shell() {
                            return Err(STREAMED_PROVIDER_SHELL_UNAVAILABLE);
                        }
                        // Settle any already proved small-dictionary keys before the later roles.
                        plan.append_in(trial, work)?;
                    }
                }
                for role in DeferredCrateRole::ORDERED {
                    if !deferred.contains(role) {
                        continue;
                    }
                    let position = role.field_position(shape.header[1])?;
                    shape.admit_scalars_before(position, provider, root, trial, work,
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        probe,
                    )?;
                    let (name, field) = provider.fields().get_index(position).ok_or(INVALID)?;
                    if name.as_str() != role.field_name() || position >= shape.header[2] as usize {
                        return Err(INVALID);
                    }
                    let (tag, domain, proof) = match role {
                        DeferredCrateRole::Environment => (
                            INHERITED_RUSTC_ENV,
                            CRATE_ENV_ALIASES_DOMAIN,
                            streamed_crate_environment(trial, root, field, work)?,
                        ),
                        DeferredCrateRole::EnvironmentFiles => (
                            INHERITED_RUSTC_ENV_FILES,
                            CRATE_FILE_LIST_ALIASES_DOMAIN,
                            streamed_crate_file_list(trial, root, field, work)?,
                        ),
                        DeferredCrateRole::Sources => (
                            INHERITED_SRCS,
                            CRATE_SRCS_ALIASES_DOMAIN,
                            streamed_crate_srcs(trial, root, field, work)?,
                        ),
                    };
                    charge_streamed_collection_digest(work, shape.collection_aliases.is_some())?;
                    shape.fields[position] = crate_field_reference(tag, proof.alias);
                    shape.collection_aliases = Some(paired_collection_alias_digest(
                        domain, shape.collection_aliases, proof.member_aliases,
                    ));
                    shape.deferred_collections.remove(role);
                }
                shape.admit_scalars_before(shape.header[2] as usize, provider, root, trial, work,
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    probe,
                )?;
                Ok(())
            },
        )
    }

    pub(super) fn write_with_env_ordinals(
        self,
        committed: super::CommittedCompilePair<'_, '_>,
        budget: &mut (usize, usize),
        work: &mut usize,
        resolver: &mut SealedOccurrenceResolver,
        prefix: &PreparedFrozenPrefixIndex,
        env: TerminalEnvOrdinals,
    ) -> Result<bool, GraphReceiptError> {
        let Some(writer) = committed.into_writer(self.pair, &self.required_digest) else {
            return Ok(false);
        };
        const ORDINAL_CHANGED: GraphReceiptError =
            GraphReceiptError::Unsupported("changed CrateInfo environment ordinal");
        let TerminalCrateOrdinals::Environment(env) = env.0 else {
            return Ok(false);
        };
        let keys = env.keys();
        let Some(remaining) = work.checked_sub(keys.len()) else {
            return Ok(false);
        };
        *work = remaining;
        let proof = match resolver.prepare_indexed_frozen_companion(prefix, keys, work) {
            Ok(proof) => proof,
            Err(PublishedValueError::Limit(_)) => return Ok(false),
            Err(error) => return Err(super::descriptor_error(error)),
        };
        let result = resolver.with_prepared_frozen_ordinal_trial(proof, keys, work, |ordinals| {
            if ordinals.iter().enumerate().any(|(index, id)| id.ordinal() != env.first + index as u32) {
                return Err(ORDINAL_CHANGED);
            }
            // Flatten the wire refusal here so every provisional ordinal
            // rolls back unless this exact committed ticket writes tag 27.
            self.write_body(writer, budget)?
        });
        match result {
            Ok(Ok(())) => Ok(true),
            Ok(Err(GraphReceiptError::Limit(_) | ORDINAL_CHANGED)) | Err(PublishedValueError::Limit(_)) => Ok(false),
            Ok(Err(error)) => Err(error),
            Err(error) => Err(super::descriptor_error(error)),
        }
    }
}

const STREAMED_PROVIDER_SHELL_UNAVAILABLE: GraphReceiptError =
    GraphReceiptError::Unsupported("unavailable streamed CrateInfo provider shell");

const STREAMED_SCALAR_UNAVAILABLE: GraphReceiptError =
    GraphReceiptError::Unsupported("unavailable streamed CrateInfo scalar occurrence");

const STREAMED_ENVIRONMENT_UNAVAILABLE: GraphReceiptError =
    GraphReceiptError::Unsupported("unavailable streamed CrateInfo environment");

const STREAMED_FILE_LIST_UNAVAILABLE: GraphReceiptError =
    GraphReceiptError::Unsupported("unavailable streamed CrateInfo environment File list");
const STREAMED_SRCS_UNAVAILABLE: GraphReceiptError =
    GraphReceiptError::Unsupported("unavailable streamed CrateInfo srcs");
const CRATE_ENV_ALIASES_DOMAIN: &[u8] = b"slug-cquery-crate-collection-aliases-v1\0";
const CRATE_FILE_LIST_ALIASES_DOMAIN: &[u8] = b"slug-cquery-crate-file-list-aliases-v1\0";
const CRATE_SRCS_ALIASES_DOMAIN: &[u8] = b"slug-cquery-crate-srcs-aliases-v1\0";

impl PackedCrateShape {
    fn admit_shell(
        &mut self,
        root: &PublishedValueRef,
        shell: &DeferredCrateShell,
        trial: &mut IndexedFrozenOrdinalTrial<'_>,
        work: &mut usize,
    ) -> Result<(), GraphReceiptError> {
        if !self.deferred_collections.has_shell()
            || self.header[0] != u32::MAX
            || !shell.owner.value().same_original(root)
        {
            return Err(STREAMED_PROVIDER_SHELL_UNAVAILABLE);
        }
        let ordinal = trial.admit_verified_key(shell.key, work).map_err(|error| match error {
            PublishedValueError::Limit(_) => GraphReceiptError::Limit(GraphReceiptLimit::Visits),
            error => super::descriptor_error(error),
        })?;
        self.header[0] = ordinal.ordinal();
        self.deferred_collections.finish_shell();
        Ok(())
    }

    fn admit_scalars_before(
        &mut self,
        end: usize,
        provider: &ProviderOccurrence,
        root: &PublishedValueRef,
        trial: &mut IndexedFrozenOrdinalTrial<'_>,
        work: &mut usize,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] probe: &mut PairedCrateProbe,
    ) -> Result<(), GraphReceiptError> {
        if !self.deferred_collections.has_scalars() {
            return Ok(());
        }
        if self.deferred_scalar_head == 0 || end > self.header[2] as usize {
            return Err(INVALID);
        }
        let mut edges = None;
        let arena = root.arena();
        while self.deferred_scalar_head != 0 {
            let position = usize::from(self.deferred_scalar_head - 1);
            if position >= self.header[2] as usize {
                return Err(INVALID);
            }
            if position >= end {
                return Ok(());
            }
            let [tag, next, schema, high, low] = *self.fields.get(position).ok_or(INVALID)?;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            {
                probe.field = Some([schema, 8]);
                probe.raw_alias = 2; // Lookup refused before finding a paid cursor.
            }
            *work = work.checked_sub(1).ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
            if edges.is_none() {
                if !provider.original_origin().is_some_and(|origin| origin.same_original(root)) {
                    return Err(STREAMED_SCALAR_UNAVAILABLE);
                }
                let Some(Form::Edges(RUST_CRATE, range, Some(populated))) = form(root)? else {
                    return Err(INVALID);
                };
                if self.header[1] != populated {
                    return Err(INVALID);
                }
                edges = Some(arena.edges(range).map_err(super::descriptor_error)?);
            }
            let populated = self.header[1];
            let name = *RUST_CRATE_FIELDS.get(usize::from(schema)).ok_or(INVALID)?;
            let bit = 1u32 << schema;
            let (actual, field) = provider.fields().get_index(position).ok_or(INVALID)?;
            let slot = DeferredScalarSlot::decode(tag, high, low)?;
            if populated & bit == 0
                || (populated & (bit - 1)).count_ones() as usize != position
                || actual.as_str() != name
                || (next != 0 && next <= self.deferred_scalar_head)
            {
                return Err(INVALID);
            }
            let edge = edges.as_ref().and_then(|edges| edges.get(position)).ok_or(INVALID)?;
            let child = arena.resolve(edge).map_err(super::descriptor_error)?;
            let alias = replay_required_plain_leaf(
                name, field, &child, slot, trial, work,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                probe,
            )?;
            self.fields[position] = crate_field_reference(INHERITED_LEAF, alias);
            self.deferred_scalar_head = next;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            { probe.raw_alias = 5; } // Scalar proved; a later step may refuse.
        }
        self.deferred_collections.finish_scalars();
        Ok(())
    }

    fn write_streamed_collections(
        mut self,
        resolver: &mut SealedOccurrenceResolver,
        prefix: &PreparedFrozenPrefixIndex,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        coordinate: [u32; 2],
        required_digest: &[u8; 32],
        fill: impl FnOnce(&mut Self, &mut IndexedFrozenOrdinalTrial<'_>) -> Result<(), GraphReceiptError>,
    ) -> Result<bool, GraphReceiptError> {
        let result = resolver.with_indexed_frozen_ordinal_stream(
            prefix,
            |trial| {
                fill(&mut self, trial)?;
                Ok(self)
            },
            |body| body.write(writer, budget, PACKED_PAIRED_CRATE_OVERLAY, coordinate, required_digest)?,
        );
        match result {
            Ok(Ok(())) => Ok(true),
            Ok(Err(GraphReceiptError::Limit(_) | STREAMED_PROVIDER_SHELL_UNAVAILABLE
                | STREAMED_SCALAR_UNAVAILABLE | STREAMED_ENVIRONMENT_UNAVAILABLE | STREAMED_FILE_LIST_UNAVAILABLE
                | STREAMED_SRCS_UNAVAILABLE))
            | Err(PublishedValueError::Limit(_)) => Ok(false),
            Ok(Err(error)) => Err(error),
            Err(error) => Err(super::descriptor_error(error)),
        }
    }
}

fn replay_required_plain_leaf(
    name: &str,
    field: &AnalysisValue,
    child: &PublishedValueRef,
    slot: DeferredScalarSlot,
    trial: &mut IndexedFrozenOrdinalTrial<'_>,
    work: &mut usize,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))] probe: &mut PairedCrateProbe,
) -> Result<u32, GraphReceiptError> {
    let body = required_crate_leaf(name, field).ok_or(INVALID)?;
    if !required_plain_leaf_matches(&body, child)? {
        return Err(INVALID);
    }
    // The projected body is not alias authority. Replay the actual ordered
    // child of the guarded provider, through its exact arena's paid cursor.
    let key = match slot {
        DeferredScalarSlot::Resolved => trial.resolved_frozen_key_with_work(child, work),
        DeferredScalarSlot::Omitted(hint) => {
            trial.replay_omitted_key_from_arena_hint(child, hint, work, || {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                { probe.raw_alias = 3; } // Paid cursor found; carrier replay refused.
            })
        }
    }.map_err(|error| match error {
        PublishedValueError::Limit(_) => GraphReceiptError::Limit(GraphReceiptLimit::Visits),
        error => super::descriptor_error(error),
    })?.ok_or_else(|| {
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        { probe.raw_alias = 1; } // No paid cursor for this exact arena.
        STREAMED_SCALAR_UNAVAILABLE
    })?;
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    { probe.raw_alias = 4; } // Replay proved the slot; ordinal admission refused.
    let alias = trial.admit_verified_key(key, work).map_err(|error| match error {
        PublishedValueError::Limit(_) => GraphReceiptError::Limit(GraphReceiptLimit::Visits),
        error => super::descriptor_error(error),
    })?;
    Ok(alias.ordinal())
}

fn charge_streamed_collection_digest(work: &mut usize, has_prior: bool) -> Result<(), GraphReceiptError> {
    *work = work.checked_sub(1 + usize::from(has_prior))
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
    Ok(())
}

fn paired_collection_alias_digest(
    domain: &[u8],
    prior: Option<[u8; 32]>,
    next: [u8; 32],
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(domain);
    digest.update([u8::from(prior.is_some())]);
    if let Some(prior) = prior {
        digest.update(prior);
    }
    digest.update(next);
    digest.finalize().into()
}

fn streamed_crate_file_list(
    trial: &mut IndexedFrozenOrdinalTrial<'_>,
    provider: &PublishedValueRef,
    field: &AnalysisValue,
    work: &mut usize,
) -> Result<InheritedCollectionAliases, GraphReceiptError> {
    let AnalysisValueKind::List(members) = field.kind() else {
        return Err(STREAMED_FILE_LIST_UNAVAILABLE);
    };
    let original = field.original_origin().ok_or(STREAMED_FILE_LIST_UNAVAILABLE)?;
    let mut alias = None;
    let mut member_aliases = Sha256::new();
    member_aliases.update(b"slug-cquery-crate-rustc-env-files-aliases-v1\0");
    member_aliases.update((members.len() as u64).to_be_bytes());
    let mut children = 0;
    let verified = slug_analysis_v2::visit_verified_file_list_occurrences(
        provider, "rustc_env_files", field, work, |descriptor, raw, work| {
            if alias.is_none() {
                if !descriptor.same_original(original) {
                    return Err(PublishedValueError::Invalid("retained CrateInfo environment File list"));
                }
                alias = Some(trial.admit_verified_key(raw, work)?.ordinal());
            } else {
                member_aliases.update(trial.admit_verified_key(raw, work)?.ordinal().to_be_bytes());
                children += 1;
            }
            Ok(())
        },
    );
    match verified {
        Ok(true) if children == members.len() => Ok(InheritedCollectionAliases {
            alias: alias.ok_or(STREAMED_FILE_LIST_UNAVAILABLE)?,
            member_aliases: member_aliases.finalize().into(),
        }),
        Err(PublishedValueError::Limit(_)) => Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)),
        _ => Err(STREAMED_FILE_LIST_UNAVAILABLE),
    }
}

struct StreamedCrateSrcs<'a, 'trial> {
    trial: &'a mut IndexedFrozenOrdinalTrial<'trial>,
    alias: Option<u32>,
    frozen_graph: Sha256,
}

fn streamed_crate_srcs(
    trial: &mut IndexedFrozenOrdinalTrial<'_>,
    provider: &PublishedValueRef,
    field: &AnalysisValue,
    work: &mut usize,
) -> Result<InheritedCollectionAliases, GraphReceiptError> {
    use slug_analysis_v2::FrozenFileDepsetPart;

    const CHANGED: PublishedValueError = PublishedValueError::Invalid("retained CrateInfo srcs");
    const WORK: PublishedValueError = PublishedValueError::Limit("retained CrateInfo srcs work");
    let mut state = StreamedCrateSrcs { trial, alias: None, frozen_graph: Sha256::new() };
    state.frozen_graph.update(b"slug-cquery-crate-srcs-frozen-depset-v1\0");
    let verified = slug_analysis_v2::visit_verified_file_depset_occurrences(
        provider,
        "srcs",
        field,
        work,
        STREAMED_FILE_DEPSET_VISITOR_BYTES,
        &mut state,
        |state, descriptor, work| state.trial.resolved_frozen_key_with_work(descriptor, work),
        |state, descriptor, raw, part, work| {
            *work = work.checked_sub(1).ok_or(WORK)?;
            let ordinal = state.trial.admit_verified_key(raw, work)?.ordinal();
            match part {
                FrozenFileDepsetPart::Set(count) => {
                    let PublishedNode::Depset(set) = descriptor.node() else {
                        return Err(CHANGED);
                    };
                    state.alias.get_or_insert(ordinal);
                    state.frozen_graph.update([1, super::order_tag(set.order) as u8]);
                    state.frozen_graph.update([u8::from(set.element_type == AnalysisValueType::Empty)]);
                    state.frozen_graph.update((set.depth as u64).to_be_bytes());
                    state.frozen_graph.update((count as u64).to_be_bytes());
                }
                FrozenFileDepsetPart::File if state.alias.is_some() => state.frozen_graph.update([2]),
                FrozenFileDepsetPart::File => return Err(CHANGED),
            }
            state.frozen_graph.update(ordinal.to_be_bytes());
            Ok(())
        },
    );
    match verified {
        Ok(true) => Ok(InheritedCollectionAliases {
            alias: state.alias.ok_or(STREAMED_SRCS_UNAVAILABLE)?,
            member_aliases: state.frozen_graph.finalize().into(),
        }),
        Err(PublishedValueError::Limit("frozen File depset depth scratch")) => {
            Err(GraphReceiptError::Limit(GraphReceiptLimit::Depth))
        }
        Err(PublishedValueError::Limit(_)) => Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)),
        _ => Err(STREAMED_SRCS_UNAVAILABLE),
    }
}

fn paired_collection_aliases(cfgs: Option<[u8; 32]>, env: [u8; 32]) -> [u8; 32] {
    paired_collection_alias_digest(CRATE_ENV_ALIASES_DOMAIN, cfgs, env)
}

fn streamed_crate_environment(
    trial: &mut IndexedFrozenOrdinalTrial<'_>,
    provider: &PublishedValueRef,
    field: &AnalysisValue,
    work: &mut usize,
) -> Result<InheritedCollectionAliases, GraphReceiptError> {
    const CHANGED: PublishedValueError = PublishedValueError::Invalid("retained CrateInfo environment");
    const WORK: PublishedValueError = PublishedValueError::Limit("retained CrateInfo environment work");

    let AnalysisValueKind::Dictionary(entries) = field.kind() else {
        return Err(STREAMED_ENVIRONMENT_UNAVAILABLE);
    };
    if entries.len() <= (ENV_KEYS - 1) / 2 {
        return Err(STREAMED_ENVIRONMENT_UNAVAILABLE);
    }
    let original = field.original_origin().ok_or(STREAMED_ENVIRONMENT_UNAVAILABLE)?;
    let mut retained = entries.iter().flat_map(|(key, value)| [key, value]);
    let mut alias = None;
    let mut member_aliases = Sha256::new();
    member_aliases.update(b"slug-cquery-crate-rustc-env-aliases-v1\0");
    member_aliases.update((entries.len() as u64).to_be_bytes());
    let verified = slug_analysis_v2::visit_verified_string_dictionary_occurrences(
        provider, "rustc_env", original, work, |descriptor, raw, work| {
            if alias.is_none() {
                if !descriptor.same_original(original) {
                    return Err(CHANGED);
                }
                alias = Some(trial.admit_verified_key(raw, work)?.ordinal());
                return Ok(());
            }
            let retained = retained.next().ok_or(CHANGED)?;
            let (AnalysisValueKind::String(expected), PublishedNode::Leaf(leaf)) =
                (retained.kind(), descriptor.node())
            else {
                return Err(CHANGED);
            };
            let Some(PublishedScalar::String(actual)) = leaf.scalar() else {
                return Err(CHANGED);
            };
            if actual.len() != expected.len()
                || retained.original_origin().is_some_and(|prior| !prior.same_original(descriptor))
            {
                return Err(CHANGED);
            }
            *work = work.checked_sub(actual.len().checked_add(1).ok_or(WORK)?).ok_or(WORK)?;
            if actual != expected {
                return Err(CHANGED);
            }
            member_aliases.update(trial.admit_verified_key(raw, work)?.ordinal().to_be_bytes());
            Ok(())
        },
    );
    match verified {
        Ok(true) if retained.next().is_none() => Ok(InheritedCollectionAliases {
            alias: alias.ok_or(STREAMED_ENVIRONMENT_UNAVAILABLE)?,
            member_aliases: member_aliases.finalize().into(),
        }),
        Err(PublishedValueError::Limit(_)) => Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)),
        _ => Err(STREAMED_ENVIRONMENT_UNAVAILABLE),
    }
}

fn crate_field_reference(tag: u8, ordinal: u32) -> CrateFieldReference {
    let [a, b, c, d] = ordinal.to_be_bytes();
    [tag, a, b, c, d]
}

enum OverlayOriginals<'a> {
    Writable(&'a mut Originals),
    ReadOnly(&'a InheritedFrozenAliases<'a>),
}

impl OverlayOriginals<'_> {
    fn committed(&self) -> (&SealedOccurrenceResolver, Option<&InheritedFrozenAliases<'_>>) {
        match self {
            Self::Writable(originals) => (&originals.resolver, None),
            Self::ReadOnly(frozen) => (frozen.resolver(), Some(frozen)),
        }
    }

    fn writable(&mut self) -> Result<&mut Originals, GraphReceiptError> {
        match self {
            Self::Writable(originals) => Ok(originals),
            Self::ReadOnly(_) => Err(INVALID),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct InheritedCollectionAliases {
    alias: u32,
    member_aliases: [u8; 32],
}

enum Form<'a> {
    Plain(Scalar<'a>),
    Edges(u16, PublishedEdgeRange, Option<u32>),
    EmptyDict,
    BuildInfo,
    Set(&'a PublishedDepset),
    Native(Node, u16),
}

fn form(original: &PublishedValueRef) -> Result<Option<Form<'_>>, GraphReceiptError> {
    let arena = original.arena();
    let form = match original.node() {
        PublishedNode::Leaf(leaf) => leaf
            .scalar()
            .map(|literal| Form::Plain(Scalar::Literal(literal))),
        PublishedNode::SourceArtifact(file) => {
            let value = arena.source_artifact(file).map_err(|_| INVALID)?;
            plain(value).map(Form::Plain)
        }
        PublishedNode::Native(atom) => match atom.value().kind() {
            AnalysisValueKind::CcHeaderInfo(header) if atom.value().original_origin().is_none() => {
                Some(Form::Native(
                    Node::Header(header.clone()),
                    NATIVE_HEADER_LINK,
                ))
            }
            AnalysisValueKind::Depset(set) if atom.value().original_origin().is_none() => {
                Some(Form::Native(Node::NativeSet(set.node_identity()), 9))
            }
            _ => plain(atom.value()).map(Form::Plain),
        },
        // This target has Null configuration and its sole DefaultInfo
        // derives both files and executable from the same source singleton.
        // The NativeSet definition preserves that exact depset and its alias.
        PublishedNode::FileTarget(_) => source_target_parts(original).map(|(_, files)| {
            Form::Native(Node::NativeSet(files.node_identity()), RUST_SOURCE_TARGET)
        }),
        PublishedNode::Provider(row) => {
            let Some((tag, names)) = schema(row.identity.as_ref()) else {
                return Ok(None);
            };
            if !row.has_schema || row.files_to_run.is_some() {
                return Ok(None);
            }
            if tag == RUST_BUILD_INFO {
                return Ok(Some(Form::BuildInfo));
            }
            let populated = if tag == RUST_CRATE {
                let mut mask = 0u32;
                for field in row.names.iter() {
                    let Ok(index) = names.binary_search(&field.as_str()) else {
                        return Ok(None);
                    };
                    let bit = 1u32 << index;
                    if mask >= bit {
                        return Ok(None);
                    }
                    mask |= bit;
                }
                if REQUIRED_CRATE_FIELDS.iter().any(|name| {
                    let index = names
                        .binary_search(name)
                        .expect("retained CrateInfo declaration");
                    mask & (1 << index) == 0
                }) {
                    return Ok(None);
                }
                Some(mask)
            } else if tag == RUST_VARIANT
                && row
                    .names
                    .iter()
                    .map(|name| name.as_str())
                    .eq(names[..2].iter().chain(&names[3..]).copied())
            {
                // Pinned Prost and C++ injection omit crate_group_info.
                // Keep that distinct from an explicitly populated None.
                Some(VARIANT_WITHOUT_GROUP)
            } else {
                if !row
                    .names
                    .iter()
                    .map(|name| name.as_str())
                    .eq(names.iter().copied())
                {
                    return Ok(None);
                }
                None
            };
            if arena.edges(row.values).map_err(|_| INVALID)?.len() != row.names.len() {
                return Err(INVALID);
            }
            Some(Form::Edges(tag, row.values, populated))
        }
        PublishedNode::List(edges) => Some(Form::Edges(3, *edges, None)),
        PublishedNode::Tuple(edges) => Some(Form::Edges(4, *edges, None)),
        PublishedNode::Dictionary(edges) => {
            let slots = arena.edges(*edges).map_err(|_| INVALID)?;
            Some(if slots.is_empty() {
                Form::EmptyDict
            } else {
                // The sealed dictionary range alternates keys and values.
                // Admission restricts populated maps to CrateInfo.rustc_env.
                Form::Edges(RUST_ENV_MAP, *edges, None)
            })
        }
        PublishedNode::Depset(set) => Some(Form::Set(set)),
        _ => None,
    };
    Ok(form)
}

fn populated_dictionary(value: &PublishedValueRef) -> Result<bool, GraphReceiptError> {
    let PublishedNode::Dictionary(edges) = value.node() else {
        return Ok(false);
    };
    Ok(!value.arena().edges(*edges).map_err(|_| INVALID)?.is_empty())
}

fn provider_tag(value: &PublishedValueRef) -> Option<u16> {
    match value.node() {
        PublishedNode::Provider(value) => schema(value.identity.as_ref()).map(|(tag, _)| tag),
        _ => None,
    }
}

fn admits_rust_child(tag: u16, slot: usize, child: &PublishedValueRef) -> bool {
    // Only variant slots and the alias payload need a provider lookup.
    // DepInfo collections must be actual depsets, including native ones.
    let optional = |expected| {
        child.value_type() == AnalysisValueType::None || provider_tag(child) == Some(expected)
    };
    match (tag, slot) {
        (RUST_DEP_INFO, 0) => matches!(
            child.value_type(),
            AnalysisValueType::None | AnalysisValueType::Artifact
        ),
        (RUST_DEP_INFO, _) => match child.node() {
            PublishedNode::Depset(_) => true,
            PublishedNode::Native(value) => {
                matches!(value.value().kind(), AnalysisValueKind::Depset(_))
            }
            _ => false,
        },
        (RUST_ALIAS, 0) => provider_tag(child) == Some(RUST_CRATE),
        (RUST_ALIAS, 1) | (RUST_ENV_MAP, _) => child.value_type() == AnalysisValueType::String,
        (RUST_VARIANT, 0) => optional(RUST_BUILD_INFO),
        (RUST_VARIANT, 1) => optional(32),
        (RUST_VARIANT, 2) => optional(RUST_CRATE_GROUP),
        (RUST_VARIANT, 3) => optional(RUST_CRATE),
        (RUST_VARIANT, 4) => optional(RUST_DEP_INFO),
        (RUST_CRATE_GROUP, 0) => matches!(child.node(), PublishedNode::Depset(_)),
        _ => true,
    }
}

fn admits_child(tag: u16, slot: usize, child: &PublishedValueRef) -> bool {
    if !matches!(tag, ALLOCATOR_LIBRARIES | ALLOCATOR_IMPL) {
        return true;
    }
    match child.node() {
        PublishedNode::Leaf(leaf) => matches!(leaf.scalar(), Some(PublishedScalar::None)),
        PublishedNode::Native(atom) => match plain(atom.value()) {
            Some(Scalar::Literal(PublishedScalar::None)) => true,
            Some(Scalar::File(AnalysisArtifact::Derived { output, .. })) => {
                tag == ALLOCATOR_IMPL && output.kind() == ActionOutputKind::File
            }
            _ => false,
        },
        PublishedNode::Provider(provider) if tag == ALLOCATOR_LIBRARIES => {
            let expected = if slot < 2 { ALLOCATOR_IMPL } else { 32 };
            schema(provider.identity.as_ref()).is_some_and(|(tag, _)| tag == expected)
        }
        _ => false,
    }
}

// The stored alias is zero when absent, 1-based otherwise, with a
// separate synthetic bit. Decode back to the existing bit-31 wire domain.
const ALIAS_SYNTHETIC: u32 = 1 << 14;
const ALIAS_BITS: u32 = 15;
const ALIAS_MASK: u32 = (1 << ALIAS_BITS) - 1;
const DEPSET_BITS: u32 = 12;
const DEPSET_MASK: u32 = (1 << DEPSET_BITS) - 1;
pub(super) const PACKED_DEPSET_OCCURRENCES: usize = DEPSET_MASK as usize;
// This proof is local to the exact immutable definition and the CrateGroup role.
const GROUP_MEMBERS_PROVED: u32 = 1 << (ALIAS_BITS + DEPSET_BITS);
// Native Header definitions are disjoint from the CrateGroup depset role.
const HEADER_FILE_GRAPH_PROVED: u32 = GROUP_MEMBERS_PROVED;
const NATIVE_HEADER_LINK: u16 = 8;
// BuildInfo rows reuse their empty depset ordinal for an intrusive link.
// Its high bits skip the CrateGroup proof bit and stop below the marker.
const BUILD_INFO_INDEXED: u32 = 1 << 31;
const BUILD_INFO_LINK_HIGH_SHIFT: u32 = ALIAS_BITS + DEPSET_BITS + 1;
const BUILD_INFO_LINK_HIGH_MASK: u32 = (BUILD_INFO_INDEXED - 1) >> BUILD_INFO_LINK_HIGH_SHIFT;
// The retained whole-provider suffix follows Source's wider raw ordinal
// domain. Non-indexed rows leave bits 28..30 free. The high two bits store
// the rest of a zero-based index and bit30 distinguishes this encoding.
// Indexed BuildInfo rows always retain their legacy interpretation.
const WIDE_FROZEN_ALIAS: u32 = 1 << 30;
const WIDE_FROZEN_UPPER_MASK: u32 = 3;
const WIDE_FROZEN_LIMIT: usize = 1 << (ALIAS_BITS + 2);
const _: () = assert!(
    slug_build_api_v2::published_value::RETAINED_FACT_LIMIT <= WIDE_FROZEN_LIMIT
);
const _: () = assert!(MAX_DEFINITION_ROWS <= u16::MAX as usize);
const _: () = assert!(
    MAX_DEFINITION_ROWS <= ((BUILD_INFO_LINK_HIGH_MASK << DEPSET_BITS) | DEPSET_MASK) as usize
);
const BUILD_INFO_BUCKETS: usize = 16;
type BuildInfoHeads = [u16; BUILD_INFO_BUCKETS];

fn build_info_bucket(alias: u32) -> usize {
    alias as usize % BUILD_INFO_BUCKETS
}

pub(super) const PACKED_FROZEN_ORIGINALS: usize = ALIAS_SYNTHETIC as usize - 1;
const _: () = assert!(CC_ORIGINALS + RUST_ORIGINAL_SUFFIX <= PACKED_FROZEN_ORIGINALS);
const _: () = assert!(MAX_SYNTHETIC < ALIAS_SYNTHETIC as usize);
const _: () = assert!(MAX_DEPSET_OCCURRENCES <= DEPSET_MASK as usize);

#[repr(transparent)]
#[derive(Clone, Copy, Default)]
struct Definition(u32);

impl Definition {
    fn new(alias: Option<u32>, depset: Option<u32>) -> Result<Self, GraphReceiptError> {
        let alias = match alias {
            None => 0,
            Some(ordinal) if ordinal & SYNTHETIC_ORIGINAL_BIT != 0 => {
                let ordinal = ordinal & !SYNTHETIC_ORIGINAL_BIT;
                if ordinal as usize >= MAX_SYNTHETIC {
                    return Err(INVALID);
                }
                ALIAS_SYNTHETIC | (ordinal + 1)
            }
            Some(ordinal) if (ordinal as usize) < PACKED_FROZEN_ORIGINALS => ordinal + 1,
            Some(_) => return Err(INVALID),
        };
        let depset = match depset {
            None => 0,
            Some(ordinal) if (ordinal as usize) < PACKED_DEPSET_OCCURRENCES => ordinal + 1,
            Some(_) => return Err(INVALID),
        };
        Ok(Self(alias | (depset << ALIAS_BITS)))
    }

    fn alias(self) -> Option<u32> {
        let alias = self.0 & ALIAS_MASK;
        if self.0 & (BUILD_INFO_INDEXED | WIDE_FROZEN_ALIAS) == WIDE_FROZEN_ALIAS {
            let upper = (self.0 >> BUILD_INFO_LINK_HIGH_SHIFT) & WIDE_FROZEN_UPPER_MASK;
            return Some(alias | (upper << ALIAS_BITS));
        }
        let original = if alias & ALIAS_SYNTHETIC != 0 {
            SYNTHETIC_ORIGINAL_BIT
        } else {
            0
        };
        (alias & !ALIAS_SYNTHETIC)
            .checked_sub(1)
            .map(|ordinal| original | ordinal)
    }

    fn depset(self) -> Option<u32> {
        if self.0 & BUILD_INFO_INDEXED != 0 {
            return None;
        }
        ((self.0 >> ALIAS_BITS) & DEPSET_MASK).checked_sub(1)
    }

    fn group_members_proved(self) -> bool {
        self.0 & (GROUP_MEMBERS_PROVED | BUILD_INFO_INDEXED) == GROUP_MEMBERS_PROVED
    }

    fn set_build_info_link(&mut self, next: u16) {
        debug_assert!(self.0 <= ALIAS_MASK);
        let next = u32::from(next);
        debug_assert!(next >> DEPSET_BITS <= BUILD_INFO_LINK_HIGH_MASK);
        self.0 |= BUILD_INFO_INDEXED
            | ((next & DEPSET_MASK) << ALIAS_BITS)
            | ((next >> DEPSET_BITS) << BUILD_INFO_LINK_HIGH_SHIFT);
    }

    fn build_info_link(self) -> u16 {
        debug_assert!(self.0 & BUILD_INFO_INDEXED != 0);
        let low = (self.0 >> ALIAS_BITS) & DEPSET_MASK;
        let high =
            ((self.0 >> BUILD_INFO_LINK_HIGH_SHIFT) & BUILD_INFO_LINK_HIGH_MASK) << DEPSET_BITS;
        (high | low) as u16
    }

    fn set_ordinals(
        &mut self,
        alias: Option<u32>,
        depset: Option<u32>,
    ) -> Result<(), GraphReceiptError> {
        self.0 = Self::new(alias, depset)?.0 | (self.0 & GROUP_MEMBERS_PROVED);
        Ok(())
    }

    fn set_retained_suffix_ordinals(
        &mut self,
        alias: Option<u32>,
        depset: Option<u32>,
    ) -> Result<(), GraphReceiptError> {
        if self.0 & BUILD_INFO_INDEXED != 0 {
            return Err(INVALID);
        }
        if let Some(alias) = alias
            && (alias as usize) >= PACKED_FROZEN_ORIGINALS
        {
            if (alias as usize) >= WIDE_FROZEN_LIMIT {
                return Err(INVALID);
            }
            let upper = (alias >> ALIAS_BITS) << BUILD_INFO_LINK_HIGH_SHIFT;
            self.0 = Self::new(None, depset)?.0
                | (self.0 & GROUP_MEMBERS_PROVED)
                | WIDE_FROZEN_ALIAS | upper | (alias & ALIAS_MASK);
            Ok(())
        } else {
            self.set_ordinals(alias, depset)
        }
    }
}

type Definitions = SmallMap<Node, ()>;
const INHERITED_HEADS: usize = 256;
const INHERITED_CELLS: usize = INHERITED_HEADS + MAX_NODES;
const _: () = assert!(MAX_NODES < u16::MAX as usize && INHERITED_HEADS.is_power_of_two());

#[derive(Clone, Copy)]
pub(in crate::runtime::configured_receipt) enum InheritedDefinitionPass {
    BeforeSource,
    CompletePair,
}

/// Read-only chains over insertion-order rows from the exact committed map.
pub(super) struct InheritedDefinitions<'a> {
    definitions: &'a Definitions,
    cells: std::borrow::Cow<'a, [u16]>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    probes: Cell<usize>,
}

impl<'a> InheritedDefinitions<'a> {
    fn bucket(hash: starlark_map::StarlarkHashValue) -> usize {
        hash.promote() as usize & (INHERITED_HEADS - 1)
    }

    fn setup_work(rows: usize) -> Option<usize> {
        // Preserve the existing pre-Source work division and cutoff.
        (rows <= MAX_NODES).then(|| INHERITED_CELLS + rows)
    }

    fn try_new(
        definitions: &'a Definitions,
        available: &mut usize,
    ) -> Option<Self> {
        let work = Self::setup_work(definitions.len())?;
        let cells = Self::try_cells(definitions, available, work)?;
        Some(Self {
            definitions,
            cells: std::borrow::Cow::Owned(cells),
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            probes: Cell::new(0),
        })
    }

    fn shared_setup_work(rows: usize) -> Option<usize> {
        // Each initialized head costs one visit. One subsequent row visit
        // appends its link and uses the stored hash to update at most one head.
        (rows <= MAX_NODES).then(|| INHERITED_HEADS + rows)
    }

    fn try_cells(
        definitions: &Definitions,
        available: &mut usize,
        work: usize,
    ) -> Option<Vec<u16>> {
        let remaining = available.checked_sub(work)?;
        let mut cells = Vec::new();
        cells.try_reserve_exact(INHERITED_CELLS).ok()?;
        if cells.capacity() != INHERITED_CELLS {
            return None;
        }
        *available = remaining;
        cells.resize(INHERITED_HEADS, 0);
        for (row, (key, _)) in definitions.iter_hashed().enumerate() {
            // Each charged definition visit supplies its consecutive link
            // directly. Only the heads need a separate initialization pass.
            let previous = if matches!(key.key(), Node::Sealed(_)) {
                let bucket = Self::bucket(key.hash());
                std::mem::replace(&mut cells[bucket], (row + 1) as u16)
            } else {
                0
            };
            cells.push(previous);
        }
        Some(cells)
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn probes(&self) -> usize {
        self.probes.get()
    }

    fn find(&self, key: Hashed<&Node>, work: &Cell<usize>) -> Result<Option<usize>, &'static str> {
        take_work(work, 1)?;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        self.probes.set(self.probes.get() + 1);
        let mut next = self.cells[Self::bucket(key.hash())];
        while let Some(row) = next.checked_sub(1).map(usize::from) {
            take_work(work, 1)?;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            self.probes.set(self.probes.get() + 1);
            let (candidate, _) = self
                .definitions
                .get_index(row)
                .expect("committed definition row");
            if candidate == *key.key() {
                return Ok(Some(row));
            }
            next = self.cells[INHERITED_HEADS + row];
        }
        Ok(None)
    }
}

const INHERITED_FRAME_SCRATCH: usize = size_of::<Sha256>()
    + size_of::<Option<InheritedCollectionAliases>>()
    + size_of::<Option<[u8; 32]>>()
    + size_of::<InheritedCollectionAliases>();
const INHERITED_INDEX_SCRATCH: usize = INHERITED_FRAME_SCRATCH
    + INHERITED_CELLS * size_of::<u16>()
    + size_of::<Option<InheritedDefinitions<'static>>>()
    + size_of::<[CrateFieldReference; RUST_CRATE_FIELDS.len()]>()
    + size_of::<GraphReceiptWriter>()
    + size_of::<[usize; 16]>();
const PAIRED_DEFINITION_FIELDS: usize = RUST_CRATE_FIELDS.len();
const PAIRED_DEFINITION_SCRATCH: usize = INHERITED_FRAME_SCRATCH
    + size_of::<[CrateFieldReference; PAIRED_DEFINITION_FIELDS]>()
    + size_of::<GraphReceiptWriter>()
    + size_of::<[usize; 16]>()
    + size_of::<[Option<Hashed<Node>>; PAIRED_DEFINITION_FIELDS]>()
    + size_of::<[Option<starlark_map::StarlarkHashValue>; PAIRED_DEFINITION_FIELDS]>()
    + 2 * size_of::<[Option<usize>; PAIRED_DEFINITION_FIELDS]>()
    + Definitions::ordered_hash_batch_control_bytes::<PAIRED_DEFINITION_FIELDS>();
// The post-pair scan replaces, and never overlaps, the temporary chain index.
const _: () = assert!(PAIRED_DEFINITION_SCRATCH <= INHERITED_INDEX_SCRATCH);
const PAIRED_ENV_SCRATCH: usize = PAIRED_DEFINITION_SCRATCH
    + 2 * size_of::<TerminalEnvOrdinals>()
    + ReceiptStringDictionaryOccurrences::CONTROL_BYTES
    + size_of::<[u32; ENV_KEYS]>()
    + 2 * PreparedFrozenOrdinals::CONTROL_BYTES
    + PreparedFrozenOrdinals::TRIAL_CONTROL_BYTES
    + PreparedCompleteCrate::CONTROL_BYTES;
const STREAMED_COLLECTION_CORE_SCRATCH: usize = INHERITED_FRAME_SCRATCH
    + size_of::<GraphReceiptWriter>()
    + 2 * size_of::<TerminalEnvOrdinals>()
    + PreparedCompleteCrate::CONTROL_BYTES
    + IndexedFrozenOrdinalTrial::CONTROL_BYTES
    + size_of::<[usize; 16]>();
// Only one visitor is live at a time. The depset visitor funds its depth
// vector from the remainder of this already-paid temporary envelope.
const STREAMED_ENV_SCRATCH: usize = STREAMED_COLLECTION_CORE_SCRATCH
    + slug_analysis_v2::STREAMED_STRING_DICTIONARY_OCCURRENCE_BYTES;
const STREAMED_FILE_LIST_SCRATCH: usize = STREAMED_COLLECTION_CORE_SCRATCH
    + slug_analysis_v2::STREAMED_FILE_LIST_OCCURRENCE_BYTES;
const STREAMED_FILE_DEPSET_VISITOR_BYTES: usize = PAIRED_ENV_SCRATCH
    - STREAMED_COLLECTION_CORE_SCRATCH
    - size_of::<StreamedCrateSrcs<'static, 'static>>();
const _: () = assert!(STREAMED_ENV_SCRATCH <= PAIRED_ENV_SCRATCH);
const _: () = assert!(STREAMED_FILE_LIST_SCRATCH <= PAIRED_ENV_SCRATCH);
const _: () = assert!(PAIRED_ENV_SCRATCH <= INHERITED_INDEX_SCRATCH);
// The shared chain replaces the batch arrays. Pay its owner control and
// the full environment transaction alongside the borrowed index frame.
const SHARED_DEFINITION_SCRATCH: usize = INHERITED_INDEX_SCRATCH
    + size_of::<Option<Vec<u16>>>()
    + (PAIRED_ENV_SCRATCH - PAIRED_DEFINITION_SCRATCH);
// First-seen exact definition ordinals awaiting CrateGroup member validation.
struct GroupSets {
    ordered: Vec<u16>,
    seen: Vec<u64>,
}

impl GroupSets {
    fn storage_bytes(capacity: usize) -> Option<usize> {
        let words = capacity.div_ceil(u64::BITS as usize);
        capacity
            .checked_mul(size_of::<u16>())?
            .checked_add(words.checked_mul(size_of::<u64>())?)?
            .checked_add(size_of::<Self>())
    }

    fn new(capacity: usize) -> Result<Self, GraphReceiptError> {
        let words = capacity.div_ceil(u64::BITS as usize);
        let mut ordered = Vec::new();
        let mut seen = Vec::new();
        let limit = GraphReceiptError::Limit(GraphReceiptLimit::Bytes);
        ordered.try_reserve_exact(capacity).map_err(|_| limit)?;
        seen.try_reserve_exact(words).map_err(|_| limit)?;
        if ordered.capacity() != capacity || seen.capacity() != words {
            return Err(limit);
        }
        seen.resize(words, 0);
        Ok(Self { ordered, seen })
    }

    fn insert(&mut self, index: usize) {
        debug_assert!(index < self.ordered.capacity());
        let bits = u64::BITS as usize;
        let word = &mut self.seen[index / bits];
        let mask = 1 << (index % bits);
        if *word & mask == 0 {
            *word |= mask;
            self.ordered.push(index as u16);
        }
    }
}
type Admission<T> = Result<Result<T, &'static str>, GraphReceiptError>;

fn write_admitted_artifact(
    value: GraphReceiptValue<'_>,
    file: &AnalysisArtifact,
    configs: &mut ReceiptConfigurations,
) -> Written {
    write_artifact_with(value, file, |bytes| configs.admitted_id(bytes))
}

struct Frame {
    root: u32,
    fresh: Range<usize>,
    link_lane: LinkLane,
    known_missing_depset: bool,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    dep_info_root_admission: Option<(usize, usize)>,
}

const PREFIX_LINK_ENTRIES: usize = 16;
const PREFIX_LINK_SLOTS: usize = 16;
const DEPSET_LINKS: u16 = 0;
const TRANSITIVE_LINK: u16 = 1 << 15;
const _: () = assert!(
    MAX_DEFINITION_ROWS < TRANSITIVE_LINK as usize && PREFIX_LINK_ENTRIES.is_power_of_two()
);
type PrefixLinkMemo = [Option<PrefixLinkProof>; PREFIX_LINK_ENTRIES];

const WIDE_BUCKETS: usize = 2048;
type WideMemo = [Option<RepeatedFields>; WIDE_BUCKETS];

// Only repeated positions survive a rollback. Each points to the same
// immutable child as an earlier position of this exact published parent.
// The first encounter is always resolved anew in the current trial.
struct RepeatedFields {
    parent: PublishedValueIdentity,
    repeats: u32,
}

#[derive(Default)]
struct FieldCapture {
    seen: [u16; 32],
    repeats: u32,
}

impl FieldCapture {
    fn observe(&mut self, slot: usize, child: u32) {
        // IDs are exact within this row. A collision may lose a hit but
        // cannot equate two definitions. Never retain this table.
        let cell = &mut self.seen[child as usize & 31];
        let id = (child + 1) as u16;
        if *cell == id {
            self.repeats |= 1 << slot;
        }
        *cell = id;
    }
}

impl RepeatedFields {
    fn bucket(key: &PublishedValueIdentity) -> usize {
        Hashed::new(key).hash().promote() as usize & (WIDE_BUCKETS - 1)
    }

    fn remaining(&self, count: usize) -> u32 {
        // Visit the first duplicate normally to pay for reuse at its
        // original position. Only subsequent duplicates can be skipped.
        let skip = self.repeats & (self.repeats - 1);
        (u32::MAX >> (32 - count)) & !skip
    }
}

const _: () = assert!(WIDE_BUCKETS.is_power_of_two() && MAX_DEFINITION_ROWS < u16::MAX as usize);

#[derive(Clone, Copy, Eq, PartialEq)]
struct LinkLane {
    rust: bool,
    extended: bool,
}

#[derive(Clone, Copy)]
struct PrefixLinkCapture {
    slots: [u16; PREFIX_LINK_SLOTS],
    required_prefix: u16,
    unknown: u16,
    len: u8,
}

impl PrefixLinkCapture {
    fn new(count: usize) -> Option<Self> {
        if !(2..=PREFIX_LINK_SLOTS).contains(&count) {
            return None;
        }
        Some(Self {
            slots: [0; PREFIX_LINK_SLOTS],
            required_prefix: 0,
            unknown: ((1u32 << count) - 1) as u16,
            len: count as u8,
        })
    }

    fn remember(capture: &mut Option<Self>, slot: usize, start: usize, id: u32, transitive: bool) {
        if let Some(capture) = capture
            && (id as usize) < start
        {
            let id = id as u16;
            capture.slots[slot] = id | if transitive { TRANSITIVE_LINK } else { 0 };
            capture.unknown &= !(1 << slot);
            capture.required_prefix = capture.required_prefix.max(id + 1);
        }
    }

    fn saved(&self) -> u32 {
        (u32::from(self.len) - self.unknown.count_ones()).saturating_sub(1)
    }

    fn complete(&self) -> Option<&[u16]> {
        (self.unknown == 0).then(|| &self.slots[..usize::from(self.len)])
    }
}

/// Keep the ordinary ordered iterator. A memo hit only accesses its unchecked
/// coordinates, in that same order.
fn unproved_links<T>(
    mut remaining: Option<u32>,
    mut all: impl Iterator<Item = (usize, T)>,
    mut get: impl FnMut(usize) -> Option<T>,
) -> impl Iterator<Item = Result<(usize, T), GraphReceiptError>> {
    std::iter::from_fn(move || match &mut remaining {
        None => all.next().map(Ok),
        Some(0) => None,
        Some(mask) => {
            let slot = mask.trailing_zeros() as usize;
            *mask &= *mask - 1;
            Some(get(slot).map(|edge| (slot, edge)).ok_or(INVALID))
        }
    })
}

struct PrefixLinkProof {
    key: PublishedValueIdentity,
    links: PrefixLinkCapture,
    kind: u8,
}

const _: () = assert!(
    size_of::<PrefixLinkProof>()
        <= size_of::<(
            PublishedValueIdentity,
            LinkLane,
            u16,
            [u16; PREFIX_LINK_SLOTS],
            u8,
            u16
        )>()
);

impl PrefixLinkProof {
    const TAG_MASK: u8 = 0x3f;

    fn kind(lane: LinkLane, tag: u16) -> Option<u8> {
        let tag = u8::try_from(tag)
            .ok()
            .filter(|&tag| tag <= Self::TAG_MASK)?;
        Some(tag | (u8::from(lane.rust) << 6) | (u8::from(lane.extended) << 7))
    }

    fn bucket(key: &PublishedValueIdentity) -> usize {
        Hashed::new(key).hash().promote() as usize & (PREFIX_LINK_ENTRIES - 1)
    }
}

const DEFINITION_FIT_SLOTS: usize = 16;
type DefinitionFits = [FitSlot; DEFINITION_FIT_SLOTS];

#[derive(Default)]
struct FitSlot {
    proof: Option<DefinitionFit>,
    hits: [u32; 2],
}

struct DefinitionFit {
    root: Hashed<Node>,
    frontier: u16,
    prefix: u16,
}

impl DefinitionFit {
    fn slot(root: Hashed<&Node>) -> usize {
        root.hash().promote() as usize & (DEFINITION_FIT_SLOTS - 1)
    }

    fn rejects(&self, root: Hashed<&Node>, frontier: usize, prefix: Option<usize>) -> bool {
        frontier <= usize::from(self.frontier)
            && prefix.is_none_or(|prefix| prefix == usize::from(self.prefix))
            && root.hash() == self.root.hash()
            && *root.key() == self.root.key()
    }
}

#[derive(Clone, Copy)]
enum WriterRefusal {
    ConfigurationWork,
    Limit(GraphReceiptLimit),
}

impl WriterRefusal {
    fn reason(self) -> &'static str {
        match self {
            Self::ConfigurationWork => CC_INFO_CONFIGURATION_WORK_LIMIT,
            Self::Limit(GraphReceiptLimit::Rows) => "cc_info_receipt_row_limit",
            Self::Limit(GraphReceiptLimit::Visits) => "cc_info_receipt_visit_limit",
            Self::Limit(GraphReceiptLimit::Bytes) => "cc_info_receipt_byte_limit",
            Self::Limit(GraphReceiptLimit::Depth) => "cc_info_receipt_depth_limit",
        }
    }
}

// The narrower sticky refusal pays for the memo's optional allocation handle.
const _: () = assert!(
    size_of::<Option<WriterRefusal>>()
        + size_of::<Option<Box<DefinitionFits>>>()
        + size_of::<bool>()
        <= size_of::<Option<&str>>()
);

const FAILED_FRAME_FAMILIES: [&str; 5] = [
    "cc_info",
    "allocator",
    "dep_info",
    "crate_group",
    "crate_info",
];
const FAILED_FRAME_REASONS: [&str; 6] = [
    "definition_limit",
    "traversal_limit",
    "unsupported",
    "occurrence_limit",
    "writer_refusal",
    "other",
];
// Each cell holds the number, total debit and maximum debit of positive-work refusals.
type FailedFrameWork = [[[u32; 3]; FAILED_FRAME_REASONS.len()]; FAILED_FRAME_FAMILIES.len()];
// Count the complete suffix with every family and reason present, including an
// extra leading separator per family/cell. Each scalar is bounded by MAX_WORK.
const FAILED_FRAME_LOG_BYTES: usize = {
    assert!(MAX_WORK <= 99_999);
    let mut cells = 0;
    let mut reason = 0;
    while reason < FAILED_FRAME_REASONS.len() {
        cells += FAILED_FRAME_REASONS[reason].len() + r#","":[99999,99999,99999]"#.len();
        reason += 1;
    }
    let mut bytes = r#","failed_frames":{}"#.len();
    let mut family = 0;
    while family < FAILED_FRAME_FAMILIES.len() {
        bytes += FAILED_FRAME_FAMILIES[family].len() + r#","":{}"#.len() + cells;
        family += 1;
    }
    bytes
};
const _: () = assert!(FAILED_FRAME_LOG_BYTES <= 1280);

fn failed_frame_reason(reason: &str, sticky_writer: bool) -> usize {
    if sticky_writer {
        return 4;
    }
    match reason {
        DEFINITION_LIMIT => 0,
        WALK_WORK => 1,
        RICH_SHAPE
        | UNADMITTED
        | DEP_INFO_TARGET
        | DEP_INFO_SCHEMA
        | DEP_INFO_ROLE
        | "allocator_libraries_unadmitted_payload"
        | "crate_group_unadmitted_members"
        | "crate_group_unadmitted_payload"
        | "crate_info_unadmitted_payload"
        | "dep_info_unadmitted_payload" => 2,
        OCCURRENCE_LIMIT
        | "cc_info_occurrence_work_limit"
        | "cc_info_occurrence_byte_limit"
        | "cc_info_occurrence_arena_limit"
        | "cc_info_occurrence_slot_limit"
        | "cc_info_occurrence_table_limit"
        | "cc_info_depset_occurrence_limit"
        | "cc_info_synthetic_ordinal_limit" => 3,
        _ if super::TERMINAL_DEP_INFO_DEPSET_REASONS.contains(&reason) => 3,
        _ => 5,
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::runtime::configured_receipt) struct LateIndexWork {
    pub(in crate::runtime::configured_receipt) rebuilt: usize,
    pub(in crate::runtime::configured_receipt) charged: usize,
    pub(in crate::runtime::configured_receipt) refused: usize,
    pub(in crate::runtime::configured_receipt) first_refusal: Option<[usize; 2]>,
    pub(in crate::runtime::configured_receipt) probe_work: usize,
    pub(in crate::runtime::configured_receipt) definition_capacity: Option<usize>,
    pub(in crate::runtime::configured_receipt) definition_fit_hits: [u32; 2],
    // Positive shape hits and saved per-link minimum work.
    pub(in crate::runtime::configured_receipt) prefix_link_reuse: [u32; 2],
    // Total joint debit in selected frames, ordered [committed, rolled back].
    pub(in crate::runtime::configured_receipt) frame_work: [u32; 2],
    pub(in crate::runtime::configured_receipt) failed_frames: FailedFrameWork,
}

impl LateIndexWork {
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(in crate::runtime::configured_receipt) fn dep_info_failed_frame_work(
        &self,
    ) -> [[u32; 2]; FAILED_FRAME_REASONS.len()] {
        let family = FAILED_FRAME_FAMILIES.iter()
            .position(|&name| name == "dep_info").expect("DepInfo work family");
        self.failed_frames[family].map(|[count, work, _]| [count, work])
    }

    pub(in crate::runtime::configured_receipt) fn write_failed_frames(&self, stderr: &mut String) {
        use std::fmt::Write as _;

        let start = stderr.len();
        let mut family_separator = r#","failed_frames":{"#;
        for (name, reasons) in FAILED_FRAME_FAMILIES.into_iter().zip(&self.failed_frames) {
            let mut separator = "";
            for (reason, &[count, total, max]) in FAILED_FRAME_REASONS.into_iter().zip(reasons) {
                if count == 0 {
                    continue;
                }
                if separator.is_empty() {
                    write!(stderr, r#"{family_separator}"{name}":{{"#).unwrap();
                }
                write!(stderr, r#"{separator}"{reason}":[{count},{total},{max}]"#).unwrap();
                separator = ",";
            }
            if !separator.is_empty() {
                stderr.push('}');
                family_separator = ",";
            }
        }
        if stderr.len() != start {
            stderr.push('}');
        }
        debug_assert!(stderr.len() - start <= FAILED_FRAME_LOG_BYTES);
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
pub(in crate::runtime::configured_receipt) type DepInfoDepsetCutoffRows = ([u16; 3], [[u32; 3]; 2], [u32; 7]);

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[derive(Clone, Copy, Debug, Default)]
struct DepInfoDepsetCutoff {
    refused: u16,
    full_at_entry: u16,
    with_slot_work: u16,
    first: [u32; 3],
    most_slot_work: [u32; 3],
    discovery: [u32; 7],
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
impl DepInfoDepsetCutoff {
    fn record(&mut self, prefix: usize, fresh_offset: usize, slot_work: usize) {
        let row = [prefix, fresh_offset, slot_work].map(|value| u32::try_from(value).unwrap());
        if self.refused == 0 {
            self.first = row;
            self.most_slot_work = row;
        } else if row[2] > self.most_slot_work[2] {
            self.most_slot_work = row;
        }
        self.refused += 1;
        self.full_at_entry += u16::from(prefix == MAX_DEPSET_OCCURRENCES);
        self.with_slot_work += u16::from(slot_work != 0);
    }

    fn record_discovery(&mut self, native_set: bool, root_tail: Option<[usize; 3]>) {
        let [root, deeper, sealed, native, tail_work, configuration_rows, configuration_bytes] =
            &mut self.discovery;
        if native_set {
            *native += 1;
        } else {
            *sealed += 1;
        }
        if let Some([work, rows, bytes]) = root_tail {
            *root += 1;
            *tail_work += u32::try_from(work).unwrap();
            *configuration_rows += u32::try_from(rows).unwrap();
            *configuration_bytes += u32::try_from(bytes).unwrap();
        } else {
            *deeper += 1;
        }
    }

    fn rows(self) -> Option<DepInfoDepsetCutoffRows> {
        (self.refused != 0).then_some((
            [self.refused, self.full_at_entry, self.with_slot_work],
            [self.first, self.most_slot_work],
            self.discovery,
        ))
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn terminal_dep_info_depset_cutoff_preserves_first_and_highest_slot_cost() {
    let mut cutoff = DepInfoDepsetCutoff::default();
    assert_eq!(cutoff.rows(), None);
    cutoff.record(MAX_DEPSET_OCCURRENCES - 1, 7, 0);
    cutoff.record(MAX_DEPSET_OCCURRENCES, 11, 37);
    cutoff.record(MAX_DEPSET_OCCURRENCES, 24, 37);
    cutoff.record(MAX_DEPSET_OCCURRENCES, 1, 0);
    cutoff.record_discovery(false, Some([300, 15, 80]));
    cutoff.record_discovery(true, None);
    cutoff.record_discovery(true, Some([100, 5, 20]));
    assert_eq!(
        cutoff.rows(),
        Some(([4, 3, 2], [[2047, 7, 0], [2048, 11, 37]], [2, 1, 1, 2, 400, 20, 100])),
    );
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum DepInfoRootCutoff {
    Disabled,
    Armed,
    Used,
}

pub(super) struct CcInfos {
    nodes: Definitions,
    // This exact primary owner discards the chain before append or pop.
    // Source and the late suffixes do not modify these rows.
    shared_definition_cells: Option<Vec<u16>>,
    late: Option<LateDefinitions>,
    final_late: Option<LateDefinitions>,
    ordinals: Vec<Definition>,
    definition_limit: usize,
    work: Cell<usize>,
    frame_work: [u32; 2],
    failed_frames: FailedFrameWork,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    dep_info_depset_cutoff: DepInfoDepsetCutoff,
    build_info_heads: BuildInfoHeads,
    rust_shape_reserved: usize,
    writer_refusal: Option<WriterRefusal>,
    definition_fits: Option<Box<DefinitionFits>>,
    prefix_links: Option<Box<PrefixLinkMemo>>,
    wide_memo: Option<Box<WideMemo>>,
    prefix_link_reuse: [u32; 2],
    terminal_shape_work: bool,
    // Candidate qualification remains opt-in until ordinary same-evaluation
    // provider/Source/pair preservation has been established.
    dep_info_root_cutoff: DepInfoRootCutoff,
}

pub(super) fn check_definition_scratch(capacity: usize) -> Result<(), GraphReceiptError> {
    definition_scratch(capacity.min(MAX_NODES), capacity)
        .filter(|&bytes| bytes <= MAX_SCRATCH)
        .map(|_| ())
        .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))
}

fn definition_scratch(initial: usize, capacity: usize) -> Option<usize> {
    // The final frontier reserves the largest suffix even with an empty
    // baseline. Optional proof storage uses the exact live phase instead.
    let (primary, final_rows) = if initial == capacity {
        (0, 0)
    } else {
        (
            capacity.min(LEGACY_LATE_DEFINITIONS),
            capacity.saturating_sub(LEGACY_LATE_DEFINITIONS),
        )
    };
    phase_scratch(initial, capacity, primary, final_rows)
}

fn definition_temporary_scratch(capacity: usize) -> Option<usize> {
    Some(
        GroupSets::storage_bytes(capacity)?
            .checked_add(size_of::<Option<FieldCapture>>())?
            .max(AdmittedBuildInfoBody::extra_scratch_bytes()?)
            .max(INHERITED_FRAME_SCRATCH)
            .max(
                size_of::<Option<InheritedCollectionAliases>>()
                    + size_of::<[CrateFieldReference; RUST_CRATE_FIELDS.len()]>()
                    + size_of::<[u32; 3]>(),
            ),
    )
}

fn phase_scratch(
    initial: usize,
    capacity: usize,
    primary: usize,
    final_rows: usize,
) -> Option<usize> {
    let ordinals = capacity.checked_mul(size_of::<Definition>())?;
    let late = LateDefinitions::storage_bytes(primary)?
        .checked_add(LateDefinitions::storage_bytes(final_rows)?)?;
    Definitions::storage_bytes_for_capacity(initial)
        .zip(definition_temporary_scratch(capacity))
        .and_then(|(definitions, temporary)| {
            // Group validation ends before a BuildInfo body is written.
            // The failure census and its snapshot can both live during a
            // terminal proof that also holds the current and trial BuildInfo
            // index heads, alongside the pending controls and bitmaps.
            let controls = super::super::LATE_PENDING_CONTROL_BYTES
                + super::super::LATE_RUST_PROOF_STORAGE
                + 2 * size_of::<FailedFrameWork>()
                + 2 * size_of::<BuildInfoHeads>()
                + size_of::<Option<Box<PrefixLinkMemo>>>()
                + size_of::<Option<Box<WideMemo>>>()
                + 2 * size_of::<[u32; 2]>();
            definitions
                .checked_add(ordinals)?
                .checked_add(size_of::<Vec<Definition>>())?
                .checked_add(size_of::<[Option<LateDefinitions>; 2]>())?
                .checked_add(size_of::<[u32; 2]>())?
                .checked_add(late)?
                .checked_add(temporary)?
                .checked_add(controls)
        })
}

fn definition_capacity(initial: usize) -> usize {
    let mut fits = initial;
    let mut exceeds = MAX_DEFINITION_ROWS + 1;
    while fits + 1 < exceeds {
        let next = fits + (exceeds - fits) / 2;
        if definition_scratch(initial, next).is_some_and(|bytes| bytes <= MAX_SCRATCH) {
            fits = next;
        } else {
            exceeds = next;
        }
    }
    fits
}

fn take_work(work: &Cell<usize>, count: usize) -> Result<(), &'static str> {
    work.set(work.get().checked_sub(count).ok_or(WALK_WORK)?);
    Ok(())
}

impl CcInfos {
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn enable_dep_info_root_cutoff(&mut self) {
        self.dep_info_root_cutoff = DepInfoRootCutoff::Armed;
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn used_dep_info_root_cutoff(&self) -> bool {
        self.dep_info_root_cutoff == DepInfoRootCutoff::Used
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn dep_info_depset_cutoff(&self) -> Option<DepInfoDepsetCutoffRows> {
        self.dep_info_depset_cutoff.rows()
    }

    pub(super) fn proof_work(&self) -> [usize; 2] {
        [
            MAX_WORK - self.work.get() - self.rust_shape_reserved,
            self.definition_count(),
        ]
    }

    pub(super) fn late_rust_shape(&self) -> Option<([usize; 2], LateIndexWork)> {
        self.admits_extended_rust_shapes().then(|| {
            let probe_work = self.late.as_ref().map_or(0, LateDefinitions::probe_work)
                + self
                    .final_late
                    .as_ref()
                    .map_or(0, LateDefinitions::probe_work);
            (
                self.proof_work(),
                LateIndexWork {
                    probe_work,
                    definition_capacity: Some(self.ordinals.capacity()),
                    definition_fit_hits: self.definition_fits.as_deref().map_or([0; 2], |slots| {
                        slots.iter().fold([0; 2], |[roots, children], slot| {
                            [roots + slot.hits[0], children + slot.hits[1]]
                        })
                    }),
                    prefix_link_reuse: self.prefix_link_reuse,
                    frame_work: self.frame_work,
                    failed_frames: self.failed_frames,
                    ..LateIndexWork::default()
                },
            )
        })
    }

    // Both admitted families use the same definition/alias tables. Reserve
    // half the existing shape work for the later Rust pass, and let it also
    // use whatever work the C++/allocator pass leaves.
    pub(super) fn reserve_rust_shape(&mut self) {
        debug_assert_eq!(self.rust_shape_reserved, 0);
        self.rust_shape_reserved = self.work.get().min(MAX_WORK / 2);
        self.work.set(self.work.get() - self.rust_shape_reserved);
    }

    pub(super) fn release_rust_shape(&mut self) {
        self.work
            .set(self.work.get() + std::mem::take(&mut self.rust_shape_reserved));
    }

    pub(super) fn open_rust_definition_suffix(&mut self) -> Result<(), GraphReceiptError> {
        let capacity = self.ordinals.capacity();
        if self.late.is_none() && capacity > self.nodes.capacity() {
            let primary = capacity.min(LEGACY_LATE_DEFINITIONS) - self.nodes.len();
            let extra = capacity.saturating_sub(LEGACY_LATE_DEFINITIONS);
            self.admit_definition_fits(primary, extra);
            self.admit_prefix_links(primary, extra);
            let late = LateDefinitions::new(primary)?;
            let final_late = (extra != 0)
                .then(|| LateDefinitions::new(extra))
                .transpose()?;
            self.late = Some(late);
            self.final_late = final_late;
            self.reserve_wide_memo(primary, extra);
            self.definition_limit = capacity.min(PRIMARY_LATE_DEFINITIONS);
        }
        Ok(())
    }

    pub(super) fn has_reserved_rust_definitions(&self) -> bool {
        self.ordinals.capacity() > self.nodes.capacity()
    }

    pub(super) fn terminal_shape_definitions(&self) -> [u16; 2] {
        [
            self.definition_count() as u16,
            self.ordinals.capacity() as u16,
        ]
    }

    pub(super) fn begin_terminal_shape_work(&mut self, allowance: usize) -> usize {
        debug_assert!(!self.terminal_shape_work);
        debug_assert!(!self.has_reserved_rust_definitions() || self.late.is_some());
        debug_assert_eq!(self.rust_shape_reserved, 0);
        self.definition_limit = self.ordinals.capacity();
        self.terminal_shape_work = true;
        self.work.replace(allowance)
    }

    pub(super) fn finish_terminal_shape_work(
        &mut self,
        allowance: usize,
        previous: usize,
    ) -> usize {
        debug_assert!(self.terminal_shape_work);
        self.terminal_shape_work = false;
        allowance - self.work.replace(previous)
    }

    pub(super) fn open_remaining_rust_definitions(&mut self) -> bool {
        let capacity = self.ordinals.capacity();
        if self.late.is_none()
            || self.work.get() == 0
            || self.writer_refusal.is_some()
            || self.definition_limit >= capacity
        {
            return false;
        }
        self.definition_limit = capacity;
        true
    }

    fn definition_count(&self) -> usize {
        self.nodes.len()
            + self.late.as_ref().map_or(0, LateDefinitions::len)
            + self.final_late.as_ref().map_or(0, LateDefinitions::len)
    }

    fn definition_node(&self, index: usize) -> Option<&Node> {
        if index < self.nodes.len() {
            self.nodes.get_index(index).map(|(node, _)| node)
        } else {
            let late = self.late.as_ref()?;
            let index = index - self.nodes.len();
            if index < late.len() {
                late.node(index)
            } else {
                self.final_late.as_ref()?.node(index - late.len())
            }
        }
    }

    fn definition_index(&self, node: Node) -> Result<Option<usize>, &'static str> {
        let key = Hashed::new(node);
        if let Some(index) = self.nodes.get_index_of_hashed(key.as_ref()) {
            return Ok(Some(index));
        }
        self.late_definition_index(key.as_ref())
    }

    fn inherited_definition_index(
        &self,
        node: Node,
        indexed: Option<&InheritedDefinitions<'_>>,
    ) -> Result<Option<usize>, CrateOverlayRefusal> {
        let key = Hashed::new(node);
        let refusal = CrateOverlayRefusal::BaselineDefinitionWork;
        let baseline = match indexed {
            Some(index) if matches!(key.key(), Node::Sealed(_)) => {
                debug_assert!(std::ptr::eq(index.definitions, &self.nodes));
                index.find(key.as_ref(), &self.work).map_err(|_| refusal)?
            }
            _ => self.metered_baseline_definition(key.as_ref(), &self.work).map_err(|_| refusal)?,
        };
        if baseline.is_some() {
            return Ok(baseline);
        }
        self.late_definition_index(key.as_ref())
            .map_err(|_| CrateOverlayRefusal::LateDefinitionWork)
    }

    fn paired_baseline_definitions(
        &self,
        provider: &ProviderOccurrence,
        root: &PublishedValueRef,
        edges: &PublishedEdges<'_>,
        links: CrateOverlayLinks,
        paired: [usize; 2],
    ) -> OverlayAdmission<[Option<usize>; PAIRED_DEFINITION_FIELDS]> {
        use CrateOverlayRefusal::BaselineDefinitionWork;

        let mut keys = [const { None }; PAIRED_DEFINITION_FIELDS];
        for (position, ((name, field), edge)) in provider.fields().iter().zip(edges.iter()).enumerate() {
            if take_work(&self.work, 1).is_err() {
                return Ok(Err(BaselineDefinitionWork));
            }
            if paired.contains(&position)
                || links.field(name).is_some()
                || required_crate_leaf(name, field).is_some()
            {
                continue;
            }
            let child = root.arena().resolve(edge).map_err(|_| INVALID)?;
            keys[position] = Some(Hashed::new(Node::Sealed(child.identity())));
        }
        let hashes = keys.each_ref().map(|key| key.as_ref().map(Hashed::hash));
        let result = self.nodes.find_hashed_ordered_batch(
            &hashes,
            |position, candidate| {
                Ok(keys[position].as_ref().is_some_and(|key| key.key() == candidate))
            },
            &mut |work, _| take_work(&self.work, work),
        );
        Ok(result.map_err(|_| BaselineDefinitionWork))
    }

    fn late_definition_index(&self, key: Hashed<&Node>) -> Result<Option<usize>, &'static str> {
        let Some(late) = &self.late else {
            return Ok(None);
        };
        if let Some(index) = late.find(key, &self.work)? {
            return Ok(Some(self.nodes.len() + index));
        }
        if let Some(final_late) = &self.final_late
            && final_late.len() != 0
            && let Some(index) = final_late.find(key, &self.work)?
        {
            return Ok(Some(LEGACY_LATE_DEFINITIONS + index));
        }
        Ok(None)
    }

    fn admits_extended_rust_shapes(&self) -> bool {
        self.definition_limit > MAX_NODES
    }

    pub(super) fn optional_writer_exhausted(&self) -> bool {
        self.writer_refusal.is_some()
    }

    pub(super) fn new() -> Result<Self, GraphReceiptError> {
        Self::with_definition_frontier(MAX_NODES, MAX_NODES)
    }

    pub(super) fn with_reserved_rust_definitions() -> Result<Self, GraphReceiptError> {
        Self::with_definition_frontier(MAX_NODES, definition_capacity(MAX_NODES))
    }

    fn with_definition_frontier(
        initial: usize,
        capacity: usize,
    ) -> Result<Self, GraphReceiptError> {
        if initial > capacity || capacity > MAX_DEFINITION_ROWS {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        }
        if !definition_scratch(initial, capacity).is_some_and(|bytes| bytes <= MAX_SCRATCH) {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        }
        let mut ordinals = Vec::new();
        ordinals
            .try_reserve_exact(capacity)
            .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        if ordinals.capacity() != capacity {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        }
        let mut joint = Self {
            nodes: Definitions::with_capacity(initial),
            shared_definition_cells: None,
            late: None,
            final_late: None,
            ordinals,
            definition_limit: initial,
            work: Cell::new(MAX_WORK),
            frame_work: [0; 2],
            failed_frames: FailedFrameWork::default(),
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            dep_info_depset_cutoff: DepInfoDepsetCutoff::default(),
            build_info_heads: [0; BUILD_INFO_BUCKETS],
            rust_shape_reserved: 0,
            writer_refusal: None,
            definition_fits: None,
            prefix_links: None,
            wide_memo: None,
            prefix_link_reuse: [0; 2],
            terminal_shape_work: false,
            dep_info_root_cutoff: DepInfoRootCutoff::Disabled,
        };
        joint.admit_definition_fits(0, 0);
        joint.admit_prefix_links(0, 0);
        Ok(joint)
    }

    fn admit_definition_fits(&mut self, primary: usize, final_rows: usize) {
        let fits = phase_scratch(
            self.nodes.capacity(),
            self.ordinals.capacity(),
            primary,
            final_rows,
        )
        .and_then(|bytes| bytes.checked_add(size_of::<DefinitionFits>()))
        .is_some_and(|bytes| bytes <= MAX_SCRATCH);
        if !fits {
            self.definition_fits = None;
        } else if self.definition_fits.is_none() {
            let mut slots = Vec::new();
            if slots.try_reserve_exact(DEFINITION_FIT_SLOTS).is_ok()
                && slots.capacity() == DEFINITION_FIT_SLOTS
            {
                slots.resize_with(DEFINITION_FIT_SLOTS, FitSlot::default);
                self.definition_fits = slots.into_boxed_slice().try_into().ok();
            }
        }
    }

    fn admit_prefix_links(&mut self, primary: usize, final_rows: usize) {
        let fits = phase_scratch(
            self.nodes.capacity(),
            self.ordinals.capacity(),
            primary,
            final_rows,
        )
        .and_then(|bytes| {
            let existing =
                usize::from(self.definition_fits.is_some()) * size_of::<DefinitionFits>();
            bytes
                .checked_add(existing)?
                .checked_add(size_of::<PrefixLinkMemo>())?
                .checked_add(size_of::<Option<PrefixLinkProof>>())?
                .checked_add(size_of::<Option<PrefixLinkCapture>>())
        })
        .is_some_and(|bytes| bytes <= MAX_SCRATCH);
        if !fits {
            self.prefix_links = None;
        } else if self.prefix_links.is_none() {
            let mut proofs = Vec::new();
            if proofs.try_reserve_exact(PREFIX_LINK_ENTRIES).is_ok()
                && proofs.capacity() == PREFIX_LINK_ENTRIES
            {
                proofs.resize_with(PREFIX_LINK_ENTRIES, || None);
                self.prefix_links = proofs.into_boxed_slice().try_into().ok();
            }
        }
    }

    fn reserve_wide_memo(&mut self, primary: usize, extra: usize) {
        // Use only the slack released by a populated frozen index.
        // The ordinary prefix and capacity proofs keep priority.
        let fits = phase_scratch(
            self.nodes.capacity(),
            self.ordinals.capacity(),
            primary,
            extra,
        )
        .and_then(|bytes| {
            bytes
                .checked_add(size_of::<DefinitionFits>())?
                .checked_add(size_of::<PrefixLinkMemo>())?
                .checked_add(size_of::<Option<PrefixLinkProof>>())?
                .checked_add(size_of::<Option<PrefixLinkCapture>>())?
                .checked_add(size_of::<WideMemo>())?
                .checked_add(size_of::<Vec<Option<RepeatedFields>>>())?
                .checked_add(size_of::<Option<RepeatedFields>>())
        })
        .is_some_and(|bytes| bytes <= MAX_SCRATCH);
        if !fits {
            return;
        }
        let mut memo = Vec::new();
        if memo.try_reserve_exact(WIDE_BUCKETS).is_ok() && memo.capacity() == WIDE_BUCKETS {
            memo.resize_with(WIDE_BUCKETS, || None);
            self.wide_memo = memo.into_boxed_slice().try_into().ok();
        }
    }

    fn start_link_capture(&self, count: usize) -> Option<PrefixLinkCapture> {
        self.prefix_links.as_ref()?;
        PrefixLinkCapture::new(count)
    }

    fn remember_prefix_links(
        &mut self,
        key: &PublishedValueIdentity,
        lane: LinkLane,
        tag: u16,
        capture: Option<PrefixLinkCapture>,
    ) {
        if let Some(links) = capture.filter(|links| links.saved() != 0)
            && let Some(kind) = PrefixLinkProof::kind(lane, tag)
            && let Some(memo) = &mut self.prefix_links
        {
            // Only populated links name the committed prefix. The unknown
            // mask owns no trial identity, alias ordinal or writer state.
            memo[PrefixLinkProof::bucket(key)] = Some(PrefixLinkProof {
                key: key.clone(),
                links,
                kind,
            });
        }
    }

    fn prefix_link_proof(
        &self,
        key: &PublishedValueIdentity,
        lane: LinkLane,
        tag: u16,
        start: usize,
    ) -> Option<&PrefixLinkCapture> {
        let proof = self.prefix_links.as_ref()?[PrefixLinkProof::bucket(key)].as_ref()?;
        if proof.key != *key || usize::from(proof.links.required_prefix) > start {
            return None;
        }
        let kind = PrefixLinkProof::kind(lane, tag)?;
        if proof.kind == kind {
            return Some(&proof.links);
        }
        // Resolved depset links check the same child shape in either lane.
        // Their committed ordinals and direct/transitive order belong to this
        // exact descriptor. Provider slots and CrateGroup membership keep
        // their own admission checks.
        (self.terminal_shape_work
            && tag == DEPSET_LINKS
            && proof.kind & PrefixLinkProof::TAG_MASK == DEPSET_LINKS as u8
            && matches!(key.value().node(), PublishedNode::Depset(_)))
        .then_some(&proof.links)
    }

    fn committed_links(
        &self,
        key: &PublishedValueIdentity,
        lane: LinkLane,
        tag: u16,
        start: usize,
    ) -> Option<&[u16]> {
        self.prefix_link_proof(key, lane, tag, start)?.complete()
    }

    fn use_prefix_link_proof(
        &mut self,
        key: &PublishedValueIdentity,
        lane: LinkLane,
        tag: u16,
        start: usize,
    ) -> Result<Option<PrefixLinkCapture>, &'static str> {
        let Some(links) = self.prefix_link_proof(key, lane, tag, start).copied() else {
            return Ok(None);
        };
        take_work(&self.work, 1)?;
        self.prefix_link_reuse[0] += 1;
        self.prefix_link_reuse[1] += links.saved();
        Ok(Some(links))
    }

    fn terminal_definition_frontier(&self) -> bool {
        self.late.is_some() && self.definition_limit == self.ordinals.capacity()
    }

    fn add(&mut self, node: Node) -> Result<u32, &'static str> {
        self.add_with_fit(node, None, false)
    }

    fn add_with_fit(
        &mut self,
        node: Node,
        root_prefix: Option<usize>,
        terminal_child: bool,
    ) -> Result<u32, &'static str> {
        // The existing definition encounter pays for hashing and at most
        // one fixed memo slot check before proceeding to the exact index.
        take_work(&self.work, 1)?;
        let key = Hashed::new(node);
        if root_prefix.is_some() || terminal_child {
            let same_prefix = if self.terminal_definition_frontier() {
                None
            } else {
                root_prefix
            };
            if let Some(slots) = &mut self.definition_fits {
                let slot = &mut slots[DefinitionFit::slot(key.as_ref())];
                if slot.proof.as_ref().is_some_and(|proof| {
                    proof.rejects(key.as_ref(), self.definition_limit, same_prefix)
                }) {
                    slot.hits[usize::from(terminal_child)] += 1;
                    return Err(PROVED_NO_FIT);
                }
            }
        }
        if let Some(index) = self.nodes.get_index_of_hashed(key.as_ref()) {
            return Ok(index as u32);
        }
        let index = self.definition_count();
        if let Some(late) = &mut self.late {
            let entry = match late.entry(key, &self.work)? {
                Probe::Found(index) => return Ok((self.nodes.len() + index) as u32),
                Probe::Vacant(entry) => entry,
            };
            let entry = if let Some(final_late) = &mut self.final_late
                && index >= LEGACY_LATE_DEFINITIONS
            {
                match final_late.entry(entry.into_key(), &self.work)? {
                    Probe::Found(index) => return Ok((LEGACY_LATE_DEFINITIONS + index) as u32),
                    Probe::Vacant(entry) => entry,
                }
            } else {
                entry
            };
            if index == self.definition_limit {
                return Err(DEFINITION_LIMIT);
            }
            entry
                .insert(|| Ok::<_, &'static str>(()))?
                .ok_or(DEFINITION_LIMIT)?;
        } else {
            if index == self.definition_limit {
                return Err(DEFINITION_LIMIT);
            }
            self.nodes
                .prepare_reserved_append(|quote| take_work(&self.work, quote))
                .map_err(|error| match error {
                    BoundedMapError::Operation(reason) => reason,
                    _ => DEFINITION_LIMIT,
                })?;
            self.shared_definition_cells = None;
            self.nodes.insert_hashed_unique_unchecked(key, ());
        }
        self.ordinals.push(Definition::default());
        Ok(index as u32)
    }

    pub(super) fn write_selected(
        &mut self,
        originals: &mut Originals,
        writer: &mut GraphReceiptWriter,
        configurations: &mut ReceiptConfigurations,
        budget: &mut (usize, usize),
        coordinate: (u32, usize),
        root: &PublishedValueRef,
    ) -> Admission<()> {
        self.write_selected_with_aliases(
            originals,
            writer,
            configurations,
            budget,
            coordinate,
            root,
            false,
            false,
            None,
        )
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn retained_cc_shape_ready(&self) -> bool {
        self.late.is_some() && self.writer_refusal.is_none()
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn write_retained_cc(
        &mut self,
        originals: &mut Originals,
        writer: &mut GraphReceiptWriter,
        configurations: &mut ReceiptConfigurations,
        budget: &mut (usize, usize),
        coordinate: (u32, usize),
        root: &PublishedValueRef,
    ) -> Admission<()> {
        if !self.terminal_shape_work || provider_tag(root) != Some(32) {
            return Err(INVALID);
        }
        self.write_selected_with_aliases(
            originals,
            writer,
            configurations,
            budget,
            coordinate,
            root,
            true,
            false,
            None,
        )
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn charge_retained_suffix(&self, work: usize) -> bool {
        self.terminal_shape_work && take_work(&self.work, work).is_ok()
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) const RETAINED_BODY_INITIAL_WORK: usize = MAX_WORK;

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn retained_suffix_work(&self) -> usize {
        assert!(self.terminal_shape_work);
        self.work.get()
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn begin_retained_body_work(&self, offer: usize) -> usize {
        let remaining = self.retained_suffix_work();
        assert!(offer <= remaining);
        self.work.set(offer);
        remaining
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn finish_retained_body_work(&self, before: usize, offer: usize) -> usize {
        let spent = offer - self.retained_suffix_work();
        self.work.set(before - spent);
        spent
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn write_retained_suffix(
        &mut self,
        originals: &mut Originals,
        writer: &mut GraphReceiptWriter,
        configurations: &mut ReceiptConfigurations,
        budget: &mut (usize, usize),
        coordinate: (u32, usize),
        root: &PublishedValueRef,
        prefix: Option<&super::RetainedSuffixPrefix<'_>>,
    ) -> Admission<()> {
        if !self.terminal_shape_work
            || originals.build_info.synthetic_ordinal_storage_is_live()
            || !matches!(root.node(), PublishedNode::Provider(provider)
                if matches!(selected_tag(provider.identity.as_ref()),
                    Some(12 | 13 | DEP_INFO_FRAME | DIRECT_CRATE_FRAME)))
        {
            return Ok(Err(UNADMITTED));
        }
        self.write_selected_with_aliases(
            originals, writer, configurations, budget, coordinate, root, true, true, prefix,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn write_selected_with_aliases(
        &mut self,
        originals: &mut Originals,
        writer: &mut GraphReceiptWriter,
        configurations: &mut ReceiptConfigurations,
        budget: &mut (usize, usize),
        (node, slot): (u32, usize),
        root: &PublishedValueRef,
        committed_aliases_only: bool,
        retained_suffix: bool,
        prefix: Option<&super::RetainedSuffixPrefix<'_>>,
    ) -> Admission<()> {
        if let Some(refusal) = self.writer_refusal {
            return Ok(Err(refusal.reason()));
        }
        let PublishedNode::Provider(provider) = root.node() else {
            return Err(INVALID);
        };
        let tag = selected_tag(provider.identity.as_ref()).ok_or(INVALID)?;
        let start = self.definition_count();
        let work_before = self.work.get();
        // Check the entire fresh shape before assigning shared ordinals.
        let suffix_checkpoint = retained_suffix.then(|| originals.ordinal_checkpoint());
        let admitted = if retained_suffix {
            self.admit_from(root, start, tag, None, Some((&mut *originals, prefix)))
        } else {
            let early_dep_info = (tag == DEP_INFO_FRAME
                && self.terminal_shape_work
                && self.dep_info_root_cutoff != DepInfoRootCutoff::Disabled
                && !committed_aliases_only
                && root.original_slot().is_some()
                && originals.closed_depset_prefix_full())
            .then_some(&*originals);
            self.admit_from(root, start, tag, early_dep_info, None)
        };
        let result = match admitted {
            Ok(Ok(frame)) => {
                let checkpoint = originals.ordinal_checkpoint();
                let result = self.resolve_and_write(
                    originals,
                    writer,
                    configurations,
                    budget,
                    (node, slot),
                    frame,
                    tag,
                    committed_aliases_only,
                    retained_suffix,
                );
                if !committed_aliases_only && !matches!(&result, Ok(Ok(()))) {
                    originals.discard_ordinals_after(checkpoint);
                }
                result
            }
            Ok(Err(PROVED_NO_FIT)) => Ok(Err(DEFINITION_LIMIT)),
            Ok(Err(reason)) => {
                if reason == DEFINITION_LIMIT
                    && self.definition_count() == self.definition_limit
                    && let Some(slots) = &mut self.definition_fits
                {
                    // The failed append proved one more distinct mandatory
                    // key than the committed prefix and full trial can hold.
                    let root = Hashed::new(Node::Sealed(root.identity()));
                    let slot = DefinitionFit::slot(root.as_ref());
                    slots[slot].proof = Some(DefinitionFit {
                        root,
                        frontier: self.definition_limit as u16,
                        prefix: start as u16,
                    });
                }
                Ok(Err(reason))
            }
            Err(cause) => Err(cause),
        };
        let committed = matches!(&result, Ok(Ok(())));
        if !committed {
            if let Some(checkpoint) = suffix_checkpoint {
                // Discovery may already have appended exact raw aliases.
                // Remove them before dropping the provisional definitions.
                originals.discard_ordinals_after(checkpoint);
            }
            if let Some(late) = &mut self.late {
                if let Some(final_late) = &mut self.final_late {
                    final_late.truncate(start.saturating_sub(LEGACY_LATE_DEFINITIONS));
                }
                late.truncate(start.min(LEGACY_LATE_DEFINITIONS) - self.nodes.len());
            } else {
                if self.nodes.len() > start {
                    self.shared_definition_cells = None;
                }
                while self.nodes.len() > start {
                    let _ = self.nodes.pop();
                }
            }
            self.ordinals.truncate(start);
        }
        // Probes within a frame are included here and in the index census.
        // Other joint debits, such as committed-crate lookups, stay residual.
        let spent = (work_before - self.work.get()) as u32;
        self.frame_work[usize::from(!committed)] += spent;
        if !committed && spent != 0 {
            let family = match tag {
                12 => 0,
                13 => 1,
                DEP_INFO_FRAME => 2,
                CRATE_GROUP_FRAME => 3,
                DIRECT_CRATE_FRAME => 4,
                _ => unreachable!("selected joint provider frame"),
            };
            let reason = match &result {
                Ok(Err(reason)) => failed_frame_reason(
                    reason,
                    self.writer_refusal
                        .is_some_and(|refusal| refusal.reason() == *reason),
                ),
                _ => 5,
            };
            let [count, total, max] = &mut self.failed_frames[family][reason];
            *count += 1;
            *total += spent;
            *max = (*max).max(spent);
        }
        result
    }

    fn metered_baseline_definition(
        &self,
        key: Hashed<&Node>,
        work: &Cell<usize>,
    ) -> Result<Option<usize>, &'static str> {
        self.nodes
            .find_hashed_bounded(
                key.hash(),
                |candidate| Ok(candidate == *key.key()),
                &mut |visits, _| take_work(work, visits),
            )
            .map_err(|_| WALK_WORK)
    }

    fn committed_provider_index(
        &self,
        root: &PublishedValueRef,
        work: &Cell<usize>,
    ) -> Result<Option<usize>, &'static str> {
        take_work(work, 1)?;
        let key = Hashed::new(Node::Sealed(root.identity()));
        let baseline = self.metered_baseline_definition(key.as_ref(), work)?;
        if baseline.is_some() {
            return Ok(baseline);
        }
        let Some(late) = &self.late else {
            return Ok(None);
        };
        take_work(work, 1)?;
        if let Some(index) = late.find(key.as_ref(), work)? {
            return Ok(Some(self.nodes.len() + index));
        }
        if let Some(final_late) = self.final_late.as_ref().filter(|tail| tail.len() != 0) {
            take_work(work, 1)?;
            return Ok(final_late.find(key.as_ref(), work)?.map(|index| LEGACY_LATE_DEFINITIONS + index));
        }
        Ok(None)
    }

    pub(super) fn write_committed_provider_reference(
        &self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        (node, slot): (u32, usize),
        root: &PublishedValueRef,
    ) -> Result<bool, GraphReceiptError> {
        // The established family row with no fresh definitions.
        const FRAME_VISITS: usize = 9;
        const FRAME_BYTES: usize = 51;
        let PublishedNode::Provider(provider) = root.node() else {
            return Ok(false);
        };
        let Some(tag @ (12 | DEP_INFO_FRAME | DIRECT_CRATE_FRAME)) =
            selected_tag(provider.identity.as_ref())
        else {
            return Ok(false);
        };
        let (visits, bytes) = writer.finished_usage()?;
        if self.writer_refusal.is_some()
            || budget.0 <= FRAME_VISITS
            || budget.1 < FRAME_BYTES
            || writer.visit_usage().1 - visits < FRAME_VISITS
            || writer.encoded_byte_usage().1 - bytes < FRAME_BYTES
            || writer.row_usage().0 == writer.row_usage().1
        {
            return Ok(false);
        }
        let available = budget.0 - FRAME_VISITS;
        let work = Cell::new(available);
        let found = self.committed_provider_index(root, &work);
        budget.0 -= available - work.get();
        let Ok(Some(index)) = found else { return Ok(false) };
        if self.ordinals.get(index).and_then(|row| row.alias()).is_none() {
            return Ok(false);
        }
        // The index contains complete definitions outside a live trial. The
        // exact immutable descriptor already owns its frozen alias and body.
        let slot = u32::try_from(slot).map_err(|_| INVALID)?;
        if writer.try_record_within(tag, *budget, |row| {
            write_slot_fields(row, node, slot, |value| {
                write_provider_frame(value, index as u32, 0, |_| Ok(()))
            })
        })?.is_err() {
            return Ok(false);
        }
        let (after_visits, after_bytes) = writer.finished_usage()?;
        debug_assert_eq!(after_visits - visits, FRAME_VISITS);
        debug_assert_eq!(after_bytes - bytes, FRAME_BYTES);
        budget.0 -= after_visits - visits;
        budget.1 -= after_bytes - bytes;
        Ok(true)
    }

    pub(super) fn write_committed_crate(
        &mut self,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        (node, slot): (u32, usize),
        root: &PublishedValueRef,
    ) -> Admission<()> {
        if let Some(refusal) = self.writer_refusal {
            return Ok(Err(refusal.reason()));
        }
        // A failed joint frame rolls back all of its fresh definitions.
        // Reuse only the exact committed descriptor in this same writer.
        let index = match self.definition_index(Node::Sealed(root.identity())) {
            Ok(Some(index)) if provider_tag(root) == Some(RUST_CRATE) => index,
            Ok(_) => return Ok(Err("crate_info_original_projection_partial")),
            Err(reason) => return Ok(Err(reason)),
        };
        let before = writer.finished_usage()?;
        let slot = u32::try_from(slot).map_err(|_| INVALID)?;
        let reference = [node, slot, index as u32].map(u32::to_be_bytes);
        let row = writer.try_record_within(COMMITTED_CRATE_FRAME, *budget, |row| {
            row.field(1, |value| value.bytes(reference.as_flattened()))
        })?;
        self.finish_trial_row(writer, budget, before, row)
    }

    fn inherited_definition_setup_work(&self) -> Option<usize> {
        if self.nodes.is_empty() {
            return None;
        }
        definition_temporary_scratch(self.ordinals.capacity())
            .filter(|&bytes| bytes >= INHERITED_INDEX_SCRATCH)?;
        InheritedDefinitions::setup_work(self.nodes.len())
    }

    pub(super) fn prepare_shared_definition_index(&mut self, available: &mut usize) {
        if self.shared_definition_cells.is_some()
            || self.nodes.is_empty()
            || !definition_temporary_scratch(self.ordinals.capacity())
                .is_some_and(|bytes| bytes >= SHARED_DEFINITION_SCRATCH)
        {
            return;
        }
        let Some(work) = InheritedDefinitions::shared_setup_work(self.nodes.len()) else {
            return;
        };
        self.shared_definition_cells = InheritedDefinitions::try_cells(&self.nodes, available, work);
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    pub(super) fn retire_shared_definition_index(&mut self) {
        drop(self.shared_definition_cells.take());
    }

    fn admits_paired_definition_batch(&self) -> bool {
        definition_temporary_scratch(self.ordinals.capacity())
            .is_some_and(|bytes| bytes >= PAIRED_DEFINITION_SCRATCH)
    }

    pub(super) fn paired_completion_reserve(&self, fields: usize) -> (usize, usize) {
        let fields = fields.min(PAIRED_DEFINITION_FIELDS);
        let wire = PreparedCompleteCrate::minimum_wire(fields);
        let batch = if self.admits_paired_definition_batch() {
            // The field discovery pass and one full borrowed hash scan are
            // local to this frame. Candidate comparisons remain fallible.
            fields + self.nodes
                .ordered_hash_batch_scan_work::<PAIRED_DEFINITION_FIELDS>()
                .expect("CrateInfo schema fits the ordered hash batch")
        } else {
            0
        };
        // Preserve the ticket, shape entry, two shape passes, and at most
        // one optional collection digest in the existing writer allowance.
        (wire.0 + 2 * fields + 2 + batch, wire.1 + 32)
    }

    pub(super) fn with_inherited_definitions<T>(
        &mut self,
        residual: &mut (usize, usize),
        pass: InheritedDefinitionPass,
        run: impl FnOnce(&Self, Option<&InheritedDefinitions<'_>>, &mut (usize, usize)) -> T,
    ) -> T {
        debug_assert!(!self.terminal_shape_work);
        self.terminal_shape_work = true;
        let result = {
            // GroupSets and FileDag are retired. The read-only index and the
            // inherited field frame can share their existing temporary bound.
            let indexed = if let Some(cells) = self.shared_definition_cells.as_deref() {
                Some(InheritedDefinitions {
                    definitions: &self.nodes,
                    cells: std::borrow::Cow::Borrowed(cells),
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    probes: Cell::new(0),
                })
            } else {
                matches!(pass, InheritedDefinitionPass::BeforeSource)
                    .then(|| self.inherited_definition_setup_work())
                    .flatten()
                    .filter(|&work| residual.0 > work)
                    .and_then(|_| InheritedDefinitions::try_new(&self.nodes, &mut residual.0))
            };
            run(self, indexed.as_ref(), residual)
        };
        self.terminal_shape_work = false;
        result
    }

    pub(super) fn prepare_complete_crate<'a>(
        &self,
        indexed: Option<&InheritedDefinitions<'_>>,
        originals: &InheritedFrozenAliases<'_>,
        residual: &mut (usize, usize),
        pair: super::CompilePairRow<'a>,
        selected: &SelectedCrateLinks<'_>,
        required_digest: &[u8; 32],
        env: Option<&mut TerminalEnvOrdinals>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] probe: &mut PairedCrateProbe,
    ) -> OverlayAdmission<PreparedCompleteCrate<'a>> {
        let [node, slot, _, _] = pair.coordinate;
        if selected.coordinate != (node, slot as usize)
            || !std::ptr::eq(selected.provider, pair.provider)
        {
            return Ok(Err(CrateOverlayRefusal::Evidence));
        }
        let mut body = None;
        let work = residual.0;
        let previous = self.work.replace(work);
        let result = self.try_crate_overlay(
            OverlayOriginals::ReadOnly(originals),
            CrateOverlayOutput::PreparePair {
                coordinate: pair.coordinate,
                output: &mut body,
                allow_streamed_env: env.is_some()
                    && definition_temporary_scratch(self.ordinals.capacity())
                        .is_some_and(|bytes| bytes >= STREAMED_ENV_SCRATCH),
                allow_streamed_file_list: env.is_some()
                    && definition_temporary_scratch(self.ordinals.capacity())
                        .is_some_and(|bytes| bytes >= STREAMED_FILE_LIST_SCRATCH.max(STREAMED_ENV_SCRATCH)),
                env: env.filter(|_| definition_temporary_scratch(self.ordinals.capacity())
                    .is_some_and(|bytes| bytes >= PAIRED_ENV_SCRATCH)),
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                probe,
            },
            residual,
            (node, slot as usize),
            pair.provider,
            required_digest,
            Some(selected),
            selected.links.cfgs().then_some(true),
            indexed,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            None,
            #[cfg(all(
                test,
                feature = "installed-cquery-diagnostic",
                feature = "native-probe-observer"
            ))]
            None,
        );
        residual.0 -= work - self.work.replace(previous);
        match result? {
            Ok(()) => Ok(Ok(PreparedCompleteCrate {
                pair, required_digest: *required_digest, body: body.ok_or(INVALID)?,
            })),
            Err(refusal) => Ok(Err(refusal)),
        }
    }

    pub(super) fn write_inherited_crate_from_residual(
        &self,
        indexed: Option<&InheritedDefinitions<'_>>,
        originals: &InheritedFrozenAliases<'_>,
        writer: &mut GraphReceiptWriter,
        residual: &mut (usize, usize),
        source_reserve: (usize, usize),
        required_body_digest: &[u8; 32],
        selected: &SelectedCrateLinks<'_>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] census: Option<
            &mut CrateOverlayCensus,
        >,
        #[cfg(all(
            test,
            feature = "installed-cquery-diagnostic",
            feature = "native-probe-observer"
        ))]
        mut continuation: Option<&mut ConfirmedCompileData<'_>>,
    ) -> OverlayAdmission {
        // This lane uses only the inherited shape. Leave the definition and
        // original frontiers unchanged, including when their tails are closed.
        let count = selected.provider.fields().len();
        if self.writer_refusal.is_some()
            || !selected.links.has_evidence()
            || count > RUST_CRATE_FIELDS.len()
        {
            return Ok(Err(CrateOverlayRefusal::Evidence));
        }
        let (used_visits, used_bytes) = writer.finished_usage()?;
        // Exact inherited-overlay framing and one packed five-byte value per
        // field. Allow the list's member-alias digest only beyond Source's reserve.
        let bytes = 96 + 14 * count;
        let available_bytes = residual
            .1
            .min((writer.encoded_byte_usage().1 - used_bytes).saturating_sub(source_reserve.1));
        let cfgs = selected
            .links
            .cfgs()
            .then_some(bytes + 32 <= available_bytes);
        let mut wire = (10 + count, bytes + 32 * usize::from(cfgs == Some(true)));
        let Some(work) = residual.0.checked_sub(wire.0).filter(|&work| work != 0) else {
            return Ok(Err(CrateOverlayRefusal::VisitQuote));
        };
        if wire.0 + source_reserve.0 > writer.visit_usage().1 - used_visits {
            return Ok(Err(CrateOverlayRefusal::VisitQuote));
        }
        if wire.1 > available_bytes {
            return Ok(Err(CrateOverlayRefusal::ByteQuote));
        }
        let quoted = wire;
        debug_assert!(self.terminal_shape_work);
        let previous = self.work.replace(work);
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut census = census;
        let result = self.try_crate_overlay(
            OverlayOriginals::ReadOnly(originals),
            CrateOverlayOutput::Writer(writer),
            &mut wire,
            selected.coordinate,
            selected.provider,
            required_body_digest,
            Some(selected),
            cfgs,
            indexed,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            census.as_deref_mut(),
            #[cfg(all(
                test,
                feature = "installed-cquery-diagnostic",
                feature = "native-probe-observer"
            ))]
            continuation.as_deref_mut(),
        );
        #[cfg(all(
            test,
            feature = "installed-cquery-diagnostic",
            feature = "native-probe-observer"
        ))]
        let result = if let Some(probe) = continuation
            && let Some(meter) = probe.meter.take()
        {
            // Keep the old preview's work report and charge only the new
            // legacy preflight against the existing non-Source residual.
            let source_work = meter.source_preview.map_or(0, |source| source[7]);
            let remaining = self.work.replace(meter.ordinary - source_work);
            let spent = meter.offered - remaining - source_work;
            if let (Some([files, known]), Some([status, targets, compact, sealed, root, resolved, aliases, work])) =
                (meter.files, meter.source_preview)
            {
                probe.source_preview = Some([
                    [selected.coordinate.0 as usize, selected.coordinate.1, files, known],
                    [status, targets, compact, sealed],
                    [root, resolved, aliases, work],
                ]);
            }
            let entered = meter.refusal.is_none();
            let guard = meter.refusal.map_or_else(
                || match result {
                    Ok(Err(refusal)) => refusal as usize,
                    Err(_) => CrateOverlayRefusal::OtherFieldsProved as usize + 1,
                    Ok(Ok(())) => unreachable!("compile_data diagnostic wrote a provider"),
                },
                |refusal| refusal as usize,
            );
            let [field, class] = meter.next.unwrap_or([RUST_CRATE_FIELDS.len(), 10]);
            if spent != 0 {
                probe.report = Some([
                    selected.coordinate.0 as usize,
                    selected.coordinate.1,
                    usize::from(entered),
                    field,
                    class,
                    guard,
                    spent,
                ]);
            }
            let resolver = originals.resolver();
            assert_eq!(
                (resolver.ordinal_checkpoint(), resolver.remaining_work()),
                meter.original_frontier
            );
            assert_eq!(quoted, wire);
            assert_eq!(writer.finished_usage()?, (used_visits, used_bytes));
            Ok(Err(CrateOverlayRefusal::DefinitionMissing))
        } else {
            result
        };
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let result = if let Some(census) = census
            && let Some(((node, slot), start_work)) = census.cfgs_root_probe.take()
        {
            // Later diagnostic errors stay separate from the ordinary root refusal.
            let guard = match result {
                Ok(Err(guard)) => guard as usize,
                Err(_) => CrateOverlayRefusal::OtherFieldsProved as usize + 1,
                Ok(Ok(())) => unreachable!("cfgs root diagnostic cannot emit an overlay"),
            };
            census.cfgs_root_followup =
                Some([node as usize, slot, start_work - self.work.get(), guard]);
            debug_assert_eq!(quoted, wire);
            Ok(Err(CrateOverlayRefusal::AliasMissing))
        } else {
            result
        };
        residual.0 -= work - self.work.replace(previous) + quoted.0 - wire.0;
        residual.1 -= quoted.1 - wire.1;
        result
    }

    pub(super) fn write_required_crate_overlay(
        &self,
        originals: &mut Originals,
        writer: &mut GraphReceiptWriter,
        budget: &mut (usize, usize),
        (node, slot): (u32, usize),
        provider: &ProviderOccurrence,
        required_body_digest: &[u8; 32],
        selected_links: Option<&SelectedCrateLinks<'_>>,
    ) -> Admission<()> {
        self.try_crate_overlay(
            OverlayOriginals::Writable(originals),
            if selected_links.is_some() {
                CrateOverlayOutput::PackedInherited(writer)
            } else {
                CrateOverlayOutput::Writer(writer)
            },
            budget,
            (node, slot),
            provider,
            required_body_digest,
            selected_links,
            None,
            None,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            None,
            #[cfg(all(
                test,
                feature = "installed-cquery-diagnostic",
                feature = "native-probe-observer"
            ))]
            None,
        )
        .map(|outcome| outcome.map_err(|_| DEFINITION_LIMIT))
    }

    fn inherited_crate_alias(
        &self,
        resolver: &SealedOccurrenceResolver,
        frozen: Option<&InheritedFrozenAliases<'_>>,
        value: &PublishedValueRef,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] probe: Option<&mut PairedCrateProbe>,
    ) -> OverlayAdmission<u32> {
        match self.inherited_crate_alias_or_defer(
            resolver, frozen, value, DeferredInheritedAlias::None,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            probe,
        )? {
            Ok(Some(ordinal)) => Ok(Ok(ordinal)),
            Ok(None) => Err(INVALID),
            Err(refusal) => Ok(Err(refusal)),
        }
    }

    /// A successful None defers the ordinal to the indexed row transaction.
    fn inherited_crate_alias_or_defer(
        &self,
        resolver: &SealedOccurrenceResolver,
        frozen: Option<&InheritedFrozenAliases<'_>>,
        value: &PublishedValueRef,
        defer: DeferredInheritedAlias<'_>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] probe: Option<&mut PairedCrateProbe>,
    ) -> OverlayAdmission<Option<u32>> {
        use CrateOverlayRefusal::*;

        let charge = |work| {
            take_work(&self.work, work)
                .map_err(|_| PublishedValueError::Limit("inherited CrateInfo alias work"))
        };
        let result = match frozen {
            Some(frozen) => frozen.resolved_key_ordinal_and_arena_hint(value, charge),
            None => resolver.existing_resolved_ordinal_with_work(value, charge)
                .map(|ordinal| (None, ordinal, None)),
        };
        match result {
            Ok((key, ordinal, hint)) => {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let Some(probe) = probe.filter(|_| frozen.is_some()) {
                    probe.raw_alias = match (key.is_some(), ordinal.is_some()) {
                        (true, false) => 1,
                        (false, false) => 2,
                        (_, true) => 0,
                    };
                }
                if let Some(ordinal) = ordinal {
                    Ok(Ok(Some(ordinal.ordinal())))
                } else if value.original_slot().is_none() {
                    Ok(Err(SyntheticAliasUnchecked))
                } else {
                    match (defer, key, hint) {
                        (DeferredInheritedAlias::Shell(plan), Some(key), _) => {
                            if plan.defer_shell(value, key) {
                                Ok(Ok(None))
                            } else {
                                Ok(Err(AliasMissing))
                            }
                        }
                        (DeferredInheritedAlias::Scalar(slot), Some(_), _) => {
                            *slot = Some(DeferredScalarSlot::Resolved);
                            Ok(Ok(None))
                        }
                        (DeferredInheritedAlias::Scalar(slot), None, Some(hint)) => {
                            *slot = Some(DeferredScalarSlot::Omitted(hint));
                            Ok(Ok(None))
                        }
                        _ => Ok(Err(AliasMissing)),
                    }
                }
            }
            Err(PublishedValueError::Limit(_)) => Ok(Err(AliasWork)),
            Err(error) => Err(super::descriptor_error(error)),
        }
    }

    fn inherited_crate_cfgs(
        &self,
        resolver: &SealedOccurrenceResolver,
        frozen: Option<&InheritedFrozenAliases<'_>>,
        field: &AnalysisValue,
        original: &PublishedValueRef,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] mut census: Option<
            &mut CrateOverlayCensus,
        >,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] mut probe: Option<&mut PairedCrateProbe>,
    ) -> OverlayAdmission<InheritedCollectionAliases> {
        use CrateOverlayRefusal::*;

        let (AnalysisValueKind::List(values), PublishedNode::List(range)) =
            (field.kind(), original.node())
        else {
            return Ok(Err(Field));
        };
        if !field
            .original_origin()
            .is_some_and(|origin| origin.same_original(original))
        {
            return Ok(Err(Evidence));
        }
        let arena = original.arena();
        let edges = arena.edges(*range).map_err(|_| INVALID)?;
        if values.len() != edges.len() {
            return Ok(Err(Field));
        }
        let alias = match self.inherited_crate_alias(
                resolver, frozen, original,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                probe.as_deref_mut(),
            )? {
            Ok(alias) => alias,
            Err(refusal) => {
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if refusal == AliasMissing
                    && let Some(census) = census.as_deref_mut()
                {
                    census.cfgs_alias_missing[0] += 1;
                    if census.cfgs_root_slot.is_none() {
                        census.cfgs_root_slot =
                            Some(inspect_cfgs_root(resolver, original, values.len()));
                    }
                }
                return Ok(Err(refusal));
            }
        };
        let mut member_aliases = Sha256::new();
        member_aliases.update(b"slug-cquery-crate-cfgs-aliases-v1\0");
        member_aliases.update((values.len() as u64).to_be_bytes());
        for (value, edge) in values.iter().zip(edges.iter()) {
            if take_work(&self.work, 1).is_err() {
                return Ok(Err(ShapeWork));
            }
            let member = arena.resolve(edge).map_err(|_| INVALID)?;
            let (AnalysisValueKind::String(expected), PublishedNode::Leaf(leaf)) =
                (value.kind(), member.node())
            else {
                return Ok(Err(Field));
            };
            let Some(PublishedScalar::String(actual)) = leaf.scalar() else {
                return Ok(Err(Field));
            };
            if actual.len() != expected.len()
                || value
                    .original_origin()
                    .is_some_and(|prior| !prior.same_original(&member))
            {
                return Ok(Err(Field));
            }
            if take_work(&self.work, actual.len()).is_err() {
                return Ok(Err(ShapeWork));
            }
            if actual != expected {
                return Ok(Err(Field));
            }
            match self.inherited_crate_alias(
                resolver, frozen, &member,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                probe.as_deref_mut(),
            )? {
                Ok(ordinal) => member_aliases.update(ordinal.to_be_bytes()),
                Err(refusal) => {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    if refusal == AliasMissing
                        && let Some(census) = census.as_deref_mut()
                    {
                        census.cfgs_alias_missing[1] += 1;
                    }
                    return Ok(Err(refusal));
                }
            }
        }
        Ok(Ok(InheritedCollectionAliases {
            alias,
            member_aliases: member_aliases.finalize().into(),
        }))
    }

    fn borrowed_crate_env(
        &self,
        frozen: &InheritedFrozenAliases<'_>,
        provider: &PublishedValueRef,
        field: &AnalysisValue,
        original: &PublishedValueRef,
        plan: &mut TerminalEnvOrdinals,
    ) -> OverlayAdmission<Option<InheritedCollectionAliases>> {
        use CrateOverlayRefusal::*;

        let TerminalCrateOrdinals::Environment(plan) = &mut plan.0 else {
            return Err(INVALID);
        };
        let (AnalysisValueKind::Dictionary(entries), PublishedNode::Dictionary(range)) =
            (field.kind(), original.node())
        else {
            return Ok(Err(Field));
        };
        if !field.original_origin().is_some_and(|origin| origin.same_original(original)) {
            return Ok(Err(Evidence));
        }
        let edges = original.arena().edges(*range).map_err(|_| INVALID)?;
        if entries.len().checked_mul(2) != Some(edges.len()) {
            return Ok(Err(Field));
        }

        let mut work = self.work.replace(0);
        let raw = slug_analysis_v2::verified_string_dictionary_occurrences(
            provider, "rustc_env", original, &mut work,
        );
        self.work.set(work);
        let raw = match raw {
            Ok(Some(raw)) => raw,
            Ok(None) => return Ok(Ok(None)),
            Err(PublishedValueError::Limit(_)) => return Ok(Err(AliasWork)),
            Err(_) => return Ok(Err(Evidence)),
        };
        let mut work = self.work.replace(0);
        let hits = frozen.probe_committed_frozen_batch(raw.keys(), &mut work);
        self.work.set(work);
        let hits = match hits {
            Ok(hits) => hits,
            Err(PublishedValueError::Limit(_)) => return Ok(Err(AliasWork)),
            Err(error) => return Err(super::descriptor_error(error)),
        };
        let [base, suffix, tail] = frozen.resolver().committed_frozen_counts();
        plan.first = u32::try_from(base + suffix + tail).map_err(|_| INVALID)?;
        let mut ordinals = [0; ENV_KEYS];
        for ((ordinal, &key), prior) in ordinals.iter_mut().zip(raw.keys()).zip(hits) {
            *ordinal = match prior {
                Some(id) => id.ordinal(),
                None => match plan.proposed(key, &self.work) {
                    Ok(id) => id,
                    Err(refusal) => return Ok(Err(refusal)),
                },
            };
        }
        let mut member_aliases = Sha256::new();
        member_aliases.update(b"slug-cquery-crate-rustc-env-aliases-v1\0");
        member_aliases.update((entries.len() as u64).to_be_bytes());
        let mut ordered = edges.iter().zip(&ordinals[1..raw.keys().len()]);
        for (key, value) in entries {
            for retained in [key, value] {
                let (edge, &alias) = ordered.next().ok_or(INVALID)?;
                if take_work(&self.work, 1).is_err() {
                    return Ok(Err(ShapeWork));
                }
                let child = original.arena().resolve(edge).map_err(|_| INVALID)?;
                let (AnalysisValueKind::String(expected), PublishedNode::Leaf(leaf)) =
                    (retained.kind(), child.node())
                else {
                    return Ok(Err(Field));
                };
                let Some(PublishedScalar::String(actual)) = leaf.scalar() else {
                    return Ok(Err(Field));
                };
                if expected.len() != actual.len()
                    || retained.original_origin().is_some_and(|prior| !prior.same_original(&child))
                {
                    return Ok(Err(Field));
                }
                if take_work(&self.work, actual.len()).is_err() {
                    return Ok(Err(ShapeWork));
                }
                if actual != expected {
                    return Ok(Err(Field));
                }
                member_aliases.update(alias.to_be_bytes());
            }
        }
        Ok(Ok(Some(InheritedCollectionAliases {
            alias: ordinals[0], member_aliases: member_aliases.finalize().into(),
        })))
    }

    fn inherited_crate_env(
        &self,
        resolver: &SealedOccurrenceResolver,
        frozen: Option<&InheritedFrozenAliases<'_>>,
        field: &AnalysisValue,
        original: &PublishedValueRef,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        mut probe: Option<&mut PairedCrateProbe>,
    ) -> OverlayAdmission<InheritedCollectionAliases> {
        use CrateOverlayRefusal::*;

        let (AnalysisValueKind::Dictionary(entries), PublishedNode::Dictionary(range)) =
            (field.kind(), original.node())
        else {
            return Ok(Err(Field));
        };
        if !field.original_origin().is_some_and(|origin| origin.same_original(original)) {
            return Ok(Err(Evidence));
        }
        let arena = original.arena();
        let edges = arena.edges(*range).map_err(|_| INVALID)?;
        if entries.len().checked_mul(2) != Some(edges.len()) {
            return Ok(Err(Field));
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let Some(probe) = probe.as_deref_mut() {
            probe.env_slot = Some(0);
        }
        let alias = match self.inherited_crate_alias(
            resolver, frozen, original,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            probe.as_deref_mut(),
        )? {
            Ok(alias) => alias,
            Err(refusal) => return Ok(Err(refusal)),
        };
        let mut member_aliases = Sha256::new();
        member_aliases.update(b"slug-cquery-crate-rustc-env-aliases-v1\0");
        member_aliases.update((entries.len() as u64).to_be_bytes());
        let mut ordered = edges.iter();
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut alias_slot = 0u16;
        for (key, value) in entries {
            for retained in [key, value] {
                if take_work(&self.work, 1).is_err() {
                    return Ok(Err(ShapeWork));
                }
                let member = arena.resolve(ordered.next().ok_or(INVALID)?).map_err(|_| INVALID)?;
                let (AnalysisValueKind::String(retained_text), PublishedNode::Leaf(leaf)) =
                    (retained.kind(), member.node())
                else {
                    return Ok(Err(Field));
                };
                let Some(PublishedScalar::String(actual)) = leaf.scalar() else {
                    return Ok(Err(Field));
                };
                if actual.len() != retained_text.len()
                    || retained.original_origin().is_some_and(|prior| !prior.same_original(&member))
                {
                    return Ok(Err(Field));
                }
                if take_work(&self.work, actual.len()).is_err() {
                    return Ok(Err(ShapeWork));
                }
                if actual != retained_text {
                    return Ok(Err(Field));
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                {
                    alias_slot = alias_slot.saturating_add(1);
                    if let Some(probe) = probe.as_deref_mut() {
                        probe.env_slot = Some(alias_slot);
                    }
                }
                match self.inherited_crate_alias(
                    resolver, frozen, &member,
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    probe.as_deref_mut(),
                )? {
                    Ok(alias) => member_aliases.update(alias.to_be_bytes()),
                    Err(refusal) => return Ok(Err(refusal)),
                }
            }
        }
        Ok(Ok(InheritedCollectionAliases {
            alias,
            member_aliases: member_aliases.finalize().into(),
        }))
    }

    fn try_crate_overlay(
        &self,
        mut originals: OverlayOriginals<'_>,
        #[allow(unused_mut)] mut output: CrateOverlayOutput<'_>,
        budget: &mut (usize, usize),
        (node, slot): (u32, usize),
        provider: &ProviderOccurrence,
        required_body_digest: &[u8; 32],
        selected_links: Option<&SelectedCrateLinks<'_>>,
        cfgs_quote: Option<bool>,
        indexed: Option<&InheritedDefinitions<'_>>,
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))] mut census: Option<
            &mut CrateOverlayCensus,
        >,
        #[cfg(all(
            test,
            feature = "installed-cquery-diagnostic",
            feature = "native-probe-observer"
        ))]
        mut continuation: Option<&mut ConfirmedCompileData<'_>>,
    ) -> OverlayAdmission {
        use CrateOverlayRefusal::*;

        if !self.terminal_shape_work
            || self.writer_refusal.is_some()
            || budget.0 == 0
            || budget.1 == 0
        {
            return Ok(Err(Evidence));
        }
        let Some(root) = provider.original_origin() else {
            return Ok(Err(Evidence));
        };
        let fields = provider.fields();
        if take_work(&self.work, 1 + fields.len()).is_err() {
            return Ok(Err(ShapeWork));
        }
        let Some(Form::Edges(RUST_CRATE, range, Some(populated))) = form(root)? else {
            return Ok(Err(Schema));
        };
        let arena = root.arena();
        let edges = arena.edges(range).map_err(|_| INVALID)?;
        if edges.len() != fields.len() || edges.len() > RUST_CRATE_FIELDS.len() {
            return Err(INVALID);
        }
        // Decide the complete shape before spending original replay work or
        // emitting any bytes. The existing schema bounds this stack array.
        let links = selected_links
            .map(|links| links.for_row((node, slot), provider))
            .unwrap_or_default();
        if selected_links.is_some() && !links.has_evidence() {
            return Ok(Err(Evidence));
        }
        let paired = match &output {
            CrateOverlayOutput::PreparePair { coordinate, .. } => {
                let [pair_node, pair_slot, file, target] = *coordinate;
                if (pair_node, pair_slot as usize) != (node, slot)
                    || file == target
                    || file as usize >= fields.len()
                    || target as usize >= fields.len()
                {
                    return Ok(Err(Evidence));
                }
                Some([file as usize, target as usize])
            }
            _ => None,
        };
        let baseline = if let Some(paired) = paired
            && indexed.is_none()
            && self.admits_paired_definition_batch()
        {
            match self.paired_baseline_definitions(provider, root, &edges, links, paired)? {
                Ok(baseline) => Some(baseline),
                Err(refusal) => return Ok(Err(refusal)),
            }
        } else {
            None
        };
        let (resolver, frozen) = originals.committed();
        let mut references = [[REQUIRED_LEAF; 5]; RUST_CRATE_FIELDS.len()];
        let mut inherited = links.shell();
        let mut cfgs = None;
        let mut rustc_env = None;
        let mut deferred_collections = DeferredCrateCollections::default();
        let mut deferred_scalar_head = 0;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut field_bits = populated;
        for (position, (((name, field), edge), reference)) in
            fields.iter().zip(edges.iter()).zip(&mut references).enumerate()
        {
            #[cfg(all(
                test,
                feature = "installed-cquery-diagnostic",
                feature = "native-probe-observer"
            ))]
            if let Some(meter) = continuation
                .as_deref_mut()
                .and_then(ConfirmedCompileData::continued)
            {
                meter.next = None;
            }
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let field_index = {
                let index = field_bits.trailing_zeros() as u8;
                field_bits &= field_bits.wrapping_sub(1);
                if let CrateOverlayOutput::PreparePair { probe, .. } = &mut output {
                    probe.field = Some([index, 10]);
                    probe.raw_alias = 0;
                }
                index
            };
            if take_work(&self.work, 1).is_err() {
                return Ok(Err(ShapeWork));
            }
            if let Some([file, target]) = paired && (position == file || position == target) {
                let (expected, tag) = if position == file {
                    ("compile_data", PAIRED_FILE)
                } else {
                    ("compile_data_targets", PAIRED_TARGET)
                };
                let child = arena.resolve(edge).map_err(|_| INVALID)?;
                if name.as_str() != expected
                    || !field.original_origin().is_some_and(|prior| prior.same_original(&child))
                {
                    return Ok(Err(Evidence));
                }
                *reference = crate_field_reference(tag, position as u32);
                inherited = true;
                continue;
            }
            if let Some(prior) = links.field(name) {
                let tag = match prior {
                    CratePriorField::RequiredOriginal => REQUIRED_ORIGINAL,
                    CratePriorField::SelectedSource => SELECTED_SOURCE,
                };
                *reference = crate_field_reference(tag, position as u32);
                inherited = true;
                continue;
            }
            let child = arena.resolve(edge).map_err(|_| INVALID)?;
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if let CrateOverlayOutput::PreparePair { probe, .. } = &mut output {
                probe.field = Some([field_index, crate_node_class(child.node())]);
            }
            #[cfg(all(
                test,
                feature = "installed-cquery-diagnostic",
                feature = "native-probe-observer"
            ))]
            if let Some(meter) = continuation
                .as_deref_mut()
                .and_then(ConfirmedCompileData::continued)
            {
                if take_work(&self.work, 7).is_err() {
                    return Ok(Err(ShapeWork));
                }
                meter.next = Some(crate_field_location(name, child.node()));
            }
            if let Some(body) = required_crate_leaf(name, field) {
                if !required_plain_leaf_matches(&body, &child)? {
                    return Ok(Err(Field));
                }
            } else {
                if populated_dictionary(&child)?
                    && (name != "rustc_env" || !self.admits_extended_rust_shapes())
                {
                    return Ok(Err(Field));
                }
                let key = Node::Sealed(child.identity());
                let committed = if let Some(baseline) = baseline.as_ref() {
                    if let Some(index) = baseline[position] {
                        Ok(Some(index))
                    } else {
                        self.late_definition_index(Hashed::new(key).as_ref())
                            .map_err(|_| LateDefinitionWork)
                    }
                } else if selected_links.is_some() {
                    self.inherited_definition_index(key, indexed)
                } else {
                    self.definition_index(key).map_err(|_| LateDefinitionWork)
                };
                let index = match committed {
                    Ok(Some(index)) => index,
                    Ok(None) if cfgs_quote.is_some() && links.cfgs() && name == "cfgs" => {
                        if cfgs_quote == Some(false) {
                            return Ok(Err(ByteQuote));
                        }
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        let root_misses =
                            census.as_ref().map_or(0, |row| row.cfgs_alias_missing[0]);
                        match self.inherited_crate_cfgs(
                            resolver,
                            frozen,
                            field,
                            &child,
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            census.as_deref_mut(),
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            match &mut output {
                                CrateOverlayOutput::PreparePair { probe, .. } => Some(&mut **probe),
                                _ => None,
                            },
                        )? {
                            Ok(proof) => {
                                *reference = crate_field_reference(INHERITED_CFGS, proof.alias);
                                cfgs = Some(proof);
                            }
                            Err(refusal) => {
                                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                                if refusal == AliasMissing
                                    && let Some(row) = census.as_deref_mut()
                                    && row.cfgs_alias_missing[0] != root_misses
                                    && row.cfgs_root_followup.is_none()
                                {
                                    row.cfgs_root_probe = Some(((node, slot), self.work.get()));
                                    *reference = [INHERITED_CFGS; 5];
                                    inherited = true;
                                    continue;
                                }
                                return Ok(Err(refusal));
                            }
                        }
                        inherited = true;
                        continue;
                    }
                    Ok(None) if name == "rustc_env" && paired.is_some() => {
                        let known = self.inherited_crate_env(
                            resolver, frozen, field, &child,
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            match &mut output {
                                CrateOverlayOutput::PreparePair { probe, .. } => Some(&mut **probe),
                                _ => None,
                            },
                        )?;
                        let proof = match known {
                            Ok(proof) => proof,
                            Err(AliasMissing) => {
                                if matches!(&output, CrateOverlayOutput::PreparePair {
                                    allow_streamed_env: true, ..
                                }) && matches!(field.kind(), AnalysisValueKind::Dictionary(entries)
                                    if entries.len() > (ENV_KEYS - 1) / 2)
                                {
                                    deferred_collections.insert(DeferredCrateRole::Environment);
                                    inherited = true;
                                    continue;
                                }
                                let (CrateOverlayOutput::PreparePair { env: Some(env), .. }, Some(frozen)) =
                                    (&mut output, frozen)
                                else {
                                    return Ok(Err(AliasMissing));
                                };
                                match self.borrowed_crate_env(frozen, root, field, &child, env)? {
                                    Ok(Some(proof)) => proof,
                                    Ok(None) => return Ok(Err(AliasMissing)),
                                    Err(refusal) => return Ok(Err(refusal)),
                                }
                            }
                            Err(refusal) => return Ok(Err(refusal)),
                        };
                        *reference = crate_field_reference(INHERITED_RUSTC_ENV, proof.alias);
                        rustc_env = Some(proof.member_aliases);
                        inherited = true;
                        continue;
                    }
                    Ok(None) if name == "rustc_env_files"
                        && matches!(&output, CrateOverlayOutput::PreparePair {
                            allow_streamed_file_list: true, ..
                        })
                        && matches!(field.kind(), AnalysisValueKind::List(_))
                        && matches!(child.node(), PublishedNode::List(_))
                        && field.original_origin().is_some_and(|origin| origin.same_original(&child)) =>
                    {
                        // The matched required row already wrote the ordered
                        // File values. This trial must prove their occurrences.
                        deferred_collections.insert(DeferredCrateRole::EnvironmentFiles);
                        inherited = true;
                        continue;
                    }
                    Ok(None) if name == "srcs"
                        && matches!(&output, CrateOverlayOutput::PreparePair { env: Some(_), .. })
                        && matches!(field.kind(), AnalysisValueKind::Depset(_))
                        && matches!(child.node(), PublishedNode::Depset(_))
                        && field.original_origin().is_some_and(|origin| origin.same_original(&child)) =>
                    {
                        // The matched required row already wrote this typed
                        // ArtifactDepsets root. Prove its raw graph here.
                        deferred_collections.insert(DeferredCrateRole::Sources);
                        inherited = true;
                        continue;
                    }
                    Ok(None) => {
                        #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
                        if let Some(probe) = continuation.as_deref_mut()
                            && let Some(frozen) = frozen
                        {
                            probe.preview_source_targets(field, &child, frozen, &self.work);
                        }
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        if let Some(row) = census.as_deref_mut() {
                            #[cfg(feature = "native-probe-observer")]
                            let first = row.first_compile_data_miss.is_none()
                                && row.cfgs_root_probe.is_none()
                                && name.as_str() == "compile_data"
                                && matches!(child.node(), PublishedNode::Depset(set)
                                    if set.element_type == AnalysisValueType::Artifact);
                            record_definition_miss(row, name, child.node());
                            #[cfg(feature = "native-probe-observer")]
                            if first {
                                row.first_compile_data_miss = Some((node, slot));
                                if let Some(probe) = continuation.as_deref_mut()
                                    && let Some(frozen) = frozen
                                    && probe
                                        .enter(position, root, field, &child, frozen, &self.work)
                                {
                                    inherited = true;
                                    *reference = [COMPILE_DATA_PREVIEW; 5];
                                    census = None;
                                    continue;
                                }
                            }
                        }
                        return Ok(Err(DefinitionMissing));
                    }
                    Err(refusal) => return Ok(Err(refusal)),
                };
                *reference = crate_field_reference(COMMITTED_DEFINITION, index as u32);
            }
        }
        if selected_links.is_some() && !inherited {
            return Ok(Err(Evidence));
        }
        #[cfg(all(
            test,
            feature = "installed-cquery-diagnostic",
            feature = "native-probe-observer"
        ))]
        if let Some(meter) = continuation
            .as_deref_mut()
            .and_then(ConfirmedCompileData::continued)
        {
            meter.next = None;
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if let CrateOverlayOutput::PreparePair { probe, .. } = &mut output {
            probe.field = None;
            probe.raw_alias = 0;
        }
        let inherited_shell = if inherited {
            // Resolve the shell before opening the writer. Only an indexed
            // paired row can carry a proved raw occurrence without its ordinal.
            let alias = if links.shell() {
                u32::MAX
            } else {
                let alias = match &mut output {
                    CrateOverlayOutput::PreparePair {
                        env,
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        probe,
                        ..
                    } => self.inherited_crate_alias_or_defer(
                        resolver, frozen, root,
                        env.as_deref_mut().map_or(DeferredInheritedAlias::None, DeferredInheritedAlias::Shell),
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        Some(&mut **probe),
                    )?,
                    _ => self.inherited_crate_alias(
                        resolver, frozen, root,
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        None,
                    )?.map(Some),
                };
                match alias {
                    Ok(Some(alias)) => alias,
                    Ok(None) => {
                        deferred_collections.defer_shell();
                        u32::MAX
                    }
                    Err(refusal) => return Ok(Err(refusal)),
                }
            };
            let mut field_bits = populated;
            let mut scalar_tail: Option<usize> = None;
            for (position, ((name, field), edge)) in fields.iter().zip(edges.iter()).enumerate() {
                let field_index = field_bits.trailing_zeros() as u8;
                field_bits &= field_bits.wrapping_sub(1);
                #[cfg(all(
                    test,
                    feature = "installed-cquery-diagnostic",
                    feature = "native-probe-observer"
                ))]
                if let Some(meter) = continuation
                    .as_deref_mut()
                    .and_then(ConfirmedCompileData::continued)
                {
                    meter.next = None;
                }
                if references[position][0] != REQUIRED_LEAF
                    || DeferredCrateRole::for_field(name.as_str())
                        .is_some_and(|role| deferred_collections.contains(role))
                {
                    continue;
                }
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                if let CrateOverlayOutput::PreparePair { probe, .. } = &mut output {
                    probe.field = Some([field_index, 10]);
                    probe.raw_alias = 0;
                }
                if take_work(&self.work, 1).is_err() {
                    return Ok(Err(ShapeWork));
                }
                let child = arena.resolve(edge).map_err(|_| INVALID)?;
                #[cfg(all(
                    test,
                    feature = "installed-cquery-diagnostic",
                    feature = "native-probe-observer"
                ))]
                if let Some(meter) = continuation
                    .as_deref_mut()
                    .and_then(ConfirmedCompileData::continued)
                {
                    if take_work(&self.work, 7).is_err() {
                        return Ok(Err(ShapeWork));
                    }
                    meter.next = Some(crate_field_location(name, child.node()));
                }
                let mut scalar_slot = None;
                // This REQUIRED_LEAF slot already passed the exact plain-body
                // comparison above. Replay will prove its own frozen alias.
                let defer = if matches!(&output, CrateOverlayOutput::PreparePair { env: Some(_), .. })
                    && required_crate_leaf(name, field).is_some()
                {
                    DeferredInheritedAlias::Scalar(&mut scalar_slot)
                } else {
                    DeferredInheritedAlias::None
                };
                let alias = match self.inherited_crate_alias_or_defer(
                    resolver, frozen, &child, defer,
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    match &mut output {
                        CrateOverlayOutput::PreparePair { probe, .. } => {
                            probe.field = Some([field_index, crate_node_class(child.node())]);
                            Some(&mut **probe)
                        }
                        _ => None,
                    },
                )? {
                    Ok(Some(alias)) => alias,
                    Ok(None) => {
                        let next = u8::try_from(position + 1).map_err(|_| INVALID)?;
                        references[position] = scalar_slot.ok_or(INVALID)?.reference(field_index);
                        if let Some(previous) = scalar_tail.replace(position) {
                            references[previous][1] = next;
                        } else {
                            deferred_scalar_head = next;
                        }
                        deferred_collections.defer_scalars();
                        continue;
                    }
                    Err(refusal) => return Ok(Err(refusal)),
                };
                references[position] = crate_field_reference(INHERITED_LEAF, alias);
            }
            Some(alias)
        } else {
            None
        };
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        if census
            .as_ref()
            .is_some_and(|row| row.cfgs_root_probe.is_some())
        {
            return Ok(Err(OtherFieldsProved));
        }
        #[cfg(all(
            test,
            feature = "installed-cquery-diagnostic",
            feature = "native-probe-observer"
        ))]
        if let Some(meter) = continuation
            .as_deref_mut()
            .and_then(ConfirmedCompileData::continued)
        {
            meter.next = None;
            return Ok(Err(OtherFieldsProved));
        }
        let writer = match output {
            CrateOverlayOutput::Writer(writer) => writer,
            CrateOverlayOutput::PackedInherited(writer) => {
                let slot = u32::try_from(slot).map_err(|_| INVALID)?;
                let alias = inherited_shell.ok_or(INVALID)?;
                let body = PackedCrateShape {
                    header: [alias, populated, edges.len() as u32],
                    fields: references,
                    collection_aliases: cfgs.map(|proof| proof.member_aliases),
                    deferred_collections: DeferredCrateCollections::default(),
                    deferred_scalar_head: 0,
                };
                return match body.write(
                    writer, budget, PACKED_INHERITED_CRATE_OVERLAY, [node, slot],
                    required_body_digest,
                )? {
                    Ok(()) => Ok(Ok(())),
                    Err(GraphReceiptError::Limit(_)) => Ok(Err(Writer)),
                    Err(error) => Err(error),
                };
            }
            CrateOverlayOutput::PreparePair { output, .. } => {
                let alias = inherited_shell.ok_or(INVALID)?;
                let mut collection_aliases = cfgs.map(|proof| proof.member_aliases);
                if let Some(env) = rustc_env {
                    if take_work(&self.work, 1 + usize::from(collection_aliases.is_some())).is_err() {
                        return Ok(Err(ShapeWork));
                    }
                    collection_aliases = Some(paired_collection_aliases(collection_aliases, env));
                }
                *output = Some(PackedCrateShape {
                    header: [alias, populated, edges.len() as u32],
                    fields: references,
                    collection_aliases,
                    deferred_collections,
                    deferred_scalar_head,
                });
                return Ok(Ok(()));
            }
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            CrateOverlayOutput::Discard => return Ok(Err(OtherFieldsProved)),
        };
        let slot = u32::try_from(slot).map_err(|_| INVALID)?;
        let checkpoint = if inherited {
            None
        } else {
            Some(originals.writable()?.ordinal_checkpoint())
        };
        let tag = if inherited {
            INHERITED_CRATE_OVERLAY
        } else {
            REQUIRED_CRATE_OVERLAY
        };
        let result = writer.try_supplement_within(tag, budget, |row| {
            write_slot_fields(row, node, slot, |value| {
                // The required section already encodes the ordered fields for
                // this selected node and provider slot. Raw alias ordinals
                // never choose the field body or a committed definition.
                let alias = match inherited_shell {
                    Some(alias) => alias,
                    None => resolve_alias(originals.writable()?, root)?.map_err(|_| UNPROVED_CRATE_OVERLAY)?,
                };
                let shell = [alias, populated].map(u32::to_be_bytes);
                value.record(1, |row| {
                    row.field(1, |value| {
                        value.bytes_parts([required_body_digest, shell.as_flattened()])
                    })?;
                    row.field(2, |value| {
                        value.sequence(edges.len(), |items| {
                            for (edge, reference) in edges.iter().zip(references) {
                                match reference[0] {
                                    REQUIRED_LEAF => {
                                        take_work(&self.work, 1)
                                            .map_err(|_| UNPROVED_CRATE_OVERLAY)?;
                                        let child = arena.resolve(edge).map_err(|_| INVALID)?;
                                        let alias = resolve_alias(originals.writable()?, &child)?
                                            .map_err(|_| UNPROVED_CRATE_OVERLAY)?;
                                        let field = crate_field_reference(INHERITED_LEAF, alias);
                                        items.item(|value| value.bytes(&field))?;
                                    }
                                    INHERITED_CFGS => {
                                        // Bind the list and the ordered aliases of its members.
                                        let proof = cfgs.as_ref().ok_or(INVALID)?;
                                        items.item(|value| {
                                            value.bytes_parts([&reference, &proof.member_aliases])
                                        })?;
                                    }
                                    #[cfg(all(
                                        test,
                                        feature = "installed-cquery-diagnostic",
                                        feature = "native-probe-observer"
                                    ))]
                                    COMPILE_DATA_PREVIEW => return Err(UNPROVED_CRATE_OVERLAY),
                                    _ => items.item(|value| value.bytes(&reference))?,
                                }
                            }
                            Ok(())
                        })
                    })
                })
            })
        });
        if !matches!(result, Ok(Ok(())))
            && let Some(checkpoint) = checkpoint
        {
            originals.writable()?.discard_ordinals_after(checkpoint);
        }
        match result? {
            Ok(()) => Ok(Ok(())),
            Err(UNPROVED_CRATE_OVERLAY | GraphReceiptError::Limit(_)) => Ok(Err(Writer)),
            Err(error) => Err(error),
        }
    }

    pub(super) fn committed_build_info(
        &self,
        originals: &mut Originals,
        root: &PublishedValueRef,
        metered: bool,
        mut exact_descriptor_hit: Option<&mut bool>,
    ) -> Result<Option<u32>, GraphReceiptError> {
        if self.build_info_heads.iter().all(|&head| head == 0) || !originals.build_info.probe(1) {
            return Ok(None);
        }
        let Some(alias) = super::build_info::committed_alias(originals, root, metered)? else {
            return Ok(None);
        };
        let mut link = self.build_info_heads[build_info_bucket(alias)];
        while let Some(index) = link.checked_sub(1) {
            if !originals.build_info.probe(1) {
                return Ok(None);
            }
            let index = usize::from(index);
            let definition = self.ordinals[index];
            if definition.alias() == Some(alias) {
                let Some(Node::Sealed(committed)) = self.definition_node(index) else {
                    return Err(INVALID);
                };
                if let Some(hit) = exact_descriptor_hit.as_deref_mut() {
                    *hit |= root.same_original(committed.value());
                }
                if super::build_info::matches_committed_body(
                    originals,
                    root,
                    committed.value(),
                    metered,
                )? {
                    return Ok(Some(index as u32));
                }
            }
            link = definition.build_info_link();
        }
        Ok(None)
    }

    fn resolve_and_write(
        &mut self,
        originals: &mut Originals,
        writer: &mut GraphReceiptWriter,
        configurations: &mut ReceiptConfigurations,
        budget: &mut (usize, usize),
        (node, slot): (u32, usize),
        frame: Frame,
        tag: u16,
        committed_aliases_only: bool,
        retained_suffix: bool,
    ) -> Admission<()> {
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let configuration_work_before = configurations.work_bytes;
        for index in frame.fresh.clone() {
            if let Err(cause) = self.check_configuration(index, configurations) {
                return match cause {
                    GraphReceiptError::Unsupported(CC_INFO_CONFIGURATION_UNAVAILABLE) => {
                        Ok(Err(CC_INFO_CONFIGURATION_UNAVAILABLE))
                    }
                    GraphReceiptError::Unsupported(CC_INFO_CONFIGURATION_WORK_LIMIT) => {
                        self.writer_refusal = Some(WriterRefusal::ConfigurationWork);
                        Ok(Err(CC_INFO_CONFIGURATION_WORK_LIMIT))
                    }
                    _ => Err(cause),
                };
            }
        }
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut dep_info_cutoff = (tag == DEP_INFO_FRAME && self.terminal_shape_work
            && !committed_aliases_only).then(|| (originals.depsets.len(), 0));
        let mut build_info_heads = self.build_info_heads;
        for index in frame.fresh.clone() {
            let node = self.definition_node(index).expect("admitted definition");
            let (alias, occurrence, build_info) = match node {
                Node::Sealed(key) => {
                    let original = key.value();
                    let alias = if retained_suffix {
                        // Discovery resolved every fresh sealed row in exact
                        // definition order, before traversing its descendants.
                        Ok(Ok(self.ordinals[index].alias().ok_or(INVALID)?))
                    } else if committed_aliases_only {
                        self.retained_cc_alias(originals, original)
                    } else {
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        {
                            if let Some((_, work)) = &mut dep_info_cutoff
                                && original.original_slot().is_some()
                            {
                                let (ordinal, [slot_work, ..]) =
                                    originals.resolver.identify_with_terminal_work(original);
                                // Each attempted frozen lookup pays one fixed visit before
                                // any cursor initialization, replay, or fallback decode.
                                *work += slot_work.saturating_sub(1);
                                resolve_frozen_alias(ordinal)
                            } else {
                                resolve_alias(originals, original)
                            }
                        }
                        #[cfg(not(all(test, feature = "installed-cquery-diagnostic")))]
                        {
                            resolve_alias(originals, original)
                        }
                    };
                    let alias = match alias? {
                        Ok(alias) => alias,
                        Err(reason) => return Ok(Err(reason)),
                    };
                    let occurrence = match original.node() {
                        PublishedNode::Depset(set) => Some(set.occurrence.clone()),
                        _ => None,
                    };
                    let build_info = alias & SYNTHETIC_ORIGINAL_BIT == 0
                        && provider_tag(original) == Some(RUST_BUILD_INFO);
                    if retained_suffix && build_info {
                        return Err(INVALID);
                    }
                    (Some(alias), occurrence, build_info)
                }
                Node::NativeSet(set) => (None, Some(set.depset().occurrence()), false),
                Node::Header(_) => (None, None, false),
            };
            let depset = if let Some(occurrence) = occurrence {
                if retained_suffix {
                    match originals.retained_suffix_depset_ordinal(&occurrence, |work| {
                        take_work(&self.work, work)
                    }) {
                        Ok(id) => Some(id),
                        Err(reason) => return Ok(Err(reason)),
                    }
                } else if committed_aliases_only {
                    match originals.existing_depset_ordinal_charged(&occurrence, |work| {
                        take_work(&self.work, work)
                    }) {
                        Ok(Some(id)) => Some(id),
                        Ok(None) => return Ok(Err(DEPSET_OCCURRENCE_LIMIT)),
                        Err(reason) => return Ok(Err(reason)),
                    }
                } else if tag == DEP_INFO_FRAME
                    && self.terminal_shape_work
                    && self.dep_info_root_cutoff != DepInfoRootCutoff::Disabled
                    && originals.closed_depset_prefix_full()
                    && let Some(id) = self.ordinals[index].depset()
                {
                    // Only the guarded root probe preloads a fresh definition.
                    // Its exact occurrence already names this immutable ordinal.
                    Some(id)
                } else {
                    let ordinal = if frame.known_missing_depset && index + 1 == frame.fresh.end {
                        if !originals.closed_depset_prefix_full() {
                            return Err(INVALID);
                        }
                        // The paid exact root lookup already witnessed this
                        // occurrence absent from the immutable full prefix.
                        Err(super::DepsetOrdinalRefusal::LegacyFull)
                    } else {
                        originals.try_depset_ordinal(&occurrence)
                    };
                    match ordinal {
                        Ok(id) => Some(id),
                        Err(refusal) => {
                            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                            if let Some((prefix, slot_work)) = dep_info_cutoff {
                                let native_set = matches!(node, Node::NativeSet(_));
                                let cutoff = &mut self.dep_info_depset_cutoff;
                                cutoff.record(prefix, index - frame.fresh.start, slot_work);
                                if matches!(refusal, super::DepsetOrdinalRefusal::LegacyFull)
                                    && prefix == MAX_DEPSET_OCCURRENCES
                                {
                                    let root_tail = frame.dep_info_root_admission
                                        .filter(|&(end, _)| index < end)
                                        .map(|(_, remaining)| [
                                            remaining - self.work.get(),
                                            frame.fresh.len(),
                                            configurations.work_bytes - configuration_work_before,
                                        ]);
                                    cutoff.record_discovery(native_set, root_tail);
                                }
                            }
                            return Ok(Err(if tag == DEP_INFO_FRAME && self.terminal_shape_work {
                                refusal.terminal_dep_info_reason()
                            } else {
                                DEPSET_OCCURRENCE_LIMIT
                            }));
                        }
                    }
                }
            } else {
                None
            };
            let definition = &mut self.ordinals[index];
            if retained_suffix {
                definition.set_retained_suffix_ordinals(alias, depset)?;
            } else {
                definition.set_ordinals(alias, depset)?;
            }
            if build_info {
                let head = &mut build_info_heads[build_info_bucket(alias.expect("sealed alias"))];
                definition.set_build_info_link(*head);
                *head = u16::try_from(index + 1).map_err(|_| INVALID)?;
            }
        }

        if frame.known_missing_depset {
            // The first missing exact occurrence must have refused above.
            // A truncated discovery interval can never authorize a wire row.
            return Err(INVALID);
        }
        let (visits, bytes) = writer.finished_usage()?;
        let slot = u32::try_from(slot).map_err(|_| INVALID)?;
        let result = match writer.try_record_within(tag, *budget, |row| {
            write_slot_fields(row, node, slot, |value| {
                self.write(value, frame, configurations, originals)
            })
        }) {
            Err(GraphReceiptError::Unsupported(
                reason @ (UNPROVED_BUILD_INFO | CC_INFO_CONFIGURATION_UNAVAILABLE | WALK_WORK),
            )) => Ok(Err(reason)),
            Err(GraphReceiptError::Unsupported(CC_INFO_CONFIGURATION_WORK_LIMIT)) => {
                self.writer_refusal = Some(WriterRefusal::ConfigurationWork);
                Ok(Err(CC_INFO_CONFIGURATION_WORK_LIMIT))
            }
            Err(cause) => Err(cause),
            Ok(result) => self.finish_trial_row(writer, budget, (visits, bytes), result),
        };
        if matches!(&result, Ok(Ok(()))) {
            self.build_info_heads = build_info_heads;
        }
        result
    }

    fn retained_suffix_alias(
        &self,
        originals: &mut Originals,
        value: &PublishedValueRef,
        prefix: Option<&super::RetainedSuffixPrefix<'_>>,
    ) -> Admission<u32> {
        if value.original_slot().is_none() {
            return Ok(Err("cc_info_synthetic_ordinal_limit"));
        }
        let before = self.work.get();
        let mut work = before;
        let ordinal = originals.resolver.admit_retained_frozen_ordinal_with_prefix(
            value, prefix.map(|prefix| prefix.index), &mut work,
        );
        self.work.set(work);
        if let Some(prefix) = prefix {
            prefix.attempts.set(prefix.attempts.get() + 1);
            prefix.work.set(prefix.work.get() + before - work);
        }
        match ordinal {
            Ok(Some(alias)) if (alias.ordinal() as usize) < WIDE_FROZEN_LIMIT => Ok(Ok(alias.ordinal())),
            Ok(Some(_)) => Err(INVALID),
            Ok(None) => Ok(Err("cc_info_occurrence_unavailable")),
            Err(PublishedValueError::Limit("receipt original occurrence work")) => Ok(Err(WALK_WORK)),
            Err(PublishedValueError::Limit(reason)) => Ok(Err(occurrence_limit_reason(reason))),
            Err(_) => Err(INVALID),
        }
    }

    fn retained_cc_alias(
        &self,
        originals: &Originals,
        value: &PublishedValueRef,
    ) -> Admission<u32> {
        if value.original_slot().is_none() {
            return Ok(Err("cc_info_synthetic_ordinal_limit"));
        }
        match originals
            .resolver
            .existing_resolved_ordinal_with_work(value, |work| {
                take_work(&self.work, work).map_err(PublishedValueError::Limit)
            }) {
            Ok(Some(alias)) if (alias.ordinal() as usize) < PACKED_FROZEN_ORIGINALS => {
                Ok(Ok(alias.ordinal()))
            }
            Ok(Some(_)) => Ok(Err(OCCURRENCE_LIMIT)),
            Ok(None) => Ok(Err("cc_info_occurrence_unavailable")),
            Err(PublishedValueError::Limit(WALK_WORK)) => Ok(Err(WALK_WORK)),
            Err(_) => Err(INVALID),
        }
    }

    fn finish_trial_row(
        &mut self,
        writer: &GraphReceiptWriter,
        budget: &mut (usize, usize),
        (visits, bytes): (usize, usize),
        result: Result<(), GraphReceiptLimit>,
    ) -> Admission<()> {
        match result {
            Ok(()) => {
                let (after_visits, after_bytes) = writer.finished_usage()?;
                budget.0 -= after_visits - visits;
                budget.1 -= after_bytes - bytes;
                Ok(Ok(()))
            }
            Err(limit) => {
                let refusal = WriterRefusal::Limit(limit);
                self.writer_refusal = Some(refusal);
                Ok(Err(refusal.reason()))
            }
        }
    }

    fn check_configuration(
        &self,
        index: usize,
        configs: &mut ReceiptConfigurations,
    ) -> Result<(), GraphReceiptError> {
        let node = self.definition_node(index).expect("admitted definition");
        let mut check = |file: &AnalysisArtifact| -> Result<(), GraphReceiptError> {
            if let AnalysisArtifact::Derived { owner, output } = file {
                configs.admitted_id(owner.configuration_backing())?;
                configs.admitted_id(output.root().configuration().canonical_bytes_backing())?;
            }
            Ok(())
        };
        match node {
            Node::Sealed(original) => {
                // Shape admission already validated the immutable row. Only
                // these two variants can be plain Files. Native collections
                // and headers have their own definitions below.
                let original = original.value();
                let value = match original.node() {
                    PublishedNode::Native(atom) => atom.value(),
                    PublishedNode::SourceArtifact(file) => {
                        original.arena().source_artifact(file).map_err(|_| INVALID)?
                    }
                    _ => return Ok(()),
                };
                if let Some(Scalar::File(file)) = plain(value) {
                    check(file)?;
                }
            }
            Node::NativeSet(set) => {
                for input in set.depset().successors() {
                    if let AnalysisDepsetSuccessor::Direct(leaf) = input
                        && let Some(Scalar::File(file)) = plain(leaf)
                    {
                        check(file)?;
                    }
                }
            }
            Node::Header(header) => {
                for file in header_files(header).into_iter().flatten() {
                    check(file)?;
                }
            }
        }
        Ok(())
    }

    // Called after normal root schema and direct-edge admission. Fresh
    // definitions are in the very order used by resolve_and_write.
    fn closed_dep_info_root_miss(
        &mut self,
        originals: &Originals,
        fresh: Range<usize>,
    ) -> Result<Option<usize>, GraphReceiptError> {
        debug_assert!(originals.closed_depset_prefix_full());
        for index in fresh {
            // The original root walk already admitted these definitions;
            // this separate discovery scan pays each row it actually reads.
            if take_work(&self.work, 1).is_err() {
                return Ok(None);
            }
            let node = self.definition_node(index).ok_or(INVALID)?;
            let Node::Sealed(key) = node else {
                continue;
            };
            let original = key.value();
            let PublishedNode::Depset(set) = original.node() else {
                continue;
            };
            if original.original_slot().is_none() {
                // Leave synthetic or unproved raw alias paths to the full walk.
                return Ok(None);
            }
            match originals.existing_depset_ordinal_charged(&set.occurrence, |work| {
                take_work(&self.work, work)
            }) {
                Ok(Some(id)) => {
                    self.ordinals[index].set_ordinals(None, Some(id))?;
                    // One exact early probe per frame. Later root misses use
                    // the old path. This bounds added work on fitting graphs.
                    return Ok(None);
                }
                Ok(None) => {
                    self.dep_info_root_cutoff = DepInfoRootCutoff::Used;
                    return Ok(Some(index));
                }
                // This optional probe grants neither an absence nor a body
                // on exhaustion. The full walk owns the remaining work.
                Err(_) => return Ok(None),
            }
        }
        Ok(None)
    }

    fn admit_from(
        &mut self,
        root: &PublishedValueRef,
        start: usize,
        tag: u16,
        early_dep_info: Option<&Originals>,
        mut retained_originals: Option<(&mut Originals, Option<&super::RetainedSuffixPrefix<'_>>)>,
    ) -> Admission<Frame> {
        let dep_info = tag == DEP_INFO_FRAME;
        let rust = dep_info || matches!(tag, CRATE_GROUP_FRAME | DIRECT_CRATE_FRAME);
        let link_lane = LinkLane {
            rust,
            extended: self.admits_extended_rust_shapes(),
        };
        let unsupported = match tag {
            CRATE_GROUP_FRAME => "crate_group_unadmitted_payload",
            DEP_INFO_FRAME => "dep_info_unadmitted_payload",
            DIRECT_CRATE_FRAME => "crate_info_unadmitted_payload",
            _ => UNADMITTED,
        };
        let child_role = if dep_info { DEP_INFO_ROLE } else { unsupported };
        let mut group_sets = None;
        macro_rules! admit {
            ($result:expr) => {
                match $result {
                    Ok(value) => value,
                    Err(reason) => return Ok(Err(reason)),
                }
            };
        }
        let terminal = self.terminal_definition_frontier();
        let root = admit!(self.add_with_fit(Node::Sealed(root.identity()), Some(start), false));
        let mut index = start;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut dep_info_root_admission = None;
        while let Some(node) = self.definition_node(index) {
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            if dep_info && self.terminal_shape_work && index == start + 1 {
                dep_info_root_admission = Some((self.definition_count(), self.work.get()));
            }
            let node = node.clone();
            if index == start + 1
                && let Some(originals) = early_dep_info
                && let Some(missing) = self.closed_dep_info_root_miss(
                    originals, start..self.definition_count(),
                )?
            {
                // No descendant can add an ordinal to the closed full prefix.
                // Still run the normal configuration/alias machinery through
                // this first missing row. Its decoded raw cursor effects are
                // retained by the existing ordinal rollback.
                return Ok(Ok(Frame {
                    root,
                    fresh: start..missing + 1,
                    link_lane,
                    known_missing_depset: true,
                    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                    dep_info_root_admission,
                }));
            }
            match &node {
                Node::Sealed(key) => {
                    let original = key.value();
                    let Some(form) = form(original)? else {
                        let reason = if dep_info {
                            match original.node() {
                                PublishedNode::ConfiguredTarget { identity, .. }
                                    if identity.configured().is_some() =>
                                {
                                    DEP_INFO_TARGET
                                }
                                PublishedNode::FileTarget(target)
                                    if matches!(
                                        target.identity(original.arena()),
                                        Ok(PublishedTargetIdentityRef::Full(identity))
                                            if identity.configured().is_some()
                                    ) =>
                                {
                                    DEP_INFO_TARGET
                                }
                                PublishedNode::Provider(_) => DEP_INFO_SCHEMA,
                                _ => unsupported,
                            }
                        } else {
                            unsupported
                        };
                        return Ok(Err(reason));
                    };
                    if let Some((originals, prefix)) = retained_originals.as_mut() {
                        // Source already owns retired BuildInfo and synthetic
                        // scratch. Only previously committed BuildInfo rows
                        // may be referenced; a fresh body refuses here.
                        if matches!(&form, Form::BuildInfo) {
                            return Ok(Err(UNPROVED_BUILD_INFO));
                        }
                        let alias = match self.retained_suffix_alias(&mut **originals, original, *prefix)? {
                            Ok(alias) => alias,
                            Err(reason) => return Ok(Err(reason)),
                        };
                        self.ordinals[index].set_retained_suffix_ordinals(Some(alias), None)?;
                    }
                    let arena = original.arena();
                    match form {
                        Form::Plain(_) | Form::EmptyDict => {}
                        Form::BuildInfo if rust => {}
                        Form::BuildInfo => return Ok(Err(unsupported)),
                        Form::Edges(tag, range, populated) => {
                            if tag >= RUST_DEP_INFO && !rust {
                                return Ok(Err(unsupported));
                            }
                            // Rust provider tags can require additional role
                            // proof (including CrateGroup member closure).
                            // Ordinary typed edge rows have no such work.
                            let cacheable = tag < RUST_DEP_INFO;
                            let prior = if cacheable {
                                admit!(self.use_prefix_link_proof(key, link_lane, tag, start))
                            } else {
                                None
                            };
                            if prior.is_some_and(|links| links.unknown == 0) {
                                index += 1;
                                continue;
                            }
                            let edges = arena.edges(range).map_err(|_| INVALID)?;
                            // Wide C++ rows have no group, fit or slot-specific effects.
                            // They never overlap the short committed-prefix memo.
                            let mut capture = None;
                            let mut unknown = prior.map(|links| u32::from(links.unknown));
                            if dep_info
                                && self.terminal_shape_work
                                && matches!(tag, 33 | 36)
                                && (PREFIX_LINK_SLOTS + 1..=32).contains(&edges.len())
                                && let Some(memo) = &self.wide_memo
                            {
                                let entry = &memo[RepeatedFields::bucket(key)];
                                if let Some(proof) = entry.as_ref().filter(|proof| proof.parent == *key) {
                                    unknown = Some(proof.remaining(edges.len()));
                                } else {
                                    capture = Some(FieldCapture::default());
                                }
                            }
                            let mut prefix_links = if cacheable {
                                prior.or_else(|| self.start_link_capture(edges.len()))
                            } else {
                                None
                            };
                            let env_slot = match original.node() {
                                PublishedNode::Provider(provider) if tag == RUST_CRATE => {
                                    provider.names.field_index("rustc_env")
                                }
                                _ => None,
                            };
                            for edge in unproved_links(unknown, edges.iter().enumerate(), |slot| {
                                edges.get(slot)
                            }) {
                                let (slot, edge) = edge?;
                                let child = arena.resolve(edge).map_err(|_| INVALID)?;
                                if populated_dictionary(&child)? {
                                    if env_slot != Some(slot) {
                                        return Ok(Err(child_role));
                                    }
                                    if !self.admits_extended_rust_shapes() {
                                        return Ok(Err(RICH_SHAPE));
                                    }
                                }
                                let declared_slot = slot
                                    + usize::from(
                                        tag == RUST_VARIANT
                                            && populated == Some(VARIANT_WITHOUT_GROUP)
                                            && slot >= 2,
                                    );
                                if rust && !admits_rust_child(tag, declared_slot, &child) {
                                    return Ok(Err(child_role));
                                }
                                if !admits_child(tag, slot, &child) {
                                    return Ok(Err("allocator_libraries_unadmitted_payload"));
                                }
                                // Only the terminal pass may substitute a
                                // descendant's capacity proof for the walk.
                                // An earlier refusal can decide later eligibility.
                                let terminal_child = terminal
                                    && matches!(
                                        (tag, declared_slot),
                                        (RUST_ALIAS, 0) | (RUST_VARIANT, 1..=4)
                                    );
                                let child = match self.add_with_fit(
                                    Node::Sealed(child.identity()),
                                    None,
                                    terminal_child,
                                ) {
                                    Ok(child) => child,
                                    Err(reason) => {
                                        self.remember_prefix_links(
                                            key,
                                            link_lane,
                                            tag,
                                            prefix_links,
                                        );
                                        return Ok(Err(reason));
                                    }
                                };
                                PrefixLinkCapture::remember(
                                    &mut prefix_links,
                                    slot,
                                    start,
                                    child,
                                    false,
                                );
                                if let Some(row) = &mut capture {
                                    row.observe(slot, child);
                                }
                                if tag == RUST_CRATE_GROUP
                                    && !self.ordinals[child as usize].group_members_proved()
                                {
                                    if group_sets.is_none() {
                                        group_sets = Some(GroupSets::new(self.definition_limit)?);
                                    }
                                    group_sets
                                        .as_mut()
                                        .expect("admitted group queue")
                                        .insert(child as usize);
                                }
                            }
                            if let Some(row) = &capture
                                && row.repeats.count_ones() >= 2
                                && let Some(memo) = &mut self.wide_memo
                            {
                                memo[RepeatedFields::bucket(key)] = Some(RepeatedFields {
                                    parent: key.clone(),
                                    repeats: row.repeats,
                                });
                            }
                            self.remember_prefix_links(key, link_lane, tag, prefix_links);
                        }
                        Form::Set(set) => {
                            let prior = admit!(self.use_prefix_link_proof(
                                key,
                                link_lane,
                                DEPSET_LINKS,
                                start
                            ));
                            if prior.is_some_and(|links| links.unknown == 0) {
                                index += 1;
                                continue;
                            }
                            let inputs = arena.depset_inputs(set).map_err(|_| INVALID)?;
                            let unknown = prior.map(|links| u32::from(links.unknown));
                            let mut prefix_links =
                                prior.or_else(|| self.start_link_capture(inputs.len()));
                            for edge in unproved_links(unknown, inputs.iter().enumerate(), |slot| {
                                inputs.get(slot)
                            }) {
                                let (slot, edge) = edge?;
                                let child = arena.resolve(edge.edge()).map_err(|_| INVALID)?;
                                if populated_dictionary(&child)? {
                                    return Ok(Err(child_role));
                                }
                                let id = match self.add(Node::Sealed(child.identity())) {
                                    Ok(id) => id,
                                    Err(reason) => {
                                        self.remember_prefix_links(
                                            key,
                                            link_lane,
                                            DEPSET_LINKS,
                                            prefix_links,
                                        );
                                        return Ok(Err(reason));
                                    }
                                };
                                PrefixLinkCapture::remember(
                                    &mut prefix_links,
                                    slot,
                                    start,
                                    id,
                                    edge.is_transitive(),
                                );
                            }
                            self.remember_prefix_links(key, link_lane, DEPSET_LINKS, prefix_links);
                        }
                        Form::Native(node, RUST_SOURCE_TARGET) => {
                            if !rust {
                                return Ok(Err(unsupported));
                            }
                            if !self.admits_extended_rust_shapes() {
                                return Ok(Err(RICH_SHAPE));
                            }
                            admit!(self.add(node));
                        }
                        Form::Native(node, NATIVE_HEADER_LINK) => {
                            let PublishedNode::Native(atom) = original.node() else {
                                return Err(INVALID);
                            };
                            let id = admit!(self.add(node));
                            if atom.header_file_graph_has_no_workspace_status() {
                                self.ordinals[id as usize].0 |= HEADER_FILE_GRAPH_PROVED;
                            }
                        }
                        Form::Native(node, _) => {
                            admit!(self.add(node));
                        }
                    }
                }
                Node::NativeSet(key) => {
                    let set = key.depset();
                    if !matches!(
                        set.element_type(),
                        AnalysisValueType::Empty
                            | AnalysisValueType::Artifact
                            | AnalysisValueType::Label
                            | AnalysisValueType::String
                    ) {
                        return Ok(Err(UNADMITTED));
                    }
                    if set.has_certified_direct_file_leaves() {
                        // The exact immutable row already proves the only
                        // direct-leaf admission checks. Wire/configuration
                        // work and the depset's occurrence are independent.
                        index += 1;
                        continue;
                    }
                    for child in set.successors() {
                        match child {
                            AnalysisDepsetSuccessor::Transitive(child) => {
                                admit!(self.add(Node::NativeSet(child.node_identity())));
                            }
                            AnalysisDepsetSuccessor::Direct(leaf) => {
                                admit!(take_work(&self.work, 1));
                                if plain(leaf).is_none() {
                                    return Ok(Err(UNADMITTED));
                                }
                            }
                        }
                    }
                }
                Node::Header(header) => {
                    let model = header.model();
                    let proved = self.ordinals[index].0 & HEADER_FILE_GRAPH_PROVED != 0;
                    for child in &model.deps {
                        let id = admit!(self.add(Node::Header(child.clone())));
                        if proved {
                            self.ordinals[id as usize].0 |= HEADER_FILE_GRAPH_PROVED;
                        }
                    }
                    if proved {
                        index += 1;
                        continue;
                    }
                    for files in header_files(header) {
                        admit!(take_work(&self.work, files.len()));
                        if files
                            .iter()
                            .any(|file| matches!(file, AnalysisArtifact::WorkspaceStatus(_)))
                        {
                            return Ok(Err(UNADMITTED));
                        }
                    }
                }
            }
            index += 1;
        }
        if let Some(groups) = group_sets {
            admit!(self.validate_group_sets(groups)?);
        }
        Ok(Ok(Frame {
            root,
            fresh: start..index,
            link_lane,
            known_missing_depset: false,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            dep_info_root_admission,
        }))
    }

    // Verify each new member closure before assigning publication ordinals.
    // A proved set reached through a transitive edge already covers its children.
    fn validate_group_sets(&mut self, mut groups: GroupSets) -> Admission<()> {
        const MEMBERS: &str = "crate_group_unadmitted_members";
        let mut index = 0;
        while let Some(&id) = groups.ordered.get(index) {
            let node = self.definition_node(usize::from(id)).ok_or(INVALID)?;
            let Node::Sealed(key) = node else {
                return Err(INVALID);
            };
            let value = key.value();
            let PublishedNode::Depset(set) = value.node() else {
                return Ok(Err(MEMBERS));
            };
            if !matches!(
                set.element_type,
                AnalysisValueType::Empty | AnalysisValueType::Struct
            ) {
                return Ok(Err(MEMBERS));
            }
            let arena = value.arena();
            for edge in arena.depset_inputs(set).map_err(|_| INVALID)?.iter() {
                if let Err(limit) = take_work(&self.work, 1) {
                    return Ok(Err(limit));
                }
                let child = arena.resolve(edge.edge()).map_err(|_| INVALID)?;
                if edge.is_transitive() {
                    let child = match self.definition_index(Node::Sealed(child.identity())) {
                        Ok(child) => child.ok_or(INVALID)?,
                        Err(reason) => return Ok(Err(reason)),
                    };
                    if !self.ordinals[child].group_members_proved() {
                        groups.insert(child);
                    }
                } else if provider_tag(&child) != Some(RUST_VARIANT) {
                    return Ok(Err(MEMBERS));
                }
            }
            index += 1;
        }
        // Publish the role fact only after the whole pending closure passed.
        // A later frame rollback removes fresh definitions and keeps this proof
        // on older exact definitions. Neither path publishes any new ordinal.
        for id in groups.ordered {
            self.ordinals[usize::from(id)].0 |= GROUP_MEMBERS_PROVED;
        }
        Ok(Ok(()))
    }

    fn write(
        &self,
        value: GraphReceiptValue<'_>,
        frame: Frame,
        configurations: &mut ReceiptConfigurations,
        originals: &mut Originals,
    ) -> Written {
        write_provider_frame(value, frame.root, frame.fresh.len(), |items| {
            for index in frame.fresh.clone() {
                let node = self.definition_node(index).expect("admitted definition");
                let definition = self.ordinals[index];
                items.item(|value| {
                    value.record(1, |row| {
                        row.field(1, |value| value.u32(index as u32))?;
                        if let Some(alias) = definition.alias() {
                            row.field(2, |value| value.u32(alias))?;
                        }
                        row.field(3, |value| {
                            self.write_definition(
                                value,
                                node,
                                definition,
                                &frame,
                                configurations,
                                originals,
                            )
                        })
                    })
                })?;
            }
            Ok(())
        })
    }

    fn ordinal(&self, node: Node) -> Result<u32, GraphReceiptError> {
        self.definition_index(node)
            .map_err(GraphReceiptError::Unsupported)?
            .map(|id| id as u32)
            .ok_or(INVALID)
    }

    fn write_definition(
        &self,
        value: GraphReceiptValue<'_>,
        node: &Node,
        definition: Definition,
        frame: &Frame,
        configs: &mut ReceiptConfigurations,
        originals: &mut Originals,
    ) -> Written {
        let depset = || definition.depset().ok_or(INVALID);
        match node {
            Node::Sealed(key) => {
                let original = key.value();
                let arena = original.arena();
                match form(original)?.ok_or(INVALID)? {
                    Form::Plain(scalar) => scalar.write(value, configs),
                    Form::EmptyDict => value.record(5, |_| Ok(())),
                    Form::BuildInfo => {
                        // Capture one body inside the tentative residual
                        // frame. Only sealed configuration IDs are usable.
                        let alias = definition.alias().ok_or(INVALID)?;
                        let mut refusal = BuildInfoRefusal::Schema;
                        let body = if self.terminal_shape_work {
                            let mut left = self.work.get();
                            let body = AdmittedBuildInfoBody::capture_from_residual(
                                originals,
                                original,
                                Some(alias),
                                &mut refusal,
                                &mut left,
                            );
                            self.work.set(left);
                            body?
                        } else {
                            AdmittedBuildInfoBody::capture(
                                originals,
                                original,
                                Some(alias),
                                &mut refusal,
                            )?
                        };
                        let body = body.ok_or_else(|| {
                            GraphReceiptError::Unsupported(
                                if self.terminal_shape_work
                                    && BuildInfoRefusal::is_work_refusal(refusal.reason())
                                {
                                    WALK_WORK
                                } else {
                                    UNPROVED_BUILD_INFO
                                },
                            )
                        })?;
                        value.record(RUST_BUILD_INFO, |row| {
                            row.field(1, |value| body.write(value, configs))
                        })
                    }
                    Form::Edges(tag, range, populated) => value.record(tag, |row| {
                        row.field(1, |value| {
                            if let Some(links) =
                                self.committed_links(key, frame.link_lane, tag, frame.fresh.start)
                            {
                                return value.sequence(links.len(), |items| {
                                    for &id in links {
                                        items.item(|value| value.u32(u32::from(id)))?;
                                    }
                                    Ok(())
                                });
                            }
                            let edges = arena.edges(range).map_err(|_| INVALID)?;
                            value.sequence(edges.len(), |items| {
                                for edge in edges.iter() {
                                    let child = arena.resolve(edge).map_err(|_| INVALID)?;
                                    items.item(|value| {
                                        value.u32(self.ordinal(Node::Sealed(child.identity()))?)
                                    })?;
                                }
                                Ok(())
                            })
                        })?;
                        if let Some(mask) = populated {
                            row.field(2, |value| value.u32(mask))?;
                        }
                        Ok(())
                    }),
                    Form::Set(set) => write_set(
                        value,
                        6,
                        depset()?,
                        set.order,
                        set.element_type,
                        set.depth,
                        |value| {
                            if let Some(links) = self.committed_links(
                                key,
                                frame.link_lane,
                                DEPSET_LINKS,
                                frame.fresh.start,
                            ) {
                                return value.sequence(links.len(), |items| {
                                    for &link in links {
                                        let id = u32::from(link & !TRANSITIVE_LINK);
                                        let relation = u8::from(link & TRANSITIVE_LINK != 0);
                                        items.item(|value| {
                                            value.bytes_parts([&[relation], &id.to_be_bytes()])
                                        })?;
                                    }
                                    Ok(())
                                });
                            }
                            let inputs = arena.depset_inputs(set).map_err(|_| INVALID)?;
                            value.sequence(inputs.len(), |items| {
                                for edge in inputs.iter() {
                                    let child = arena.resolve(edge.edge()).map_err(|_| INVALID)?;
                                    let id = self.ordinal(Node::Sealed(child.identity()))?;
                                    items.item(|value| {
                                        value.bytes_parts([
                                            &[u8::from(edge.is_transitive())],
                                            &id.to_be_bytes(),
                                        ])
                                    })?;
                                }
                                Ok(())
                            })
                        },
                    ),
                    Form::Native(node, tag) => value.record(tag, |row| {
                        row.field(1, |value| value.u32(self.ordinal(node)?))
                    }),
                }
            }
            Node::NativeSet(set) => write_set(
                value,
                10,
                depset()?,
                set.depset().order(),
                set.depset().element_type(),
                set.depset().depth(),
                |value| {
                    let inputs = set.depset().successors();
                    value.sequence(inputs.len(), |items| {
                        for input in inputs {
                            items.item(|value| match input {
                                AnalysisDepsetSuccessor::Direct(leaf) => {
                                    plain(leaf).ok_or(INVALID)?.write(value, configs)
                                }
                                AnalysisDepsetSuccessor::Transitive(child) => {
                                    value.u32(self.ordinal(Node::NativeSet(child.node_identity()))?)
                                }
                            })?;
                        }
                        Ok(())
                    })
                },
            ),
            Node::Header(header) => value.record(11, |row| {
                for (index, files) in header_files(header).into_iter().enumerate() {
                    row.field(index as u16 + 1, |value| {
                        value.sequence(files.len(), |items| {
                            for file in files {
                                items
                                    .item(|value| write_admitted_artifact(value, file, configs))?;
                            }
                            Ok(())
                        })
                    })?;
                }
                let deps = &header.model().deps;
                row.field(9, |value| {
                    value.sequence(deps.len(), |items| {
                        for child in deps {
                            items.item(|value| {
                                value.u32(self.ordinal(Node::Header(child.clone()))?)
                            })?;
                        }
                        Ok(())
                    })
                })
            }),
        }
    }
}

fn write_provider_frame(
    value: GraphReceiptValue<'_>,
    root: u32,
    definitions: usize,
    write: impl FnOnce(&mut GraphReceiptSequence<'_>) -> Result<(), GraphReceiptError>,
) -> Written {
    value.record(1, |row| {
        row.field(1, |value| value.u32(root))?;
        row.field(2, |value| value.sequence(definitions, write))
    })
}

fn resolve_alias(originals: &mut Originals, value: &PublishedValueRef) -> Admission<u32> {
    if value.original_slot().is_none() {
        const LIMIT: &str = "cc_info_synthetic_ordinal_limit";
        // Source owns this scratch once BuildInfo retires. Previously
        // committed Cc definitions bypass fresh alias resolution.
        if !originals.build_info.synthetic_ordinal_storage_is_live() {
            return Ok(Err(LIMIT));
        }
        return Ok(original_ordinal(originals, value)?.ok_or(LIMIT));
    }
    resolve_frozen_alias(originals.resolver.identify(value))
}

fn resolve_frozen_alias(
    ordinal: Result<Option<SealedOccurrenceOrdinal>, PublishedValueError>,
) -> Admission<u32> {
    let ordinal = match ordinal {
        Ok(Some(ordinal)) => Ok(ordinal.ordinal()),
        Ok(None) => Err("cc_info_occurrence_unavailable"),
        Err(PublishedValueError::Limit(limit)) => Err(occurrence_limit_reason(limit)),
        Err(_) => return Err(INVALID),
    };
    Ok(ordinal)
}

fn occurrence_limit_reason(limit: &str) -> &'static str {
    match limit {
        "receipt original occurrence work" => "cc_info_occurrence_work_limit",
        "receipt original occurrence bytes" => "cc_info_occurrence_byte_limit",
        "receipt original occurrence arenas" => "cc_info_occurrence_arena_limit",
        "receipt original occurrence entries" => OCCURRENCE_LIMIT,
        "receipt original occurrence slots" => "cc_info_occurrence_slot_limit",
        _ => "cc_info_occurrence_table_limit",
    }
}

fn write_set(
    value: GraphReceiptValue<'_>,
    tag: u16,
    occurrence: u32,
    order: DepsetOrder,
    element_type: AnalysisValueType,
    depth: usize,
    members: impl FnOnce(GraphReceiptValue<'_>) -> Written,
) -> Written {
    let depth = u32::try_from(depth).map_err(|_| INVALID)?;
    value.record(tag, |row| {
        row.field(1, |value| {
            value.bytes_parts([
                &occurrence.to_be_bytes(),
                &[super::order_tag(order) as u8],
                &depth.to_be_bytes(),
            ])
        })?;
        row.field(2, |value| value.text(element_type.as_str()))?;
        row.field(3, members)
    })
}

fn header_files(header: &CcHeaderInfo) -> [&[AnalysisArtifact]; 8] {
    let model = header.model();
    [
        model.header_module.as_slice(),
        model.pic_header_module.as_slice(),
        model.separate_module.as_slice(),
        model.separate_pic_module.as_slice(),
        &model.modular_public_headers,
        &model.modular_private_headers,
        &model.textual_headers,
        &model.separate_module_headers,
    ]
}

#[cfg(test)]
fn seal_test_rows(
    draft: slug_build_api_v2::published_value::PublishedValueArenaBuilder,
    last: slug_build_api_v2::published_value::PublishedNodeId,
) -> slug_build_api_v2::published_value::PublishedValueArena {
    seal_test_row_prefix(draft, last.index() + 1)
}

#[cfg(test)]
fn seal_test_row_prefix(
    draft: slug_build_api_v2::published_value::PublishedValueArenaBuilder,
    count: usize,
) -> slug_build_api_v2::published_value::PublishedValueArena {
    seal_test_row_with_anchors(draft, count, count)
}

#[cfg(test)]
fn seal_test_row_with_anchors(
    mut draft: slug_build_api_v2::published_value::PublishedValueArenaBuilder,
    count: usize,
    anchors: usize,
) -> slug_build_api_v2::published_value::PublishedValueArena {
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::published_value::PublishedNodeId;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;

    #[derive(Debug)]
    struct Originals { roots: usize, anchors: usize }
    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn root_count(&self) -> usize {
            self.roots
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            NonZeroUsize::new(slot.index() + 1).filter(|key| key.get() <= self.anchors)
        }
    }

    for index in 0..count {
        draft
            .set_original_slot(
                PublishedNodeId::new(index).unwrap(),
                PublishedRootSlot::new(index).unwrap(),
            )
            .unwrap();
    }
    draft.seal(Arc::new(Originals { roots: count, anchors })).unwrap()
}

#[test]
fn inherited_definition_index_meters_exact_committed_collision_chains() {
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use starlark_map::StarlarkHashValue;

    let mut draft = PublishedValueArenaBuilder::new();
    let mut add = || {
        let id = draft.reserve().unwrap();
        let row = draft.string_leaf("same spelling").unwrap();
        draft.set_node(id, row).unwrap();
        id
    };
    let (first, second, absent) = (add(), add(), add());
    let arena = seal_test_rows(draft, absent);
    let key = |id| Node::Sealed(arena.value(id).unwrap().identity());
    let (first, second, absent) = (key(first), key(second), key(absent));
    assert!(first != second && second != absent);
    let hash = StarlarkHashValue::new_unchecked(7);
    let mut committed = Definitions::with_capacity(2);
    // Force a full-hash collision of distinct arena/node identities.
    committed.insert_hashed(Hashed::new_unchecked(hash, first.clone()), ());
    committed.insert_hashed(Hashed::new_unchecked(hash, second.clone()), ());

    let native = Node::NativeSet(
        slug_build_api_v2::AnalysisDepset::empty(DepsetOrder::Default).node_identity(),
    );
    committed.insert_hashed(Hashed::new_unchecked(hash, native.clone()), ());
    let open = |setup: usize| {
        let mut short = setup - 1;
        assert!(InheritedDefinitions::try_new(&committed, &mut short).is_none());
        assert_eq!(short, setup - 1);
        let mut exact = setup;
        let index = InheritedDefinitions::try_new(&committed, &mut exact).unwrap();
        assert_eq!(exact, 0);
        index
    };
    let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
    joint.nodes = committed.clone();
    let before_quote = joint.inherited_definition_setup_work().unwrap();
    assert_eq!(before_quote, INHERITED_CELLS + committed.len());
    let fields = PAIRED_DEFINITION_FIELDS;
    let (visits, bytes) = PreparedCompleteCrate::minimum_wire(fields);
    let reserve = joint.paired_completion_reserve(fields);
    assert_eq!(reserve, (visits + 3 * fields + 2 + 256 + 2 * fields + 1, bytes + 32));
    assert!(reserve.0 < MAX_NODES && before_quote > MAX_NODES);
    assert_eq!(joint.paired_completion_reserve(fields + 1), reserve);

    let before_source = InheritedDefinitionPass::BeforeSource;
    let mut exact = (before_quote, 0);
    joint.with_inherited_definitions(&mut exact, before_source, |_, index, _| {
        assert!(index.is_none());
    });
    assert_eq!(exact.0, before_quote);
    let mut payable = (before_quote + 1, 0);
    joint.with_inherited_definitions(&mut payable, before_source, |_, index, _| {
        assert!(index.is_some());
    });
    assert_eq!(payable.0, 1);

    // CompletePair keeps the scheduling hold separate from actual work.
    // Its borrowed lookup pays for three keys, bucket initialization, one
    // stored-hash group, and six exact comparisons across the three rows.
    let batch_work = 3 + 256 + 3 + 1 + 6;
    let keys = [&first, &second, &absent];
    let mut batch = |offered| {
        let mut residual = (offered, 0);
        let result = joint.with_inherited_definitions(
            &mut residual,
            InheritedDefinitionPass::CompletePair,
            |joint, index, residual| {
                assert!(index.is_none());
                assert_eq!(residual.0, offered);
                let work = Cell::new(residual.0);
                let result = joint.nodes.find_hashed_ordered_batch(
                    &[Some(hash); 3],
                    |position, key| Ok(keys[position] == key),
                    &mut |visits, bytes| {
                        assert_eq!(bytes, 0);
                        take_work(&work, visits)
                    },
                );
                residual.0 = work.get();
                result
            },
        );
        assert_eq!(residual, (0, 0));
        result
    };
    assert!(batch(batch_work - 1).is_err());
    assert_eq!(batch(batch_work).unwrap(), [Some(0), Some(1), None]);

    let shared = INHERITED_HEADS + committed.len();
    assert_eq!(InheritedDefinitions::shared_setup_work(MAX_NODES), Some(4352));
    let mut short = shared - 1;
    joint.prepare_shared_definition_index(&mut short);
    assert!(joint.shared_definition_cells.is_none());
    assert_eq!(short, shared - 1);
    let mut exact = shared;
    joint.prepare_shared_definition_index(&mut exact);
    assert_eq!(exact, 0);
    let cells = joint.shared_definition_cells.as_ref().expect("admitted shared index");
    assert_eq!(cells.capacity(), INHERITED_CELLS);
    let address = cells.as_ptr();
    for pass in [before_source, InheritedDefinitionPass::CompletePair] {
        let mut residual = (8, 0);
        joint.with_inherited_definitions(&mut residual, pass, |joint, index, residual| {
            let index = index.expect("one shared index");
            assert!(std::ptr::eq(index.definitions, &joint.nodes));
            assert_eq!(index.cells.as_ptr(), address);
            let work = Cell::new(residual.0);
            let lookup = |key| index.find(Hashed::new_unchecked(hash, key), &work);
            assert_eq!(lookup(&first), Ok(Some(0)));
            assert_eq!(lookup(&second), Ok(Some(1)));
            assert_eq!(lookup(&absent), Ok(None));
            assert_eq!(work.get(), 0);
        });
    }
    let index = open(before_quote);
    assert_eq!(index.cells[INHERITED_HEADS + 2], 0);

    let lookup = |key: &Node, amount| {
        let work = Cell::new(amount);
        let result = index.find(Hashed::new_unchecked(hash, key), &work);
        (result, work.get())
    };
    assert_eq!(lookup(&first, 3), (Ok(Some(0)), 0));
    assert_eq!(lookup(&first, 2), (Err(WALK_WORK), 0));
    assert_eq!(lookup(&second.clone(), 2), (Ok(Some(1)), 0));
    assert_eq!(lookup(&absent, 3), (Ok(None), 0));
    assert_eq!(lookup(&native, 3), (Ok(None), 0));
    assert_eq!(lookup(&absent, 2), (Err(WALK_WORK), 0));
    let empty = (0..16)
        .map(StarlarkHashValue::new_unchecked)
        .find(|&key| InheritedDefinitions::bucket(key) != InheritedDefinitions::bucket(hash))
        .unwrap();
    assert_eq!(
        index.find(Hashed::new_unchecked(empty, &absent), &Cell::new(1)),
        Ok(None)
    );
    assert_eq!(
        index.find(Hashed::new_unchecked(empty, &absent), &Cell::new(0)),
        Err(WALK_WORK)
    );
    assert_eq!(
        committed.get_index_of_hashed(Hashed::new_unchecked(hash, &first)),
        Some(0)
    );
    assert_eq!(
        committed.get_index_of_hashed(Hashed::new_unchecked(hash, &second)),
        Some(1)
    );
    assert!(
        definition_temporary_scratch(LEGACY_LATE_DEFINITIONS).unwrap() >= INHERITED_INDEX_SCRATCH
    );
}

#[test]
fn terminal_crate_overlay_reuses_required_bodies_and_exact_committed_definitions() {
    assert_terminal_crate_overlay(false);
}

#[test]
fn terminal_crate_overlay_reuses_exact_required_cfgs() {
    assert_terminal_crate_overlay(true);
}

#[cfg(test)]
fn assert_terminal_crate_overlay(include_cfgs: bool) {
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedProvider;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    use super::super::ArtifactDepsets;
    use super::super::CRATE_INFO_FIELD_SECTION;
    use super::super::RequiredCrateProof;
    use super::super::crate_receipt_memos;
    use super::super::rust_crate_info_identity;
    use super::super::write_crate_info_fields;
    use super::SealedCrateFields;

    let fixture = |file: &str| {
        let source = |name| {
            AnalysisValue::artifact(AnalysisArtifact::Source(
                CanonicalLabel::parse(name).unwrap(),
            ))
        };
        let files = AnalysisDepset::new(DepsetOrder::Default, vec![source(file)], vec![]).unwrap();
        let fields = [
            (
                "aliases",
                AnalysisValue::dictionary(std::iter::empty()).unwrap(),
            ),
            ("data", AnalysisValue::depset(files)),
            ("edition", AnalysisValue::string("2024")),
            ("name", AnalysisValue::string("overlay")),
            ("output", source("@@//:output")),
            (
                "owner",
                AnalysisValue::label(CanonicalLabel::parse("@@//:owner").unwrap()),
            ),
            ("root", source("@@//:input.rs")),
            ("type", AnalysisValue::string("rlib")),
        ]
        .into_iter()
        .chain(include_cfgs.then(|| {
            (
                "cfgs",
                AnalysisValue::list(vec![
                    AnalysisValue::string("first"),
                    AnalysisValue::string("second"),
                    AnalysisValue::string("first"),
                ]),
            )
        }));
        let provider = ProviderOccurrence::new(rust_crate_info_identity(), fields)
            .with_schema_classification(true);

        let mut draft = PublishedValueArenaBuilder::new();
        let mut crate_edges = Vec::new();
        for (_, value) in provider.fields() {
            let node = draft.reserve().unwrap();
            let atom = match value.kind() {
                AnalysisValueKind::String(text) => draft.string_leaf(text).unwrap(),
                AnalysisValueKind::List(values) => {
                    let children = values
                        .iter()
                        .map(|value| {
                            let AnalysisValueKind::String(text) = value.kind() else {
                                unreachable!()
                            };
                            let leaf = draft.string_leaf(text).unwrap();
                            let id = draft.reserve().unwrap();
                            draft.set_node(id, leaf).unwrap();
                            PublishedEdge::Local(id)
                        })
                        .collect::<Vec<_>>();
                    PublishedNode::List(draft.append_edges(&children).unwrap())
                }
                AnalysisValueKind::Dictionary(entries) if entries.is_empty() => {
                    PublishedNode::Dictionary(draft.append_edges(&[]).unwrap())
                }
                AnalysisValueKind::Depset(set) => {
                    PublishedNode::Native(draft.depset_atom_borrowed(set).unwrap())
                }
                _ => PublishedNode::Native(draft.native_atom_borrowed(value).unwrap()),
            };
            draft.set_node(node, atom).unwrap();
            crate_edges.push(PublishedEdge::Local(node));
        }
        let data_slot = provider.fields().get_index_of("data").unwrap();
        let PublishedEdge::Local(data) = crate_edges[data_slot] else {
            unreachable!()
        };
        let aliases_slot = provider.fields().get_index_of("aliases").unwrap();
        let PublishedEdge::Local(aliases) = crate_edges[aliases_slot] else {
            unreachable!()
        };
        let crate_values = draft.append_edges(&crate_edges).unwrap();
        let root = draft.reserve().unwrap();
        draft
            .set_node(
                root,
                PublishedNode::Provider(PublishedProvider {
                    identity: provider.identity().clone().into(),
                    has_schema: true,
                    names: provider
                        .fields()
                        .keys()
                        .cloned()
                        .collect::<Arc<[_]>>()
                        .into(),
                    values: crate_values,
                    files_to_run: None,
                }),
            )
            .unwrap();

        let none = draft.reserve().unwrap();
        let atom = draft.none_leaf().unwrap();
        draft.set_node(none, atom).unwrap();
        let metadata = ProviderIdentity::user(
            slug_build_api_v2::ProviderId::new(PROVIDERS_SOURCE, "DepInfo").unwrap(),
        );
        let (_, names) = schema(&metadata).unwrap();
        let mut inputs = vec![PublishedEdge::Local(data); names.len()];
        inputs[0] = PublishedEdge::Local(none);
        let values = draft.append_edges(&inputs).unwrap();
        let donor = draft.reserve().unwrap();
        draft
            .set_node(
                donor,
                PublishedNode::Provider(PublishedProvider {
                    identity: metadata.into(),
                    has_schema: true,
                    names: names
                        .iter()
                        .map(|&name| compact_str::CompactString::from(name))
                        .collect::<Arc<[_]>>()
                        .into(),
                    values,
                    files_to_run: None,
                }),
            )
            .unwrap();
        let arena = seal_test_rows(draft, donor);
        let aliases = AnalysisValue::with_original_origin(
            provider.fields().get("aliases").unwrap().clone(),
            arena.value(aliases).unwrap(),
        )
        .unwrap();
        let provider = arena
            .value(root)
            .unwrap()
            .project_provider(provider.fields().iter().zip(&crate_edges).map(
                |((name, value), &edge)| {
                    let value = match name.as_str() {
                        "aliases" => aliases.clone(),
                        "cfgs" => AnalysisValue::with_original_origin(
                            value.clone(),
                            arena.resolve(edge).unwrap(),
                        )
                        .unwrap(),
                        _ => value.clone(),
                    };
                    (name.clone(), value)
                },
            ))
            .unwrap();
        (
            provider,
            arena.value(donor).unwrap(),
            arena.value(data).unwrap(),
        )
    };

    let (exact, donor, data) = fixture("@@//:a");
    let (alternate, _, foreign) = fixture("@@//:b");
    assert!(!data.same_original(&foreign));
    let raw_key = |value: &PublishedValueRef| {
        value
            .arena()
            .originals()
            .anchored_occurrence(value.original_slot().unwrap())
    };
    assert_eq!(raw_key(&data), raw_key(&foreign));

    let mut configurations = ReceiptConfigurations::default();
    let mut artifact_depsets = ArtifactDepsets::new().unwrap();
    let (mut collections, mut schemas) = crate_receipt_memos().unwrap();
    let mut fields = SealedCrateFields::default();
    let mut required = GraphReceiptWriter::new(
        GraphReceiptVerb::Cquery,
        CRATE_INFO_FIELD_SECTION,
        GraphReceiptLimits::new(2, 512, 8192, 12),
    )
    .unwrap();
    let mut links = None;
    for (node, provider) in [(3, &exact), (4, &alternate)] {
        let mut proof = RequiredCrateProof::default();
        required
            .record(1, |row| {
                write_slot_fields(row, node, 0, |value| {
                    write_crate_info_fields(
                        value,
                        provider,
                        &mut configurations,
                        &mut artifact_depsets,
                        &mut collections,
                        &mut schemas,
                        &mut fields,
                        &mut proof,
                    )
                })
            })
            .unwrap();
        if node == 3 {
            assert!(proof.links.shell());
            assert_eq!(proof.links.cfgs(), include_cfgs);
            assert!(matches!(
                proof.links.field("aliases"),
                Some(CratePriorField::RequiredOriginal)
            ));
            links = Some(SelectedCrateLinks {
                coordinate: (node, 0),
                provider,
                links: proof.links,
            });
        }
    }
    let links = links.unwrap();
    let required = required.finish().unwrap();
    let mut originals = fields.0.unwrap();
    originals
        .resolver
        .open_reserved_ordinal_prefix(CC_ORIGINALS)
        .unwrap();
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Cquery,
        "crate_overlay",
        GraphReceiptLimits::new(4, 8192, 65_536, 12),
    )
    .unwrap();
    let mut joint = CcInfos::new().unwrap();
    let mut budget = (8192, 65_536);
    assert_eq!(
        joint
            .write_selected(
                &mut originals,
                &mut writer,
                &mut configurations,
                &mut budget,
                (2, 0),
                &donor
            )
            .unwrap(),
        Ok(()),
    );
    let work = joint.begin_terminal_shape_work(1024);
    let committed = joint.definition_count();
    joint.definition_limit = committed;
    assert_eq!(
        joint
            .write_selected(
                &mut originals,
                &mut writer,
                &mut configurations,
                &mut budget,
                (3, 0),
                exact.original_origin().unwrap(),
            )
            .unwrap(),
        Err(DEFINITION_LIMIT),
    );
    let checkpoint = originals.resolver.ordinal_checkpoint();
    let before = writer.finished_usage().unwrap();
    let foreign_provider = exact.clone();
    for (coordinate, candidate, evidence) in [
        ((3, 0), &exact, None),
        ((4, 0), &exact, Some(&links)),
        ((3, 0), &foreign_provider, Some(&links)),
    ] {
        // Missing proof, a different coordinate, or a separately owned view.
        assert_eq!(
            joint
                .write_required_crate_overlay(
                    &mut originals,
                    &mut writer,
                    &mut budget,
                    coordinate,
                    candidate,
                    &required.sha256,
                    evidence,
                )
                .unwrap(),
            Err(DEFINITION_LIMIT),
        );
        assert_eq!(writer.finished_usage().unwrap(), before);
    }
    assert_eq!(
        joint
            .write_required_crate_overlay(
                &mut originals,
                &mut writer,
                &mut budget,
                (4, 0),
                &alternate,
                &required.sha256,
                Some(&links),
            )
            .unwrap(),
        Err(DEFINITION_LIMIT),
    );
    assert_eq!(writer.finished_usage().unwrap(), before);
    let source_balance = originals.resolver.remaining_work();
    let capture = |joint: &CcInfos,
                   originals: &mut Originals,
                   writer: &mut GraphReceiptWriter,
                   budget: &mut (usize, usize)| {
        joint
            .write_required_crate_overlay(
                originals,
                writer,
                budget,
                (3, 0),
                &exact,
                &required.sha256,
                Some(&links),
            )
            .unwrap()
    };
    let initial = joint.work.get();
    let prior_wire_budget = budget;
    assert_eq!(
        capture(&joint, &mut originals, &mut writer, &mut budget),
        Err(DEFINITION_LIMIT),
    );
    assert!(joint.work.get() < initial);
    assert_eq!(writer.finished_usage().unwrap(), before);
    assert_eq!(budget, prior_wire_budget);
    assert_eq!(originals.resolver.remaining_work(), source_balance);
    assert_eq!(originals.resolver.ordinal_checkpoint(), checkpoint);

    let crate_root = exact.original_origin().unwrap();
    let Some(Form::Edges(_, range, _)) = form(crate_root).unwrap() else {
        unreachable!();
    };
    let edges = crate_root.arena().edges(range).unwrap();
    let required_leaves = exact
        .fields()
        .iter()
        .zip(edges.iter())
        .filter_map(|((name, value), edge)| {
            required_crate_leaf(name, value).map(|_| crate_root.arena().resolve(edge).unwrap())
        })
        .collect::<Vec<_>>();
    assert!(!required_leaves.is_empty());
    for value in &required_leaves {
        assert!(originals.resolver.identify(value).unwrap().is_some());
    }
    let mut cfgs_work = 0;
    if let Some(field) = exact.field("cfgs") {
        let root = field.original_origin().unwrap();
        let foreign = alternate.field("cfgs").unwrap().original_origin().unwrap();
        assert_eq!(raw_key(root), raw_key(foreign));
        #[cfg(feature = "installed-cquery-diagnostic")]
        {
            let checkpoint = originals.ordinal_checkpoint();
            let source_work = originals.resolver.remaining_work();
            let old_work = joint.work.replace(16_384);
            let mut census = CrateOverlayCensus::default();
            assert_eq!(
                joint
                    .try_crate_overlay(
                        OverlayOriginals::Writable(&mut originals),
                        CrateOverlayOutput::Writer(&mut writer),
                        &mut budget,
                        (3, 0),
                        &exact,
                        &required.sha256,
                        Some(&links),
                        Some(true),
                        None,
                        Some(&mut census),
                        #[cfg(feature = "native-probe-observer")]
                        None,
                    )
                    .unwrap(),
                Err(CrateOverlayRefusal::OtherFieldsProved),
            );
            let (coordinate, start_work) = census.cfgs_root_probe.take().unwrap();
            assert_eq!(coordinate, (3, 0));
            assert!(start_work > joint.work.get());
            assert_eq!(census.cfgs_alias_missing, [1, 0]);
            let slot = census.cfgs_root_slot.as_ref().unwrap();
            assert_eq!(slot.members, 3);
            assert_eq!(slot.slot, "resolved_other");
            assert_eq!(slot.committed_empty_list, None);
            assert!(slot.work > 0);
            assert_eq!(originals.ordinal_checkpoint(), checkpoint);
            assert_eq!(originals.resolver.remaining_work(), source_work);
            assert_eq!(writer.finished_usage().unwrap(), before);
            assert_eq!(budget, prior_wire_budget);
            joint.work.set(old_work);
            assert_eq!(census.cfgs_root_definition_missing, None);

            // Without the donor's exact data definition, only the diagnostic
            // records the later miss. The original root refusal still wins.
            let mut absent_definition = CcInfos::new().unwrap();
            let mut census = CrateOverlayCensus::default();
            let mut residual = (1024, 8192);
            assert_eq!(
                absent_definition
                    .with_inherited_definitions(&mut residual, InheritedDefinitionPass::BeforeSource, |joint, indexed, residual| {
                        let frozen = originals.resolver.inherited_frozen_aliases(&mut residual.0);
                        joint.write_inherited_crate_from_residual(
                            indexed,
                            &frozen,
                            &mut writer,
                            residual,
                            (0, 0),
                            &required.sha256,
                            &links,
                            Some(&mut census),
                            #[cfg(feature = "native-probe-observer")]
                            None,
                        )
                    })
                    .unwrap(),
                Err(CrateOverlayRefusal::AliasMissing),
            );
            assert_eq!(
                census
                    .cfgs_root_followup
                    .map(|[node, slot, _, guard]| [node, slot, guard]),
                Some([3, 0, CrateOverlayRefusal::DefinitionMissing as usize]),
            );
            assert_eq!(census.cfgs_root_definition_missing, Some([4, 5])); // data, native depset
            assert!(
                census
                    .definition_misses
                    .iter()
                    .flatten()
                    .all(|&count| count == 0)
            );
            assert_eq!(originals.ordinal_checkpoint(), checkpoint);
            assert_eq!(originals.resolver.remaining_work(), source_work);
            assert_eq!(writer.finished_usage().unwrap(), before);
        }
        #[cfg(feature = "installed-cquery-diagnostic")]
        let mut census = CrateOverlayCensus::default();
        let inspect = |originals: &Originals, candidate: &PublishedValueRef| {
            joint
                .inherited_crate_cfgs(
                    &originals.resolver,
                    None,
                    field,
                    candidate,
                    #[cfg(feature = "installed-cquery-diagnostic")]
                    Some(&mut census),
                    #[cfg(feature = "installed-cquery-diagnostic")]
                    None,
                )
                .unwrap()
        };
        #[cfg(feature = "installed-cquery-diagnostic")]
        let mut inspect = inspect;
        assert_eq!(
            inspect(&originals, foreign),
            Err(CrateOverlayRefusal::Evidence)
        );
        assert_eq!(
            inspect(&originals, root),
            Err(CrateOverlayRefusal::AliasMissing)
        );
        let root_alias = originals
            .resolver
            .identify(root)
            .unwrap()
            .unwrap()
            .ordinal();
        assert_eq!(
            inspect(&originals, root),
            Err(CrateOverlayRefusal::AliasMissing)
        );
        #[cfg(feature = "installed-cquery-diagnostic")]
        assert_eq!(census.cfgs_alias_missing, [1, 1]);
        let PublishedNode::List(range) = root.node() else {
            unreachable!()
        };
        let members = root.arena().edges(*range).unwrap();
        let mut committed = vec![root_alias];
        for edge in members.iter() {
            let item = root.arena().resolve(edge).unwrap();
            committed.push(
                originals
                    .resolver
                    .identify(&item)
                    .unwrap()
                    .unwrap()
                    .ordinal(),
            );
        }
        assert_eq!(committed.len(), 4);
        assert_ne!(committed[1], committed[3]); // Same text, independent originals.
        let mut expected = Sha256::new();
        expected.update(b"slug-cquery-crate-cfgs-aliases-v1\0");
        expected.update(3u64.to_be_bytes());
        for alias in &committed[1..] {
            expected.update(alias.to_be_bytes());
        }
        let previous = joint.work.replace(1024);
        assert_eq!(
            joint
                .inherited_crate_cfgs(
                    &originals.resolver,
                    None,
                    field,
                    root,
                    #[cfg(feature = "installed-cquery-diagnostic")]
                    None,
                    #[cfg(feature = "installed-cquery-diagnostic")]
                    None,
                )
                .unwrap(),
            Ok(InheritedCollectionAliases {
                alias: committed[0],
                member_aliases: expected.finalize().into()
            }),
        );
        cfgs_work = 1024 - joint.work.replace(previous);
        let missing = Hashed::new(Node::Sealed(root.identity()));
        assert!(
            joint
                .nodes
                .find_hashed_bounded(
                    missing.hash(),
                    |candidate| Ok(candidate == missing.key()),
                    &mut |work, _| {
                        cfgs_work += work;
                        Ok::<(), &'static str>(())
                    },
                )
                .unwrap()
                .is_none()
        );
        for body in [["first", "edited", "first"], ["second", "first", "first"]] {
            // The frozen origin rejects both changed bytes and reordered values.
            let values = body
                .into_iter()
                .map(AnalysisValue::string)
                .collect::<Vec<_>>();
            assert!(
                AnalysisValue::with_original_origin(AnalysisValue::list(values), root.clone(),)
                    .is_err()
            );
        }
    }
    let source_balance = originals.resolver.remaining_work();
    let source_ordinals = originals.resolver.ordinal_checkpoint();
    assert!(source_ordinals > checkpoint);

    // The donor committed the data descriptor in the baseline index.
    // Independently quote its controls and equality probe for the exact
    // inherited proof boundary below.
    let key = Hashed::new(Node::Sealed(data.identity()));
    let mut definition_work = 0;
    assert!(
        joint
            .nodes
            .find_hashed_bounded(
                key.hash(),
                |candidate| Ok(candidate == key.key()),
                &mut |work, bytes| {
                    assert_eq!(bytes, 0);
                    definition_work += work;
                    Ok::<(), &'static str>(())
                },
            )
            .unwrap()
            .is_some()
    );
    assert!(definition_work > 1);

    // Count one shape check for the provider, two per field, and one
    // descriptor read plus the actual committed lookup per required leaf.
    let mut exact_work =
        1 + 2 * exact.fields().len() + required_leaves.len() + definition_work + cfgs_work;
    for value in &required_leaves {
        assert!(
            originals
                .resolver
                .existing_resolved_ordinal_with_work(value, |work| {
                    exact_work += work;
                    Ok(())
                })
                .unwrap()
                .is_some()
        );
    }
    if !include_cfgs {
        joint.work.set(exact_work - 1);
        assert_eq!(
            capture(&joint, &mut originals, &mut writer, &mut budget),
            Err(DEFINITION_LIMIT),
        );
        assert_eq!(joint.work.get(), 0);
    }
    assert_eq!(writer.finished_usage().unwrap(), before);
    assert_eq!(budget, prior_wire_budget);
    assert_eq!(originals.resolver.remaining_work(), source_balance);
    assert_eq!(originals.resolver.ordinal_checkpoint(), source_ordinals);
    joint.finish_terminal_shape_work(1024, work);

    if !include_cfgs {
        let fresh_packed = || {
            GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "crate_overlay_exact_wire",
                GraphReceiptLimits::new(1, 8192, 65_536, 12),
            )
            .unwrap()
        };
        let packed_quote = (6, 81 + 5 * exact.fields().len());
        let balance = joint.work.get();
        let mut capture_packed =
            |originals: &mut Originals,
             writer: &mut GraphReceiptWriter,
             remaining: &mut (usize, usize)| {
                let previous = joint.begin_terminal_shape_work(MAX_WORK);
                let result = capture(&joint, originals, writer, remaining);
                joint.finish_terminal_shape_work(MAX_WORK, previous);
                result
            };
        for (visits, bytes) in [
            (packed_quote.0 - 1, packed_quote.1),
            (packed_quote.0, packed_quote.1 - 1),
        ] {
            let mut refused = fresh_packed();
            assert_eq!(
                capture_packed(&mut originals, &mut refused, &mut (visits, bytes)),
                Err(DEFINITION_LIMIT),
            );
            assert_eq!(refused.finish().unwrap(), fresh_packed().finish().unwrap());
        }

        let mut packed = fresh_packed();
        let mut exact_wire = packed_quote;
        assert_eq!(
            capture_packed(&mut originals, &mut packed, &mut exact_wire),
            Ok(()),
        );
        assert_eq!(exact_wire, (0, 0));

        // Independently assemble the legacy field semantics in the new wire
        // order. The versioned frame intentionally has its own digest.
        let mut body = required.sha256.to_vec();
        let Some(Form::Edges(_, _, Some(populated))) = form(crate_root).unwrap() else {
            unreachable!();
        };
        for word in [u32::MAX, populated, exact.fields().len() as u32] {
            body.extend(word.to_be_bytes());
        }
        for (position, ((name, field), edge)) in exact.fields().iter().zip(edges.iter()).enumerate()
        {
            let child = crate_root.arena().resolve(edge).unwrap();
            let (tag, word) = match links.links.field(name) {
                Some(CratePriorField::RequiredOriginal) => (3, position as u32),
                Some(CratePriorField::SelectedSource) => (4, position as u32),
                None if required_crate_leaf(name, field).is_some() => {
                    let alias = originals
                        .resolver
                        .existing_resolved_ordinal(&child)
                        .unwrap();
                    (1, alias.ordinal())
                }
                None => (
                    2,
                    joint
                        .definition_index(Node::Sealed(child.identity()))
                        .unwrap()
                        .unwrap() as u32,
                ),
            };
            body.push(tag);
            body.extend(word.to_be_bytes());
        }
        let mut expected = fresh_packed();
        let mut expected_wire = packed_quote;
        expected
            .try_supplement_within(25, &mut expected_wire, |row| {
                write_slot_fields(row, 3, 0, |value| value.bytes(&body))
            })
            .unwrap()
            .unwrap();
        assert_eq!(packed.finish().unwrap(), expected.finish().unwrap());
        assert_eq!(originals.resolver.remaining_work(), source_balance);
        assert_eq!(originals.resolver.ordinal_checkpoint(), source_ordinals);
        assert_eq!(joint.definition_count(), committed);
        assert_eq!(joint.work.get(), balance);
    }

    // A closed legacy loan has no authority to run the frame. The fallback
    // can spend the exact shape and wire cost while leaving Source headroom
    // whole in both section dimensions and leaving other frontiers intact.
    let quote = (
        10 + exact.fields().len(),
        96 + 14 * exact.fields().len() + 32 * usize::from(include_cfgs),
    );
    let exact_total = (exact_work + quote.0, quote.1);
    let usage = writer.finished_usage().unwrap();
    let source = (
        writer.visit_usage().1 - usage.0 - quote.0,
        writer.encoded_byte_usage().1 - usage.1 - quote.1,
    );
    assert_eq!(
        super::super::terminal_dep_info_visit_budget(exact_total.0, writer.visit_usage()),
        (exact_total.0, 0),
    );
    #[cfg(feature = "installed-cquery-diagnostic")]
    {
        // This fixture's ordinary provider is fully admissible below. Even
        // when the read-only sink reaches that boundary, it admits no row.
        let mut dry = quote;
        let mut available = exact_total;
        joint.with_inherited_definitions(&mut available, InheritedDefinitionPass::BeforeSource, |joint, indexed, residual| {
            let frozen = originals.resolver.inherited_frozen_aliases(&mut residual.0);
            let prior = joint.work.replace(exact_work);
            let outcome = joint.try_crate_overlay(
                OverlayOriginals::ReadOnly(&frozen),
                CrateOverlayOutput::Discard,
                &mut dry,
                (3, 0),
                &exact,
                &required.sha256,
                Some(&links),
                include_cfgs.then_some(true),
                indexed,
                None,
                #[cfg(feature = "native-probe-observer")]
                None,
            );
            joint.work.set(prior);
            assert_eq!(outcome.unwrap(), Err(CrateOverlayRefusal::OtherFieldsProved));
        });
        assert_eq!(dry, quote);
        assert_eq!(writer.finished_usage().unwrap(), usage);
        assert_eq!(originals.resolver.remaining_work(), source_balance);
        assert_eq!(originals.resolver.ordinal_checkpoint(), source_ordinals);
    }
    let mut trial = |residual: &mut (usize, usize), source: (usize, usize)| {
        joint.with_inherited_definitions(residual, InheritedDefinitionPass::BeforeSource, |joint, indexed, residual| {
            // This small exact shape stays on the bounded-only fallback.
            assert!(indexed.is_none());
            let frozen = originals.resolver.inherited_frozen_aliases(&mut residual.0);
            joint
                .write_inherited_crate_from_residual(
                    indexed,
                    &frozen,
                    &mut writer,
                    residual,
                    source,
                    &required.sha256,
                    &links,
                    #[cfg(feature = "installed-cquery-diagnostic")]
                    None,
                    #[cfg(all(
                        feature = "installed-cquery-diagnostic",
                        feature = "native-probe-observer"
                    ))]
                    None,
                )
                .unwrap()
        })
    };
    for (larger, refusal) in [
        ((source.0 + 1, source.1), CrateOverlayRefusal::VisitQuote),
        ((source.0, source.1 + 1), CrateOverlayRefusal::ByteQuote),
    ] {
        let mut residual = exact_total;
        assert_eq!(trial(&mut residual, larger), Err(refusal));
        // A cfgs frame can discover that the extra bytes are needed only
        // after the exact committed-definition lookup.
        if include_cfgs && refusal == CrateOverlayRefusal::ByteQuote {
            assert!(residual.0 < exact_total.0);
            assert_eq!(residual.1, exact_total.1);
        } else {
            assert_eq!(residual, exact_total);
        }
    }
    let mut short = (exact_total.0 - 1, exact_total.1);
    assert_eq!(
        trial(&mut short, source),
        Err(CrateOverlayRefusal::AliasWork)
    );
    assert_eq!(short, quote);
    let mut one_short_byte = (exact_total.0, exact_total.1 - 1);
    assert_eq!(
        trial(&mut one_short_byte, source),
        Err(CrateOverlayRefusal::ByteQuote)
    );
    assert_eq!(one_short_byte.1, exact_total.1 - 1);
    assert_eq!(one_short_byte.0 < exact_total.0, include_cfgs);
    let mut residual = exact_total;
    assert_eq!(trial(&mut residual, source), Ok(()));
    assert_eq!(residual, (0, 0));
    assert_eq!(
        writer.finished_usage().unwrap(),
        (usage.0 + quote.0, usage.1 + quote.1)
    );
    assert_eq!(originals.resolver.remaining_work(), source_balance);
    assert_eq!(originals.resolver.ordinal_checkpoint(), source_ordinals);
    assert_eq!(joint.definition_count(), committed);
}

#[test]
fn certified_dense_native_file_sets_skip_only_redundant_shape_work() {
    use std::sync::Arc;

    use slug_build_api_v2::ActionOutput;
    use slug_build_api_v2::AnalysisConfiguredTargetKey;
    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::AnalysisDepsetGraphInput;
    use slug_build_api_v2::AnalysisDepsetGraphNode;
    use slug_build_api_v2::AnalysisDepsetGraphRow;
    use slug_build_api_v2::AnalysisDepsetOccurrence;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::WorkspaceStatusArtifacts;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedProvider;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_workspace_v2::NormalizedAbsolutePath;

    const WIDTH: usize = 64;
    let root = crate::runtime::configured_output::test_root();
    let configuration = root.configuration().canonical_bytes_backing().clone();
    let owner = AnalysisConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:owner").unwrap(),
        configuration.clone(),
    );
    let files = (0..WIDTH)
        .map(|index| {
            AnalysisValue::artifact(AnalysisArtifact::Derived {
                owner: owner.clone(),
                output: ActionOutput::new(
                    root.clone(),
                    format!("file{index}"),
                    ActionOutputKind::File,
                ),
            })
        })
        .collect::<Vec<_>>();
    let dense = |leaves: &[AnalysisValue], inspected| {
        let successors = leaves
            .iter()
            .cloned()
            .map(AnalysisDepsetGraphInput::Direct)
            .collect();
        AnalysisDepset::from_local_graph(vec![
            AnalysisDepsetGraphNode::new(
                AnalysisDepsetOccurrence::new(),
                DepsetOrder::Default,
                1,
                AnalysisDepsetGraphRow::Successors(successors),
            )
            .with_evaluator_file_successors(inspected),
        ])
        .unwrap()
        .pop()
        .unwrap()
    };
    let checked = dense(&files, true);
    let ordinary = dense(&files, false);
    assert!(checked.has_certified_direct_file_leaves());
    assert!(ordinary.has_implicit_direct_successors());
    assert!(!ordinary.has_certified_direct_file_leaves());

    let write = |set: &AnalysisDepset, allowance, admit_configuration| {
        let mut draft = PublishedValueArenaBuilder::new();
        let none = draft.reserve().unwrap();
        let leaf = draft.none_leaf().unwrap();
        draft.set_node(none, leaf).unwrap();
        let file_set = draft.reserve().unwrap();
        let atom = draft.depset_atom_borrowed(set).unwrap();
        draft
            .set_node(file_set, PublishedNode::Native(atom))
            .unwrap();
        let provider = draft.reserve().unwrap();
        let identity =
            ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, "DepInfo").unwrap());
        let (_, names) = schema(&identity).unwrap();
        let mut edges = [PublishedEdge::Local(file_set); 10];
        edges[0] = PublishedEdge::Local(none);
        let edges = draft.append_edges(&edges).unwrap();
        draft
            .set_node(
                provider,
                PublishedNode::Provider(PublishedProvider {
                    identity: identity.into(),
                    has_schema: true,
                    names: names
                        .iter()
                        .map(|&name| compact_str::CompactString::from(name))
                        .collect::<Arc<[_]>>()
                        .into(),
                    values: edges,
                    files_to_run: None,
                }),
            )
            .unwrap();
        let arena = seal_test_rows(draft, provider);
        let mut configurations = ReceiptConfigurations::default();
        if admit_configuration {
            configurations.register(&configuration).unwrap();
        }
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "native_direct_file_test",
            GraphReceiptLimits::new(1, 8192, 65_536, 12),
        )
        .unwrap();
        let mut joint = CcInfos::new().unwrap();
        joint.work.set(allowance);
        let result = joint
            .write_selected(
                &mut Originals::new().unwrap(),
                &mut writer,
                &mut configurations,
                &mut (8192, 65_536),
                (7, 2),
                &arena.value(provider).unwrap(),
            )
            .unwrap();
        (
            result,
            allowance - joint.work.get(),
            writer.finish().unwrap(),
        )
    };

    let (trusted, work, wire) = write(&checked, MAX_WORK, true);
    let (raw, raw_work, raw_wire) = write(&ordinary, MAX_WORK, true);
    assert_eq!(trusted, Ok(()));
    assert_eq!(raw, Ok(()));
    assert_eq!(wire, raw_wire);
    assert_eq!(raw_work - work, WIDTH);
    assert_eq!(write(&checked, work, true).0, Ok(()));
    assert_eq!(write(&ordinary, work, true).0, Err(WALK_WORK));
    assert_eq!(
        write(&checked, work, false).0,
        Err(CC_INFO_CONFIGURATION_UNAVAILABLE)
    );

    let status = WorkspaceStatusArtifacts::new(NormalizedAbsolutePath::new("/workspace").unwrap());
    let foreign = dense(
        &[AnalysisValue::artifact(AnalysisArtifact::WorkspaceStatus(
            status.stable().clone(),
        ))],
        true,
    );
    assert!(!foreign.has_certified_direct_file_leaves());
    assert_eq!(write(&foreign, MAX_WORK, true).0, Err(UNADMITTED));
}

#[test]
fn original_occurrence_omissions_distinguish_each_admission_bank() {
    for (limit, reason) in [
        ("work", "cc_info_occurrence_work_limit"),
        ("bytes", "cc_info_occurrence_byte_limit"),
        ("arenas", "cc_info_occurrence_arena_limit"),
        ("entries", "cc_info_occurrence_ordinal_limit"),
        ("slots", "cc_info_occurrence_slot_limit"),
        ("other", "cc_info_occurrence_table_limit"),
    ] {
        let actual = occurrence_limit_reason(&format!("receipt original occurrence {limit}"));
        assert_eq!(actual, reason);
        assert!(actual.len() <= 48);
        assert_eq!(
            FAILED_FRAME_REASONS[failed_frame_reason(actual, false)],
            "occurrence_limit"
        );
    }
    for (reason, expected) in [
        (DEFINITION_LIMIT, "definition_limit"),
        (WALK_WORK, "traversal_limit"),
        (UNADMITTED, "unsupported"),
        ("cc_info_occurrence_unavailable", "other"),
    ] {
        assert_eq!(
            FAILED_FRAME_REASONS[failed_frame_reason(reason, false)],
            expected
        );
    }
}

#[cfg(test)]
#[test]
fn joint_definition_storage_keeps_exact_keys_through_the_late_index_frontier() {
    type LegacyDefinitions = SmallMap<Node, [u32; 2]>;

    let capacity = definition_capacity(MAX_NODES);
    assert!(capacity > 7_168);
    assert!(check_definition_scratch(capacity).is_ok());
    assert!(check_definition_scratch(capacity + 1).is_err());
    let old = LegacyDefinitions::storage_bytes_for_capacity(capacity).unwrap();
    let compact = Definitions::storage_bytes_for_capacity(capacity).unwrap()
        + capacity * size_of::<Definition>()
        + size_of::<Vec<Definition>>();
    assert!(compact < old);
    let mut build_info = Definition::new(Some(17), None).unwrap();
    build_info.set_build_info_link(MAX_DEFINITION_ROWS as u16);
    assert_eq!(build_info.alias(), Some(17));
    assert_eq!(build_info.depset(), None);
    assert!(!build_info.group_members_proved());
    assert_eq!(build_info.build_info_link(), MAX_DEFINITION_ROWS as u16);

    let empty_header = || CcHeaderInfo::create(Default::default(), false, &[]).unwrap();
    let first = Node::Header(empty_header());
    let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
    assert_eq!(joint.add(first.clone()), Ok(0));
    for index in 1..MAX_NODES {
        assert_eq!(joint.add(Node::Header(empty_header())), Ok(index as u32));
    }
    assert_eq!(joint.add(first.clone()), Ok(0));
    assert_eq!(
        joint.add(Node::Header(empty_header())),
        Err(DEFINITION_LIMIT)
    );
    joint.open_rust_definition_suffix().unwrap();
    assert_eq!(joint.definition_limit, 6_144);
    for index in MAX_NODES..PRIMARY_LATE_DEFINITIONS {
        assert_eq!(joint.add(Node::Header(empty_header())), Ok(index as u32));
    }
    assert_eq!(
        joint.add(Node::Header(empty_header())),
        Err(DEFINITION_LIMIT)
    );
    assert!(joint.open_remaining_rust_definitions());
    for index in PRIMARY_LATE_DEFINITIONS..capacity {
        assert_eq!(joint.add(Node::Header(empty_header())), Ok(index as u32));
    }
    assert_eq!(joint.add(first), Ok(0));
    assert_eq!(joint.ordinals.len(), capacity);
    assert_eq!(
        joint.add(Node::Header(empty_header())),
        Err(DEFINITION_LIMIT)
    );
    assert_eq!(joint.late_rust_shape().unwrap().1.rebuilt, 0);
}

#[cfg(test)]
#[test]
fn inherited_rustc_env_preserves_ordered_frozen_aliases_and_packed_wire() {
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    let mut draft = PublishedValueArenaBuilder::new();
    let mut text_leaf = |text: &str| {
        let id = draft.reserve().unwrap();
        let leaf = draft.string_leaf(text).unwrap();
        draft.set_node(id, leaf).unwrap();
        id
    };
    let key_a = text_leaf("A");
    let key_b = text_leaf("B");
    let value = text_leaf("same");
    let equal_text = text_leaf("same");
    let mut dictionary = |last| {
        let id = draft.reserve().unwrap();
        let edges = [
            PublishedEdge::Local(key_a), PublishedEdge::Local(value),
            PublishedEdge::Local(key_b), PublishedEdge::Local(last),
        ];
        let edges = draft.append_edges(&edges).unwrap();
        draft.set_node(id, PublishedNode::Dictionary(edges)).unwrap();
        id
    };
    let shared = dictionary(value);
    let split = dictionary(equal_text);
    let arena = seal_test_rows(draft, split);
    let shared = arena.value(shared).unwrap();
    let split = arena.value(split).unwrap();
    let projected = |keys: [&str; 2], origin: PublishedValueRef| {
        let map = AnalysisValue::dictionary(keys.map(|key| {
            (AnalysisValue::string(key), AnalysisValue::string("same"))
        })).unwrap();
        AnalysisValue::with_original_origin(map, origin)
    };
    let shared_field = projected(["A", "B"], shared.clone()).unwrap();
    let split_field = projected(["A", "B"], split.clone()).unwrap();
    assert!(projected(["B", "A"], shared.clone()).is_err());

    let joint = CcInfos::new().unwrap();
    let mut originals = Originals::new().unwrap();
    let inspect = |originals: &Originals, field, origin, work| {
        joint.work.set(work);
        joint.inherited_crate_env(
            &originals.resolver, None, field, origin,
            #[cfg(feature = "installed-cquery-diagnostic")]
            None,
        ).unwrap()
    };
    assert_eq!(inspect(&originals, &shared_field, &split, 4096), Err(CrateOverlayRefusal::Evidence));
    assert_eq!(inspect(&originals, &shared_field, &shared, 4096), Err(CrateOverlayRefusal::AliasMissing));
    let shared_alias = originals.resolver.identify(&shared).unwrap().unwrap().ordinal();
    let split_alias = originals.resolver.identify(&split).unwrap().unwrap().ordinal();
    let checkpoint = originals.ordinal_checkpoint();
    assert_eq!(inspect(&originals, &shared_field, &shared, 4096), Err(CrateOverlayRefusal::AliasMissing));
    assert_eq!(originals.ordinal_checkpoint(), checkpoint);
    let children = [key_a, key_b, value, equal_text].map(|id| {
        let child = arena.value(id).unwrap();
        originals.resolver.identify(&child).unwrap().unwrap().ordinal()
    });
    let expected = |last: u32| {
        let mut digest = Sha256::new();
        digest.update(b"slug-cquery-crate-rustc-env-aliases-v1\0");
        digest.update(2u64.to_be_bytes());
        for alias in [children[0], children[2], children[1], last] {
            digest.update(alias.to_be_bytes());
        }
        <[u8; 32]>::from(digest.finalize())
    };
    assert_ne!(children[2], children[3]);
    let proof = inspect(&originals, &shared_field, &shared, 4096).unwrap();
    let work = 4096 - joint.work.get();
    assert_eq!(proof, InheritedCollectionAliases {
        alias: shared_alias,
        member_aliases: expected(children[2]),
    });
    assert_eq!(inspect(&originals, &shared_field, &shared, work).as_ref(), Ok(&proof));
    assert!(matches!(
        inspect(&originals, &shared_field, &shared, work - 1),
        Err(CrateOverlayRefusal::AliasWork | CrateOverlayRefusal::ShapeWork)
    ));
    let split_proof = inspect(&originals, &split_field, &split, 4096).unwrap();
    assert_eq!(split_proof, InheritedCollectionAliases {
        alias: split_alias,
        member_aliases: expected(children[3]),
    });
    assert_ne!(proof.member_aliases, split_proof.member_aliases);

    let attempt = |available: (usize, usize), proof: &InheritedCollectionAliases, deferred: bool| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "rustc_env_packed_frame_unit",
            GraphReceiptLimits::new(1, 256, 8192, 12),
        ).unwrap();
        let before = writer.finished_usage().unwrap();
        let fits = PreparedCompleteCrate::streamed_collections_fit(&writer, available, 1, true).unwrap();
        let mut fields = [[REQUIRED_LEAF; 5]; RUST_CRATE_FIELDS.len()];
        fields[0] = crate_field_reference(INHERITED_RUSTC_ENV, proof.alias);
        let frame = PackedCrateShape {
            header: [u32::MAX, 1 << 17, 1],
            fields,
            collection_aliases: Some(proof.member_aliases),
            deferred_collections: DeferredCrateCollections(u8::from(deferred)),
            deferred_scalar_head: 0,
        };
        let mut budget = available;
        let outcome = frame.write(
            &mut writer, &mut budget, PACKED_PAIRED_CRATE_OVERLAY, [3, 0], &[42; 32],
        ).unwrap_or_else(Err);
        let after = writer.finished_usage().unwrap();
        assert_eq!(fits && !deferred, outcome.is_ok());
        (outcome, (after.0 - before.0, after.1 - before.1), writer.finish().unwrap().sha256)
    };
    let (outcome, exact, digest) = attempt((256, 4096), &proof, false);
    assert_eq!(outcome, Ok(()));
    assert_eq!(exact, (6, PreparedCompleteCrate::minimum_wire(1).1 + 32));
    assert_eq!(exact.0, 6);
    assert_eq!(attempt(exact, &proof, false), (Ok(()), exact, digest));
    assert_ne!(attempt(exact, &split_proof, false).2, digest);
    let deferred = attempt(exact, &proof, true);
    assert_eq!((deferred.0, deferred.1), (Err(INVALID), (0, 0)));
    assert_eq!(
        attempt((exact.0, exact.1 - 1), &proof, false).0,
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes)),
    );
    assert_eq!(attempt((exact.0, exact.1 - 1), &proof, false).1, (0, 0));
}

#[test]
fn streamed_required_plain_leaves_preserve_body_and_exact_arena() {
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::{ActionOutput, AnalysisConfiguredTargetKey};
    use slug_build_api_v2::published_value::{
        PublishedArenaIdentity, PublishedOccurrencePrefix, PublishedOriginalBinding,
        PublishedRootSlot, PublishedValueArena, PublishedValueArenaBuilder,
    };

    struct Prefix {
        arena: PublishedArenaIdentity,
        seen: u8,
    }
    impl Prefix {
        fn index(&self, value: &PublishedValueRef) -> Option<usize> {
            if value.arena().identity() != self.arena {
                return None;
            }
            value.original_slot().map(|slot| slot.index()).filter(|&index| index < 3)
        }
    }
    impl PublishedOccurrencePrefix for Prefix {
        fn resolved_omitted_occurrence(&self, value: &PublishedValueRef) -> Option<NonZeroUsize> {
            let index = self.index(value)?;
            (self.seen & (1 << index) != 0).then(|| NonZeroUsize::new(index + 1).unwrap())
        }
        fn omitted_occurrence(
            &mut self,
            value: &PublishedValueRef,
            charge: &mut dyn FnMut(usize) -> Result<(), PublishedValueError>,
        ) -> Result<NonZeroUsize, PublishedValueError> {
            let index = self.index(value).ok_or(PublishedValueError::Invalid("fixture arena"))?;
            if self.seen & (1 << index) == 0 {
                charge(1)?;
                self.seen |= 1 << index;
            }
            Ok(NonZeroUsize::new(index + 1).unwrap())
        }
    }
    #[derive(Debug)]
    struct Binding;
    impl PublishedOriginalBinding for Binding {
        fn as_any(&self) -> &dyn std::any::Any { self }
        fn root_count(&self) -> usize { 6 }
        fn imported_arenas(&self) -> &[PublishedValueArena] { &[] }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            (3..6).contains(&slot.index()).then(|| NonZeroUsize::new(slot.index() + 1).unwrap())
        }
        fn occurrence_prefix(
            &self,
            arena: &PublishedValueArena,
            admit: &mut dyn FnMut(usize, usize) -> Result<(), PublishedValueError>,
        ) -> Result<Option<Box<dyn PublishedOccurrencePrefix>>, PublishedValueError> {
            admit(1, size_of::<Prefix>())?;
            Ok(Some(Box::new(Prefix { arena: arena.identity(), seen: 0 })))
        }
    }

    let output_root = crate::runtime::configured_output::test_root();
    let owner_label = CanonicalLabel::parse("@@//:owner").unwrap();
    let owner = AnalysisConfiguredTargetKey::new(
        owner_label.clone(), output_root.configuration().canonical_bytes_backing().clone(),
    );
    let output = ActionOutput::new(output_root, "crate.rlib", ActionOutputKind::File);
    let file = AnalysisValue::artifact(AnalysisArtifact::Derived {
        owner: owner.clone(), output: output.clone(),
    });
    let label = AnalysisValue::label(owner_label);
    let fixture = || {
        let mut draft = PublishedValueArenaBuilder::new();
        let rows = [0, 1, 2, 3, 4, 5].map(|index| {
            let node = draft.reserve().unwrap();
            let body = match index {
                1 => PublishedNode::Native(draft.native_atom_borrowed(&file).unwrap()),
                2 => PublishedNode::Native(draft.native_atom_borrowed(&label).unwrap()),
                _ => draft.string_leaf("fixture").unwrap(),
            };
            draft.set_node(node, body).unwrap();
            draft.set_original_slot(node, PublishedRootSlot::new(index).unwrap()).unwrap();
            node
        });
        let arena = draft.seal(Arc::new(Binding)).unwrap();
        rows.map(|id| arena.value(id).unwrap())
    };
    let [seed, file_row, label_row, anchor, primary, incompatible] = fixture();
    let foreign = fixture()[1].clone();
    let file_body = required_crate_leaf("output", &file).unwrap();
    assert!(required_plain_leaf_matches(&file_body, &file_row).unwrap());
    assert!(required_plain_leaf_matches(&file_body, &foreign).unwrap());
    assert!(required_plain_leaf_matches(&required_crate_leaf("owner", &label).unwrap(), &label_row).unwrap());
    assert!(!required_plain_leaf_matches(&file_body, &incompatible).unwrap());
    let foreign_owner = AnalysisValue::artifact(AnalysisArtifact::Derived {
        owner: AnalysisConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:other").unwrap(), owner.configuration_backing().clone(),
        ),
        output,
    });
    assert!(!required_plain_leaf_matches(&required_crate_leaf("output", &foreign_owner).unwrap(), &file_row).unwrap());

    let run = |selected_file: &PublishedValueRef, allowance| {
        let mut resolver = SealedOccurrenceResolver::new(1, 65_536, 262_144).unwrap();
        resolver.allow_late_ordinal_suffix(1).unwrap();
        assert_eq!(resolver.identify(&seed).unwrap().unwrap().ordinal(), 0);
        assert_eq!(resolver.identify(&anchor).unwrap().unwrap().ordinal(), 1);
        let keys = [resolver.resolved_frozen_key_with_work(&primary, &mut |_| Ok(())).unwrap().unwrap()];
        let bytes = resolver.prepared_frozen_prefix_index_bytes().unwrap();
        let (prepared, prefix) = resolver.prepare_indexed_frozen_primary(&keys, &mut 2048, bytes).unwrap();
        let prefix = prefix.unwrap();
        resolver.extend_final_ordinals(12, 0, 0).unwrap();
        resolver.with_prepared_frozen_ordinal_trial(prepared, &keys, &mut 64, |_| Ok::<_, ()>(()))
            .unwrap().unwrap();
        let hints = {
            let aliases = resolver.inherited_frozen_aliases_from_prefix(&prefix).unwrap();
            [&file_row, &label_row].map(|row| {
                let (raw, ordinal, hint) = aliases.resolved_key_ordinal_and_arena_hint(row, |_| Ok(())).unwrap();
                assert_eq!((raw, ordinal), (None, None));
                hint.unwrap()
            })
        };
        let before = resolver.terminal_frontier();
        let source_work = resolver.remaining_work();
        let mut work = allowance;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut probe = PairedCrateProbe::default();
        let result = resolver.with_indexed_frozen_ordinal_stream(&prefix, |trial| {
            let output = replay_required_plain_leaf("output", &file, selected_file, DeferredScalarSlot::Omitted(hints[0]), trial, &mut work,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                &mut probe,
            )?;
            let owner = replay_required_plain_leaf("owner", &label, &label_row, DeferredScalarSlot::Omitted(hints[1]), trial, &mut work,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                &mut probe,
            )?;
            Ok([output, owner])
        }, Ok::<_, GraphReceiptError>);
        assert_eq!(resolver.remaining_work(), source_work);
        if !matches!(result, Ok(Ok(_))) {
            assert_eq!(resolver.terminal_frontier(), before);
        }
        (result, allowance - work)
    };
    assert_eq!(run(&foreign, 128).0, Ok(Err(STREAMED_SCALAR_UNAVAILABLE)));
    assert_eq!(run(&incompatible, 128).0, Ok(Err(INVALID)));
    let (success, exact) = run(&file_row, 128);
    assert_eq!(success, Ok(Ok([3, 4])));
    assert_eq!(run(&file_row, exact), (success, exact));
    let (short, _) = run(&file_row, exact - 1);
    assert!(matches!(short,
        Ok(Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)))
        | Err(PublishedValueError::Limit(_))
    ));
}

#[test]
fn streamed_resolved_required_leaves_keep_guarded_parent_and_rollback() {
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisDepset;
    use slug_build_api_v2::published_value::{PublishedEdge, PublishedProvider, PublishedValueArenaBuilder};

    use super::super::rust_crate_info_identity;

    let fixture = || {
        let mut draft = PublishedValueArenaBuilder::new();
        let prior = [0, 1, 2].map(|_| {
            let id = draft.reserve().unwrap();
            let body = draft.string_leaf("prefix").unwrap();
            draft.set_node(id, body).unwrap();
            id
        });
        let owner = CanonicalLabel::parse("@@//:owner").unwrap();
        let file = AnalysisValue::artifact(AnalysisArtifact::Source(
            CanonicalLabel::parse("@@//:output").unwrap(),
        ));
        let fields = ProviderOccurrence::new(rust_crate_info_identity(), [
            ("data", AnalysisValue::depset(AnalysisDepset::new(
                DepsetOrder::Default, vec![], vec![],
            ).unwrap())),
            ("edition", AnalysisValue::string("2024")),
            ("name", AnalysisValue::string("fixture")),
            ("output", file.clone()),
            ("owner", AnalysisValue::label(owner)),
            ("root", file),
            ("type", AnalysisValue::string("rlib")),
        ]).with_schema_classification(true);
        let field_nodes: Vec<_> = fields.fields().values().map(|value| {
            let id = draft.reserve().unwrap();
            let body = match value.kind() {
                AnalysisValueKind::String(text) => draft.string_leaf(text).unwrap(),
                AnalysisValueKind::Depset(set) => {
                    PublishedNode::Native(draft.depset_atom_borrowed(set).unwrap())
                }
                _ => PublishedNode::Native(draft.native_atom_borrowed(value).unwrap()),
            };
            draft.set_node(id, body).unwrap();
            id
        }).collect();
        let edges = field_nodes.iter().copied().map(PublishedEdge::Local).collect::<Vec<_>>();
        let values = draft.append_edges(&edges).unwrap();
        let root = draft.reserve().unwrap();
        draft.set_node(root, PublishedNode::Provider(PublishedProvider {
            identity: fields.identity().clone().into(),
            has_schema: true,
            names: fields.fields().keys().cloned().collect::<Arc<[_]>>().into(),
            values,
            files_to_run: None,
        })).unwrap();
        let arena = seal_test_rows(draft, root);
        let root = arena.value(root).unwrap();
        let provider = root.project_provider(
            fields.fields().iter().map(|(name, value)| (name.clone(), value.clone())),
        ).unwrap();
        let children = ["output", "owner"].map(|name| {
            arena.value(field_nodes[fields.fields().get_index_of(name).unwrap()]).unwrap()
        });
        (provider, root, prior.map(|id| arena.value(id).unwrap()), children)
    };
    assert!(DeferredScalarSlot::decode(DEFERRED_RESOLVED_SCALAR, 0, 1).is_err());
    let (provider, root, [seed, anchor, primary], children) = fixture();
    let (_, foreign, _, _) = fixture();
    assert!(!root.same_original(&foreign));
    let Some(Form::Edges(RUST_CRATE, _, Some(populated))) = form(&root).unwrap() else {
        panic!("complete guarded CrateInfo schema");
    };
    let run = |parent: &PublishedValueRef, allowance: usize, refuse_commit: bool| {
        let mut resolver = SealedOccurrenceResolver::new(1, 65_536, 262_144).unwrap();
        resolver.allow_late_ordinal_suffix(1).unwrap();
        assert_eq!(resolver.identify(&seed).unwrap().unwrap().ordinal(), 0);
        assert_eq!(resolver.identify(&anchor).unwrap().unwrap().ordinal(), 1);
        let keys = [resolver.resolved_frozen_key_with_work(&primary, &mut |_| Ok(())).unwrap().unwrap()];
        let bytes = resolver.prepared_frozen_prefix_index_bytes().unwrap();
        let (prepared, prefix) = resolver.prepare_indexed_frozen_primary(&keys, &mut 2048, bytes).unwrap();
        let prefix = prefix.unwrap();
        resolver.extend_final_ordinals(12, 0, 0).unwrap();
        resolver.with_prepared_frozen_ordinal_trial(prepared, &keys, &mut 64, |_| Ok::<_, ()>(()))
            .unwrap().unwrap();
        let joint = CcInfos::new().unwrap();
        let mut fields = [[REQUIRED_LEAF; 5]; RUST_CRATE_FIELDS.len()];
        let positions = ["output", "owner"].map(|name| provider.fields().get_index_of(name).unwrap());
        {
            let frozen = resolver.inherited_frozen_aliases_from_prefix(&prefix).unwrap();
            for (index, child) in children.iter().enumerate() {
                let position = positions[index];
                let mut slot = None;
                assert_eq!(
                    joint.inherited_crate_alias_or_defer(&resolver, Some(&frozen), child,
                        DeferredInheritedAlias::Scalar(&mut slot),
                        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                        None,
                    ).unwrap(),
                    Ok(None),
                );
                assert!(matches!(slot, Some(DeferredScalarSlot::Resolved)));
                let name = provider.fields().get_index(position).unwrap().0;
                let schema = RUST_CRATE_FIELDS.binary_search(&name.as_str()).unwrap() as u8;
                fields[position] = slot.unwrap().reference(schema);
            }
        }
        fields[positions[0]][1] = (positions[1] + 1) as u8;
        let mut deferred = DeferredCrateCollections::default();
        deferred.defer_scalars();
        let mut shape = PackedCrateShape {
            header: [0, populated, provider.fields().len() as u32],
            fields,
            collection_aliases: None,
            deferred_collections: deferred,
            deferred_scalar_head: (positions[0] + 1) as u8,
        };
        let before = resolver.terminal_frontier();
        let source_work = resolver.remaining_work();
        let mut work = allowance;
        #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
        let mut probe = PairedCrateProbe::default();
        let result = resolver.with_indexed_frozen_ordinal_stream(&prefix, |trial| {
            shape.admit_scalars_before(provider.fields().len(), &provider, parent, trial, &mut work,
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                &mut probe,
            )?;
            assert_eq!(shape.fields[positions[0]], crate_field_reference(INHERITED_LEAF, 3));
            assert_eq!(shape.fields[positions[1]], crate_field_reference(INHERITED_LEAF, 4));
            Ok(())
        }, |_| if refuse_commit { Err(INVALID) } else { Ok(()) });
        assert_eq!(resolver.remaining_work(), source_work);
        if !matches!(result, Ok(Ok(_))) {
            assert_eq!(resolver.terminal_frontier(), before);
        }
        (result, allowance - work)
    };
    assert_eq!(run(&foreign, 128, false).0, Ok(Err(STREAMED_SCALAR_UNAVAILABLE)));
    let (success, exact) = run(&root, 128, false);
    assert_eq!(success, Ok(Ok(())));
    assert_eq!(run(&root, exact, false), (success, exact));
    assert_eq!(run(&root, exact, true), (Ok(Err(INVALID)), exact));
    assert!(matches!(run(&root, exact - 1, false).0,
        Ok(Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)))
        | Err(PublishedValueError::Limit(_))
    ));
}

#[test]
fn streamed_crate_collections_roll_back_all_ordinals_on_late_refusal() {
    use std::sync::Arc;

    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::published_value::{PublishedProvider, PublishedValueArenaBuilder};
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    let mut builder = PublishedValueArenaBuilder::new();
    let empty = builder.append_edges(&[]).unwrap();
    let nominal = ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, "CrateInfo").unwrap());
    let rows: [_; 9] = std::array::from_fn(|index| {
        let descriptor = if index < 6 {
            builder.string_leaf("ordinal fixture").unwrap()
        } else {
            PublishedNode::Provider(PublishedProvider {
                identity: nominal.clone().into(),
                has_schema: true,
                names: Arc::<[_]>::from([]).into(),
                values: empty,
                files_to_run: None,
            })
        };
        let id = builder.reserve().unwrap();
        builder.set_node(id, descriptor).unwrap();
        id
    });
    let arena = seal_test_row_with_anchors(builder, rows.len(), rows.len() - 1);
    let [shell, foreign, missing] = [rows[6], rows[7], rows[8]].map(|id| arena.value(id).unwrap());
    let mut resolver = SealedOccurrenceResolver::new(1, 65_536, 262_144).unwrap();
    resolver.allow_late_ordinal_suffix(1).unwrap();
    for (index, &id) in rows[..2].iter().enumerate() {
        let value = arena.value(id).unwrap();
        assert_eq!(resolver.identify(&value).unwrap().unwrap().ordinal(), index as u32);
    }
    let keys: [_; 6] = std::array::from_fn(|index| {
        let value = arena.value(rows[index]).unwrap();
        resolver.resolved_frozen_key_with_work(&value, &mut |_| Ok(())).unwrap().unwrap()
    });
    let bytes = resolver.prepared_frozen_prefix_index_bytes().unwrap();
    let (primary, prefix) = resolver.prepare_indexed_frozen_primary(&keys[2..3], &mut 2048, bytes).unwrap();
    let prefix = prefix.unwrap();
    resolver.extend_final_ordinals(12, 0, 0).unwrap();
    resolver.with_prepared_frozen_ordinal_trial(primary, &keys[2..3], &mut 64, |ordinals| {
        assert_eq!(ordinals[0].ordinal(), 2);
        Ok::<_, ()>(())
    }).unwrap().unwrap();
    assert_eq!(resolver.committed_frozen_counts(), [1, 1, 1]);

    let joint = CcInfos::new().unwrap();
    let mut plan = TerminalEnvOrdinals::default();
    {
        let frozen = resolver.inherited_frozen_aliases_from_prefix(&prefix).unwrap();
        let lookup = |value: &PublishedValueRef, pending: Option<&mut TerminalEnvOrdinals>, allowance| {
            joint.work.set(allowance);
            joint.inherited_crate_alias_or_defer(
                &resolver, Some(&frozen), value,
                pending.map_or(DeferredInheritedAlias::None, DeferredInheritedAlias::Shell),
                #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
                None,
            ).unwrap()
        };
        use CrateOverlayRefusal::{AliasMissing, AliasWork};
        assert_eq!(lookup(&shell, None, 128), Err(AliasMissing));
        assert_eq!(lookup(&missing, Some(&mut plan), 128), Err(AliasMissing));
        assert_eq!(lookup(&shell, Some(&mut plan), 0), Err(AliasWork));
        assert!(plan.is_empty());
        let TerminalCrateOrdinals::Environment(env) = &mut plan.0 else { unreachable!() };
        env.proposed(keys[3], &Cell::new(128)).unwrap();
        assert_eq!(lookup(&shell, Some(&mut plan), 128), Err(AliasMissing));
        plan = TerminalEnvOrdinals::default();
        assert_eq!(lookup(&shell, Some(&mut plan), 128), Ok(None));
    }
    let TerminalCrateOrdinals::Shell(plan) = plan.0 else { panic!("exact deferred shell") };
    assert!(plan.owner.value().same_original(&shell));
    assert!(!plan.owner.value().same_original(&foreign));
    assert_eq!(resolver.committed_frozen_counts(), [1, 1, 1]);

    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Cquery,
        "crate_streamed_collections_rollback",
        GraphReceiptLimits::new(1, 256, 8192, 12),
    ).unwrap();
    let before_wire = writer.current_digest().unwrap();
    let before_ordinals = resolver.terminal_frontier();
    let (visits, bytes) = PreparedCompleteCrate::minimum_wire(3);
    for has_collection_digest in [false, true] {
        let exact_bytes = bytes + 32 * usize::from(has_collection_digest);
        for (offer, admitted) in [
            ((visits, exact_bytes), true),
            ((visits - 1, exact_bytes), false),
            ((visits, exact_bytes - 1), false),
        ] {
            assert_eq!(
                PreparedCompleteCrate::streamed_collections_fit(
                    &writer, offer, 3, has_collection_digest,
                ),
                Ok(admitted),
            );
        }
    }
    let mut scalar = DeferredCrateCollections::default();
    scalar.defer_scalars();
    assert!(scalar.has_scalars() && !scalar.has_collections());
    let mut fields = [[REQUIRED_LEAF; 5]; RUST_CRATE_FIELDS.len()];
    fields[0] = [DEFERRED_SCALAR, 0, 8, 0, 0];
    let provisional = PackedCrateShape {
        header: [0, 1 << 8, 1],
        fields,
        collection_aliases: None,
        deferred_collections: scalar,
        deferred_scalar_head: 1,
    };
    let original_offer = (visits, bytes);
    let mut offer = original_offer;
    assert_eq!(
        provisional.write(&mut writer, &mut offer, PACKED_PAIRED_CRATE_OVERLAY, [3, 0], &[42; 32]),
        Err(INVALID),
    );
    assert_eq!(offer, original_offer);
    assert_eq!(writer.current_digest().unwrap(), before_wire);
    assert_eq!(resolver.terminal_frontier(), before_ordinals);
    scalar.insert(DeferredCrateRole::Environment);
    assert!(scalar.has_collections());
    scalar.remove(DeferredCrateRole::Environment);
    scalar.finish_scalars();
    assert!(scalar.is_empty());
    let exact = (visits, bytes + 32);
    for (root, fail_srcs, mut offer, expected) in [
        (&foreign, false, exact, false),
        (&shell, true, exact, false),
        (&shell, false, (exact.0, exact.1 - 1), false),
        (&shell, false, exact, true),
    ] {
        let before_offer = offer;
        let mut roles = DeferredCrateCollections(0b111);
        roles.defer_shell();
        let body = PackedCrateShape {
            header: [u32::MAX, (1 << 17) | (1 << 18) | (1 << 21), 3],
            fields: [[REQUIRED_LEAF; 5]; RUST_CRATE_FIELDS.len()],
            collection_aliases: None,
            deferred_collections: roles,
            deferred_scalar_head: 0,
        };
        let mut work = 128;
        let result = body.write_streamed_collections(&mut resolver, &prefix, &mut writer, &mut offer,
            [3, 0], &[42; 32], |body, trial| {
                body.admit_shell(root, &plan, trial, &mut work)?;
                assert_eq!(body.header[0], 3);
                let env = trial.admit_verified_key(keys[3], &mut work).unwrap().ordinal();
                let list = trial.admit_verified_key(keys[4], &mut work).unwrap().ordinal();
                assert_eq!([env, list], [4, 5]);
                assert_eq!(trial.admit_verified_key(keys[4], &mut work).unwrap().ordinal(), list);
                let srcs = trial.admit_verified_key(keys[5], &mut work).unwrap().ordinal();
                assert_eq!(srcs, 6);
                if fail_srcs {
                    return Err(STREAMED_SRCS_UNAVAILABLE);
                }
                body.fields[0] = crate_field_reference(INHERITED_RUSTC_ENV, env);
                body.fields[1] = crate_field_reference(INHERITED_RUSTC_ENV_FILES, list);
                body.fields[2] = crate_field_reference(INHERITED_SRCS, srcs);
                let files = paired_collection_alias_digest(
                    CRATE_FILE_LIST_ALIASES_DOMAIN,
                    Some(paired_collection_aliases(None, [3; 32])),
                    [4; 32],
                );
                body.collection_aliases = Some(paired_collection_alias_digest(
                    CRATE_SRCS_ALIASES_DOMAIN, Some(files), [5; 32],
                ));
                for role in DeferredCrateRole::ORDERED {
                    assert_eq!(RUST_CRATE_FIELDS[role.schema_index()], role.field_name());
                    assert_eq!(role.field_position(body.header[1]), Ok(role as usize));
                    body.deferred_collections.remove(role);
                }
                Ok(())
            },
        );
        assert_eq!(result, Ok(expected));
        assert_eq!(work == 128, root.same_original(&foreign));
        if expected {
            assert_eq!(offer, (0, 0));
            assert_eq!(resolver.committed_frozen_counts(), [1, 1, 5]);
        } else {
            if fail_srcs || root.same_original(&foreign) {
                assert_eq!(offer, before_offer);
            } else {
                // The failed interpretation spends its actual wire allowance.
                assert!(offer.0 < before_offer.0 && offer.1 < before_offer.1);
            }
            assert_eq!(resolver.terminal_frontier(), before_ordinals);
            assert_eq!(writer.current_digest().unwrap(), before_wire);
        }
    }
    let mut legacy = GraphReceiptWriter::new(
        GraphReceiptVerb::Cquery,
        "crate_streamed_collections_rollback",
        GraphReceiptLimits::new(1, 256, 8192, 12),
    ).unwrap();
    let mut fields = [[REQUIRED_LEAF; 5]; RUST_CRATE_FIELDS.len()];
    fields[0] = crate_field_reference(INHERITED_RUSTC_ENV, 4);
    fields[1] = crate_field_reference(INHERITED_RUSTC_ENV_FILES, 5);
    fields[2] = crate_field_reference(INHERITED_SRCS, 6);
    let collection_aliases = paired_collection_alias_digest(
        CRATE_SRCS_ALIASES_DOMAIN,
        Some(paired_collection_alias_digest(
            CRATE_FILE_LIST_ALIASES_DOMAIN,
            Some(paired_collection_aliases(None, [3; 32])),
            [4; 32],
        )),
        [5; 32],
    );
    PackedCrateShape {
        header: [3, (1 << 17) | (1 << 18) | (1 << 21), 3],
        fields,
        collection_aliases: Some(collection_aliases),
        deferred_collections: DeferredCrateCollections::default(),
        deferred_scalar_head: 0,
    }.write(&mut legacy, &mut (exact.0, exact.1), PACKED_PAIRED_CRATE_OVERLAY, [3, 0], &[42; 32])
        .unwrap().unwrap();
    assert_eq!(writer.current_digest().unwrap(), legacy.current_digest().unwrap());
}

#[test]
fn packed_definition_ordinals_keep_the_existing_wire_domain() {
    let last_frozen = PACKED_FROZEN_ORIGINALS as u32 - 1;
    let last_synthetic = SYNTHETIC_ORIGINAL_BIT | (MAX_SYNTHETIC as u32 - 1);
    let last_depset = PACKED_DEPSET_OCCURRENCES as u32 - 1;
    for alias in [
        None,
        Some(0),
        Some(last_frozen),
        Some(SYNTHETIC_ORIGINAL_BIT),
        Some(last_synthetic),
    ] {
        for depset in [None, Some(0), Some(last_depset)] {
            let packed = Definition::new(alias, depset).unwrap();
            assert_eq!(packed.alias(), alias);
            assert_eq!(packed.depset(), depset);
            let mut proved = Definition(GROUP_MEMBERS_PROVED);
            proved.set_ordinals(alias, depset).unwrap();
            assert!(proved.group_members_proved());
            assert_eq!(proved.alias(), alias);
            assert_eq!(proved.depset(), depset);
        }
    }
    assert_eq!(
        Definition::new(Some(last_frozen + 1), None).err(),
        Some(INVALID)
    );
    assert_eq!(
        Definition::new(Some(last_synthetic + 1), None).err(),
        Some(INVALID)
    );
    assert_eq!(
        Definition::new(None, Some(last_depset + 1)).err(),
        Some(INVALID)
    );
}

#[test]
fn retained_suffix_wide_frozen_ordinals_keep_legacy_link_and_proof_bits() {
    for alias in [PACKED_FROZEN_ORIGINALS as u32, 22_431, 32_768, 65_536, WIDE_FROZEN_LIMIT as u32 - 1] {
        for depset in [None, Some(0), Some(PACKED_DEPSET_OCCURRENCES as u32 - 1)] {
            assert!(Definition::new(Some(alias), depset).is_err());
            let mut row = Definition(GROUP_MEMBERS_PROVED);
            row.set_retained_suffix_ordinals(Some(alias), depset).unwrap();
            assert_eq!(row.alias(), Some(alias));
            assert_eq!(row.depset(), depset);
            assert!(row.group_members_proved());
        }
    }
    let mut invalid = Definition::default();
    assert_eq!(invalid.set_retained_suffix_ordinals(Some(WIDE_FROZEN_LIMIT as u32), None), Err(INVALID));
    assert_eq!(invalid.set_retained_suffix_ordinals(Some(SYNTHETIC_ORIGINAL_BIT), None), Err(INVALID));
    let mut indexed = Definition::new(Some(15), None).unwrap();
    let link = ((BUILD_INFO_LINK_HIGH_MASK << DEPSET_BITS) | DEPSET_MASK) as u16;
    indexed.set_build_info_link(link);
    assert_ne!(indexed.0 & WIDE_FROZEN_ALIAS, 0);
    assert_eq!(indexed.build_info_link(), link);
    assert_eq!(indexed.alias(), Some(15));
    assert_eq!(indexed.depset(), None);
    assert!(!indexed.group_members_proved());
    assert_eq!(indexed.set_retained_suffix_ordinals(Some(22_431), None), Err(INVALID));
    assert_eq!(indexed.build_info_link(), link);
}

#[cfg(test)]
#[test]
fn joint_rust_definitions_open_the_paid_suffix_at_the_phase_boundary() {
    assert!(CcInfos::with_reserved_rust_definitions().is_ok());
    assert!(
        CcInfos::with_definition_frontier(MAX_NODES, definition_capacity(MAX_NODES) + 1).is_err()
    );

    let fresh = || Node::Header(CcHeaderInfo::create(Default::default(), false, &[]).unwrap());
    let repeat = fresh();
    let limit = Err("cc_info_definition_limit");
    let mut joint = CcInfos::with_definition_frontier(2, 4).unwrap();
    joint.reserve_rust_shape();
    assert_eq!(joint.add(repeat.clone()), Ok(0));
    assert_eq!(joint.add(fresh()), Ok(1));
    assert_eq!(joint.add(fresh()), limit);
    assert_eq!(joint.add(repeat.clone()), Ok(0));
    assert_eq!(joint.proof_work(), [4, 2]);

    joint.release_rust_shape();
    assert_eq!(joint.add(fresh()), limit);
    joint.open_rust_definition_suffix().unwrap();
    assert_eq!(joint.add(fresh()), Ok(2));
    assert_eq!(joint.add(fresh()), Ok(3));
    assert_eq!(joint.add(fresh()), limit);
    assert_eq!(joint.add(repeat), Ok(0));
    assert_eq!(joint.proof_work(), [9, 4]);
    assert_eq!(joint.nodes.capacity(), 2);
    assert_eq!(joint.ordinals.capacity(), 4);
}

#[cfg(test)]
#[test]
fn late_dep_info_reverse_bfs_preserves_exact_shared_definitions_under_pressure() {
    use std::any::Any;
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisDepsetOccurrence;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::published_value::PublishedDepsetInput;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedNodeId;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedProvider;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    #[derive(Debug)]
    struct SyntheticOriginals(usize);
    impl PublishedOriginalBinding for SyntheticOriginals {
        fn as_any(&self) -> &dyn Any {
            self
        }

        fn root_count(&self) -> usize {
            self.0
        }

        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }

        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            (slot.index() < self.0).then(|| NonZeroUsize::new(slot.index() + 1).unwrap())
        }
    }

    fn provider<const N: usize>(
        builder: &mut PublishedValueArenaBuilder,
        name: &str,
        fields: [&str; N],
        inputs: [PublishedNodeId; N],
    ) -> PublishedNodeId {
        let identity = ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, name).unwrap());
        let values = builder
            .append_edges(&inputs.map(PublishedEdge::Local))
            .unwrap();
        let node = builder.reserve().unwrap();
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
        node
    }

    fn depset(
        builder: &mut PublishedValueArenaBuilder,
        element: AnalysisValueType,
        inputs: &[PublishedDepsetInput],
    ) -> PublishedNodeId {
        let node = builder.reserve().unwrap();
        builder
            .set_depset(
                node,
                DepsetOrder::Default,
                element,
                0,
                AnalysisDepsetOccurrence::new(),
                inputs,
            )
            .unwrap();
        node
    }

    let mut builder = PublishedValueArenaBuilder::new();
    let none = builder.reserve().unwrap();
    let none_value = builder.none_leaf().unwrap();
    builder.set_node(none, none_value).unwrap();
    let files: [_; 16] = std::array::from_fn(|index| {
        let node = builder.reserve().unwrap();
        let label = CanonicalLabel::parse(&format!("@@//pkg:file{index}")).unwrap();
        let file = builder
            .native_atom(AnalysisValue::artifact(AnalysisArtifact::Source(label)))
            .unwrap();
        builder.set_node(node, PublishedNode::Native(file)).unwrap();
        PublishedDepsetInput::direct(PublishedEdge::Local(node))
    });
    let empty = depset(&mut builder, AnalysisValueType::Empty, &[]);
    let shared = depset(&mut builder, AnalysisValueType::Artifact, &files);
    let foreign = depset(&mut builder, AnalysisValueType::Artifact, &files);
    let opaque = provider(&mut builder, "Unadmitted", [], []);
    let invalid = depset(
        &mut builder,
        AnalysisValueType::Struct,
        &[PublishedDepsetInput::direct(PublishedEdge::Local(opaque))],
    );

    let rust_identity =
        ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, "DepInfo").unwrap());
    let fields: [&str; 10] = schema(&rust_identity).unwrap().1.try_into().unwrap();
    let rust = |builder: &mut PublishedValueArenaBuilder, files, final_set| {
        let mut inputs = [empty; 10];
        inputs[0] = none;
        inputs[6] = files;
        inputs[9] = final_set;
        provider(builder, "DepInfo", fields, inputs)
    };
    let failed = rust(&mut builder, shared, invalid);
    let parent = rust(&mut builder, shared, empty);
    let child = rust(&mut builder, shared, empty);
    let split = rust(&mut builder, foreign, empty);
    let small = rust(&mut builder, empty, empty);
    let variant =
        ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, "DepVariantInfo").unwrap());
    let variant = provider(
        &mut builder,
        "DepVariantInfo",
        schema(&variant).unwrap().1.try_into().unwrap(),
        [none, none, none, none, child],
    );
    let dependent_set = depset(
        &mut builder,
        AnalysisValueType::Struct,
        &[PublishedDepsetInput::direct(PublishedEdge::Local(variant))],
    );
    let dependent = rust(&mut builder, dependent_set, empty);
    let unsupported_dependent = rust(&mut builder, dependent_set, invalid);
    let nested_build = provider(
        &mut builder,
        "BuildInfo",
        BUILD_INFO_FIELDS,
        [empty, none, none, none, none, none, none],
    );
    let variant_id =
        ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, "DepVariantInfo").unwrap());
    let variant = provider(
        &mut builder,
        "DepVariantInfo",
        schema(&variant_id).unwrap().1.try_into().unwrap(),
        [nested_build, none, none, none, none],
    );
    let with_build = depset(
        &mut builder,
        AnalysisValueType::Struct,
        &[PublishedDepsetInput::direct(PublishedEdge::Local(variant))],
    );
    let terminal = rust(&mut builder, with_build, empty);
    // A direct missing depset cannot establish the first refusal. Its
    // descendants may fail shape or configuration before ordinal resolution.
    let output_root = crate::runtime::configured_output::test_root();
    let output_cfg = output_root
        .configuration()
        .canonical_bytes_backing()
        .clone();
    let owner_cfg: Arc<[u8]> = Arc::from(&b"other-owner"[..]);
    let derived = builder.reserve().unwrap();
    let atom = builder
        .native_atom(AnalysisValue::artifact(AnalysisArtifact::Derived {
            owner: slug_build_api_v2::AnalysisConfiguredTargetKey::new(
                CanonicalLabel::parse("@@//:owner").unwrap(),
                owner_cfg.clone(),
            ),
            output: slug_build_api_v2::ActionOutput::new(
                output_root,
                "configured".to_owned(),
                ActionOutputKind::File,
            ),
        }))
        .unwrap();
    builder
        .set_node(derived, PublishedNode::Native(atom))
        .unwrap();
    let configured_files = depset(
        &mut builder,
        AnalysisValueType::Artifact,
        &[PublishedDepsetInput::direct(PublishedEdge::Local(derived))],
    );
    let configured = rust(&mut builder, configured_files, empty);
    // Ample real shape work beyond a single worst-case metered full-prefix
    // probe. The other controls retain their original small graphs.
    let large_files: Vec<_> = (0..2_048).map(|index| {
        let node = builder.reserve().unwrap();
        let label = CanonicalLabel::parse(&format!("@@//cutoff:file{index}")).unwrap();
        let file = builder.native_atom(AnalysisValue::artifact(
            AnalysisArtifact::Source(label),
        )).unwrap();
        builder.set_node(node, PublishedNode::Native(file)).unwrap();
        PublishedDepsetInput::direct(PublishedEdge::Local(node))
    }).collect();
    let large_set = depset(&mut builder, AnalysisValueType::Artifact, &large_files);
    let large_cutoff = rust(&mut builder, large_set, empty);
    let original_count = large_cutoff.index() + 1;
    for index in 0..original_count {
        builder
            .set_original_slot(
                PublishedNodeId::new(index).unwrap(),
                PublishedRootSlot::new(index).unwrap(),
            )
            .unwrap();
    }
    let arena = builder
        .seal(Arc::new(SyntheticOriginals(original_count)))
        .unwrap();

    {
        let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
        joint.open_rust_definition_suffix().unwrap();
        let mut originals = Originals::new().unwrap();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "dep_info_refusal_order",
            GraphReceiptLimits::new(8, 8192, 65536, 12),
        )
        .unwrap();
        let mut budget = (8192, 65536);
        let mut write = |joint: &mut CcInfos,
                         originals: &mut Originals,
                         writer: &mut GraphReceiptWriter,
                         configuration: &Arc<[u8]>,
                         node| {
            let mut configs = ReceiptConfigurations::default();
            configs.register(configuration).unwrap();
            joint
                .write_selected(
                    originals,
                    writer,
                    &mut configs,
                    &mut budget,
                    (1, 0),
                    &arena.value(node).unwrap(),
                )
                .unwrap()
        };
        assert_eq!(
            write(&mut joint, &mut originals, &mut writer, &output_cfg, small),
            Ok(())
        );
        for index in originals.depsets.len()..MAX_DEPSET_OCCURRENCES {
            assert_eq!(
                originals.depset_ordinal(&AnalysisDepsetOccurrence::new()),
                Some(index as u32)
            );
        }
        for id in [shared, configured_files] {
            let value = arena.value(id).unwrap();
            let PublishedNode::Depset(set) = value.node() else {
                unreachable!()
            };
            assert_eq!(originals.existing_depset_ordinal(&set.occurrence), None);
        }
        let prefix = writer.current_digest().unwrap();
        let committed = joint.definition_count();
        let checkpoint = originals.ordinal_checkpoint();
        let remaining = originals.resolver.remaining_work();
        let previous = joint.begin_terminal_shape_work(MAX_WORK);
        let capacity = joint.definition_limit;
        for (node, limit, configuration, reason) in [
            (failed, capacity, &output_cfg, DEP_INFO_SCHEMA),
            (parent, committed + 2, &output_cfg, DEFINITION_LIMIT),
            (
                configured,
                capacity,
                &owner_cfg,
                CC_INFO_CONFIGURATION_UNAVAILABLE,
            ),
            (
                configured,
                capacity,
                &output_cfg,
                CC_INFO_CONFIGURATION_UNAVAILABLE,
            ),
        ] {
            joint.definition_limit = limit;
            assert_eq!(
                write(&mut joint, &mut originals, &mut writer, configuration, node),
                Err(reason)
            );
            assert_eq!(writer.current_digest().unwrap(), prefix);
            assert_eq!(joint.definition_count(), committed);
            assert_eq!(originals.ordinal_checkpoint(), checkpoint);
            assert_eq!(originals.resolver.remaining_work(), remaining);
        }
        joint.finish_terminal_shape_work(MAX_WORK, previous);
        let mut configs = ReceiptConfigurations::default();
        configs.register(&owner_cfg).unwrap();
        configs.register(&output_cfg).unwrap();
        let configured = arena.value(configured).unwrap();
        assert_eq!(
            joint
                .write_selected(
                    &mut originals,
                    &mut writer,
                    &mut configs,
                    &mut budget,
                    (2, 0),
                    &configured
                )
                .unwrap(),
            Err("cc_info_depset_occurrence_limit")
        );
        assert!(originals.resolver.remaining_work() < remaining);
        assert_eq!(writer.current_digest().unwrap(), prefix);
        assert_eq!(joint.definition_count(), committed);
        assert_eq!(originals.ordinal_checkpoint(), checkpoint);
        originals.allow_terminal_depsets();
        assert_eq!(
            joint
                .write_selected(
                    &mut originals,
                    &mut writer,
                    &mut configs,
                    &mut budget,
                    (2, 0),
                    &configured
                )
                .unwrap(),
            Ok(())
        );
        assert_eq!(writer.current_digest().unwrap().rows, prefix.rows + 1);
    }

    {
        let empty = arena.value(empty).unwrap();
        let PublishedNode::Depset(empty) = empty.node() else { panic!("empty set"); };
        let large = arena.value(large_set).unwrap();
        let PublishedNode::Depset(large) = large.node() else { panic!("large set"); };
        let shared = arena.value(shared).unwrap();
        let PublishedNode::Depset(shared) = shared.node() else { panic!("shared set"); };
        let filler: Vec<_> = (0..MAX_DEPSET_OCCURRENCES - 1)
            .map(|_| AnalysisDepsetOccurrence::new())
            .collect();
        let run_cutoff = |early, full, open_suffix, known, allowance| {
            let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
            joint.open_rust_definition_suffix().unwrap();
            if early {
                joint.dep_info_root_cutoff = DepInfoRootCutoff::Armed;
            }
            let mut originals = Originals::new().unwrap();
            assert_eq!(originals.depset_ordinal(&empty.occurrence), Some(0));
            let mut n = if full { filler.len() } else { filler.len() - 1 };
            if known {
                n -= 1;
            }
            for (index, other) in filler[..n].iter().enumerate() {
                assert_eq!(originals.depset_ordinal(other), Some((index + 1) as u32));
            }
            if known {
                assert_eq!(originals.depset_ordinal(&shared.occurrence), Some((n + 1) as u32));
            }
            if open_suffix {
                originals.allow_terminal_depsets();
            }
            let mut configurations = ReceiptConfigurations::default();
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "dep_info_root_cutoff",
                GraphReceiptLimits::new(8, 8192, 65536, 12),
            ).unwrap();
            let mut budget = (8192, 65536);
            // Establish exact ordinary committed prefix rows first.
            assert_eq!(joint.write_selected(
                &mut originals, &mut writer, &mut configurations, &mut budget,
                (0, 0), &arena.value(small).unwrap(),
            ).unwrap(), Ok(()));
            let before = writer.current_digest().unwrap();
            let ordinals_before = originals.ordinal_checkpoint();
            let original_work = originals.resolver.remaining_work();
            let previous = joint.begin_terminal_shape_work(allowance);
            let rejected = full && !open_suffix && !known;
            let root = if rejected { large_cutoff } else { parent };
            let outcome = joint.write_selected(
                &mut originals, &mut writer, &mut configurations, &mut budget,
                (1, 0), &arena.value(root).unwrap(),
            ).unwrap();
            let spent = joint.finish_terminal_shape_work(allowance, previous);
            let original_spent = original_work - originals.resolver.remaining_work();
            if outcome.is_err() {
                assert_eq!(before, writer.current_digest().unwrap());
                assert_eq!(ordinals_before, originals.ordinal_checkpoint());
                assert_eq!(originals.existing_depset_ordinal(&large.occurrence), None);
            }
            assert_eq!(joint.write_selected(
                &mut originals, &mut writer, &mut configurations, &mut budget,
                (2, 0), &arena.value(small).unwrap(),
            ).unwrap(), Ok(()));
            (writer.finish().unwrap(), outcome, spent, original_spent)
        };
        let baseline = run_cutoff(false, true, false, false, MAX_WORK);
        let cutoff = run_cutoff(true, true, false, false, MAX_WORK);
        let legacy_full = super::DepsetOrdinalRefusal::LegacyFull.terminal_dep_info_reason();
        assert_eq!(baseline.1, Err(legacy_full));
        assert_eq!(cutoff.1, baseline.1);
        assert_eq!(cutoff.0, baseline.0);
        assert!(cutoff.2 < baseline.2);
        assert_eq!(cutoff.3, baseline.3);
        let exact = run_cutoff(true, true, false, false, cutoff.2);
        assert_eq!(exact, cutoff);
        let short = run_cutoff(true, true, false, false, cutoff.2 - 1);
        assert_eq!(short.0, cutoff.0);
        assert_eq!(short.1, Err(WALK_WORK));
        assert!(short.2 < cutoff.2);
        assert_eq!(short.3, 0);
        for (full, open) in [(false, false), (true, true)] {
            let old = run_cutoff(false, full, open, false, MAX_WORK);
            let new = run_cutoff(true, full, open, false, MAX_WORK);
            assert_eq!(old.1, Ok(()));
            assert_eq!(new, old);
        }
        let known = run_cutoff(true, true, false, true, MAX_WORK);
        let old = run_cutoff(false, true, false, true, MAX_WORK);
        assert_eq!(known.0, old.0);
        assert_eq!(known.1, Ok(()));
        assert_eq!(known.3, old.3);
        assert!(known.2 > old.2);
    }

    #[cfg(feature = "installed-cquery-diagnostic")]
    {
        let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
        joint.open_rust_definition_suffix().unwrap();
        let mut originals = Originals::new().unwrap();
        let empty_row = arena.value(empty).unwrap();
        let PublishedNode::Depset(empty_row) = empty_row.node() else { panic!("empty set"); };
        assert_eq!(originals.depset_ordinal(&empty_row.occurrence), Some(0));
        for index in 1..MAX_DEPSET_OCCURRENCES {
            assert_eq!(originals.depset_ordinal(&AnalysisDepsetOccurrence::new()), Some(index as u32));
        }
        // Keep the genuine missing shared occurrence for the retained suffix.
        originals.allow_terminal_depsets();
        assert_eq!(originals.depset_ordinal(&AnalysisDepsetOccurrence::new()), Some(MAX_DEPSET_OCCURRENCES as u32));
        let mut configs = ReceiptConfigurations::default();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery, "retained_provider_suffix",
            GraphReceiptLimits::new(8, 8_192, 65_536, 12),
        ).unwrap();
        let mut budget = (8_192, 65_536);
        assert_eq!(joint.write_selected(&mut originals, &mut writer, &mut configs, &mut budget,
            (0, 0), &arena.value(small).unwrap()).unwrap(), Ok(()));
        // The ordinary resolver owns these exact anchored keys already.
        // Leave a different whole root unassigned, including its own anchor.
        for (id, _) in arena.local_nodes().take(terminal.index() + 1) {
            if id != split {
                assert!(originals.resolver.identify(&arena.value(id).unwrap()).unwrap().is_some());
            }
        }
        originals.build_info.retire_for_source_targets().unwrap();
        let frontier = originals.resolver.terminal_frontier();
        let previous = joint.begin_terminal_shape_work(MAX_WORK);
        let before = writer.current_digest().unwrap();
        let before_ordinals = originals.ordinal_checkpoint();
        assert_eq!(joint.write_retained_suffix(&mut originals, &mut writer, &mut configs,
            &mut budget, (1, 0), &arena.value(parent).unwrap(), None).unwrap(), Ok(()));
        let accepted = writer.current_digest().unwrap();
        assert_eq!(accepted.rows, before.rows + 1);
        let after_ordinals = originals.ordinal_checkpoint();
        assert_eq!(after_ordinals.depsets, before_ordinals.depsets + 1);
        let count = joint.definition_count();
        for (node, root, expected) in [
            (2, split, OCCURRENCE_LIMIT),
            (3, terminal, UNPROVED_BUILD_INFO),
        ] {
            assert_eq!(joint.write_retained_suffix(&mut originals, &mut writer, &mut configs,
                &mut budget, (node, 0), &arena.value(root).unwrap(), None).unwrap(), Err(expected));
            assert_eq!(writer.current_digest().unwrap(), accepted);
            assert_eq!(joint.definition_count(), count);
            assert_eq!(originals.ordinal_checkpoint(), after_ordinals);
        }
        assert_eq!(originals.resolver.terminal_frontier(), frontier);
        assert!(joint.finish_terminal_shape_work(MAX_WORK, previous) != 0);
    }

    #[cfg(feature = "installed-cquery-diagnostic")]
    {
        let run = |allowance| {
            let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
            joint.open_rust_definition_suffix().unwrap();
            let mut originals = Originals::new().unwrap();
            // The exact small ordinary root has three distinct sealed rows.
            // Use a real smaller resolver to fill its old base/suffix from
            // that root before opening the paid reversible terminal table.
            originals.resolver = SealedOccurrenceResolver::new(2, 512, 65_536).unwrap();
            originals.resolver.allow_late_ordinal_suffix(1).unwrap();
            let mut configs = ReceiptConfigurations::default();
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery, "retained_provider_suffix_raw",
                GraphReceiptLimits::new(8, 8_192, 65_536, 12),
            ).unwrap();
            let mut budget = (8_192, 65_536);
            assert_eq!(joint.write_selected(&mut originals, &mut writer, &mut configs, &mut budget,
                (0, 0), &arena.value(small).unwrap()).unwrap(), Ok(()));
            assert_eq!(originals.resolver.ordinal_checkpoint(), 3);
            let shared_set = arena.value(shared).unwrap();
            let PublishedNode::Depset(set) = shared_set.node() else { panic!("shared set"); };
            assert!(originals.depset_ordinal(&set.occurrence).is_some());
            originals.resolver.extend_final_ordinals(
                slug_build_api_v2::published_value::RETAINED_FACT_LIMIT, 0, 0,
            ).unwrap();
            assert!(originals.resolver.terminal_frontier()[1] >= 22);
            let work = originals.resolver.remaining_work();
            originals.resolver.charge_terminal_work(work - 1).unwrap();
            originals.build_info.retire_for_source_targets().unwrap();
            let checkpoint = originals.ordinal_checkpoint();
            let frontier = originals.resolver.terminal_frontier();
            let before = writer.current_digest().unwrap();
            let defs = joint.definition_count();
            let previous = joint.begin_terminal_shape_work(allowance);
            let outcome = joint.write_retained_suffix(&mut originals, &mut writer, &mut configs,
                &mut budget, (1, 0), &arena.value(parent).unwrap(), None).unwrap();
            let spent = joint.finish_terminal_shape_work(allowance, previous);
            assert_eq!(originals.resolver.remaining_work(), 1);
            if outcome.is_ok() {
                assert!(originals.ordinal_checkpoint().frozen > checkpoint.frozen);
                assert_eq!(writer.current_digest().unwrap().rows, before.rows + 1);
            } else {
                assert_eq!(originals.ordinal_checkpoint(), checkpoint);
                assert_eq!(joint.definition_count(), defs);
                assert_eq!(writer.current_digest().unwrap(), before);
            }
            let next = originals.resolver.terminal_frontier();
            assert_eq!(next[1..], frontier[1..]);
            (outcome, spent, writer.current_digest().unwrap(), before)
        };
        let full = run(MAX_WORK);
        assert_eq!(full.0, Ok(()));
        let exact = run(full.1);
        assert_eq!(exact, full);
        let short = run(full.1 - 1);
        assert_eq!(short.0, Err(WALK_WORK));
        assert_eq!(short.2, short.3);
    }

    {
        let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
        let mut originals = Originals::new().unwrap();
        let mut configs = ReceiptConfigurations::default();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "committed_provider_reference",
            GraphReceiptLimits::new(8, 8_192, 65_536, 12),
        )
        .unwrap();
        let mut normal = (8_192, 65_536);
        let committed = arena.value(parent).unwrap();
        assert_eq!(
            joint.write_selected(&mut originals, &mut writer, &mut configs, &mut normal, (0, 0), &committed),
            Ok(Ok(())),
        );
        assert!(matches!(
            joint.write_selected(&mut originals, &mut writer, &mut configs, &mut normal, (1, 0), &arena.value(failed).unwrap()),
            Ok(Err(_)),
        ));
        let before = writer.current_digest().unwrap();
        let snapshot = joint.terminal_shape_definitions();
        let ordinals = originals.ordinal_checkpoint();
        let measure = Cell::new(8_192);
        assert!(joint.committed_provider_index(&committed, &measure).unwrap().is_some());
        let exact = (8_192 - measure.get() + 9, 51);
        let mut one_short = (exact.0 - 1, exact.1);
        assert!(!joint.write_committed_provider_reference(
            &mut writer, &mut one_short, (2, 0), &committed,
        ).unwrap());
        for uncommitted in [child, split, failed] {
            let mut offered = (8_192, 65_536);
            assert!(!joint.write_committed_provider_reference(
                &mut writer, &mut offered, (2, 0), &arena.value(uncommitted).unwrap(),
            ).unwrap());
        }
        assert_eq!(before, writer.current_digest().unwrap());
        let mut budget = exact;
        assert!(joint.write_committed_provider_reference(&mut writer, &mut budget, (2, 0), &committed).unwrap());
        assert_eq!(budget, (0, 0));
        assert_eq!(joint.terminal_shape_definitions(), snapshot);
        assert_eq!(originals.ordinal_checkpoint(), ordinals);
        let after = writer.current_digest().unwrap();
        assert_eq!(after.rows, before.rows + 1);
        assert_eq!(after.visits - before.visits, 9);
        assert_eq!(after.encoded_bytes - before.encoded_bytes, 51);
        let pending = arena.value(child).unwrap();
        joint.add(Node::Sealed(pending.identity())).unwrap();
        let mut budget = normal;
        assert!(!joint.write_committed_provider_reference(&mut writer, &mut budget, (3, 0), &pending).unwrap());
        assert_eq!(after, writer.current_digest().unwrap());
    }

    let prove = |order: &[(u32, PublishedNodeId)], allowance, late, staged| {
        let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
        take_work(&joint.work, MAX_WORK - allowance).unwrap();
        let mut originals = Originals::new().unwrap();
        let mut configurations = ReceiptConfigurations::default();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "late_dep_info_test",
            GraphReceiptLimits::new(8, 8_192, 65_536, 12),
        )
        .unwrap();
        writer
            .record(1, |row| row.field(1, |value| value.u32(7)))
            .unwrap();
        if late {
            joint.open_rust_definition_suffix().unwrap();
        }
        let mut budget = (8_192, 65_536);
        if staged {
            // Small analogue of the primary frontier. The broader root
            // must roll back, leaving the short root its original ordinals.
            joint.definition_limit = 4;
        }
        let mut write = |joint: &mut CcInfos, ordinal, node| {
            joint
                .write_selected(
                    &mut originals,
                    &mut writer,
                    &mut configurations,
                    &mut budget,
                    (ordinal, 2),
                    &arena.value(node).unwrap(),
                )
                .unwrap()
        };
        let mut outcomes: Vec<_> = order
            .iter()
            .map(|&(ordinal, node)| write(&mut joint, ordinal, node))
            .collect();
        if staged {
            assert_eq!(outcomes, [Err(DEFINITION_LIMIT), Ok(())]);
            assert!(joint.open_remaining_rust_definitions());
            for (&(ordinal, node), outcome) in order.iter().zip(&mut outcomes) {
                if *outcome == Err(DEFINITION_LIMIT) {
                    *outcome = write(&mut joint, ordinal, node);
                }
            }
        }
        drop(write);
        assert_eq!(joint.definition_count(), joint.ordinals.len());
        (
            writer.finish().unwrap(),
            allowance - joint.work.get(),
            outcomes,
        )
    };

    let plain = prove(&[], MAX_WORK, true, false).0;
    let (refused, _, outcomes) = prove(&[(0, failed)], MAX_WORK, true, false);
    assert_eq!(outcomes, [Err(DEP_INFO_SCHEMA)]);
    assert_eq!(refused, plain);
    let (joint, allowance, outcomes) = prove(&[(2, child), (1, parent)], MAX_WORK, true, false);
    assert_eq!(outcomes, [Ok(()), Ok(())]);
    let (baseline_digest, _, baseline_outcomes) =
        prove(&[(2, child), (1, parent)], MAX_WORK, false, false);
    assert_eq!(baseline_outcomes, outcomes);
    assert_eq!(baseline_digest, joint);

    let rows = [(0, failed), (1, parent), (2, child)];
    let reverse = [rows[2], rows[1], rows[0]];
    let (forward, _, outcomes) = prove(&rows, allowance, true, false);
    assert_eq!(
        outcomes,
        [Err(DEP_INFO_SCHEMA), Err(WALK_WORK), Err(WALK_WORK)]
    );
    assert_eq!(forward, plain);
    let (ordered, used, outcomes) = prove(&reverse, allowance, true, false);
    assert_eq!(outcomes, [Ok(()), Ok(()), Err(WALK_WORK)]);
    assert_eq!(used, allowance);
    assert_eq!(ordered, joint);

    let (independent, _, outcomes) = prove(
        &[(2, child), (1, split), (0, failed)],
        allowance,
        true,
        false,
    );
    assert_eq!(outcomes, [Ok(()), Err(WALK_WORK), Err(WALK_WORK)]);
    assert_eq!(independent, prove(&[(2, child)], MAX_WORK, true, false).0);

    let (staged, used, outcomes) = prove(&[(0, parent), (1, small)], MAX_WORK, true, true);
    assert_eq!(outcomes, [Ok(()), Ok(())]);
    let (short_first, accepted_work, outcomes) =
        prove(&[(1, small), (0, parent)], MAX_WORK, true, false);
    assert_eq!(outcomes, [Ok(()), Ok(())]);
    assert_eq!(staged, short_first);
    assert!(used > accepted_work);

    let frontier = 12;
    let cached_child = Node::Sealed(arena.value(child).unwrap().identity());
    let foreign_child = Node::Sealed(arena.value(parent).unwrap().identity());
    let hash = starlark_map::StarlarkHashValue::new_unchecked(11);
    let collision = DefinitionFit {
        root: Hashed::new_unchecked(hash, cached_child.clone()),
        frontier: frontier as u16,
        prefix: 0,
    };
    assert!(collision.rejects(
        Hashed::new_unchecked(hash, &cached_child),
        frontier,
        Some(0)
    ));
    assert!(!collision.rejects(
        Hashed::new_unchecked(hash, &foreign_child),
        frontier,
        Some(0)
    ));
    assert!(!collision.rejects(
        Hashed::new_unchecked(hash, &cached_child),
        frontier + 1,
        None
    ));
    assert!(!collision.rejects(
        Hashed::new_unchecked(hash, &cached_child),
        frontier,
        Some(1)
    ));

    #[derive(Clone, Copy)]
    enum FitPhase {
        Primary,
        Final,
        Widen,
    }

    let run_fit = |reuse: bool, allowance, phase| {
        let mut joint = match phase {
            FitPhase::Final => {
                let mut joint = CcInfos::with_definition_frontier(1, frontier).unwrap();
                joint.open_rust_definition_suffix().unwrap();
                joint
            }
            FitPhase::Primary | FitPhase::Widen => {
                let mut joint = CcInfos::with_definition_frontier(1, 2 * frontier).unwrap();
                joint.open_rust_definition_suffix().unwrap();
                joint.definition_limit = frontier;
                joint
            }
        };
        assert!(joint.definition_fits.is_some());
        take_work(&joint.work, MAX_WORK - allowance).unwrap();
        let mut originals = Originals::new().unwrap();
        let mut configurations = ReceiptConfigurations::default();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "late_dep_info_fit",
            GraphReceiptLimits::new(8, 8_192, 65_536, 12),
        )
        .unwrap();
        writer
            .record(1, |row| row.field(1, |value| value.u32(7)))
            .unwrap();
        let mut budget = (8_192, 65_536);
        let mut write = |joint: &mut CcInfos, ordinal, node| {
            if !reuse {
                joint.definition_fits = None;
            }
            joint
                .write_selected(
                    &mut originals,
                    &mut writer,
                    &mut configurations,
                    &mut budget,
                    (ordinal, 2),
                    &arena.value(node).unwrap(),
                )
                .unwrap()
        };
        let mut attempts = [(Ok(()), 0); 6];
        let first_five = [child, child, dependent, unsupported_dependent, small];
        for (index, node) in first_five.into_iter().enumerate() {
            let before = joint.work.get();
            attempts[index] = (
                write(&mut joint, index as u32, node),
                before - joint.work.get(),
            );
        }
        if matches!(phase, FitPhase::Widen) {
            assert!(joint.open_remaining_rust_definitions());
            let before = joint.work.get();
            attempts[5] = (write(&mut joint, 5, child), before - joint.work.get());
        }
        (
            writer.finish().unwrap(),
            allowance - joint.work.get(),
            attempts,
        )
    };

    let (with_fit, paid, hit) = run_fit(true, MAX_WORK, FitPhase::Primary);
    let (without_fit, repeated, miss) = run_fit(false, MAX_WORK, FitPhase::Primary);
    assert_eq!(with_fit, without_fit);
    assert_eq!(hit[0], miss[0]);
    assert_eq!(hit[1], (Err(DEFINITION_LIMIT), 1));
    assert_eq!(hit[2..5], miss[2..5]);
    assert_eq!(hit[3].0, Err(DEP_INFO_SCHEMA));
    assert!(!is_late_candidate(hit[3].0.unwrap_err()));
    assert_eq!(hit[4].0, Ok(()));
    assert_eq!(repeated - paid, miss[1].1 - 1);

    let (with_fit, paid, hit) = run_fit(true, MAX_WORK, FitPhase::Final);
    let (without_fit, repeated, miss) = run_fit(false, MAX_WORK, FitPhase::Final);
    assert_eq!(with_fit, without_fit);
    assert_eq!(hit[0], miss[0]);
    assert_eq!(hit[1], (Err(DEFINITION_LIMIT), 1));
    assert_eq!(hit[2].0, Err(DEFINITION_LIMIT));
    assert_eq!(hit[2].0, miss[2].0);
    assert!(hit[2].1 < miss[2].1);
    assert_eq!(hit[3].0, Err(DEFINITION_LIMIT));
    assert_eq!(miss[3].0, Err(DEP_INFO_SCHEMA));
    // The untreated traversal reaches the unsupported sibling without
    // charging another insertion after enqueuing the cached child.
    assert_eq!(hit[3].1, miss[3].1);
    assert_eq!(hit[4], miss[4]);
    assert_eq!(hit[4].0, Ok(()));
    assert_eq!(
        repeated - paid,
        (miss[1].1 - 1) + (miss[2].1 - hit[2].1) + (miss[3].1 - hit[3].1),
    );

    let (exact, exact_paid, attempts) = run_fit(true, paid, FitPhase::Final);
    assert_eq!(exact, with_fit);
    assert_eq!(exact_paid, paid);
    assert_eq!(attempts[4].0, Ok(()));
    assert_eq!(run_fit(false, paid, FitPhase::Final).2[4].0, Err(WALK_WORK));

    let (wide, _, attempts) = run_fit(true, MAX_WORK, FitPhase::Widen);
    assert_eq!(attempts[5].0, Ok(()));
    assert_eq!(wide, run_fit(false, MAX_WORK, FitPhase::Widen).0);

    let parent = arena.value(parent).unwrap();
    let split = arena.value(split).unwrap();
    let mut shape = CcInfos::new().unwrap();
    let Ok(frame) = shape.admit_from(&parent, 0, DEP_INFO_FRAME, None, None).unwrap() else {
        panic!("bounded parent shape");
    };
    let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
    let capacity = joint.ordinals.capacity();
    let prior = capacity - frame.fresh.len();
    assert!(prior >= 7_168);
    let filler = || Node::Header(CcHeaderInfo::create(Default::default(), false, &[]).unwrap());
    for _ in 0..MAX_NODES {
        joint.add(filler()).unwrap();
    }
    joint.open_rust_definition_suffix().unwrap();
    assert!(joint.open_remaining_rust_definitions());
    for _ in MAX_NODES..prior {
        joint.add(filler()).unwrap();
    }
    let mut configurations = ReceiptConfigurations::default();
    let mut originals = Originals::new().unwrap();
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Cquery,
        "late_dep_info_byte_frontier",
        GraphReceiptLimits::new(8, 8_192, 65_536, 12),
    )
    .unwrap();
    let mut budget = (8_192, 65_536);
    let mut write = |joint: &mut CcInfos,
                     writer: &mut GraphReceiptWriter,
                     ordinal,
                     root: &PublishedValueRef| {
        joint
            .write_selected(
                &mut originals,
                writer,
                &mut configurations,
                &mut budget,
                (ordinal, 0),
                root,
            )
            .unwrap()
    };
    joint.definition_limit = capacity - 1;
    let before = writer.finished_usage().unwrap();
    assert_eq!(
        write(&mut joint, &mut writer, 0, &parent),
        Err(DEFINITION_LIMIT)
    );
    assert_eq!(joint.definition_count(), prior);
    assert_eq!(writer.finished_usage().unwrap(), before);
    assert!(joint.open_remaining_rust_definitions());
    assert_eq!(write(&mut joint, &mut writer, 0, &parent), Ok(()));
    assert_eq!(joint.definition_count(), capacity);
    let committed = writer.finished_usage().unwrap();
    assert_eq!(
        write(&mut joint, &mut writer, 1, &split),
        Err(DEFINITION_LIMIT)
    );
    assert_eq!(writer.finished_usage().unwrap(), committed);
    assert_eq!(write(&mut joint, &mut writer, 1, &parent), Ok(()));
    assert_eq!(joint.definition_count(), capacity);

    let terminal = arena.value(terminal).unwrap();
    let run_terminal = |wire_limit, joint_visits, loan, exhaust_build_info| {
        let mut joint = CcInfos::with_reserved_rust_definitions().unwrap();
        joint.open_rust_definition_suffix().unwrap();
        let mut originals = Originals::new().unwrap();
        if exhaust_build_info {
            while originals.build_info.probe(16) {}
        }
        let mut configurations = ReceiptConfigurations::default();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "terminal_dep_info_residual",
            GraphReceiptLimits::new(8, wire_limit, 65_536, 12),
        )
        .unwrap();
        writer
            .record(1, |row| row.field(1, |value| value.u32(7)))
            .unwrap();
        let (wire, shape) =
            super::super::terminal_dep_info_visit_budget(joint_visits, writer.visit_usage());
        let mut budget = (wire, 65_536);
        let previous = if loan {
            take_work(&joint.work, MAX_WORK).unwrap();
            Some(joint.begin_terminal_shape_work(shape))
        } else {
            None
        };
        let result = joint
            .write_selected(
                &mut originals,
                &mut writer,
                &mut configurations,
                &mut budget,
                (3, 1),
                &terminal,
            )
            .unwrap();
        let spent = previous.map_or(0, |previous| {
            joint.finish_terminal_shape_work(shape, previous)
        });
        if loan {
            assert_eq!(joint.work.get(), 0);
            assert!(!originals.build_info.probe(16));
        }
        let checkpoint = originals.resolver.ordinal_checkpoint();
        let remaining = joint_visits - spent - (wire - budget.0);
        (
            writer.finish().unwrap(),
            result,
            spent,
            remaining,
            checkpoint,
        )
    };
    let (wire, result, _, _, _) = run_terminal(8_192, 8_192, false, false);
    assert_eq!(result, Ok(()));
    let (prefix, result, _, _, checkpoint) = run_terminal(8_192, 8_192, false, true);
    assert_eq!(result, Err(UNPROVED_BUILD_INFO));
    assert_eq!(checkpoint, 0);
    let (ample, result, shape, _, _) = run_terminal(wire.visits, 8_192, true, true);
    assert_eq!(ample, wire);
    assert_eq!(result, Ok(()));
    assert!(shape > 16);

    let exact_joint = wire.visits - prefix.visits + shape;
    let (exact, result, exact_shape, remaining, _) =
        run_terminal(wire.visits, exact_joint, true, true);
    assert_eq!(
        (exact, result, exact_shape, remaining),
        (wire, Ok(()), shape, 0)
    );
    let (short, result, spent, remaining, checkpoint) =
        run_terminal(wire.visits, exact_joint - 1, true, true);
    assert_eq!(short, prefix);
    assert_eq!(result, Err(WALK_WORK));
    assert_eq!(remaining + spent, exact_joint - 1);
    assert_eq!(checkpoint, 0);
    let (short, result, spent, remaining, checkpoint) =
        run_terminal(wire.visits - 1, exact_joint - 1, true, true);
    assert_eq!(short, prefix);
    assert_eq!(result, Err("cc_info_receipt_visit_limit"));
    assert_eq!(remaining + spent, exact_joint - 1);
    assert_eq!(checkpoint, 0);
}

#[cfg(test)]
#[test]
fn committed_prefix_links_keep_order_across_parent_rollback_and_ordinal_reuse() {
    use std::any::Any;
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisDepsetOccurrence;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::published_value::PublishedDepsetInput;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedNodeId;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedProvider;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    #[derive(Debug)]
    struct Anchored(usize);
    impl PublishedOriginalBinding for Anchored {
        fn as_any(&self) -> &dyn Any {
            self
        }
        fn root_count(&self) -> usize {
            self.0
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            NonZeroUsize::new(slot.index() + 1).filter(|index| index.get() <= self.0)
        }
    }

    let mut draft = PublishedValueArenaBuilder::new();
    let none = draft.reserve().unwrap();
    let none_leaf = draft.none_leaf().unwrap();
    draft.set_node(none, none_leaf).unwrap();
    let leaf = |draft: &mut PublishedValueArenaBuilder, text| {
        let id = draft.reserve().unwrap();
        let value = draft.string_leaf(text).unwrap();
        draft.set_node(id, value).unwrap();
        id
    };
    let a = leaf(&mut draft, "a");
    let b = leaf(&mut draft, "b");
    let c = leaf(&mut draft, "c");
    let d = leaf(&mut draft, "d");
    let set = |draft: &mut PublishedValueArenaBuilder, depth, slots: &[PublishedDepsetInput]| {
        let id = draft.reserve().unwrap();
        let element = if slots.is_empty() {
            AnalysisValueType::Empty
        } else {
            AnalysisValueType::String
        };
        draft
            .set_depset(
                id,
                DepsetOrder::Default,
                element,
                depth,
                AnalysisDepsetOccurrence::new(),
                slots,
            )
            .unwrap();
        id
    };
    let direct = |id| PublishedDepsetInput::direct(PublishedEdge::Local(id));
    let transitive = |id| PublishedDepsetInput::transitive(PublishedEdge::Local(id));
    let a_set = set(&mut draft, 1, &[direct(a)]);
    let b_set = set(&mut draft, 1, &[direct(b)]);
    let empty = set(&mut draft, 0, &[]);
    let shared = set(
        &mut draft,
        2,
        &[transitive(b_set), direct(a), transitive(a_set), direct(a)],
    );
    let reordered = set(
        &mut draft,
        2,
        &[transitive(a_set), direct(a), transitive(b_set), direct(a)],
    );
    let mixed = set(
        &mut draft,
        2,
        &[transitive(b_set), direct(a), direct(c), transitive(a_set)],
    );
    let fresh = set(&mut draft, 1, &[direct(c), direct(d)]);
    let provider = |draft: &mut PublishedValueArenaBuilder, first, second| {
        let identity =
            ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, "DepInfo").unwrap());
        let (_, names) = schema(&identity).unwrap();
        let mut slots = [PublishedEdge::Local(empty); 10];
        slots[0] = PublishedEdge::Local(none);
        slots[1] = PublishedEdge::Local(first);
        slots[2] = PublishedEdge::Local(second);
        let values = draft.append_edges(&slots).unwrap();
        let id = draft.reserve().unwrap();
        draft
            .set_node(
                id,
                PublishedNode::Provider(PublishedProvider {
                    identity: identity.into(),
                    has_schema: true,
                    names: names
                        .iter()
                        .map(|&name| compact_str::CompactString::from(name))
                        .collect::<Arc<[_]>>()
                        .into(),
                    values,
                    files_to_run: None,
                }),
            )
            .unwrap();
        id
    };
    let seed = provider(&mut draft, a_set, b_set);
    let failed = provider(&mut draft, shared, fresh);
    let failed_mixed = provider(&mut draft, mixed, fresh);
    let replacement = provider(&mut draft, a_set, b_set);
    let reuse = provider(&mut draft, shared, empty);
    let reuse_mixed = provider(&mut draft, mixed, empty);
    let swapped = provider(&mut draft, reordered, empty);
    for index in 0..=swapped.index() {
        draft
            .set_original_slot(
                PublishedNodeId::new(index).unwrap(),
                PublishedRootSlot::new(index).unwrap(),
            )
            .unwrap();
    }
    let arena = draft.seal(Arc::new(Anchored(swapped.index() + 1))).unwrap();
    let key = |node| arena.value(node).unwrap().identity();
    let lane = LinkLane {
        rust: true,
        extended: false,
    };
    let mut trial = PrefixLinkCapture::new(2);
    PrefixLinkCapture::remember(&mut trial, 0, 2, 1, false);
    PrefixLinkCapture::remember(&mut trial, 1, 2, 2, true);
    assert_eq!(trial.unwrap().saved(), 0);

    let run = |memo: bool, partial: bool, terminal: bool| {
        let (shared, failed, reuse, saved) = if partial {
            (mixed, failed_mixed, reuse_mixed, 2)
        } else {
            (shared, failed, reuse, 3)
        };
        let mut joint = if terminal {
            CcInfos::with_definition_frontier(MAX_NODES, MAX_NODES + 64).unwrap()
        } else {
            CcInfos::new().unwrap()
        };
        assert!(joint.prefix_links.is_some());
        if !memo {
            joint.prefix_links = None;
        }
        let mut originals = Originals::new().unwrap();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "committed_prefix_links_test",
            GraphReceiptLimits::new(8, 8_192, 65_536, 16),
        )
        .unwrap();
        let write = |joint: &mut CcInfos,
                     originals: &mut Originals,
                     writer: &mut GraphReceiptWriter,
                     node: PublishedNodeId| {
            joint
                .write_selected(
                    originals,
                    writer,
                    &mut ReceiptConfigurations::default(),
                    &mut (8_000, 65_000),
                    (node.index() as u32, 0),
                    &arena.value(node).unwrap(),
                )
                .unwrap()
        };
        assert_eq!(write(&mut joint, &mut originals, &mut writer, seed), Ok(()));
        let start = joint.definition_count();
        joint.definition_limit = start + 4;
        let before = writer.finished_usage().unwrap();
        let original_before = originals.ordinal_checkpoint();
        assert_eq!(
            write(&mut joint, &mut originals, &mut writer, failed),
            Err(DEFINITION_LIMIT)
        );
        assert_eq!(joint.definition_count(), start);
        assert_eq!(writer.finished_usage().unwrap(), before);
        assert_eq!(originals.ordinal_checkpoint(), original_before);
        assert!(
            joint
                .definition_index(Node::Sealed(key(shared)))
                .unwrap()
                .is_none()
        );
        if memo {
            let id = |node| {
                joint
                    .definition_index(Node::Sealed(key(node)))
                    .unwrap()
                    .unwrap() as u16
            };
            let proof = joint
                .prefix_link_proof(&key(shared), lane, DEPSET_LINKS, start)
                .unwrap();
            if partial {
                assert_eq!(proof.unknown, 1 << 2);
                assert_eq!(
                    proof.slots[..4],
                    [
                        id(b_set) | TRANSITIVE_LINK,
                        id(a),
                        0,
                        id(a_set) | TRANSITIVE_LINK,
                    ]
                );
                assert!(proof.complete().is_none());
                assert!(
                    joint
                        .definition_index(Node::Sealed(key(c)))
                        .unwrap()
                        .is_none()
                );
            } else {
                assert_eq!(
                    proof.complete(),
                    Some(
                        [
                            id(b_set) | TRANSITIVE_LINK,
                            id(a),
                            id(a_set) | TRANSITIVE_LINK,
                            id(a),
                        ]
                        .as_slice()
                    )
                );
            }
            assert!(
                joint
                    .prefix_link_proof(&key(shared), lane, DEPSET_LINKS, 0)
                    .is_none()
            );
            assert!(
                joint
                    .prefix_link_proof(&key(reordered), lane, DEPSET_LINKS, start)
                    .is_none()
            );
            assert!(
                joint
                    .prefix_link_proof(
                        &key(shared),
                        LinkLane {
                            rust: false,
                            ..lane
                        },
                        DEPSET_LINKS,
                        start
                    )
                    .is_none()
            );
            assert!(
                joint
                    .prefix_link_proof(
                        &key(shared),
                        LinkLane {
                            extended: true,
                            ..lane
                        },
                        DEPSET_LINKS,
                        start
                    )
                    .is_none()
            );
        }
        assert_eq!(
            write(&mut joint, &mut originals, &mut writer, replacement),
            Ok(())
        );
        assert_eq!(
            joint
                .definition_index(Node::Sealed(key(replacement)))
                .unwrap(),
            Some(start)
        );
        let mut retry_lane = lane;
        let terminal_work = if terminal {
            joint.open_rust_definition_suffix().unwrap();
            retry_lane.extended = true;
            assert!(
                joint
                    .prefix_link_proof(&key(shared), retry_lane, DEPSET_LINKS, start)
                    .is_none()
            );
            let previous = joint.begin_terminal_shape_work(MAX_WORK);
            if memo {
                let identity = key(shared);
                let proof = joint
                    .prefix_link_proof(&identity, retry_lane, DEPSET_LINKS, start)
                    .expect("terminal retry reuses the exact baseline depset");
                let links = *proof;
                let short = usize::from(links.required_prefix) - 1;
                assert_eq!(links.saved(), saved);
                assert!(
                    joint
                        .prefix_link_proof(&identity, retry_lane, DEPSET_LINKS, short)
                        .is_none()
                );
                assert!(
                    joint
                        .prefix_link_proof(&key(reordered), retry_lane, DEPSET_LINKS, start)
                        .is_none()
                );
                let bucket = PrefixLinkProof::bucket(&identity);
                let provider_kind = PrefixLinkProof::kind(lane, RUST_DEP_INFO).unwrap();
                let entry = joint.prefix_links.as_mut().unwrap()[bucket]
                    .as_mut()
                    .unwrap();
                let depset_kind = std::mem::replace(&mut entry.kind, provider_kind);
                assert!(
                    joint
                        .prefix_link_proof(&identity, retry_lane, DEPSET_LINKS, start)
                        .is_none()
                );
                assert!(
                    joint
                        .prefix_link_proof(&identity, retry_lane, RUST_DEP_INFO, start)
                        .is_none()
                );
                joint.prefix_links.as_mut().unwrap()[bucket]
                    .as_mut()
                    .unwrap()
                    .kind = depset_kind;

                // Even a depset-tagged entry with an exact provider key
                // cannot stand in for that provider's field proof.
                let provider = key(replacement);
                let provider_bucket = PrefixLinkProof::bucket(&provider);
                let prior = joint.prefix_links.as_mut().unwrap()[provider_bucket].replace(
                    PrefixLinkProof {
                        key: provider.clone(),
                        links,
                        kind: depset_kind,
                    },
                );
                assert!(
                    joint
                        .prefix_link_proof(&provider, retry_lane, DEPSET_LINKS, start)
                        .is_none()
                );
                joint.prefix_links.as_mut().unwrap()[provider_bucket] = prior;
            } else {
                joint.prefix_links = None;
            }
            Some(previous)
        } else {
            None
        };
        assert_eq!(
            write(&mut joint, &mut originals, &mut writer, reuse),
            Ok(())
        );
        assert_eq!(
            joint.prefix_link_reuse,
            if memo { [1, saved] } else { [0, 0] }
        );
        if memo {
            let prior = joint.work.replace(0);
            assert!(matches!(
                joint.use_prefix_link_proof(&key(shared), retry_lane, DEPSET_LINKS, start),
                Err(WALK_WORK),
            ));
            joint.work.set(prior);
            assert_eq!(joint.prefix_link_reuse, [1, saved]);
        }
        if !terminal {
            joint.definition_limit = MAX_NODES;
        }
        assert_eq!(
            write(&mut joint, &mut originals, &mut writer, swapped),
            Ok(())
        );
        assert_eq!(
            joint.prefix_link_reuse,
            if memo { [1, saved] } else { [0, 0] }
        );
        let spent = match terminal_work {
            Some(previous) => joint.finish_terminal_shape_work(MAX_WORK, previous),
            None => joint.proof_work()[0],
        };
        (
            writer.finish().unwrap(),
            originals.ordinal_checkpoint(),
            joint.definition_count(),
            spent,
        )
    };

    for terminal in [false, true] {
        for (partial, saved) in [(false, 3), (true, 2)] {
            let (cached, aliases, definitions, spent) = run(true, partial, terminal);
            let (uncached, no_memo_aliases, no_memo_definitions, full) =
                run(false, partial, terminal);
            assert_eq!(
                (cached, aliases, definitions),
                (uncached, no_memo_aliases, no_memo_definitions)
            );
            assert_eq!(full - spent, saved);
        }
    }
}

#[test]
fn crate_group_member_proofs_reuse_only_exact_definitions_and_survive_parent_rollback() {
    use std::any::Any;
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisDepsetOccurrence;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::published_value::PublishedDepsetInput;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedNodeId;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedProvider;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    #[derive(Debug)]
    struct OriginalsBinding(usize);

    impl PublishedOriginalBinding for OriginalsBinding {
        fn as_any(&self) -> &dyn Any {
            self
        }

        fn root_count(&self) -> usize {
            self.0
        }

        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }

        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            NonZeroUsize::new(slot.index() + 1).filter(|index| index.get() <= self.0)
        }
    }

    let provider = |draft: &mut PublishedValueArenaBuilder, name, children: &[PublishedNodeId]| {
        let identity = ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, name).unwrap());
        let (_, names) = schema(&identity).unwrap();
        let edges: Vec<_> = children.iter().copied().map(PublishedEdge::Local).collect();
        let values = draft.append_edges(&edges).unwrap();
        let id = draft.reserve().unwrap();
        draft
            .set_node(
                id,
                PublishedNode::Provider(PublishedProvider {
                    identity: identity.into(),
                    has_schema: true,
                    names: names
                        .iter()
                        .map(|&name| compact_str::CompactString::from(name))
                        .collect::<Arc<[_]>>()
                        .into(),
                    values,
                    files_to_run: None,
                }),
            )
            .unwrap();
        id
    };
    let set =
        |draft: &mut PublishedValueArenaBuilder, kind, depth, members: &[PublishedDepsetInput]| {
            let id = draft.reserve().unwrap();
            draft
                .set_depset(
                    id,
                    DepsetOrder::Default,
                    kind,
                    depth,
                    AnalysisDepsetOccurrence::new(),
                    members,
                )
                .unwrap();
            id
        };
    let mut pending = GroupSets::new(65).unwrap();
    for ordinal in [64, 0, 64, 63, 0] {
        pending.insert(ordinal);
    }
    assert_eq!(pending.ordered, [64, 0, 63]);
    assert_eq!(
        GroupSets::storage_bytes(65),
        Some(
            size_of::<GroupSets>()
                + pending.ordered.capacity() * size_of::<u16>()
                + pending.seen.capacity() * size_of::<u64>()
        ),
    );
    drop(pending);

    let mut draft = PublishedValueArenaBuilder::new();
    let none = draft.reserve().unwrap();
    let none_row = draft.none_leaf().unwrap();
    draft.set_node(none, none_row).unwrap();
    let variant = provider(&mut draft, "DepVariantInfo", &[none; 5]);
    let direct = PublishedDepsetInput::direct(PublishedEdge::Local(variant));
    let inner = set(&mut draft, AnalysisValueType::Struct, 1, &[direct]);
    let other_inner = set(&mut draft, AnalysisValueType::Struct, 1, &[direct]);
    let mut outer = |child| {
        let edge = PublishedDepsetInput::transitive(PublishedEdge::Local(child));
        set(&mut draft, AnalysisValueType::Struct, 2, &[edge])
    };
    let shared = outer(inner);
    let independent = outer(other_inner);
    let empty = set(&mut draft, AnalysisValueType::Empty, 0, &[]);
    let mut children = [empty; 10];
    children[0] = none;
    children[6] = inner;
    let ordinary = provider(&mut draft, "DepInfo", &children);
    let first = provider(&mut draft, "CrateGroupInfo", &[shared]);
    let second = provider(&mut draft, "CrateGroupInfo", &[shared]);
    let third = provider(&mut draft, "CrateGroupInfo", &[independent]);
    let selected_crate = provider(&mut draft, "CrateInfo", &[none; RUST_CRATE_FIELDS.len()]);
    let original_count = selected_crate.index() + 1;
    for index in 0..original_count {
        draft
            .set_original_slot(
                PublishedNodeId::new(index).unwrap(),
                PublishedRootSlot::new(index).unwrap(),
            )
            .unwrap();
    }
    let arena = draft
        .seal(Arc::new(OriginalsBinding(original_count)))
        .unwrap();
    for slot in 0..5 {
        assert!(admits_rust_child(
            RUST_VARIANT,
            slot,
            &arena.value(none).unwrap()
        ));
        for (declared, id) in [(2, first), (3, selected_crate), (4, ordinary)] {
            assert_eq!(
                admits_rust_child(RUST_VARIANT, slot, &arena.value(id).unwrap()),
                slot == declared,
            );
        }
    }
    let depset = arena.value(inner).unwrap();
    assert!(!admits_rust_child(RUST_DEP_INFO, 0, &depset));
    for slot in 1..10 {
        assert!(admits_rust_child(RUST_DEP_INFO, slot, &depset));
        assert!(!admits_rust_child(
            RUST_DEP_INFO,
            slot,
            &arena.value(none).unwrap()
        ));
    }
    let key = |id| Node::Sealed(arena.value(id).unwrap().identity());
    assert!(
        arena
            .value(shared)
            .unwrap()
            .publication_eq(&arena.value(independent).unwrap())
    );
    assert!(key(shared) != key(independent));

    let new_writer = || {
        GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "crate_group_member_test",
            GraphReceiptLimits::new(8, 8_192, 65_536, 12),
        )
        .unwrap()
    };
    let write = |joint: &mut CcInfos,
                 originals: &mut Originals,
                 writer: &mut GraphReceiptWriter,
                 node: PublishedNodeId,
                 mut budget| {
        joint
            .write_selected(
                originals,
                writer,
                &mut ReceiptConfigurations::default(),
                &mut budget,
                (node.index() as u32, 2),
                &arena.value(node).unwrap(),
            )
            .unwrap()
    };

    let run = |clear_proof| {
        let mut joint = CcInfos::new().unwrap();
        let mut writer = new_writer();
        let mut originals = Originals::new().unwrap();
        let budget = (8_192, 65_536);
        assert_eq!(
            write(&mut joint, &mut originals, &mut writer, first, budget),
            Ok(())
        );
        for node in [shared, inner] {
            let index = joint.definition_index(key(node)).unwrap().unwrap();
            assert!(joint.ordinals[index].group_members_proved());
            if clear_proof {
                joint.ordinals[index].0 &= !GROUP_MEMBERS_PROVED;
            }
        }
        let work = joint.work.get();
        assert_eq!(
            write(&mut joint, &mut originals, &mut writer, second, budget),
            Ok(())
        );
        let second_work = work - joint.work.get();
        let work = joint.work.get();
        assert_eq!(
            write(&mut joint, &mut originals, &mut writer, third, budget),
            Ok(())
        );
        (
            writer.finish().unwrap(),
            second_work,
            work - joint.work.get(),
        )
    };
    let (wire, reused, independent_work) = run(false);
    let (uncached_wire, reread, uncached_independent_work) = run(true);
    assert_eq!(wire, uncached_wire);
    assert_eq!(reread - reused, 2);
    assert_eq!(independent_work, uncached_independent_work);

    use super::super::CqueryReceiptSection;
    use super::super::TerminalProviderPledge;
    use super::super::with_terminal_provider_budget;
    use super::SealedCrateFields;

    let selected_crate = arena
        .value(selected_crate)
        .unwrap()
        .project_provider(
            RUST_CRATE_FIELDS
                .iter()
                .map(|&name| (name, AnalysisValue::none())),
        )
        .unwrap();
    let run_crate = |wire_limit, balance| {
        let mut joint = CcInfos::new().unwrap();
        joint.definition_limit = 1;
        let mut fields = SealedCrateFields(Some(Originals::new().unwrap()), Some(joint));
        let mut writer = CqueryReceiptSection::new(
            "terminal_direct_crate_residual",
            GraphReceiptLimits::new(2, wire_limit, 65_536, 12),
        )
        .unwrap();
        writer
            .record(1, |row| row.field(1, |value| value.u32(7)))
            .unwrap();
        let mut configurations = ReceiptConfigurations::default();
        let before = writer.writer.finished_usage().unwrap();
        let direct = |writer: &mut GraphReceiptWriter,
                      fields: &mut SealedCrateFields,
                      budget: &mut (usize, usize),
                      configurations: &mut ReceiptConfigurations| {
            fields.write_direct_crate(writer, budget, (3, 1), &selected_crate, configurations)
        };
        let mut budget = (balance, 65_536);
        assert_eq!(
            writer
                .write(|writer| direct(writer, &mut fields, &mut budget, &mut configurations))
                .unwrap(),
            Err(DEFINITION_LIMIT)
        );
        assert_eq!(writer.writer.finished_usage().unwrap(), before);
        assert_eq!(budget, (balance, 65_536));
        fields.1.as_ref().unwrap().work.set(0);
        let mut result = Err(DEFINITION_LIMIT);
        with_terminal_provider_budget(
            &mut writer,
            &mut fields,
            &mut budget,
            false,
            TerminalProviderPledge::WholeSection,
            |writer, fields, wire, opened| {
                assert!(opened);
                result =
                    writer.write(|writer| direct(writer, fields, wire, &mut configurations))?;
                Ok(())
            },
        )
        .unwrap();
        let joint = fields.1.as_ref().unwrap();
        assert_eq!(joint.work.get(), 0);
        assert_eq!(joint.definition_count(), if result.is_ok() { 2 } else { 0 });
        let finished = writer.finish().unwrap();
        (finished, result, balance - budget.0, budget.0, before.0)
    };
    let (wide, result, exact, _, prefix_visits) = run_crate(512, 1_024);
    assert_eq!(result, Ok(()));
    let visits = wide.visits;
    let (receipt, result, work, remaining, _) = run_crate(visits, exact);
    assert_eq!((receipt, result, work, remaining), (wide, Ok(()), exact, 0));
    let (receipt, result, _, _, _) = run_crate(visits, exact - 1);
    assert_eq!(result, Err(WALK_WORK));
    assert_eq!(receipt.visits, prefix_visits);

    let mut joint = CcInfos::new().unwrap();
    let mut writer = new_writer();
    let mut originals = Originals::new().unwrap();
    assert_eq!(
        write(
            &mut joint,
            &mut originals,
            &mut writer,
            ordinary,
            (8_192, 65_536)
        ),
        Ok(()),
    );
    let index = joint.definition_index(key(inner)).unwrap().unwrap();
    assert!(!joint.ordinals[index].group_members_proved());
    let definitions = joint.definition_count();
    let aliases = originals.resolver.ordinal_checkpoint();
    let usage = writer.finished_usage().unwrap();
    let work_before = joint.work.get();
    let committed = (MAX_WORK - work_before) as u32;
    assert!(committed > 0);
    assert_eq!(joint.frame_work, [committed, 0]);
    assert_eq!(
        write(&mut joint, &mut originals, &mut writer, first, (8_192, 0)),
        Err("cc_info_receipt_byte_limit"),
    );
    let rolled_back = (work_before - joint.work.get()) as u32;
    assert!(rolled_back > 0);
    assert_eq!(joint.frame_work, [committed, rolled_back]);
    let mut failed = FailedFrameWork::default();
    failed[3][4] = [1, rolled_back, rolled_back];
    assert_eq!(joint.failed_frames, failed);
    assert_eq!(
        write(
            &mut joint,
            &mut originals,
            &mut writer,
            first,
            (8_192, 65_536)
        ),
        Err("cc_info_receipt_byte_limit"),
    );
    assert_eq!(joint.failed_frames, failed);
    assert_eq!(writer.finished_usage().unwrap(), usage);
    assert_eq!(originals.resolver.ordinal_checkpoint(), aliases);
    assert_eq!(joint.definition_count(), definitions);
    assert!(joint.ordinals[index].group_members_proved());
    assert!(joint.definition_index(key(first)).unwrap().is_none());
    assert!(joint.definition_index(key(shared)).unwrap().is_none());
    assert_eq!(joint.add(key(independent)), Ok(definitions as u32));
    assert!(!joint.ordinals[definitions].group_members_proved());
    assert_eq!(joint.frame_work, [committed, rolled_back]);
    assert_eq!(
        joint.proof_work()[0],
        (committed + rolled_back) as usize + 1
    );
}

#[cfg(test)]
#[test]
fn certified_native_header_graphs_skip_only_direct_leaf_admission() {
    use std::sync::Arc;

    use slug_build_api_v2::CcHeaderInfoInput;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::WorkspaceStatusArtifacts;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedNodeId;
    use slug_build_api_v2::published_value::PublishedProvider;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_workspace_v2::NormalizedAbsolutePath;

    let header = |width, foreign| {
        let mut files = (0..width)
            .map(|index| {
                AnalysisArtifact::Source(
                    CanonicalLabel::parse(&format!("@@//:header{index}")).unwrap(),
                )
            })
            .collect::<Vec<_>>();
        if foreign {
            let status =
                WorkspaceStatusArtifacts::new(NormalizedAbsolutePath::new("/workspace").unwrap());
            files.push(AnalysisArtifact::WorkspaceStatus(status.stable().clone()));
        }
        let child = CcHeaderInfo::create(
            CcHeaderInfoInput {
                textual_headers: files.into_boxed_slice(),
                ..Default::default()
            },
            false,
            &[],
        )
        .unwrap();
        CcHeaderInfo::create(
            CcHeaderInfoInput {
                deps: Box::new([child.clone(), child]),
                ..Default::default()
            },
            false,
            &[],
        )
        .unwrap()
    };
    let run = |header, budget| {
        let mut builder = PublishedValueArenaBuilder::new();
        let none = builder.reserve().unwrap();
        let none_leaf = builder.none_leaf().unwrap();
        builder.set_node(none, none_leaf).unwrap();
        let native = builder.reserve().unwrap();
        let atom = builder
            .native_atom(AnalysisValue::cc_header_info(header))
            .unwrap();
        builder
            .set_node(native, PublishedNode::Native(atom))
            .unwrap();
        let provider = |draft: &mut PublishedValueArenaBuilder, name, field, value| {
            let identity = ProviderIdentity::user(
                ProviderId::new("@@rules_cc+//cc/private:cc_info.bzl", name).unwrap(),
            );
            let (_, names) = schema(&identity).unwrap();
            let edges = draft
                .append_edges(
                    &names
                        .iter()
                        .map(|&name| PublishedEdge::Local(if name == field { value } else { none }))
                        .collect::<Vec<PublishedEdge>>(),
                )
                .unwrap();
            let id = draft.reserve().unwrap();
            draft
                .set_node(
                    id,
                    PublishedNode::Provider(PublishedProvider {
                        identity: identity.into(),
                        has_schema: true,
                        names: names
                            .iter()
                            .map(|&name| compact_str::CompactString::from(name))
                            .collect::<Arc<[_]>>()
                            .into(),
                        values: edges,
                        files_to_run: None,
                    }),
                )
                .unwrap();
            id
        };
        let compilation = provider(
            &mut builder,
            "CcCompilationContextInfo",
            "_header_info",
            native,
        );
        let cc_info: PublishedNodeId =
            provider(&mut builder, "CcInfo", "compilation_context", compilation);
        let arena = seal_test_rows(builder, cc_info);
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Cquery,
            "certified_native_header_test",
            GraphReceiptLimits::new(1, 4096, 65_536, 12),
        )
        .unwrap();
        let mut joint = CcInfos::new().unwrap();
        joint.work.set(budget);
        let result = joint
            .write_selected(
                &mut Originals::new().unwrap(),
                &mut writer,
                &mut ReceiptConfigurations::default(),
                &mut (4096, 65_536),
                (1, 1),
                &arena.value(cc_info).unwrap(),
            )
            .unwrap();
        (
            result,
            budget - joint.work.get(),
            joint.definition_count(),
            writer.finish().unwrap(),
        )
    };

    let (accepted, work, definitions, short) = run(header(1, false), MAX_WORK);
    assert_eq!(accepted, Ok(()));
    let (accepted, wide_work, wide_definitions, wide) = run(header(64, false), work);
    assert_eq!(accepted, Ok(()));
    assert_eq!(wide_work, work);
    assert_eq!(wide_definitions, definitions);
    assert!(wide.visits > short.visits);
    assert_eq!(run(header(64, false), work - 1).0, Err(WALK_WORK));
    assert_eq!(run(header(64, true), MAX_WORK).0, Err(UNADMITTED));
}

#[test]
fn terminal_cc_preserves_committed_synthetic_aliases_after_source_retires_storage() {
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;

    let mut builder = PublishedValueArenaBuilder::new();
    let mut cell = || {
        let id = builder.reserve().unwrap();
        builder
            .set_node(id, PublishedNode::Cell { contents: None })
            .unwrap();
        id
    };
    let ids = [cell(), cell(), cell()];
    let arena = seal_test_row_prefix(builder, 0);
    let [first, second, fresh] = ids.map(|id| arena.value(id).unwrap());
    assert!(first.identity() != second.identity());
    assert!(
        [&first, &second, &fresh]
            .iter()
            .all(|value| value.original_slot().is_none())
    );

    let mut originals = Originals::new().unwrap();
    assert_eq!(originals.build_info.synthetic_checkpoint(), 0);
    assert!(originals.build_info.synthetic_ordinal_storage_is_live());
    assert_eq!(
        resolve_alias(&mut originals, &first).unwrap(),
        Ok(SYNTHETIC_ORIGINAL_BIT)
    );
    assert_eq!(
        resolve_alias(&mut originals, &second).unwrap(),
        Ok(SYNTHETIC_ORIGINAL_BIT | 1)
    );
    assert_eq!(
        resolve_alias(&mut originals, &first).unwrap(),
        Ok(SYNTHETIC_ORIGINAL_BIT)
    );
    assert_eq!(originals.build_info.synthetic_checkpoint(), 2);
    assert_eq!(
        originals.build_info.retire_for_source_targets(),
        super::build_info::Budget::scratch_bytes()
    );

    let frozen = originals.resolver.terminal_frontier();
    for value in [&fresh, &first, &second] {
        assert_eq!(
            resolve_alias(&mut originals, value).unwrap(),
            Err("cc_info_synthetic_ordinal_limit"),
        );
        assert_eq!(originals.build_info.synthetic_checkpoint(), 0);
        assert!(!originals.build_info.synthetic_ordinal_storage_is_live());
        assert_eq!(originals.resolver.terminal_frontier(), frozen);
    }
    assert_eq!(originals.build_info.retire_for_source_targets(), None);
}

#[test]
fn terminal_cc_only_loan_keeps_the_original_definition_frontier() {
    let mut joint = CcInfos::new().unwrap();
    assert!(!joint.has_reserved_rust_definitions());
    let previous = joint.begin_terminal_shape_work(3);
    take_work(&joint.work, 3).unwrap();
    assert_eq!(take_work(&joint.work, 1), Err(WALK_WORK));
    assert_eq!(joint.finish_terminal_shape_work(3, previous), 3);
    assert_eq!(joint.definition_limit, MAX_NODES);
    assert!(joint.late.is_none());
    assert_eq!(joint.proof_work(), [0, 0]);
}

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn retained_body_work_exact_debit_and_short_refusal_leave_outer_loan_live() {
    let mut joint = CcInfos::new().unwrap();
    let previous = joint.begin_terminal_shape_work(MAX_WORK + 3);
    let before = joint.begin_retained_body_work(MAX_WORK);
    take_work(&joint.work, MAX_WORK - 1).unwrap();
    assert_eq!(take_work(&joint.work, 2), Err(WALK_WORK));
    assert_eq!(joint.finish_retained_body_work(before, MAX_WORK), MAX_WORK - 1);
    assert_eq!(joint.retained_suffix_work(), 4);
    let before = joint.begin_retained_body_work(4);
    take_work(&joint.work, 4).unwrap();
    assert_eq!(joint.finish_retained_body_work(before, 4), 4);
    assert_eq!(joint.finish_terminal_shape_work(MAX_WORK + 3, previous), MAX_WORK + 3);
    assert_eq!(joint.work.get(), previous);
}

#[cfg(test)]
#[test]
fn terminal_wide_fields_keep_only_same_parent_equality_across_rollback() {
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisDepsetOccurrence;
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::published_value::PublishedDepsetInput;
    use slug_build_api_v2::published_value::PublishedEdge;
    use slug_build_api_v2::published_value::PublishedNodeId;
    use slug_build_api_v2::published_value::PublishedProvider;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;

    let mut collision = FieldCapture::default();
    for (slot, id) in [0, 32, 0, 0, 32].into_iter().enumerate() {
        collision.observe(slot, id);
    }
    assert_eq!(collision.repeats, 1 << 3);

    for (source, name) in [
        (
            "@@rules_cc+//cc/private:cc_info.bzl",
            "CcCompilationContextInfo",
        ),
        (
            "@@rules_cc+//cc/private/link:create_library_to_link.bzl",
            "LibraryToLinkInfo",
        ),
    ] {
        let mut draft = PublishedValueArenaBuilder::new();
        let none = draft.reserve().unwrap();
        let leaf = draft.none_leaf().unwrap();
        draft.set_node(none, leaf).unwrap();
        let mut string = |text| {
            let id = draft.reserve().unwrap();
            let leaf = draft.string_leaf(text).unwrap();
            draft.set_node(id, leaf).unwrap();
            id
        };
        let a = string("a");
        let b = string("b");
        let c = string("c");
        let provider = |draft: &mut PublishedValueArenaBuilder,
                        id: ProviderIdentity,
                        children: &[PublishedNodeId]| {
            let fields = schema(&id).unwrap().1;
            let values = draft
                .append_edges(
                    &children
                        .iter()
                        .copied()
                        .map(PublishedEdge::Local)
                        .collect::<Vec<_>>(),
                )
                .unwrap();
            let node = draft.reserve().unwrap();
            draft
                .set_node(
                    node,
                    PublishedNode::Provider(PublishedProvider {
                        identity: id.into(),
                        has_schema: true,
                        values,
                        names: fields
                            .iter()
                            .map(|&s| compact_str::CompactString::from(s))
                            .collect::<Arc<[_]>>()
                            .into(),
                        files_to_run: None,
                    }),
                )
                .unwrap();
            node
        };
        let wide = ProviderIdentity::user(ProviderId::new(source, name).unwrap());
        let count = schema(&wide).unwrap().1.len();
        let mut slots = vec![a; count];
        slots[1] = b;
        slots[count - 1] = c;
        let repeated = provider(&mut draft, wide.clone(), &slots);
        let foreign = provider(&mut draft, wide, &slots);
        let root = |draft: &mut PublishedValueArenaBuilder, child: Option<PublishedNodeId>| {
            let set = draft.reserve().unwrap();
            let inputs = child.map(|id| PublishedDepsetInput::direct(PublishedEdge::Local(id)));
            let element = if child.is_some() {
                AnalysisValueType::Struct
            } else {
                AnalysisValueType::Empty
            };
            draft
                .set_depset(
                    set,
                    DepsetOrder::Default,
                    element,
                    usize::from(child.is_some()),
                    AnalysisDepsetOccurrence::new(),
                    inputs.as_slice(),
                )
                .unwrap();
            let mut fields = [set; 10];
            fields[0] = none;
            provider(
                draft,
                ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, "DepInfo").unwrap()),
                &fields,
            )
        };
        let seed = root(&mut draft, None);
        let selected = root(&mut draft, Some(repeated));
        let other = root(&mut draft, Some(foreign));
        let arena = seal_test_rows(draft, other);
        let run = |memo: bool, target, allowance: usize, limit: usize| {
            let mut joint = CcInfos::new().unwrap();
            if memo {
                joint.reserve_wide_memo(0, 0);
                assert!(joint.wide_memo.is_some());
            }
            joint.begin_terminal_shape_work(MAX_WORK);
            let mut originals = Originals::new().unwrap();
            let mut configs = ReceiptConfigurations::default();
            let mut writer = GraphReceiptWriter::new(
                GraphReceiptVerb::Cquery,
                "wide_retry",
                GraphReceiptLimits::new(4, 8192, 65536, 12),
            )
            .unwrap();
            let mut budget = (8192, 65536);
            // Full shape discovery succeeds but the subsequent depset occurrence
            // cannot be admitted. Roll back definitions and their ordinal trial.
            for _ in 0..MAX_DEPSET_OCCURRENCES {
                originals
                    .depset_ordinal(&AnalysisDepsetOccurrence::new())
                    .unwrap();
            }
            let saved = originals.ordinal_checkpoint();
            let baseline = writer.current_digest().unwrap();
            let mut write = |joint: &mut CcInfos,
                             originals: &mut Originals,
                             writer: &mut GraphReceiptWriter,
                             id| {
                joint
                    .write_selected(
                        originals,
                        writer,
                        &mut configs,
                        &mut budget,
                        (0, 0),
                        &arena.value(id).unwrap(),
                    )
                    .unwrap()
            };
            assert_eq!(
                write(&mut joint, &mut originals, &mut writer, selected),
                Err(super::DepsetOrdinalRefusal::LegacyFull.terminal_dep_info_reason())
            );
            assert_eq!(joint.definition_count(), 0);
            assert_eq!(writer.current_digest().unwrap(), baseline);
            assert_eq!(originals.ordinal_checkpoint(), saved);
            // Change the entire ordinal alignment and retry with space.
            originals.allow_terminal_depsets();
            write(&mut joint, &mut originals, &mut writer, seed).unwrap();
            assert_eq!(joint.definition_count(), 3);
            joint.work.set(allowance);
            joint.definition_limit = limit;
            let result = write(&mut joint, &mut originals, &mut writer, target);
            (
                result,
                allowance - joint.work.get(),
                writer.current_digest().unwrap(),
                joint.definition_count(),
                originals.ordinal_checkpoint(),
            )
        };
        let trial = |memo| run(memo, selected, MAX_WORK, MAX_NODES);
        let (Ok(()), cost, digest, n, ordinals) = trial(true) else {
            panic!("wide provider replay")
        };
        let plain = trial(false);
        assert_eq!(plain, (Ok(()), cost + count - 4, digest, n, ordinals));
        assert_eq!(run(true, selected, cost, MAX_NODES), trial(true));
        for short in [0, 1, cost - 1] {
            let result = run(true, selected, short, MAX_NODES);
            assert_eq!((result.0, result.3), (Err(WALK_WORK), 3));
        }
        assert_eq!(
            run(true, other, MAX_WORK, MAX_NODES),
            run(false, other, MAX_WORK, MAX_NODES)
        );
        assert_eq!(
            run(true, selected, MAX_WORK, 7),
            run(false, selected, MAX_WORK, 7)
        );
    }
}

#[cfg(test)]
#[test]
fn rust_shape_reservation_preserves_late_work_and_exact_shared_cap() {
    let mut joint = CcInfos::new().unwrap();
    joint.reserve_rust_shape();
    assert_eq!(joint.proof_work(), [0, 0]);
    assert_eq!(take_work(&joint.work, MAX_WORK / 2 + 1), Err(WALK_WORK));
    take_work(&joint.work, MAX_WORK / 2 - 1).unwrap();
    assert_eq!(joint.proof_work(), [MAX_WORK / 2 - 1, 0]);

    joint.release_rust_shape();
    assert_eq!(joint.proof_work(), [MAX_WORK / 2 - 1, 0]);
    take_work(&joint.work, MAX_WORK / 2 + 1).unwrap();
    assert_eq!(joint.proof_work(), [MAX_WORK, 0]);
    joint.release_rust_shape();
    assert_eq!(take_work(&joint.work, 1), Err(WALK_WORK));
}
