//! Complete bounded C++ and Rust frames from sealed provider closures.

use std::ops::Range;

use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::CcHeaderInfo;
use slug_build_api_v2::CcHeaderInfoOccurrence;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::published_value::PublishedDepset;
use slug_build_api_v2::published_value::PublishedEdgeRange;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_identity_v2::CanonicalLabel;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::GraphReceiptWriter;
use starlark_map::small_map::SmallMap;

use super::super::CC_INFO_CONFIGURATION_UNAVAILABLE;
use super::super::CC_INFO_CONFIGURATION_WORK_LIMIT;
use super::super::REQUIRED_CRATE_FIELDS;
use super::super::build_info_shapes::BUILD_INFO_FIELDS;
use super::super::build_info_shapes::PROVIDERS_SOURCE;
use super::super::native_payloads::write_slot_fields;
use super::super::write_artifact_with;
use super::super::write_crate_label;
use super::Originals;
use super::ReceiptConfigurations;
use super::Written;
use super::build_info::AdmittedBuildInfoBody;
use super::build_info::original_ordinal;

pub(super) const MAX_NODES: usize = 4096;
const MAX_WORK: usize = 65_536;
const MAX_SCRATCH: usize = 1 << 20;
const INVALID: GraphReceiptError = GraphReceiptError::Unsupported("invalid sealed CcInfo");
const UNADMITTED: &str = "cc_info_unadmitted_payload";
const WALK_WORK: &str = "cc_info_traversal_work_limit";

const ALLOCATOR_LIBRARIES: u16 = 40;
const ALLOCATOR_IMPL: u16 = 41;
const RUST_DEP_INFO: u16 = 42;
const RUST_ALIAS: u16 = 43;
const RUST_VARIANT: u16 = 44;
const RUST_CRATE: u16 = 45;
const COMMITTED_CRATE_FRAME: u16 = 17;
const RUST_BUILD_INFO: u16 = 46;
const RUST_CRATE_GROUP: u16 = 47;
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
        _ => None,
    }
}

pub(in crate::runtime::configured_receipt) fn is_selected_link_payload(
    identity: &ProviderIdentity,
) -> bool {
    matches!(selected_tag(identity), Some(12 | 13))
}

pub(in crate::runtime::configured_receipt) fn is_selected_rust_payload(
    identity: &ProviderIdentity,
) -> bool {
    matches!(selected_tag(identity), Some(DEP_INFO_FRAME | CRATE_GROUP_FRAME))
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

#[derive(Clone)]
enum Node {
    Sealed(PublishedValueRef),
    NativeSet(AnalysisDepset),
    Header(CcHeaderInfo),
}

#[derive(Eq, Hash, PartialEq)]
enum Key {
    Sealed(PublishedValueIdentity),
    NativeSet(AnalysisDepsetNodeIdentity),
    Header(CcHeaderInfoOccurrence),
}

impl Node {
    fn key(&self) -> Key {
        match self {
            Self::Sealed(value) => Key::Sealed(value.identity()),
            Self::NativeSet(set) => Key::NativeSet(set.node_identity()),
            Self::Header(header) => Key::Header(header.occurrence().clone()),
        }
    }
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

impl Scalar<'_> {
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
                Some(Form::Native(Node::Header(header.clone()), 8))
            }
            AnalysisValueKind::Depset(set) if atom.value().original_origin().is_none() => {
                Some(Form::Native(Node::NativeSet(set.clone()), 9))
            }
            _ => plain(atom.value()).map(Form::Plain),
        },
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
        // Populated LTO/backends and extra-link callback providers are outside
        // this closed vocabulary. Preserve the empty dictionary occurrence.
        PublishedNode::Dictionary(edges)
            if arena.edges(*edges).map_err(|_| INVALID)?.is_empty() =>
        {
            Some(Form::EmptyDict)
        }
        PublishedNode::Depset(set) => Some(Form::Set(set)),
        _ => None,
    };
    Ok(form)
}

fn provider_tag(value: &PublishedValueRef) -> Option<u16> {
    match value.node() {
        PublishedNode::Provider(value) => schema(value.identity.as_ref()).map(|(tag, _)| tag),
        _ => None,
    }
}

fn admits_rust_child(tag: u16, slot: usize, child: &PublishedValueRef) -> bool {
    let kind = child.value_type();
    let provider = provider_tag(child);
    match (tag, slot) {
        (RUST_DEP_INFO, 0) => matches!(kind, AnalysisValueType::None | AnalysisValueType::Artifact),
        (RUST_DEP_INFO, _) => match child.node() {
            PublishedNode::Depset(_) => true,
            PublishedNode::Native(value) => matches!(value.value().kind(), AnalysisValueKind::Depset(_)),
            _ => false,
        },
        (RUST_ALIAS, 0) => provider == Some(RUST_CRATE),
        (RUST_ALIAS, 1) => kind == AnalysisValueType::String,
        (RUST_VARIANT, 0) => kind == AnalysisValueType::None || provider == Some(RUST_BUILD_INFO),
        (RUST_VARIANT, 2) => kind == AnalysisValueType::None || provider == Some(RUST_CRATE_GROUP),
        (RUST_VARIANT, 1) => kind == AnalysisValueType::None || provider == Some(32),
        (RUST_VARIANT, 3) => kind == AnalysisValueType::None || provider == Some(RUST_CRATE),
        (RUST_VARIANT, 4) => kind == AnalysisValueType::None || provider == Some(RUST_DEP_INFO),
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

struct Definition {
    node: Node,
    alias: Option<u32>,
    depset: Option<u32>,
}

type Definitions = SmallMap<Key, Definition>;
// Temporary exact definition indices for the stricter CrateGroup depset role.
type GroupSets = SmallMap<u32, ()>;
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
}

pub(super) struct CcInfos {
    nodes: Definitions,
    work: usize,
    rust_shape_reserved: usize,
    writer_refusal: Option<&'static str>,
}

fn take_work(work: &mut usize, count: usize) -> Result<(), &'static str> {
    *work = work.checked_sub(count).ok_or(WALK_WORK)?;
    Ok(())
}

impl CcInfos {
    pub(super) fn proof_work(&self) -> [usize; 2] {
        [MAX_WORK - self.work - self.rust_shape_reserved, self.nodes.len()]
    }

    // Both admitted families use the same definition/alias tables. Reserve
    // half the existing shape work for the later Rust pass, and let it also
    // use whatever work the C++/allocator pass leaves.
    pub(super) fn reserve_rust_shape(&mut self) {
        debug_assert_eq!(self.rust_shape_reserved, 0);
        self.rust_shape_reserved = self.work.min(MAX_WORK / 2);
        self.work -= self.rust_shape_reserved;
    }

    pub(super) fn release_rust_shape(&mut self) {
        self.work += std::mem::take(&mut self.rust_shape_reserved);
    }

    pub(super) fn optional_writer_exhausted(&self) -> bool {
        self.writer_refusal.is_some()
    }

    pub(super) fn new() -> Result<Self, GraphReceiptError> {
        Definitions::storage_bytes_for_capacity(MAX_NODES)
            .zip(GroupSets::storage_bytes_for_capacity(MAX_NODES))
            .zip(AdmittedBuildInfoBody::extra_scratch_bytes())
            .and_then(|((definitions, groups), files)| {
                // Group validation ends before the optional writer visits
                // BuildInfo definitions, one body at a time.
                definitions.checked_add(groups.max(files))
            })
            .filter(|&bytes| bytes <= MAX_SCRATCH)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        Ok(Self {
            nodes: Definitions::with_capacity(MAX_NODES),
            work: MAX_WORK,
            rust_shape_reserved: 0,
            writer_refusal: None,
        })
    }

    fn add(&mut self, node: Node) -> Result<u32, &'static str> {
        take_work(&mut self.work, 1)?;
        let key = node.key();
        if let Some(index) = self.nodes.get_index_of(&key) {
            return Ok(index as u32);
        }
        let index = self.nodes.len();
        if index == MAX_NODES {
            return Err("cc_info_definition_limit");
        }
        self.nodes.insert(
            key,
            Definition {
                node,
                alias: None,
                depset: None,
            },
        );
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
        if let Some(reason) = self.writer_refusal {
            return Ok(Err(reason));
        }
        let PublishedNode::Provider(provider) = root.node() else {
            return Err(INVALID);
        };
        let tag = selected_tag(provider.identity.as_ref()).ok_or(INVALID)?;
        let start = self.nodes.len();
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
            Ok(Err(reason)) => Ok(Err(reason)),
            Err(cause) => Err(cause),
        };
        if !matches!(&result, Ok(Ok(()))) {
            while self.nodes.len() > start {
                let _ = self.nodes.pop();
            }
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
        if let Some(reason) = self.writer_refusal {
            return Ok(Err(reason));
        }
        // A failed joint frame rolls back all of its fresh definitions.
        // Reuse only the exact committed descriptor in this same writer.
        let Some(index) = self
            .nodes
            .get_index_of(&Key::Sealed(root.identity()))
            .filter(|_| provider_tag(root) == Some(RUST_CRATE))
        else {
            return Ok(Err("crate_info_original_projection_partial"));
        };
        let before = writer.finished_usage()?;
        let slot = u32::try_from(slot).map_err(|_| INVALID)?;
        let reference = [node, slot, index as u32].map(u32::to_be_bytes);
        let row = writer.try_record_within(COMMITTED_CRATE_FRAME, *budget, |row| {
            row.field(1, |value| value.bytes(reference.as_flattened()))
        })?;
        self.finish_trial_row(writer, budget, before, row)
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
                        self.writer_refusal = Some(CC_INFO_CONFIGURATION_WORK_LIMIT);
                        Ok(Err(CC_INFO_CONFIGURATION_WORK_LIMIT))
                    }
                    _ => Err(cause),
                };
            }
        }
        for index in frame.fresh.clone() {
            let (_, definition) = self.nodes.get_index(index).expect("admitted definition");
            let key = definition.node.key();
            let (alias, occurrence) = match &definition.node {
                Node::Sealed(original) => {
                    let alias = match resolve_alias(originals, original)? {
                        Ok(alias) => alias,
                        Err(reason) => return Ok(Err(reason)),
                    };
                    let occurrence = match original.node() {
                        PublishedNode::Depset(set) => Some(set.occurrence.clone()),
                        _ => None,
                    };
                    (Some(alias), occurrence)
                }
                Node::NativeSet(set) => (None, Some(set.occurrence())),
                Node::Header(_) => (None, None),
            };
            let definition = self.nodes.get_mut(&key).expect("admitted definition");
            definition.alias = alias;
            if let Some(occurrence) = occurrence {
                let Some(id) = originals.depset_ordinal(&occurrence) else {
                    return Ok(Err("cc_info_depset_occurrence_limit"));
                };
                definition.depset = Some(id);
            }
        }

        let (visits, bytes) = writer.finished_usage()?;
        let slot = u32::try_from(slot).map_err(|_| INVALID)?;
        match writer.try_record_within(tag, *budget, |row| {
            write_slot_fields(row, node, slot, |value| {
                self.write(value, frame, configurations, originals)
            })
        }) {
            Err(GraphReceiptError::Unsupported(
                reason @ (UNPROVED_BUILD_INFO | CC_INFO_CONFIGURATION_UNAVAILABLE),
            )) => Ok(Err(reason)),
            Err(GraphReceiptError::Unsupported(CC_INFO_CONFIGURATION_WORK_LIMIT)) => {
                self.writer_refusal = Some(CC_INFO_CONFIGURATION_WORK_LIMIT);
                Ok(Err(CC_INFO_CONFIGURATION_WORK_LIMIT))
            }
            Err(cause) => Err(cause),
            Ok(result) => self.finish_trial_row(writer, budget, (visits, bytes), result),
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
                let reason = match limit {
                    GraphReceiptLimit::Rows => "cc_info_receipt_row_limit",
                    GraphReceiptLimit::Visits => "cc_info_receipt_visit_limit",
                    GraphReceiptLimit::Bytes => "cc_info_receipt_byte_limit",
                    GraphReceiptLimit::Depth => "cc_info_receipt_depth_limit",
                };
                self.writer_refusal = Some(reason);
                Ok(Err(reason))
            }
        }
    }

    fn check_configuration(
        &self,
        index: usize,
        configs: &mut ReceiptConfigurations,
    ) -> Result<(), GraphReceiptError> {
        let (_, definition) = self.nodes.get_index(index).expect("admitted definition");
        let mut check = |file: &AnalysisArtifact| -> Result<(), GraphReceiptError> {
            if let AnalysisArtifact::Derived { owner, output } = file {
                configs.admitted_id(owner.configuration_backing())?;
                configs.admitted_id(output.root().configuration().canonical_bytes_backing())?;
            }
            Ok(())
        };
        match &definition.node {
            Node::Sealed(original) => {
                if let Some(Form::Plain(Scalar::File(file))) = form(original)? {
                    check(file)?;
                }
            }
            Node::NativeSet(set) => {
                for input in set.successors() {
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
        let rust = matches!(tag, DEP_INFO_FRAME | CRATE_GROUP_FRAME);
        let unsupported = match tag {
            CRATE_GROUP_FRAME => "crate_group_unadmitted_payload",
            DEP_INFO_FRAME => "dep_info_unadmitted_payload",
            _ => UNADMITTED,
        };
        let mut group_sets = None;
        macro_rules! admit {
            ($result:expr) => {
                match $result {
                    Ok(value) => value,
                    Err(reason) => return Ok(Err(reason)),
                }
            };
        }
        let root = admit!(self.add(Node::Sealed(root.clone())));
        let mut index = start;
        while let Some((_, definition)) = self.nodes.get_index(index) {
            let node = definition.node.clone();
            match &node {
                Node::Sealed(original) => {
                    let Some(form) = form(original)? else {
                        return Ok(Err(unsupported));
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
                            let edges = arena.edges(range).map_err(|_| INVALID)?;
                            for (slot, edge) in edges.iter().enumerate() {
                                let child = arena.resolve(edge).map_err(|_| INVALID)?;
                                let declared_slot = slot + usize::from(
                                    tag == RUST_VARIANT && populated == Some(VARIANT_WITHOUT_GROUP) && slot >= 2,
                                );
                                if rust && !admits_rust_child(tag, declared_slot, &child) {
                                    return Ok(Err(unsupported));
                                }
                                if !admits_child(tag, slot, &child) {
                                    return Ok(Err("allocator_libraries_unadmitted_payload"));
                                }
                                let child = admit!(self.add(Node::Sealed(child)));
                                if tag == RUST_CRATE_GROUP {
                                    group_sets
                                        .get_or_insert_with(|| GroupSets::with_capacity(MAX_NODES))
                                        .insert(child, ());
                                }
                            }
                        }
                        Form::Set(set) => {
                            for edge in arena.depset_inputs(set).map_err(|_| INVALID)?.iter() {
                                let child = arena.resolve(edge.edge()).map_err(|_| INVALID)?;
                                admit!(self.add(Node::Sealed(child)));
                            }
                        }
                        Form::Native(node, _) => {
                            admit!(self.add(node));
                        }
                    }
                }
                Node::NativeSet(set) => {
                    if !matches!(
                        set.element_type(),
                        AnalysisValueType::Empty
                            | AnalysisValueType::Artifact
                            | AnalysisValueType::Label
                            | AnalysisValueType::String
                    ) {
                        return Ok(Err(UNADMITTED));
                    }
                    for child in set.successors() {
                        match child {
                            AnalysisDepsetSuccessor::Transitive(child) => {
                                admit!(self.add(Node::NativeSet(child)));
                            }
                            AnalysisDepsetSuccessor::Direct(leaf) => {
                                admit!(take_work(&mut self.work, 1));
                                if plain(leaf).is_none() {
                                    return Ok(Err(UNADMITTED));
                                }
                            }
                        }
                    }
                }
                Node::Header(header) => {
                    let model = header.model();
                    for child in &model.deps {
                        admit!(self.add(Node::Header(child.clone())));
                    }
                    for files in header_files(header) {
                        admit!(take_work(&mut self.work, files.len()));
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
        }))
    }

    // Each retained depset is now in the shared table. Verify its member role
    // once per trial before assigning publication ordinals or writing bytes.
    fn validate_group_sets(&mut self, mut groups: GroupSets) -> Admission<()> {
        const MEMBERS: &str = "crate_group_unadmitted_members";
        let mut index = 0;
        while let Some((&id, _)) = groups.get_index(index) {
            let (_, definition) = self.nodes.get_index(id as usize).ok_or(INVALID)?;
            let Node::Sealed(value) = &definition.node else {
                return Err(INVALID);
            };
            let PublishedNode::Depset(set) = value.node() else {
                return Ok(Err(MEMBERS));
            };
            if !matches!(set.element_type, AnalysisValueType::Empty | AnalysisValueType::Struct) {
                return Ok(Err(MEMBERS));
            }
            let arena = value.arena();
            for edge in arena.depset_inputs(set).map_err(|_| INVALID)?.iter() {
                if let Err(limit) = take_work(&mut self.work, 1) {
                    return Ok(Err(limit));
                }
                let child = arena.resolve(edge.edge()).map_err(|_| INVALID)?;
                if edge.is_transitive() {
                    let child = self.nodes.get_index_of(&Key::Sealed(child.identity())).ok_or(INVALID)?;
                    groups.insert(child as u32, ());
                } else if provider_tag(&child) != Some(RUST_VARIANT) {
                    return Ok(Err(MEMBERS));
                }
            }
            index += 1;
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
                    for index in frame.fresh {
                        let (_, definition) =
                            self.nodes.get_index(index).expect("admitted definition");
                        items.item(|value| {
                            value.record(1, |row| {
                                row.field(1, |value| value.u32(index as u32))?;
                                if let Some(alias) = definition.alias {
                                    row.field(2, |value| value.u32(alias))?;
                                }
                                row.field(3, |value| {
                                    self.write_definition(value, definition, configurations, originals)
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
        self.nodes
            .get_index_of(&node.key())
            .map(|id| id as u32)
            .ok_or(INVALID)
    }

    fn write_definition(
        &self,
        value: GraphReceiptValue<'_>,
        definition: &Definition,
        configs: &mut ReceiptConfigurations,
        originals: &mut Originals,
    ) -> Written {
        let depset = || definition.depset.ok_or(INVALID);
        match &definition.node {
            Node::Sealed(original) => {
                let arena = original.arena();
                match form(original)?.ok_or(INVALID)? {
                    Form::Plain(scalar) => scalar.write(value, configs),
                    Form::EmptyDict => value.record(5, |_| Ok(())),
                    Form::BuildInfo => {
                        // Capture one body inside the tentative residual
                        // frame. Only sealed configuration IDs are usable.
                        let body = AdmittedBuildInfoBody::capture(originals, original)?
                            .ok_or(GraphReceiptError::Unsupported(UNPROVED_BUILD_INFO))?;
                        value.record(RUST_BUILD_INFO, |row| {
                            row.field(1, |value| body.write(value, configs))
                        })
                    }
                    Form::Edges(tag, range, populated) => value.record(tag, |row| {
                        let edges = arena.edges(range).map_err(|_| INVALID)?;
                        row.field(1, |value| {
                            value.sequence(edges.len(), |items| {
                                for edge in edges.iter() {
                                    let child = arena.resolve(edge).map_err(|_| INVALID)?;
                                    items.item(|value| {
                                        value.u32(self.ordinal(Node::Sealed(child))?)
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
                        let inputs = arena.depset_inputs(set).map_err(|_| INVALID)?;
                        write_set(
                            value,
                            6,
                            depset()?,
                            set.order,
                            set.element_type,
                            set.depth,
                            |value| {
                                value.sequence(inputs.len(), |items| {
                                    for edge in inputs.iter() {
                                        let child =
                                            arena.resolve(edge.edge()).map_err(|_| INVALID)?;
                                        let id = self.ordinal(Node::Sealed(child))?;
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
                set.order(),
                set.element_type(),
                set.depth(),
                |value| {
                    let inputs = set.successors();
                    value.sequence(inputs.len(), |items| {
                        for input in inputs {
                            items.item(|value| match input {
                                AnalysisDepsetSuccessor::Direct(leaf) => {
                                    plain(leaf).ok_or(INVALID)?.write(value, configs)
                                }
                                AnalysisDepsetSuccessor::Transitive(child) => {
                                    value.u32(self.ordinal(Node::NativeSet(child))?)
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
        "receipt original occurrence entries" => "cc_info_occurrence_ordinal_limit",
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
    }
}

#[cfg(test)]
#[test]
fn rust_shape_reservation_preserves_late_work_and_exact_shared_cap() {
    let mut joint = CcInfos::new().unwrap();
    joint.reserve_rust_shape();
    assert_eq!(joint.proof_work(), [0, 0]);
    assert_eq!(take_work(&mut joint.work, MAX_WORK / 2 + 1), Err(WALK_WORK));
    take_work(&mut joint.work, MAX_WORK / 2 - 1).unwrap();
    assert_eq!(joint.proof_work(), [MAX_WORK / 2 - 1, 0]);

    joint.release_rust_shape();
    assert_eq!(joint.proof_work(), [MAX_WORK / 2 - 1, 0]);
    take_work(&mut joint.work, MAX_WORK / 2 + 1).unwrap();
    assert_eq!(joint.proof_work(), [MAX_WORK, 0]);
    joint.release_rust_shape();
    assert_eq!(take_work(&mut joint.work, 1), Err(WALK_WORK));
}
