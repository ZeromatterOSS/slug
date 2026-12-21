//! Complete bounded C++ and Rust frames from sealed provider closures.

use std::cell::Cell;
use std::mem::size_of;
use std::ops::Range;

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
use slug_build_api_v2::published_value::PublishedDepset;
use slug_build_api_v2::published_value::PublishedEdgeRange;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedTargetIdentityRef;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_identity_v2::CanonicalLabel;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptWriter;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::super::CC_INFO_CONFIGURATION_UNAVAILABLE;
use super::super::CC_INFO_CONFIGURATION_WORK_LIMIT;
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
const PACKED_INHERITED_CRATE_OVERLAY: u16 = 25;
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
        (PROVIDERS_SOURCE, "DepInfo") => (RUST_DEP_INFO, &[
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
        ]),
        ("@@rules_rust+//rust/private:rustc.bzl", "AliasableDepInfo") => {
            (RUST_ALIAS, &["dep", "name"])
        }
        (PROVIDERS_SOURCE, "DepVariantInfo") => (RUST_VARIANT, &[
            "build_info", "cc_info", "crate_group_info", "crate_info", "dep_info",
        ]),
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

fn crate_field_reference(tag: u8, ordinal: u32) -> CrateFieldReference {
    let [a, b, c, d] = ordinal.to_be_bytes();
    [tag, a, b, c, d]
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
                Some(Form::Native(Node::Header(header.clone()), NATIVE_HEADER_LINK))
            }
            AnalysisValueKind::Depset(set) if atom.value().original_origin().is_none() => {
                Some(Form::Native(Node::NativeSet(set.node_identity()), 9))
            }
            _ => plain(atom.value()).map(Form::Plain),
        },
        // This target has Null configuration and its sole DefaultInfo
        // derives both files and executable from the same source singleton.
        // The NativeSet definition preserves that exact depset and its alias.
        PublishedNode::FileTarget(_) => source_target_parts(original)
            .map(|(_, files)| Form::Native(Node::NativeSet(files.node_identity()), RUST_SOURCE_TARGET)),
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
                    let index = names.binary_search(name).expect("retained CrateInfo declaration");
                    mask & (1 << index) == 0
                }) {
                    return Ok(None);
                }
                Some(mask)
            } else if tag == RUST_VARIANT
                && row.names.iter().map(|name| name.as_str())
                    .eq(names[..2].iter().chain(&names[3..]).copied())
            {
                // Pinned Prost and C++ injection omit crate_group_info.
                // Keep that distinct from an explicitly populated None.
                Some(VARIANT_WITHOUT_GROUP)
            } else {
                if !row.names.iter().map(|name| name.as_str()).eq(names.iter().copied()) {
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
        let high = ((self.0 >> BUILD_INFO_LINK_HIGH_SHIFT) & BUILD_INFO_LINK_HIGH_MASK)
            << DEPSET_BITS;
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
}

type Definitions = SmallMap<Node, ()>;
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
        <= size_of::<(PublishedValueIdentity, LinkLane, u16, [u16; PREFIX_LINK_SLOTS], u8, u16)>()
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
    size_of::<Option<WriterRefusal>>() + size_of::<Option<Box<DefinitionFits>>>() + size_of::<bool>()
        <= size_of::<Option<&str>>()
);

const FAILED_FRAME_FAMILIES: [&str; 5] =
    ["cc_info", "allocator", "dep_info", "crate_group", "crate_info"];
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
        RICH_SHAPE | UNADMITTED | DEP_INFO_TARGET | DEP_INFO_SCHEMA | DEP_INFO_ROLE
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

pub(super) struct CcInfos {
    nodes: Definitions,
    late: Option<LateDefinitions>,
    final_late: Option<LateDefinitions>,
    ordinals: Vec<Definition>,
    definition_limit: usize,
    work: Cell<usize>,
    frame_work: [u32; 2],
    failed_frames: FailedFrameWork,
    build_info_heads: BuildInfoHeads,
    rust_shape_reserved: usize,
    writer_refusal: Option<WriterRefusal>,
    definition_fits: Option<Box<DefinitionFits>>,
    prefix_links: Option<Box<PrefixLinkMemo>>,
    wide_memo: Option<Box<WideMemo>>,
    prefix_link_reuse: [u32; 2],
    terminal_shape_work: bool,
}

pub(super) fn check_definition_scratch(
    capacity: usize,
) -> Result<(), GraphReceiptError> {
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
        // The row-local duplicate check can coexist with pending groups,
        // even when the optional table could not be allocated.
        .zip(GroupSets::storage_bytes(capacity)?.checked_add(size_of::<Option<FieldCapture>>()))
        .zip(AdmittedBuildInfoBody::extra_scratch_bytes())
        .and_then(|((definitions, groups), files)| {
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
                .checked_add(groups.max(files).max(
                    size_of::<[CrateFieldReference; RUST_CRATE_FIELDS.len()]>()
                        + size_of::<[u32; 3]>(),
                ))?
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
    pub(super) fn proof_work(&self) -> [usize; 2] {
        [MAX_WORK - self.work.get() - self.rust_shape_reserved, self.definition_count()]
    }

    pub(super) fn late_rust_shape(&self) -> Option<([usize; 2], LateIndexWork)> {
        self.admits_extended_rust_shapes().then(|| {
            let probe_work = self.late.as_ref().map_or(0, LateDefinitions::probe_work)
                + self.final_late.as_ref().map_or(0, LateDefinitions::probe_work);
            (self.proof_work(), LateIndexWork {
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
            })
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
        self.work.set(self.work.get() + std::mem::take(&mut self.rust_shape_reserved));
    }

    pub(super) fn open_rust_definition_suffix(&mut self) -> Result<(), GraphReceiptError> {
        let capacity = self.ordinals.capacity();
        if self.late.is_none() && capacity > self.nodes.capacity() {
            let primary = capacity.min(LEGACY_LATE_DEFINITIONS) - self.nodes.len();
            let extra = capacity.saturating_sub(LEGACY_LATE_DEFINITIONS);
            self.admit_definition_fits(primary, extra);
            self.admit_prefix_links(primary, extra);
            let late = LateDefinitions::new(primary)?;
            let final_late = (extra != 0).then(|| LateDefinitions::new(extra)).transpose()?;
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

    pub(super) fn finish_terminal_shape_work(&mut self, allowance: usize, previous: usize) -> usize {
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
        let Some(late) = &self.late else {
            return Ok(None);
        };
        if let Some(index) = late.find(key.as_ref(), &self.work)? {
            return Ok(Some(self.nodes.len() + index));
        }
        if let Some(final_late) = &self.final_late
            && final_late.len() != 0
            && let Some(index) = final_late.find(key.as_ref(), &self.work)?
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
            late: None,
            final_late: None,
            ordinals,
            definition_limit: initial,
            work: Cell::new(MAX_WORK),
            frame_work: [0; 2],
            failed_frames: FailedFrameWork::default(),
            build_info_heads: [0; BUILD_INFO_BUCKETS],
            rust_shape_reserved: 0,
            writer_refusal: None,
            definition_fits: None,
            prefix_links: None,
            wide_memo: None,
            prefix_link_reuse: [0; 2],
            terminal_shape_work: false,
        };
        joint.admit_definition_fits(0, 0);
        joint.admit_prefix_links(0, 0);
        Ok(joint)
    }

    fn admit_definition_fits(&mut self, primary: usize, final_rows: usize) {
        let fits = phase_scratch(self.nodes.capacity(), self.ordinals.capacity(), primary, final_rows)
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
        let fits = phase_scratch(self.nodes.capacity(), self.ordinals.capacity(), primary, final_rows)
            .and_then(|bytes| {
                let existing = usize::from(self.definition_fits.is_some()) * size_of::<DefinitionFits>();
                bytes.checked_add(existing)?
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
            let same_prefix = if self.terminal_definition_frontier() { None } else { root_prefix };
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
        (node, slot): (u32, usize),
        root: &PublishedValueRef,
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
        let result = match self.admit_from(root, start, tag) {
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
                );
                if !matches!(&result, Ok(Ok(()))) {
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
            if let Some(late) = &mut self.late {
                if let Some(final_late) = &mut self.final_late {
                    final_late.truncate(start.saturating_sub(LEGACY_LATE_DEFINITIONS));
                }
                late.truncate(start.min(LEGACY_LATE_DEFINITIONS) - self.nodes.len());
            } else {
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
                Ok(Err(reason)) => failed_frame_reason(reason, self.writer_refusal.is_some_and(|refusal| refusal.reason() == *reason)),
                _ => 5,
            };
            let [count, total, max] = &mut self.failed_frames[family][reason];
            *count += 1;
            *total += spent;
            *max = (*max).max(spent);
        }
        result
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
        if !self.terminal_shape_work
            || self.writer_refusal.is_some()
            || budget.0 == 0
            || budget.1 == 0
        {
            return Ok(Err(DEFINITION_LIMIT));
        }
        let Some(root) = provider.original_origin() else {
            return Ok(Err(DEFINITION_LIMIT));
        };
        let fields = provider.fields();
        if take_work(&self.work, 1 + fields.len()).is_err() {
            return Ok(Err(DEFINITION_LIMIT));
        }
        let Some(Form::Edges(RUST_CRATE, range, Some(populated))) = form(root)? else {
            return Ok(Err(DEFINITION_LIMIT));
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
            return Ok(Err(DEFINITION_LIMIT));
        }
        let mut references = [[REQUIRED_LEAF; 5]; RUST_CRATE_FIELDS.len()];
        let mut inherited = links.shell();
        for (position, (((name, field), edge), reference)) in
            fields.iter().zip(edges.iter()).zip(&mut references).enumerate()
        {
            if take_work(&self.work, 1).is_err() {
                return Ok(Err(DEFINITION_LIMIT));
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
            if let Some(body) = required_crate_leaf(name, field) {
                let Some(Form::Plain(actual)) = form(&child)? else {
                    return Ok(Err(DEFINITION_LIMIT));
                };
                if actual.required_crate_leaf().as_ref() != Some(&body) {
                    return Ok(Err(DEFINITION_LIMIT));
                }
            } else {
                if populated_dictionary(&child)?
                    && (name != "rustc_env" || !self.admits_extended_rust_shapes())
                {
                    return Ok(Err(DEFINITION_LIMIT));
                }
                let Ok(Some(index)) = self.definition_index(Node::Sealed(child.identity())) else {
                    return Ok(Err(DEFINITION_LIMIT));
                };
                *reference = crate_field_reference(COMMITTED_DEFINITION, index as u32);
            }
        }
        if selected_links.is_some() && !inherited {
            return Ok(Err(DEFINITION_LIMIT));
        }
        let inherited_shell = if inherited {
            // Resolve all inherited aliases before opening the optional wire
            // trial. A miss spends proof work without taking Source credit
            // or changing either writer budget or ordinal capacity.
            let existing = |value: &PublishedValueRef| match originals
                .resolver
                .existing_resolved_ordinal_with_work(value, |work| {
                    take_work(&self.work, work)
                        .map_err(|_| PublishedValueError::Limit("inherited CrateInfo alias work"))
                }) {
                Ok(ordinal) => Ok(ordinal.map(|ordinal| ordinal.ordinal())),
                Err(PublishedValueError::Limit(_)) => Ok(None),
                Err(error) => Err(super::descriptor_error(error)),
            };
            let alias = if links.shell() {
                u32::MAX
            } else if let Some(alias) = existing(root)? {
                alias
            } else {
                return Ok(Err(DEFINITION_LIMIT));
            };
            for (edge, reference) in edges.iter().zip(&mut references) {
                if reference[0] != REQUIRED_LEAF {
                    continue;
                }
                if take_work(&self.work, 1).is_err() {
                    return Ok(Err(DEFINITION_LIMIT));
                }
                let child = arena.resolve(edge).map_err(|_| INVALID)?;
                let Some(alias) = existing(&child)? else {
                    return Ok(Err(DEFINITION_LIMIT));
                };
                *reference = crate_field_reference(INHERITED_LEAF, alias);
            }
            Some(alias)
        } else {
            None
        };
        let slot = u32::try_from(slot).map_err(|_| INVALID)?;
        if let Some(alias) = inherited_shell {
            let fields = &references[..edges.len()];
            let header = [alias, populated, fields.len() as u32].map(u32::to_be_bytes);
            let result = writer.try_supplement_within(PACKED_INHERITED_CRATE_OVERLAY, budget, |row| {
                write_slot_fields(row, node, slot, |value| {
                    value.bytes_parts([
                        required_body_digest,
                        header.as_flattened(),
                        fields.as_flattened(),
                    ])
                })
            })?;
            return match result {
                Ok(()) => Ok(Ok(())),
                Err(GraphReceiptError::Limit(_)) => Ok(Err(DEFINITION_LIMIT)),
                Err(error) => Err(error),
            };
        }
        let checkpoint = originals.ordinal_checkpoint();
        let result = writer.try_supplement_within(REQUIRED_CRATE_OVERLAY, budget, |row| {
            write_slot_fields(row, node, slot, |value| {
                let alias = resolve_alias(originals, root)?
                    .map_err(|_| UNPROVED_CRATE_OVERLAY)?;
                let shell = [alias, populated].map(u32::to_be_bytes);
                value.record(1, |row| {
                    row.field(1, |value| {
                        value.bytes_parts([required_body_digest, shell.as_flattened()])
                    })?;
                    row.field(2, |value| {
                        value.sequence(edges.len(), |items| {
                            for (edge, mut reference) in edges.iter().zip(references) {
                                if reference[0] == REQUIRED_LEAF {
                                    take_work(&self.work, 1)
                                        .map_err(|_| UNPROVED_CRATE_OVERLAY)?;
                                    let child = arena.resolve(edge).map_err(|_| INVALID)?;
                                    let alias = resolve_alias(originals, &child)?
                                        .map_err(|_| UNPROVED_CRATE_OVERLAY)?;
                                    reference = crate_field_reference(INHERITED_LEAF, alias);
                                }
                                items.item(|value| value.bytes(&reference))?;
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
        match result? {
            Ok(()) => Ok(Ok(())),
            Err(UNPROVED_CRATE_OVERLAY | GraphReceiptError::Limit(_)) => Ok(Err(DEFINITION_LIMIT)),
            Err(error) => Err(error),
        }
    }

    pub(super) fn committed_build_info(
        &self,
        originals: &mut Originals,
        root: &PublishedValueRef,
        metered: bool,
    ) -> Result<Option<u32>, GraphReceiptError> {
        if self.build_info_heads.iter().all(|&head| head == 0)
            || !originals.build_info.probe(1)
        {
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
    ) -> Admission<()> {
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
        let mut build_info_heads = self.build_info_heads;
        for index in frame.fresh.clone() {
            let node = self.definition_node(index).expect("admitted definition");
            let (alias, occurrence, build_info) = match node {
                Node::Sealed(key) => {
                    let original = key.value();
                    let alias = match resolve_alias(originals, original)? {
                        Ok(alias) => alias,
                        Err(reason) => return Ok(Err(reason)),
                    };
                    let occurrence = match original.node() {
                        PublishedNode::Depset(set) => Some(set.occurrence.clone()),
                        _ => None,
                    };
                    let build_info = alias & SYNTHETIC_ORIGINAL_BIT == 0
                        && provider_tag(original) == Some(RUST_BUILD_INFO);
                    (Some(alias), occurrence, build_info)
                }
                Node::NativeSet(set) => (None, Some(set.depset().occurrence()), false),
                Node::Header(_) => (None, None, false),
            };
            let depset = if let Some(occurrence) = occurrence {
                let Some(id) = originals.depset_ordinal(&occurrence) else {
                    return Ok(Err("cc_info_depset_occurrence_limit"));
                };
                Some(id)
            } else {
                None
            };
            let definition = &mut self.ordinals[index];
            definition.set_ordinals(alias, depset)?;
            if build_info {
                let head = &mut build_info_heads[build_info_bucket(alias.expect("sealed alias"))];
                definition.set_build_info_link(*head);
                *head = u16::try_from(index + 1).map_err(|_| INVALID)?;
            }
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

    fn admit_from(&mut self, root: &PublishedValueRef, start: usize, tag: u16) -> Admission<Frame> {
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
        while let Some(node) = self.definition_node(index) {
            let node = node.clone();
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
                                let declared_slot = slot + usize::from(
                                    tag == RUST_VARIANT && populated == Some(VARIANT_WITHOUT_GROUP) && slot >= 2,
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
                                    && matches!((tag, declared_slot), (RUST_ALIAS, 0) | (RUST_VARIANT, 1..=4));
                                let child = match self.add_with_fit(
                                    Node::Sealed(child.identity()),
                                    None,
                                    terminal_child,
                                ) {
                                    Ok(child) => child,
                                    Err(reason) => {
                                        self.remember_prefix_links(
                                            key, link_lane, tag, prefix_links,
                                        );
                                        return Ok(Err(reason));
                                    }
                                };
                                PrefixLinkCapture::remember(
                                    &mut prefix_links, slot, start, child, false,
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
                            let prior = admit!(
                                self.use_prefix_link_proof(key, link_lane, DEPSET_LINKS, start)
                            );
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
                                            key, link_lane, DEPSET_LINKS, prefix_links,
                                        );
                                        return Ok(Err(reason));
                                    }
                                };
                                PrefixLinkCapture::remember(
                                    &mut prefix_links, slot, start, id, edge.is_transitive(),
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
            if !matches!(set.element_type, AnalysisValueType::Empty | AnalysisValueType::Struct) {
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
        value.record(1, |row| {
            row.field(1, |value| value.u32(frame.root))?;
            row.field(2, |value| {
                value.sequence(frame.fresh.len(), |items| {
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
            })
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
                                originals, original, Some(alias), &mut refusal, &mut left,
                            );
                            self.work.set(left);
                            body?
                        } else {
                            AdmittedBuildInfoBody::capture(originals, original, Some(alias), &mut refusal)?
                        };
                        let body = body.ok_or_else(|| GraphReceiptError::Unsupported(
                            if self.terminal_shape_work && BuildInfoRefusal::is_work_refusal(refusal.reason()) {
                                WALK_WORK
                            } else {
                                UNPROVED_BUILD_INFO
                            }
                        ))?;
                        value.record(RUST_BUILD_INFO, |row| {
                            row.field(1, |value| body.write(value, configs))
                        })
                    }
                    Form::Edges(tag, range, populated) => value.record(tag, |row| {
                        row.field(1, |value| {
                            if let Some(links) = self.committed_links(key, frame.link_lane, tag, frame.fresh.start) {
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
                    Form::Set(set) => {
                        write_set(
                            value,
                            6,
                            depset()?,
                            set.order,
                            set.element_type,
                            set.depth,
                            |value| {
                                if let Some(links) = self.committed_links(
                                    key, frame.link_lane, DEPSET_LINKS, frame.fresh.start,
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
                                        let child =
                                            arena.resolve(edge.edge()).map_err(|_| INVALID)?;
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
                        )
                    }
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

fn resolve_alias(originals: &mut Originals, value: &PublishedValueRef) -> Admission<u32> {
    if value.original_slot().is_none() {
        return Ok(original_ordinal(originals, value)?.ok_or("cc_info_synthetic_ordinal_limit"));
    }
    let ordinal = match originals.resolver.identify(value) {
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
    mut draft: slug_build_api_v2::published_value::PublishedValueArenaBuilder,
    last: slug_build_api_v2::published_value::PublishedNodeId,
) -> slug_build_api_v2::published_value::PublishedValueArena {
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::published_value::PublishedNodeId;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;

    #[derive(Debug)]
    struct Originals(usize);
    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn root_count(&self) -> usize {
            self.0
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            NonZeroUsize::new(slot.index() + 1).filter(|key| key.get() <= self.0)
        }
    }

    for index in 0..=last.index() {
        draft
            .set_original_slot(
                PublishedNodeId::new(index).unwrap(),
                PublishedRootSlot::new(index).unwrap(),
            )
            .unwrap();
    }
    draft.seal(Arc::new(Originals(last.index() + 1))).unwrap()
}

#[test]
fn terminal_crate_overlay_reuses_required_bodies_and_exact_committed_definitions() {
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
        let provider = ProviderOccurrence::new(
            rust_crate_info_identity(),
            [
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
            ],
        )
        .with_schema_classification(true);

        let mut draft = PublishedValueArenaBuilder::new();
        let mut crate_edges = Vec::new();
        for (_, value) in provider.fields() {
            let node = draft.reserve().unwrap();
            let atom = match value.kind() {
                AnalysisValueKind::String(text) => draft.string_leaf(text).unwrap(),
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
            .project_provider(provider.fields().iter().map(|(name, value)| {
                let value = if name == "aliases" { &aliases } else { value };
                (name.clone(), value.clone())
            }))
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
    let source_balance = originals.resolver.remaining_work();
    let source_ordinals = originals.resolver.ordinal_checkpoint();
    assert!(source_ordinals > checkpoint);

    // Count one shape check for the provider, two per field, and one
    // descriptor read plus the actual committed lookup per required leaf.
    let mut exact_work = 1 + 2 * exact.fields().len() + required_leaves.len();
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
    joint.work.set(exact_work - 1);
    assert_eq!(
        capture(&joint, &mut originals, &mut writer, &mut budget),
        Err(DEFINITION_LIMIT),
    );
    assert_eq!(joint.work.get(), 0);
    assert_eq!(writer.finished_usage().unwrap(), before);
    assert_eq!(budget, prior_wire_budget);
    assert_eq!(originals.resolver.remaining_work(), source_balance);
    assert_eq!(originals.resolver.ordinal_checkpoint(), source_ordinals);
    joint.work.set(exact_work);
    assert_eq!(
        capture(&joint, &mut originals, &mut writer, &mut budget),
        Ok(()),
    );
    assert_eq!(joint.work.get(), 0);
    assert_eq!(originals.resolver.remaining_work(), source_balance);
    assert_eq!(originals.resolver.ordinal_checkpoint(), source_ordinals);
    assert!(writer.finished_usage().unwrap().0 > before.0);
    assert_eq!(joint.definition_count(), committed);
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
    for (visits, bytes) in [
        (packed_quote.0 - 1, packed_quote.1),
        (packed_quote.0, packed_quote.1 - 1),
    ] {
        let mut refused = fresh_packed();
        joint.work.set(MAX_WORK);
        assert_eq!(
            capture(&joint, &mut originals, &mut refused, &mut (visits, bytes)),
            Err(DEFINITION_LIMIT),
        );
        assert_eq!(refused.finish().unwrap(), fresh_packed().finish().unwrap());
    }

    let mut packed = fresh_packed();
    let mut exact_wire = packed_quote;
    joint.work.set(MAX_WORK);
    assert_eq!(
        capture(&joint, &mut originals, &mut packed, &mut exact_wire),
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
    for (position, ((name, field), edge)) in exact.fields().iter().zip(edges.iter()).enumerate() {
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
    joint.work.set(balance);
    joint.finish_terminal_shape_work(1024, work);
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
        assert_eq!(FAILED_FRAME_REASONS[failed_frame_reason(actual, false)], "occurrence_limit");
    }
    for (reason, expected) in [
        (DEFINITION_LIMIT, "definition_limit"),
        (WALK_WORK, "traversal_limit"),
        (UNADMITTED, "unsupported"),
        ("cc_info_occurrence_unavailable", "other"),
    ] {
        assert_eq!(FAILED_FRAME_REASONS[failed_frame_reason(reason, false)], expected);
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
    assert_eq!(joint.add(Node::Header(empty_header())), Err(DEFINITION_LIMIT));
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
    assert_eq!(Definition::new(Some(last_frozen + 1), None).err(), Some(INVALID));
    assert_eq!(Definition::new(Some(last_synthetic + 1), None).err(), Some(INVALID));
    assert_eq!(Definition::new(None, Some(last_depset + 1)).err(), Some(INVALID));
}

#[cfg(test)]
#[test]
fn joint_rust_definitions_open_the_paid_suffix_at_the_phase_boundary() {
    assert!(CcInfos::with_reserved_rust_definitions().is_ok());
    assert!(CcInfos::with_definition_frontier(MAX_NODES, definition_capacity(MAX_NODES) + 1).is_err());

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
    let variant = ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, "DepVariantInfo").unwrap());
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
    let nested_build = provider(&mut builder, "BuildInfo", BUILD_INFO_FIELDS,
        [empty, none, none, none, none, none, none]);
    let variant_id = ProviderIdentity::user(ProviderId::new(PROVIDERS_SOURCE, "DepVariantInfo").unwrap());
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
    let original_count = configured.index() + 1;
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
            joint.write_selected(
                &mut originals,
                &mut writer,
                &mut configurations,
                &mut budget,
                (ordinal, 2),
                &arena.value(node).unwrap(),
            ).unwrap()
        };
        let mut outcomes: Vec<_> = order.iter()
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
        (writer.finish().unwrap(), allowance - joint.work.get(), outcomes)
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

    let (independent, _, outcomes) = prove(&[(2, child), (1, split), (0, failed)], allowance, true, false);
    assert_eq!(outcomes, [Ok(()), Err(WALK_WORK), Err(WALK_WORK)]);
    assert_eq!(independent, prove(&[(2, child)], MAX_WORK, true, false).0);

    let (staged, used, outcomes) =
        prove(&[(0, parent), (1, small)], MAX_WORK, true, true);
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
    assert!(collision.rejects(Hashed::new_unchecked(hash, &cached_child), frontier, Some(0)));
    assert!(!collision.rejects(Hashed::new_unchecked(hash, &foreign_child), frontier, Some(0)));
    assert!(!collision.rejects(Hashed::new_unchecked(hash, &cached_child), frontier + 1, None));
    assert!(!collision.rejects(Hashed::new_unchecked(hash, &cached_child), frontier, Some(1)));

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
            joint.write_selected(
                &mut originals,
                &mut writer,
                &mut configurations,
                &mut budget,
                (ordinal, 2),
                &arena.value(node).unwrap(),
            ).unwrap()
        };
        let mut attempts = [(Ok(()), 0); 6];
        let first_five = [child, child, dependent, unsupported_dependent, small];
        for (index, node) in first_five.into_iter().enumerate() {
            let before = joint.work.get();
            attempts[index] = (write(&mut joint, index as u32, node), before - joint.work.get());
        }
        if matches!(phase, FitPhase::Widen) {
            assert!(joint.open_remaining_rust_definitions());
            let before = joint.work.get();
            attempts[5] = (write(&mut joint, 5, child), before - joint.work.get());
        }
        (writer.finish().unwrap(), allowance - joint.work.get(), attempts)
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
    let Ok(frame) = shape.admit_from(&parent, 0, DEP_INFO_FRAME).unwrap() else {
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
    ).unwrap();
    let mut budget = (8_192, 65_536);
    let mut write = |joint: &mut CcInfos, writer: &mut GraphReceiptWriter, ordinal, root: &PublishedValueRef| {
        joint.write_selected(&mut originals, writer, &mut configurations, &mut budget, (ordinal, 0), root)
            .unwrap()
    };
    joint.definition_limit = capacity - 1;
    let before = writer.finished_usage().unwrap();
    assert_eq!(write(&mut joint, &mut writer, 0, &parent), Err(DEFINITION_LIMIT));
    assert_eq!(joint.definition_count(), prior);
    assert_eq!(writer.finished_usage().unwrap(), before);
    assert!(joint.open_remaining_rust_definitions());
    assert_eq!(write(&mut joint, &mut writer, 0, &parent), Ok(()));
    assert_eq!(joint.definition_count(), capacity);
    let committed = writer.finished_usage().unwrap();
    assert_eq!(write(&mut joint, &mut writer, 1, &split), Err(DEFINITION_LIMIT));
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
        ).unwrap();
        writer.record(1, |row| row.field(1, |value| value.u32(7))).unwrap();
        let (wire, shape) = super::super::terminal_dep_info_visit_budget(joint_visits, writer.visit_usage());
        let mut budget = (wire, 65_536);
        let previous = if loan {
            take_work(&joint.work, MAX_WORK).unwrap();
            Some(joint.begin_terminal_shape_work(shape))
        } else {
            None
        };
        let result = joint.write_selected(
            &mut originals, &mut writer, &mut configurations, &mut budget, (3, 1), &terminal,
        ).unwrap();
        let spent = previous.map_or(0, |previous| joint.finish_terminal_shape_work(shape, previous));
        if loan {
            assert_eq!(joint.work.get(), 0);
            assert!(!originals.build_info.probe(16));
        }
        let checkpoint = originals.resolver.ordinal_checkpoint();
        let remaining = joint_visits - spent - (wire - budget.0);
        (writer.finish().unwrap(), result, spent, remaining, checkpoint)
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
    assert_eq!((exact, result, exact_shape, remaining), (wire, Ok(()), shape, 0));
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
            let proof = joint.prefix_link_proof(&key(shared), lane, DEPSET_LINKS, start).unwrap();
            if partial {
                assert_eq!(proof.unknown, 1 << 2);
                assert_eq!(proof.slots[..4], [
                    id(b_set) | TRANSITIVE_LINK, id(a), 0, id(a_set) | TRANSITIVE_LINK,
                ]);
                assert!(proof.complete().is_none());
                assert!(joint.definition_index(Node::Sealed(key(c))).unwrap().is_none());
            } else {
                assert_eq!(proof.complete(), Some([
                    id(b_set) | TRANSITIVE_LINK, id(a), id(a_set) | TRANSITIVE_LINK, id(a),
                ].as_slice()));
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
        assert_eq!(joint.prefix_link_reuse, if memo { [1, saved] } else { [0, 0] });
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
        assert_eq!(joint.prefix_link_reuse, if memo { [1, saved] } else { [0, 0] });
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
        draft.set_node(id, PublishedNode::Provider(PublishedProvider {
            identity: identity.into(),
            has_schema: true,
            names: names
                .iter()
                .map(|&name| compact_str::CompactString::from(name))
                .collect::<Arc<[_]>>()
                .into(),
            values,
            files_to_run: None,
        })).unwrap();
        id
    };
    let set = |draft: &mut PublishedValueArenaBuilder, kind, depth, members: &[PublishedDepsetInput]| {
        let id = draft.reserve().unwrap();
        draft.set_depset(id, DepsetOrder::Default, kind, depth, AnalysisDepsetOccurrence::new(), members)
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
        Some(size_of::<GroupSets>()
            + pending.ordered.capacity() * size_of::<u16>()
            + pending.seen.capacity() * size_of::<u64>()),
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
        draft.set_original_slot(
            PublishedNodeId::new(index).unwrap(),
            PublishedRootSlot::new(index).unwrap(),
        ).unwrap();
    }
    let arena = draft.seal(Arc::new(OriginalsBinding(original_count))).unwrap();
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
    assert!(arena.value(shared).unwrap().publication_eq(&arena.value(independent).unwrap()));
    assert!(key(shared) != key(independent));

    let new_writer = || GraphReceiptWriter::new(
        GraphReceiptVerb::Cquery,
        "crate_group_member_test",
        GraphReceiptLimits::new(8, 8_192, 65_536, 12),
    ).unwrap();
    let write = |joint: &mut CcInfos,
                 originals: &mut Originals,
                 writer: &mut GraphReceiptWriter,
                 node: PublishedNodeId,
                 mut budget| {
        joint.write_selected(
            originals,
            writer,
            &mut ReceiptConfigurations::default(),
            &mut budget,
            (node.index() as u32, 2),
            &arena.value(node).unwrap(),
        ).unwrap()
    };

    let run = |clear_proof| {
        let mut joint = CcInfos::new().unwrap();
        let mut writer = new_writer();
        let mut originals = Originals::new().unwrap();
        let budget = (8_192, 65_536);
        assert_eq!(write(&mut joint, &mut originals, &mut writer, first, budget), Ok(()));
        for node in [shared, inner] {
            let index = joint.definition_index(key(node)).unwrap().unwrap();
            assert!(joint.ordinals[index].group_members_proved());
            if clear_proof {
                joint.ordinals[index].0 &= !GROUP_MEMBERS_PROVED;
            }
        }
        let work = joint.work.get();
        assert_eq!(write(&mut joint, &mut originals, &mut writer, second, budget), Ok(()));
        let second_work = work - joint.work.get();
        let work = joint.work.get();
        assert_eq!(write(&mut joint, &mut originals, &mut writer, third, budget), Ok(()));
        (writer.finish().unwrap(), second_work, work - joint.work.get())
    };
    let (wire, reused, independent_work) = run(false);
    let (uncached_wire, reread, uncached_independent_work) = run(true);
    assert_eq!(wire, uncached_wire);
    assert_eq!(reread - reused, 2);
    assert_eq!(independent_work, uncached_independent_work);

    use super::SealedCrateFields;
    use super::super::CqueryReceiptSection;
    use super::super::with_terminal_provider_budget;

    let selected_crate = arena.value(selected_crate).unwrap().project_provider(
        RUST_CRATE_FIELDS.iter().map(|&name| (name, AnalysisValue::none())),
    ).unwrap();
    let run_crate = |wire_limit, balance| {
        let mut joint = CcInfos::new().unwrap();
        joint.definition_limit = 1;
        let mut fields = SealedCrateFields(Some(Originals::new().unwrap()), Some(joint));
        let mut writer = CqueryReceiptSection::new(
            "terminal_direct_crate_residual",
            GraphReceiptLimits::new(2, wire_limit, 65_536, 12),
        ).unwrap();
        writer.record(1, |row| row.field(1, |value| value.u32(7))).unwrap();
        let mut configurations = ReceiptConfigurations::default();
        let before = writer.writer.finished_usage().unwrap();
        let direct = |writer: &mut GraphReceiptWriter,
                      fields: &mut SealedCrateFields,
                      budget: &mut (usize, usize),
                      configurations: &mut ReceiptConfigurations| {
            fields.write_direct_crate(writer, budget, (3, 1), &selected_crate, configurations)
        };
        let mut budget = (balance, 65_536);
        assert_eq!(writer.write(|writer| direct(writer, &mut fields, &mut budget, &mut configurations)).unwrap(), Err(DEFINITION_LIMIT));
        assert_eq!(writer.writer.finished_usage().unwrap(), before);
        assert_eq!(budget, (balance, 65_536));
        fields.1.as_ref().unwrap().work.set(0);
        let mut result = Err(DEFINITION_LIMIT);
        with_terminal_provider_budget(&mut writer, &mut fields, &mut budget, false, |writer, fields, wire, opened| {
            assert!(opened);
            result = writer.write(|writer| direct(writer, fields, wire, &mut configurations))?;
            Ok(())
        }).unwrap();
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
        write(&mut joint, &mut originals, &mut writer, ordinary, (8_192, 65_536)),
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
        write(&mut joint, &mut originals, &mut writer, first, (8_192, 65_536)),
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
    assert_eq!(joint.proof_work()[0], (committed + rolled_back) as usize + 1);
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
                Err("cc_info_depset_occurrence_limit")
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
