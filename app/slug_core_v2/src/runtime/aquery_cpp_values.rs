//! Retained C++ value roots, using the compiler recipe's owned publication.
//! Definition ordinals preserve aliases across the roots and actions. Native
//! guards stay local to the receipt and their addresses never enter its bytes.

use std::mem::size_of;
use std::path::Path;

use slug_analysis_v2::ConfigurationKind;
use slug_analysis_v2::ConfiguredActionOwnerContext;
use slug_analysis_v2::ConfiguredExecGroup;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_analysis_v2::PlatformSemanticFact;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepset;
use slug_build_api_v2::AnalysisDepsetNodeIdentity;
use slug_build_api_v2::AnalysisDepsetOccurrence;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisNumber;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::ArtifactInputSource;
use slug_build_api_v2::ArtifactInputs;
use slug_build_api_v2::CcHeaderInfo;
use slug_build_api_v2::CcHeaderInfoOccurrence;
use slug_build_api_v2::CallableDefinitionSpan;
use slug_build_api_v2::CallableParameterMode;
use slug_build_api_v2::DepsetOrder;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::RetainedCppFragment;
use slug_build_api_v2::analysis_value::AnalysisProjectionIdentity;
use slug_build_api_v2::analysis_value::owner_witness::{WitnessBudget, WitnessError, WitnessWriter};
use slug_build_api_v2::cc_features::CcFeatureOccurrence;
use slug_build_api_v2::cc_features::CcToolchainFeatures;
use slug_build_api_v2::cc_variables::CcToolchainVariables;
use slug_build_api_v2::cc_variables::CcVariableCacheEntry;
use slug_build_api_v2::cc_variables::CcVariablesKind;
use slug_build_api_v2::cc_variables::CcVariablesOccurrence;
use slug_build_api_v2::package_specification::receipt as package_receipt;
use slug_build_api_v2::published_value::FunctionEvaluationOwner;
use slug_build_api_v2::published_value::FunctionOwnerDomain;
use slug_build_api_v2::published_value::FunctionSymbolName;
use slug_build_api_v2::published_value::PublishedCcVariables;
use slug_build_api_v2::published_value::PublishedEdge;
use slug_build_api_v2::published_value::PublishedEdgeRange;
use slug_build_api_v2::published_value::PublishedFunction;
use slug_build_api_v2::published_value::PublishedIntrinsic;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedParameterRequirement;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedValueError;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::PublishedVariableSeed;
use slug_build_api_v2::published_value::SealedOccurrenceResolver;
use slug_build_api_v2::published_value::write_configured_callable_definition;
use slug_loading_v2::function_owner::BzlWitnessBudget;
use slug_loading_v2::function_owner::BzlWitnessError;
use slug_loading_v2::function_owner::configured_callable_source_witness;
use slug_loading_v2::function_owner::portable_bzl_owner_witness;
use slug_loading_v2::function_owner::portable_bzl_source_witness;
use slug_query_v2::receipt::GraphReceiptError;
use slug_query_v2::receipt::GraphReceiptLimit;
use slug_query_v2::receipt::GraphReceiptRecord;
use slug_query_v2::receipt::GraphReceiptValue;
use slug_query_v2::receipt::WrittenGraphValue;
use starlark_map::small_map::SmallMap;

use super::CppOwnerPhase;
use super::super::aquery_file_action_fields::write_field_artifact;
use super::super::aquery_spawn_fields::pairs;
use super::super::configured_receipt::write_exec_group;
use super::super::configured_receipt::write_label;
use super::super::configured_receipt::write_provider_identity;
use super::cpp_features::write_toolchain_model;

pub(super) const OWNER_SUPPLEMENT: u16 = 2;
const OWNER_DEFINITION_FIELD: u16 = 3;
const MAX_NODES: usize = 4096;
const OWNER_ALIAS_FIELD: u16 = OWNER_DEFINITION_FIELD + MAX_NODES as u16;
const MAX_SCRATCH: usize = 1 << 20;
type Written = Result<WrittenGraphValue, GraphReceiptError>;

const INVALID_ORIGINAL: GraphReceiptError =
    GraphReceiptError::Unsupported("invalid sealed C++ receipt value");

// rules_cc 0.2.17 archive 283fa1cdaaf172337898749cf4b9b1ef5ea269da59540954e51fba0e7b8f277a.
const PIC_MEMBER: &str = "cc/private/rules_impl/cc_toolchain_info.bzl";
const PIC_SOURCE_SHA256: [u8; 32] = [
    0xf1, 0x95, 0x89, 0x57, 0x21, 0x47, 0xb7, 0xdc, 0x8f, 0x1b, 0x16, 0xab, 0x96, 0x79, 0x1b, 0x76,
    0x51, 0x92, 0x3c, 0x36, 0x82, 0x1a, 0xed, 0x70, 0x86, 0x8a, 0x74, 0xbb, 0xfc, 0xe9, 0x63, 0xf5,
];
const PIC_DEFINITION: CallableDefinitionSpan = CallableDefinitionSpan {
    start: 681,
    end: 738,
};

fn pinned_pic_witness(
    origin: &PublishedValueRef,
    function: &PublishedFunction,
    work: &mut BzlWitnessBudget,
) -> Result<([u8; 32], [u8; 32]), &'static str> {
    let code = &function.code;
    let arena = origin.arena();
    let source = code.source.data();
    let package = source.root.label.package();
    let [parameter] = function.parameters.as_ref() else {
        return Err("signature");
    };
    if origin.original_slot().is_none() {
        return Err("original_slot");
    }
    if function.symbol.owner().domain() != FunctionOwnerDomain::BzlLoad {
        return Err("owner_domain");
    }
    if code.name != "_needs_pic_for_dynamic_libraries" || code.definition != PIC_DEFINITION {
        return Err("definition");
    }
    if parameter.name != "feature_configuration"
        || parameter.mode != CallableParameterMode::NamedOnly
        || parameter.requirement != PublishedParameterRequirement::Required
        || parameter.annotation.is_some()
        || function.return_annotation.is_some()
    {
        return Err("signature");
    }
    if !function.capture_names.is_empty()
        || !arena.edges(function.captures).map_err(|_| "environment")?.is_empty()
        || !code.globals.is_empty()
    {
        return Err("environment");
    }
    if package.repo().as_str() != "rules_cc+"
        || package.package().as_str() != "cc/private/rules_impl"
        || source.root.label.target().as_str() != "cc_toolchain_info.bzl"
        || source.root.source.archive_coordinate() != Some((package.repo(), Path::new(PIC_MEMBER)))
        || !source.reachable.first().is_some_and(|member| {
            member.identity == source.root && member.source_digest == PIC_SOURCE_SHA256
        })
    {
        return Err("source_pin");
    }
    let literals = arena.edges(code.dependencies).map_err(|_| "dependencies")?;
    if literals.len() != 1 {
        return Err("dependencies");
    }
    let literal = literals
        .get(0)
        .and_then(|edge| arena.resolve(edge).ok())
        .ok_or("dependencies")?;
    let is_feature = match literal.node() {
        PublishedNode::Leaf(leaf) => {
            matches!(leaf.scalar(), Some(PublishedScalar::String("supports_pic")))
        }
        PublishedNode::Native(atom) => {
            atom.value().original_origin().is_none()
                && atom.value().as_str() == Some("supports_pic")
        }
        _ => false,
    };
    if !is_feature {
        return Err("dependencies");
    }
    Ok((
        portable_bzl_owner_witness(function.symbol.owner(), work).map_err(|error| match error {
            BzlWitnessError::Limit => "owner_limit",
            _ => "owner_witness",
        })?,
        portable_bzl_source_witness(&code.source, work).map_err(|error| match error {
            BzlWitnessError::Limit => "source_limit",
            _ => "source_witness",
        })?,
    ))
}

pub(super) struct CppFunctionRefusal {
    pub(super) definition: usize,
    pub(super) reason: &'static str,
    pub(super) domain: &'static str,
    pub(super) original: bool,
    pub(super) span: CallableDefinitionSpan,
    pub(super) parameters: usize,
    pub(super) captures: usize,
    pub(super) globals: usize,
    pub(super) dependencies: Option<usize>,
    pub(super) source: Option<[u8; 32]>,
}

impl CppFunctionRefusal {
    fn new(
        definition: usize,
        reason: &'static str,
        origin: &PublishedValueRef,
        function: &PublishedFunction,
    ) -> Self {
        let source = function.code.source.data();
        Self {
            definition,
            reason,
            domain: match function.symbol.owner().domain() {
                FunctionOwnerDomain::BzlLoad => "bzl_load",
                FunctionOwnerDomain::ConfiguredRule => "configured_rule",
                FunctionOwnerDomain::ConfiguredAspect => "configured_aspect",
            },
            original: origin.original_slot().is_some(),
            span: function.code.definition,
            parameters: function.parameters.len(),
            captures: function.capture_names.len(),
            globals: function.code.globals.len(),
            dependencies: origin
                .arena()
                .edges(function.code.dependencies)
                .ok()
                .map(|edges| edges.len()),
            source: source.reachable.first()
                .filter(|member| member.identity == source.root)
                .map(|member| member.source_digest),
        }
    }
}

#[cfg(all(test, feature = "native-probe-observer"))]
fn pinned_dynamic_runtime_callback(origin: &PublishedValueRef, function: &PublishedFunction) -> bool {
    let code = &function.code;
    let source = code.source.data();
    let package = source.root.label.package();
    code.name == "dynamic_runtime_lib_func"
        && code.definition == (CallableDefinitionSpan { start: 1287, end: 1336 })
        && package.repo().as_str() == "rules_cc+"
        && package.package().as_str() == "cc/private/rules_impl"
        && source.root.label.target().as_str() == "cc_toolchain_info.bzl"
        && source.root.source.archive_coordinate() == Some((package.repo(), Path::new(PIC_MEMBER)))
        && source.reachable.first().is_some_and(|member| {
            member.identity == source.root && member.source_digest == PIC_SOURCE_SHA256
        })
        && origin.original_slot().is_some()
}

#[cfg(all(test, feature = "native-probe-observer"))]
pub(super) fn observe_dynamic_runtime_owner(
    ordinal: u32,
    definition: usize,
    origin: &PublishedValueRef,
    context: &ConfiguredActionOwnerContext,
) -> (serde_json::Value, Option<serde_json::Value>) {
    use slug_analysis_v2::starlark_rule::observe_configured_rule_owner_witness;
    use slug_build_api_v2::ProviderOccurrence;
    use slug_build_api_v2::analysis_value::owner_witness::{WitnessBudget, WitnessError};

    fn selected_cc(
        context: &ConfiguredActionOwnerContext,
    ) -> Result<(&ConfiguredTargetKey, &ProviderOccurrence), &'static str> {
        let selected = context.toolchain().ok_or("no_context")?;
        let rows = selected.rows();
        if rows.len() > 64 {
            return Err("selection_limit");
        }
        let mut candidate = None;
        for selection in rows.iter().filter_map(|row| row.selected()) {
            let info = selection.info();
            if !info.identity().is_builtin("ToolchainInfo") {
                continue;
            }
            if info.fields().len() > 16 {
                return Err("selection_limit");
            }
            if matches!(
                info.field("cc_provider_in_toolchain").map(AnalysisValue::kind),
                Some(AnalysisValueKind::Boolean(true))
            ) && candidate.replace(selection).is_some() {
                return Err("ambiguous_cc");
            }
        }
        let candidate = candidate.ok_or("no_cc_selection")?;
        let Some(AnalysisValueKind::Provider(cc)) =
            candidate.info().field("cc").map(AnalysisValue::kind)
        else {
            return Err("cc_carrier");
        };
        if !cc.has_schema() || cc.fields().len() > 128
            || !cc.identity().user_id().is_some_and(|id| {
                id.source_label() == "@@rules_cc+//cc/private/rules_impl:cc_toolchain_info.bzl"
                    && id.exported_name() == "CcToolchainInfo"
            })
        {
            return Err("cc_carrier");
        }
        Ok((candidate.actual_implementation(), cc))
    }

    fn alias(
        resolver: &mut SealedOccurrenceResolver,
        a: Option<&PublishedValueRef>,
        b: Option<&PublishedValueRef>,
    ) -> &'static str {
        let (Some(a), Some(b)) = (a, b) else { return "no_original"; };
        let (Some(a_slot), Some(b_slot)) = (a.original_slot(), b.original_slot()) else {
            return "no_original";
        };
        if let (Some(a_raw), Some(b_raw)) = (
            a.arena().originals().anchored_occurrence(a_slot),
            b.arena().originals().anchored_occurrence(b_slot),
        ) {
            return if a_raw == b_raw { "same_frozen" } else { "distinct_frozen" };
        }
        if a.same_original(b) {
            return "same_descriptor";
        }
        match resolver.identify(a).and_then(|a| resolver.identify(b).map(|b| (a, b))) {
            // Different descriptors cannot share a synthetic ordinal.
            Ok((Some(a), Some(b))) if a == b => "same_frozen",
            Ok((Some(_), Some(_))) => "no_shared_proof",
            Ok(_) => "no_original",
            Err(PublishedValueError::Limit(_)) => "alias_limit",
            Err(_) => "alias_invalid",
        }
    }

    let PublishedNode::Function(function) = origin.node() else {
        unreachable!("selected sealed runtime callback")
    };
    let selected = selected_cc(context);
    let (matched, phase, error, callable_refusal, mixed_usage, locator) =
        observe_configured_rule_owner_witness(
            function.symbol.owner(),
            selected.as_ref().ok().map(|(key, _)| *key),
            &mut WitnessBudget::new(32_768, 1 << 20),
        );
    let codec = match error {
        None => "ok",
        Some(WitnessError::Unsupported) => "unsupported",
        Some(WitnessError::Limit) => "limit",
        Some(WitnessError::Invalid) => "invalid",
    };
    let (selection, callback, capture) = match selected {
        Err(reason) => (reason, "not_inspected", "not_inspected"),
        Ok((_, cc)) => {
            let Ok(mut resolver) = SealedOccurrenceResolver::new(4, 8192, 64 << 10) else {
                return (serde_json::json!([
                    ordinal, definition, "selected", matched, "alias_limit", "alias_limit", phase, codec,
                ]), None);
            };
            let field = |name| cc.field(name).and_then(AnalysisValue::original_origin);
            let callback = alias(&mut resolver, Some(origin), field("dynamic_runtime_lib"));
            let arena = origin.arena();
            let captured = (function.capture_names.len() == 1
                && function.capture_names[0] == "dynamic_runtime_lib")
                .then(|| arena.edges(function.captures).ok())
                .flatten()
                .filter(|edges| edges.len() == 1)
                .and_then(|edges| arena.resolve(edges.get(0)?).ok())
                .and_then(|cell| match cell.node() {
                    PublishedNode::Cell { contents: Some(edge) } => cell.arena().resolve(*edge).ok(),
                    _ => None,
                });
            let capture = captured.as_ref().map_or("capture_shape", |captured| {
                alias(&mut resolver, Some(captured), field("_dynamic_runtime_lib_depset"))
            });
            ("selected", callback, capture)
        }
    };
    let mut row = serde_json::json!([
        ordinal, definition, selection, matched, callback, capture, phase, codec
    ]);
    if selection == "selected" && matched == Some(true) {
        let extra = if let Some((slot, failed)) = callable_refusal {
            Some(serde_json::json!([
                slot,
                failed.component,
                failed.available[0],
                failed.available[1],
                failed.requested[0],
                failed.requested[1],
            ]))
        } else {
            mixed_usage.map(
                |(stage, [entry_work, entry_bytes, work, bytes], original)| {
                    let mut observation = serde_json::json!([
                        stage,
                        entry_work,
                        entry_bytes,
                        entry_work - work,
                        entry_bytes - bytes,
                        work,
                        bytes,
                    ]);
                    if let Some(refused) = original {
                        let mut charge = serde_json::json!([
                            refused.site,
                            refused.available[0],
                            refused.available[1],
                            refused.requested[0],
                            refused.requested[1],
                        ]);
                        if let Some(progress) = refused.prefix_progress {
                            charge.as_array_mut().expect("original charge").push(serde_json::json!([
                                progress.next_row,
                                progress.requested_row,
                                progress.materialized,
                            ]));
                        }
                        observation
                            .as_array_mut()
                            .expect("mixed witness observation")
                            .push(charge);
                    }
                    observation
                },
            )
        };
        if let Some(extra) = extra {
            row.as_array_mut()
                .expect("owner observation row")
                .push(extra);
        }
    }
    let locator = locator.map(|locator| {
        let Some((dependency, owner, provider, path)) = locator else {
            return serde_json::json!([ordinal, definition]);
        };
        serde_json::json!([
            ordinal, definition, dependency, path.mixed_root, hex::encode(owner), hex::encode(provider),
            path.row, path.original_slot, path.imports, path.steps(),
        ])
    });
    (row, locator)
}

pub(super) fn additional_owner_context(context: &ConfiguredActionOwnerContext) -> bool {
    let platform = context.platform_fact().expect("checked C++ platform");
    // These values were already implicit in the original complete row.
    context.exec_group() != &ConfiguredExecGroup::Default
        || context.toolchain().is_some()
        || !context.platform_constraints().is_empty()
        || context.raw_platform_fact() != Some(platform)
        || platform.missing_toolchain_error.is_some()
}

fn optional_label(value: GraphReceiptValue<'_>, label: Option<&slug_identity_v2::CanonicalLabel>) -> Written {
    match label {
        Some(label) => value.present(|value| write_label(value, label)),
        None => value.absent(),
    }
}

fn configured_key(
    value: GraphReceiptValue<'_>,
    key: &ConfiguredTargetKey,
    compact: bool,
) -> Written {
    let configuration = key.configuration().slug_configuration()
        .ok_or(GraphReceiptError::Unsupported("unproved C++ owner configuration"))?;
    value.record(1, |row| {
        row.field(1, |value| write_label(value, key.label()))?;
        row.field(2, |value| value.u32(match key.configuration().kind() {
            ConfigurationKind::Target => 1,
            ConfigurationKind::Exec => 2,
            ConfigurationKind::HostLike => 3,
            ConfigurationKind::NoConfig => 4,
        }))?;
        row.field(3, |value| {
            if compact {
                let len = u64::try_from(configuration.canonical_bytes().len())
                    .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
                let mut commitment = [0; 40];
                commitment[..8].copy_from_slice(&len.to_be_bytes());
                commitment[8..].copy_from_slice(configuration.projection().as_bytes());
                value.bytes(&commitment)
            } else {
                value.bytes(configuration.canonical_bytes())
            }
        })?;
        row.field(4, |value| value.boolean(key.should_apply_rule_transition()))?;
        row.field(5, |value| optional_label(value, key.toolchain_execution_platform().map(AsRef::as_ref)))
    })
}

fn platform_fact(value: GraphReceiptValue<'_>, fact: &PlatformSemanticFact) -> Written {
    value.record(1, |row| {
        row.field(1, |value| pairs(
            value, fact.exec_properties.iter().map(|(k, v)| (k.as_str(), v.as_str())),
        ))?;
        row.field(2, |value| match fact.missing_toolchain_error.as_deref() {
            Some(error) => value.present(|value| value.text(error)),
            None => value.absent(),
        })
    })
}

fn depset_order(order: DepsetOrder) -> u32 {
    match order {
        DepsetOrder::Default => 1,
        DepsetOrder::Postorder => 2,
        DepsetOrder::Preorder => 3,
        DepsetOrder::Topological => 4,
    }
}

fn same_variable_body(left: &CcToolchainVariables, right: &CcToolchainVariables) -> bool {
    let (left, right) = (left.model(), right.model());
    // Analysis can lower the shared EmptyVariablesHolder occurrence into
    // independent bodies. An empty body has no descendant aliases to compare.
    std::ptr::eq(left, right)
        || (left.kind == right.kind
            && [left, right].into_iter().all(|body| {
                body.parent.is_none() && body.locals.is_empty() && body.cache.is_empty()
            }))
}

fn variable_kind(kind: CcVariablesKind) -> u32 {
    match kind {
        CcVariablesKind::Map => 1,
        CcVariablesKind::Single => 2,
    }
}

fn original_alias_error(error: PublishedValueError) -> GraphReceiptError {
    match error {
        PublishedValueError::Limit("receipt original occurrence bytes") => {
            GraphReceiptError::Limit(GraphReceiptLimit::Bytes)
        }
        PublishedValueError::Limit("receipt original occurrence work") => {
            GraphReceiptError::Limit(GraphReceiptLimit::Visits)
        }
        PublishedValueError::Limit(_) => GraphReceiptError::Limit(GraphReceiptLimit::Rows),
        _ => INVALID_ORIGINAL,
    }
}

#[derive(Eq, Hash, PartialEq)]
enum Key {
    Variable(CcVariablesOccurrence),
    VariableBody(CcVariablesOccurrence),
    Container(AnalysisProjectionIdentity),
    Depset(AnalysisDepsetNodeIdentity),
    Header(CcHeaderInfoOccurrence),
    ToolchainFeatures(CcFeatureOccurrence),
    CppFragment(RetainedCppFragment),
    Original(PublishedValueIdentity),
}

#[derive(Clone)]
enum Node {
    Variable(CcToolchainVariables, Option<u32>),
    VariableAlias,
    Container(AnalysisValue),
    Depset(AnalysisDepset),
    Header(CcHeaderInfo),
    ToolchainFeatures(CcToolchainFeatures),
    DeclaredCppFragment(u32),
    IndependentCppFragment(RetainedCppFragment),
    Original(PublishedValueRef),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum CppOmissionSite {
    Original(&'static str),
    Native(&'static str),
    FilesToRun {
        role: &'static str,
        launch: &'static str,
    },
}

impl std::fmt::Display for CppOmissionSite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Original(kind) => {
                write!(f, "cpp_original_{}", kind.to_ascii_lowercase())
            }
            Self::Native(kind) => write!(f, "cpp_native_{}", kind.to_ascii_lowercase()),
            Self::FilesToRun { role, launch } => write!(f, "cpp_files_to_run_{role}_{launch}"),
        }
    }
}

const INPUT_ROLES: [&str; 5] = ["mandatory", "cache_key", "declared", "builtin", "prunable"];

const ACTION: usize = MAX_NODES;
const NO_LINK: u16 = u16::MAX;
const MISSING: u8 = 1;
const PRIOR: u8 = 2;
const UNKNOWN: u8 = 4;

struct CoverageNode {
    mask: u8,
    incoming: u16,
}

impl Default for CoverageNode {
    fn default() -> Self {
        Self {
            mask: 0,
            incoming: NO_LINK,
        }
    }
}

struct CoverageLink {
    parent: u16,
    next: u16,
}

/// Writer-side product over the exact descriptor references. Completed earlier
/// definitions are closed, so only fresh references need temporary links.
struct RecipeCoverage {
    nodes: Vec<CoverageNode>,
    links: Vec<CoverageLink>,
    pending: Vec<(u16, u8)>,
    first: usize,
    parent: usize,
    exhausted: bool,
}

impl RecipeCoverage {
    fn fixed_bytes() -> usize {
        (MAX_NODES + 1) * (size_of::<CoverageNode>() + 3 * size_of::<(u16, u8)>())
            + size_of::<Self>()
    }

    fn new(bytes: usize) -> Option<Self> {
        fn reserve<T>(count: usize) -> Option<Vec<T>> {
            let mut rows = Vec::new();
            rows.try_reserve_exact(count).ok()?;
            (rows.capacity() == count).then_some(rows)
        }
        let links = bytes.checked_sub(Self::fixed_bytes())? / size_of::<CoverageLink>();
        // A u16 index is sufficient for every definition and link. The
        // largest index is reserved for a missing link.
        let links = reserve(links.min(NO_LINK as usize))?;
        let mut nodes = reserve(MAX_NODES + 1)?;
        nodes.resize_with(MAX_NODES + 1, CoverageNode::default);
        Some(Self {
            nodes,
            links,
            pending: reserve(3 * (MAX_NODES + 1))?,
            first: 0,
            parent: ACTION,
            exhausted: false,
        })
    }

    fn begin(&mut self, first: usize) {
        self.first = first;
        self.parent = ACTION;
        self.nodes[ACTION] = CoverageNode::default();
        self.links.clear();
        self.pending.clear();
        self.exhausted = false;
    }

    fn reference(&mut self, child: usize) {
        if child < self.first {
            let child = self.nodes[child].mask;
            if child != 0 {
                self.nodes[self.parent].mask |= child | PRIOR;
            }
        } else if self.links.len() == self.links.capacity() {
            self.exhausted = true;
        } else {
            let node = &mut self.nodes[child];
            self.links.push(CoverageLink {
                parent: self.parent as u16,
                next: node.incoming,
            });
            node.incoming = (self.links.len() - 1) as u16;
        }
    }

    fn finish(&mut self, end: usize) {
        if self.exhausted {
            for node in &mut self.nodes[self.first..end] {
                node.mask = UNKNOWN;
            }
            self.nodes[ACTION].mask = UNKNOWN;
            return;
        }
        for id in self.first..end {
            let mask = self.nodes[id].mask;
            if mask != 0 {
                self.pending.push((id as u16, mask));
            }
        }
        // Each bit changes at most once per node. Propagation tolerates
        // arbitrary ordinal order and needs no recursive re-walk.
        let mut cursor = 0;
        while let Some(&(id, bits)) = self.pending.get(cursor) {
            cursor += 1;
            let mut link = self.nodes[id as usize].incoming;
            while link != NO_LINK {
                let edge = &self.links[link as usize];
                let node = &mut self.nodes[edge.parent as usize];
                let added = bits & !node.mask;
                if added != 0 {
                    node.mask |= added;
                    self.pending.push((edge.parent, added));
                }
                link = edge.next;
            }
        }
    }
}

#[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
pub(super) struct ConfiguredCallbackStop {
    pub(super) definition: u16,
    pub(super) part: &'static str,
    pub(super) offered: [usize; 2],
    pub(super) spent: [usize; 2],
    pub(super) owner: Option<slug_analysis_v2::starlark_rule::CompactConfiguredOwnerStop>,
}

struct CompleteCallableProof {
    owner: Option<(FunctionEvaluationOwner, [u8; 32])>,
}

impl CompleteCallableProof {
    fn owner_digest(
        &mut self,
        owner: &FunctionEvaluationOwner,
        budget: &mut WitnessBudget,
        prove: impl FnOnce(&FunctionEvaluationOwner, &mut WitnessBudget) -> Result<[u8; 32], WitnessError>,
    ) -> Result<[u8; 32], WitnessError> {
        budget.charge(1, 0)?;
        if let Some((prior, digest)) = &self.owner
            && prior.same_storage(owner)
        {
            return Ok(*digest);
        }
        let digest = prove(owner, budget)?;
        self.owner = Some((owner.clone(), digest));
        Ok(digest)
    }

    fn write(
        &mut self,
        values: &mut CppValues,
        row: &mut GraphReceiptRecord<'_>,
        field: u16,
        origin: &PublishedValueRef,
    ) -> Result<(), GraphReceiptError> {
        let work = row.remaining_visits();
        let bytes = values.portable_callbacks.preimage_bytes();
        let mut budget = WitnessBudget::new(work, bytes);
        const CONTROLS: usize = size_of::<WitnessBudget>()
            + 2 * size_of::<WitnessWriter<'static>>()
            + size_of::<BzlWitnessBudget>();
        let scratch = values.original_alias_bytes.saturating_sub(CONTROLS);
        #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
        let part = std::cell::Cell::new("descriptor");
        #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
        let mut owner_stop = None;
        let result = (|| {
            let mut writer = WitnessWriter::new(&mut budget, b"slug-cpp-configured-def-v1")?;
            write_configured_callable_definition(
                &mut writer,
                origin,
                |owner, budget| {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
                    part.set("owner");
                    let result = self.owner_digest(owner, budget, |owner, budget| {
                        #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
                        return slug_analysis_v2::starlark_rule::observe_compact_configured_rule_owner_attempt(
                            owner, budget, scratch, &mut owner_stop,
                        );
                        #[cfg(not(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer")))]
                        slug_analysis_v2::starlark_rule::compact_configured_rule_owner_witness(
                            owner, budget, scratch,
                        )
                    });
                    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
                    if result.is_ok() {
                        part.set("descriptor");
                    }
                    result
                },
                |authority, budget| {
                    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
                    part.set("source");
                    let result = configured_callable_source_witness(authority, budget);
                    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
                    if result.is_ok() {
                        part.set("descriptor");
                    }
                    result
                },
                &mut |child, _| {
                    let ordinal = values
                        .node_id(Key::Original(child.identity()), Node::Original(child.clone()))
                        .map_err(|error| match error {
                            GraphReceiptError::Limit(_) => WitnessError::Limit,
                            _ => WitnessError::Invalid,
                        })?;
                    if let Some(coverage) = &mut values.coverage {
                        coverage.reference(ordinal as usize);
                    }
                    Ok(ordinal)
                },
            )?;
            Ok(writer.finish())
        })();
        let (left, preimage_bytes) = budget.remaining();
        values.portable_callbacks.charge_preimage_bytes(bytes - preimage_bytes)
            .map_err(|_| GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        row.charge_shape_visits(work - left)?;
        let written = (|| {
            let digest = result.map_err(|error| match error {
                WitnessError::Limit => GraphReceiptError::Unsupported("C++ callable witness limit"),
                WitnessError::Unsupported | WitnessError::Invalid => INVALID_ORIGINAL,
            })?;
            #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
            part.set("wire");
            values.original_aliases.mark();
            row.field(field, |value| value.record(27, |row| {
                row.field(1, |value| value.bytes(&digest))
            }))
        })();
        #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
        if written.is_err() {
            values.configured_callback_stop = Some(ConfiguredCallbackStop {
                definition: field - OWNER_DEFINITION_FIELD,
                part: part.get(),
                offered: [work, bytes],
                spent: [work - left, bytes - preimage_bytes],
                owner: owner_stop,
            });
        }
        written
    }
}

// The optional census is exact through the committed alias prefix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct OriginalAliasProgress {
    prefix: Option<u16>,
    frozen: Option<u16>,
}

const _: () = {
    assert!(MAX_NODES <= u16::MAX as usize);
    assert!(size_of::<OriginalAliasProgress>() <= size_of::<Option<usize>>());
};

impl OriginalAliasProgress {
    fn first(self) -> Option<usize> {
        self.prefix.map(usize::from)
    }

    fn mark(&mut self) {
        self.prefix.get_or_insert(0);
    }

    fn advance(&mut self, written: usize, frozen: Option<usize>) {
        debug_assert!(written <= MAX_NODES && frozen.is_none_or(|count| count <= written));
        self.prefix = Some(written as u16);
        self.frozen = frozen.map(|count| count as u16);
    }
}

#[derive(Clone, Copy)]
struct CppPrimaryBookmark {
    nodes: usize,
    depsets: usize,
    original_aliases: OriginalAliasProgress,
}

enum OwnerCompletion {
    Inactive,
    Bookmarked(CppPrimaryBookmark),
    Active(CompleteCallableProof),
}

// The bookmark shares the inactive complete-callable storage throughout
// the legacy frame, so ordinary alias-decoder scratch keeps its old quote.
const _: () = assert!(size_of::<OwnerCompletion>() <= size_of::<Option<CompleteCallableProof>>());

impl OwnerCompletion {
    fn active(&self) -> bool {
        matches!(self, Self::Active(_))
    }

    fn bookmark(&self) -> Option<CppPrimaryBookmark> {
        match self {
            Self::Bookmarked(primary) => Some(*primary),
            _ => None,
        }
    }
}

pub(super) struct CppValues {
    nodes: SmallMap<Key, Node>,
    depset_occurrences: SmallMap<AnalysisDepsetOccurrence, ()>,
    written: usize,
    coverage: Option<RecipeCoverage>,
    original: Option<CppOmissionSite>,
    native: Option<CppOmissionSite>,
    files_to_run: Option<CppOmissionSite>,
    portable_callbacks: BzlWitnessBudget,
    first_function_refusal: Option<CppFunctionRefusal>,
    #[cfg(all(test, feature = "native-probe-observer"))]
    dynamic_runtime_callback: Option<(usize, PublishedValueRef)>,
    package_work: usize,
    original_alias_bytes: usize,
    original_aliases: OriginalAliasProgress,
    completion: OwnerCompletion,
    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
    configured_callback_stop: Option<ConfiguredCallbackStop>,
}

impl CppValues {
    pub(super) fn new() -> Result<Self, GraphReceiptError> {
        let graph_scratch = MAX_SCRATCH - package_receipt::SCRATCH_BYTES;
        let table_bytes = SmallMap::<Key, Node>::storage_bytes_for_capacity(MAX_NODES)
            .zip(SmallMap::<AnalysisDepsetOccurrence, ()>::storage_bytes_for_capacity(MAX_NODES))
            .and_then(|(nodes, occurrences)| nodes.checked_add(occurrences))
            .filter(|&bytes| bytes <= graph_scratch)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        let coverage = RecipeCoverage::new(graph_scratch - table_bytes);
        // Preserve the ordinary graph and link capacities. The room beyond
        // their actual reservations can pay a temporary alias decoder.
        let original_alias_bytes = coverage.as_ref().map_or(0, |proof| {
            let used = RecipeCoverage::fixed_bytes()
                + proof.links.capacity() * size_of::<CoverageLink>()
                + size_of::<SealedOccurrenceResolver>()
                + size_of::<Option<usize>>()
                + size_of::<usize>();
            (graph_scratch - table_bytes).saturating_sub(used)
        });
        Ok(Self {
            nodes: SmallMap::with_capacity(MAX_NODES),
            depset_occurrences: SmallMap::with_capacity(MAX_NODES),
            written: 0,
            coverage,
            original: None,
            native: None,
            files_to_run: None,
            // One cumulative meter for the optional owner suffix. A failed
            // candidate still spends its work, with no new retained backing.
            portable_callbacks: BzlWitnessBudget::without_mapping_memo(32_768, 8 << 20),
            first_function_refusal: None,
            #[cfg(all(test, feature = "native-probe-observer"))]
            dynamic_runtime_callback: None,
            package_work: package_receipt::WORK_BYTES,
            original_alias_bytes,
            original_aliases: OriginalAliasProgress::default(),
            completion: OwnerCompletion::Inactive,
            #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
            configured_callback_stop: None,
        })
    }

    #[cfg(all(test, feature = "installed-cquery-diagnostic", feature = "native-probe-observer"))]
    pub(super) fn take_configured_callback_stop(&mut self) -> Option<ConfiguredCallbackStop> {
        self.configured_callback_stop.take()
    }

    pub(super) fn bookmark_primary(&mut self) {
        if self.coverage.is_some() && matches!(self.completion, OwnerCompletion::Inactive) && self.written == self.nodes.len() {
            self.completion = OwnerCompletion::Bookmarked(CppPrimaryBookmark {
                nodes: self.nodes.len(),
                depsets: self.depset_occurrences.len(),
                original_aliases: self.original_aliases,
            });
        }
    }

    pub(super) fn primary_definition_counts(&self) -> Option<[u32; 2]> {
        let primary = self.completion.bookmark()?;
        Some([primary.nodes as u32, primary.depsets as u32])
    }

    fn completion_rewind_work(&self, primary: CppPrimaryBookmark) -> Option<usize> {
        let nodes = self.nodes.ordered_suffix_retirement_work(primary.nodes, MAX_NODES)?;
        let depsets = self.depset_occurrences.ordered_suffix_retirement_work(primary.depsets, MAX_NODES)?;
        // Quote the whole coverage suffix reset before either table changes.
        let cells = self.nodes.len().checked_sub(primary.nodes)?.checked_add(1)?;
        nodes.checked_add(depsets)?.checked_add(cells)
    }

    pub(super) fn begin_owner_completion(
        &mut self,
        work: &mut usize,
    ) -> Result<(), GraphReceiptError> {
        const ROWS: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Rows);
        const BYTES: GraphReceiptError = GraphReceiptError::Limit(GraphReceiptLimit::Bytes);
        let primary = self.completion.bookmark().ok_or(INVALID_ORIGINAL)?;
        if self.coverage.is_none() || self.completion.active() || primary.nodes > self.written {
            return Err(INVALID_ORIGINAL);
        }
        // The compact census occupies the old inline prefix slot. Keep
        // the existing conservative bookmark/control debit.
        type PreviousBookmark = (usize, usize, Option<usize>);
        let controls = 2 * size_of::<Option<PreviousBookmark>>()
            + size_of::<OwnerCompletion>() + size_of::<CompleteCallableProof>();
        let bytes = self.original_alias_bytes.checked_sub(controls).ok_or(BYTES)?;
        let quote = self.completion_rewind_work(primary).ok_or(ROWS)?;
        *work = work.checked_sub(quote).ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Visits))?;
        let discarded_end = self.nodes.len();
        // The combined admission above checked both maps before either changed.
        self.nodes.try_retire_ordered_suffix(primary.nodes, MAX_NODES, |_| Ok::<(), ()>(()))
            .expect("preflighted C++ definition prefix");
        self.depset_occurrences.try_retire_ordered_suffix(primary.depsets, MAX_NODES, |_| Ok::<(), ()>(()))
            .expect("preflighted C++ depset occurrence prefix");
        let coverage = self.coverage.as_mut().expect("preflighted C++ coverage");
        coverage.nodes[primary.nodes..discarded_end].fill_with(CoverageNode::default);
        coverage.begin(primary.nodes);
        self.written = primary.nodes;
        self.original_aliases = primary.original_aliases;
        self.original = None;
        self.native = None;
        self.files_to_run = None;
        self.first_function_refusal = None;
        #[cfg(all(test, feature = "native-probe-observer"))]
        {
            self.dynamic_runtime_callback = None;
        }
        // Keep the remaining package and callable preimage allowances. The
        // legacy path has already spent its share of these bounded ledgers.
        self.original_alias_bytes = bytes;
        self.completion = OwnerCompletion::Active(CompleteCallableProof { owner: None });
        Ok(())
    }

    fn charge_complete_coverage(
        &self,
        row: &mut GraphReceiptRecord<'_>,
    ) -> Result<(), GraphReceiptError> {
        if let Some(proof) = &self.coverage
            && self.completion.active()
        {
            let new = self.written - proof.first;
            row.charge_shape_visits(new + 3 * (new + proof.links.len() + 1))?;
        }
        Ok(())
    }

    pub(super) fn recipe_omission(&self) -> Option<&'static str> {
        let mask = self
            .coverage
            .as_ref()
            .map_or(UNKNOWN, |proof| proof.nodes[ACTION].mask);
        if mask & UNKNOWN != 0 {
            Some("cpp_compile_recipe_proof_unavailable")
        } else if mask & PRIOR != 0 {
            Some("cpp_compile_prior_descriptor")
        } else if mask != 0 {
            Some("cpp_compile_retained_recipe")
        } else {
            None
        }
    }

    fn mark_omission(&mut self) {
        if let Some(proof) = &mut self.coverage {
            proof.nodes[proof.parent].mask |= MISSING;
        }
    }

    pub(super) fn take_function_refusal(&mut self) -> Option<CppFunctionRefusal> {
        self.first_function_refusal.take()
    }

    #[cfg(all(test, feature = "native-probe-observer"))]
    pub(super) fn take_dynamic_runtime_callback(&mut self) -> Option<(usize, PublishedValueRef)> {
        self.dynamic_runtime_callback.take()
    }

    pub(super) fn take_omission_sites(&mut self) -> impl Iterator<Item = CppOmissionSite> {
        [
            self.original.take(),
            self.native.take(),
            self.files_to_run.take(),
        ]
        .into_iter()
        .flatten()
    }

    pub(super) fn write(
        &mut self,
        value: GraphReceiptValue<'_>,
        variables: &CcToolchainVariables,
        context: &AnalysisValue,
        input_roles: [&ArtifactInputs; 5],
        declaration_fragment: Option<(u32, &RetainedCppFragment)>,
    ) -> Written {
        if let Some(proof) = &mut self.coverage {
            proof.begin(self.written);
        }
        let result = value.record(1, |row| {
            let fragment = declaration_fragment
                .map(|(action, fragment)| {
                    self.node_id(
                        Key::CppFragment(fragment.clone()),
                        Node::DeclaredCppFragment(action),
                    )
                })
                .transpose()?;
            row.field(1, |value| self.variable_ref(value, variables))?;
            row.field(2, |value| self.value(value, context))?;
            row.field(3, |value| {
                value.sequence(input_roles.len(), |roles| {
                    for (role, inputs) in INPUT_ROLES.into_iter().zip(input_roles) {
                        roles.item(|value| self.input_sources(value, role, inputs))?;
                    }
                    Ok(())
                })
            })?;
            row.field(4, |value| self.write_definitions(value, false))?;
            if let Some(id) = fragment {
                // This action's exact declaration fragment shares the graph
                // occurrence, even if an earlier row provided its body.
                row.field(5, |value| value.u32(id))?;
            }
            self.charge_complete_coverage(row)
        });
        self.finish_proof(result)
    }

    pub(super) fn write_additional_owner(
        &mut self,
        row: &mut GraphReceiptRecord<'_>,
        action: u32,
        owner: &ConfiguredActionOwnerContext,
        phase: &mut CppOwnerPhase,
    ) -> Result<(), GraphReceiptError> {
        if let Some(proof) = &mut self.coverage {
            proof.begin(self.written);
        }
        let result = (|| {
            row.field(1, |value| value.u32(action))?;
            *phase = CppOwnerPhase::Context;
            row.field(2, |value| self.owner_context(value, owner))?;
            // The field number binds the same exact definition ordinal used
            // by primary recipes and earlier accepted owner frames. Keeping
            // the body directly under the supplement gives feature models
            // the same depth allowance as the declaration-side model.
            self.write_owner_definitions(row, phase)?;
            *phase = CppOwnerPhase::Frame;
            self.charge_complete_coverage(row)
        })();
        self.finish_proof(result)
    }

    fn write_owner_definitions(
        &mut self,
        row: &mut GraphReceiptRecord<'_>,
        phase: &mut CppOwnerPhase,
    ) -> Result<(), GraphReceiptError> {
        *phase = CppOwnerPhase::Definitions;
        self.write_definition_fields(row, OWNER_DEFINITION_FIELD, true, Some(&mut *phase))?;
        *phase = CppOwnerPhase::FrozenAliases;
        let Some(first) = self.original_aliases.first() else {
            return Ok(());
        };
        if first > self.written || self.written != self.nodes.len() {
            return Err(INVALID_ORIGINAL);
        }
        row.charge_shape_visits(self.written - first)?;
        let is_frozen = |node: &&Node| {
            matches!(node, Node::Original(origin) if origin.original_slot().is_some())
        };
        let entries = if self.completion.active() {
            // The existing paid suffix scan also counts its frozen rows. The
            // last original decides whether any new alias links are needed.
            let mut last_original = None;
            let mut frozen = 0;
            for id in first..self.written {
                if let Some((_, Node::Original(origin))) = self.nodes.get_index(id) {
                    last_original = Some(id);
                    frozen += usize::from(origin.original_slot().is_some());
                }
            }
            let previous = self.original_aliases.frozen.map(usize::from);
            if previous.is_some_and(|count| count > first) {
                return Err(INVALID_ORIGINAL);
            }
            if last_original.is_none() {
                self.original_aliases.advance(self.written, previous);
                return Ok(());
            }
            // Pay the full alias replay, and count the old prefix once if it
            // was never admitted by this completion writer.
            row.charge_shape_visits(self.written + if previous.is_none() { first } else { 0 })?;
            previous.unwrap_or_else(|| self.nodes.values().take(first).filter(is_frozen).count()) + frozen
        } else {
            if !(first..self.written).any(|id| matches!(self.nodes.get_index(id), Some((_, Node::Original(_))))) {
                self.original_aliases.advance(self.written, None);
                return Ok(());
            }
            // The ordinary writer keeps its previous proof and debit order.
            row.charge_shape_visits(2 * self.written)?;
            self.nodes.values().filter(is_frozen).count()
        };
        // The complete immutable prefix establishes the same first-encounter
        // aliases on every trial. Only the new descriptor range emits links.
        let (init, index_bytes) = SealedOccurrenceResolver::initial_index_quote(entries)
            .ok_or(GraphReceiptError::Limit(GraphReceiptLimit::Bytes))?;
        if index_bytes > self.original_alias_bytes {
            return Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes));
        }
        row.charge_shape_visits(init)?;
        let mut resolver = SealedOccurrenceResolver::new(entries, row.remaining_visits(), self.original_alias_bytes)
            .map_err(original_alias_error)?;
        for (id, node) in self.nodes.values().enumerate() {
            let Node::Original(origin) = node else {
                continue;
            };
            let alias = if origin.original_slot().is_none() {
                // Synthetic descriptors have their own local occurrence.
                u32::MAX - id as u32
            } else {
                let work = resolver.remaining_work();
                resolver.charge_terminal_work(work.saturating_sub(row.remaining_visits()))
                    .map_err(original_alias_error)?;
                let before = resolver.remaining_work();
                let alias = resolver.identify(origin);
                row.charge_shape_visits(before - resolver.remaining_work())?;
                alias.map_err(original_alias_error)?
                    .ok_or(GraphReceiptError::Unsupported("unproved frozen C++ original occurrence"))?
                    .ordinal()
            };
            if id >= first {
                row.field(OWNER_ALIAS_FIELD + id as u16, |value| value.u32(alias))?;
            }
        }
        self.original_aliases.advance(
            self.written,
            self.completion.active().then_some(entries),
        );
        Ok(())
    }

    fn write_definitions(&mut self, value: GraphReceiptValue<'_>, owner: bool) -> Written {
        value.record(1, |definitions| self.write_definition_fields(definitions, 1, owner, None))
    }

    fn write_definition_fields(
        &mut self,
        row: &mut GraphReceiptRecord<'_>,
        first_field: u16,
        owner: bool,
        mut owner_phase: Option<&mut CppOwnerPhase>,
    ) -> Result<(), GraphReceiptError> {
        while let Some((_, node)) = self.nodes.get_index(self.written) {
            let node = node.clone();
            if let Some(proof) = &mut self.coverage {
                proof.parent = self.written;
            }
            let field = self.written as u16 + first_field;
            if owner
                && self.completion.active()
                && let Node::Original(origin) = &node
                && let PublishedNode::Function(function) = origin.node()
            {
                if function.symbol.owner().domain() == FunctionOwnerDomain::ConfiguredRule {
                    if let Some(phase) = owner_phase.as_deref_mut() {
                        *phase = CppOwnerPhase::ConfiguredCallback;
                    }
                    let OwnerCompletion::Active(mut complete) =
                        std::mem::replace(&mut self.completion, OwnerCompletion::Inactive)
                    else {
                        unreachable!("checked active C++ owner proof");
                    };
                    let result = complete.write(self, row, field, origin);
                    self.completion = OwnerCompletion::Active(complete);
                    result?;
                    if let Some(phase) = owner_phase.as_deref_mut() {
                        *phase = CppOwnerPhase::Definitions;
                    }
                } else {
                    let (proof, spent) = self.portable_callbacks.within_work(
                        row.remaining_visits(),
                        |budget| pinned_pic_witness(origin, function, budget),
                    );
                    row.charge_shape_visits(spent)?;
                    let (owner, source) = proof.map_err(|reason| match reason {
                        "owner_limit" | "source_limit" => {
                            GraphReceiptError::Unsupported("C++ callable witness limit")
                        }
                        _ => INVALID_ORIGINAL,
                    })?;
                    row.field(field, |value| {
                        self.write_pic(value, origin, function, &owner, &source)
                    })?;
                }
            } else {
                row.field(field, |value| self.definition(value, &node, owner))?;
            }
            self.written += 1;
        }
        Ok(())
    }

    fn finish_proof<T>(&mut self, result: Result<T, GraphReceiptError>) -> Result<T, GraphReceiptError> {
        if result.is_ok()
            && let Some(proof) = &mut self.coverage
        {
            proof.finish(self.written);
        }
        result
    }

    fn owner_context(
        &mut self,
        value: GraphReceiptValue<'_>,
        context: &ConfiguredActionOwnerContext,
    ) -> Written {
        value.record(1, |row| {
            row.field(1, |value| write_exec_group(value, context.exec_group()))?;
            row.field(2, |value| platform_fact(
                value, context.raw_platform_fact().expect("checked C++ raw platform"),
            ))?;
            row.field(3, |value| platform_fact(
                value, context.platform_fact().expect("checked C++ platform"),
            ))?;
            row.field(4, |value| {
                let constraints = context.platform_constraints();
                value.sequence(constraints.len(), |items| {
                    for constraint in constraints {
                        items.item(|value| value.record(1, |row| {
                            row.field(1, |value| configured_key(value, constraint.constraint_value(), self.completion.active()))?;
                            row.field(2, |value| configured_key(value, constraint.constraint_setting(), self.completion.active()))?;
                            row.field(3, |value| optional_label(value, constraint.default_constraint_value()))
                        }))?;
                    }
                    Ok(())
                })
            })?;
            row.field(5, |value| {
                let Some(context) = context.toolchain() else {
                    return value.absent();
                };
                // The constructor binds the toolchain context to the action's
                // exact execution platform; its key is in the declaration.
                value.present(|value| value.sequence(context.rows().len(), |items| {
                    for selected_type in context.rows() {
                        items.item(|value| value.record(1, |row| {
                            row.field(1, |value| configured_key(value, selected_type.requested(), self.completion.active()))?;
                            row.field(2, |value| configured_key(value, selected_type.actual(), self.completion.active()))?;
                            row.field(3, |value| value.boolean(selected_type.mandatory()))?;
                            row.field(4, |value| {
                                let Some(selected) = selected_type.selected() else {
                                    return value.absent();
                                };
                                value.present(|value| value.record(1, |row| {
                                    row.field(1, |value| write_label(value, selected.declaration()))?;
                                    row.field(2, |value| configured_key(value, selected.implementation(), self.completion.active()))?;
                                    row.field(3, |value| configured_key(value, selected.actual_implementation(), self.completion.active()))?;
                                    row.field(4, |value| {
                                        if let Some(origin) = selected.info().original_origin() {
                                            self.original_ref(value, origin)
                                        } else {
                                            self.native.get_or_insert(CppOmissionSite::Native("toolchain_info"));
                                            self.mark_omission();
                                            value.absent()
                                        }
                                    })?;
                                    row.field(5, |value| match selected.template_variable_info() {
                                        Some(info) => value.present(|value| pairs(
                                            value,
                                            info.variables().iter().map(|(k, v)| (k.as_str(), v.as_str())),
                                        )),
                                        None => value.absent(),
                                    })
                                }))
                            })
                        }))?;
                    }
                    Ok(())
                }))
            })
        })
    }

    fn input_sources(
        &mut self,
        value: GraphReceiptValue<'_>,
        role: &'static str,
        inputs: &ArtifactInputs,
    ) -> Written {
        value.sequence(inputs.sources().len(), |sources| {
            for input in inputs.sources() {
                sources.item(|value| match input {
                    // The declaration receipt binds this role and source
                    // ordinal to its exact single artifact already.
                    ArtifactInputSource::Direct(_) => value.record(1, |_| Ok(())),
                    ArtifactInputSource::Depset(inputs) => value.record(2, |row| {
                        row.field(1, |value| {
                            self.depset_ref(value, inputs.retained_depset().clone())
                        })
                    }),
                    // Preserve the file DAG even for synthetic provider
                    // roles. Launch/support semantics remain unprojected.
                    ArtifactInputSource::FilesToRun(provider) => {
                        self.mark_omission();
                        let support = provider.support.is_some();
                        self.files_to_run.get_or_insert_with(|| {
                            let launch = match (provider.executable().is_some(), support) {
                                (true, true) => "both",
                                (true, false) => "executable",
                                (false, true) => "support",
                                (false, false) => "neither",
                            };
                            CppOmissionSite::FilesToRun { role, launch }
                        });
                        value.record(3, |row| {
                            row.field(1, |value| self.depset_ref(value, provider.files().clone()))?;
                            row.field(2, |value| value.boolean(support))
                        })
                    }
                })?;
            }
            Ok(())
        })
    }

    fn node_ref(&mut self, value: GraphReceiptValue<'_>, key: Key, node: Node) -> Written {
        let id = self.node_id(key, node)?;
        if let Some(proof) = &mut self.coverage {
            proof.reference(id as usize);
        }
        value.record(1, |row| row.field(1, |value| value.u32(id)))
    }

    fn node_id(&mut self, key: Key, node: Node) -> Result<u32, GraphReceiptError> {
        let id = match self.nodes.get_index_of(&key) {
            Some(id) => {
                if let Node::Variable(new, _) = &node {
                    let (_, Node::Variable(old, _)) =
                        self.nodes.get_index(id).expect("indexed variable")
                    else {
                        unreachable!("variable key stores variable")
                    };
                    if !same_variable_body(new, old) {
                        return Err(GraphReceiptError::Unsupported(
                            "C++ variable occurrence bodies",
                        ));
                    }
                }
                id
            }
            None => {
                let id = self.nodes.len();
                if id == MAX_NODES {
                    return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
                }
                self.nodes.insert(key, node);
                id
            }
        };
        Ok(id as u32)
    }

    fn variable_ref(
        &mut self,
        value: GraphReceiptValue<'_>,
        vars: &CcToolchainVariables,
    ) -> Written {
        let key = Key::Variable(vars.occurrence().clone());
        let prior = self.nodes.get_full(&key)
            .and_then(|(id, _, node)| matches!(node, Node::VariableAlias).then_some(id as u32));
        let key = if prior.is_some() { Key::VariableBody(vars.occurrence().clone()) } else { key };
        self.node_ref(value, key, Node::Variable(vars.clone(), prior))
    }

    fn header_ref(&mut self, value: GraphReceiptValue<'_>, header: &CcHeaderInfo) -> Written {
        self.node_ref(
            value,
            Key::Header(header.occurrence().clone()),
            Node::Header(header.clone()),
        )
    }

    fn depset_ref(&mut self, value: GraphReceiptValue<'_>, depset: AnalysisDepset) -> Written {
        self.node_ref(
            value,
            Key::Depset(depset.node_identity()),
            Node::Depset(depset),
        )
    }

    fn original_ref(&mut self, value: GraphReceiptValue<'_>, origin: &PublishedValueRef) -> Written {
        self.node_ref(value, Key::Original(origin.identity()), Node::Original(origin.clone()))
    }

    fn value(&mut self, value: GraphReceiptValue<'_>, retained: &AnalysisValue) -> Written {
        if let Some(origin) = retained.original_origin() {
            return self.original_ref(value, origin);
        }
        if let Some(key) = retained.container_identity() {
            return self.node_ref(
                value,
                Key::Container(key),
                Node::Container(retained.clone()),
            );
        }
        use AnalysisValueKind as Kind;
        match retained.kind() {
            Kind::None => value.absent(),
            Kind::Boolean(boolean) => value.boolean(boolean),
            Kind::String(text) => value.text(text),
            Kind::Number(AnalysisNumber::Integer(integer)) => value.record(2, |row| {
                row.field(1, |value| value.boolean(integer.is_negative()))?;
                row.field(2, |value| value.bytes(integer.magnitude()))
            }),
            Kind::Number(AnalysisNumber::Float(bits)) => {
                value.record(3, |row| row.field(1, |value| value.u64(*bits)))
            }
            Kind::Artifact(
                artifact @ (AnalysisArtifact::Source(_) | AnalysisArtifact::Derived { .. }),
            ) => value.record(4, |row| {
                row.field(1, |value| write_field_artifact(value, artifact))
            }),
            Kind::Label(label) => {
                value.record(5, |row| row.field(1, |value| write_label(value, label)))
            }
            Kind::Provider(provider)
                if matches!(provider.identity(), ProviderIdentity::User(_)) =>
            {
                value.record(6, |row| {
                    row.field(1, |value| {
                        write_provider_identity(value, provider.identity())
                    })?;
                    row.field(2, |value| value.boolean(provider.has_schema()))?;
                    row.field(3, |value| {
                        self.named(
                            value,
                            provider
                                .fields()
                                .iter()
                                .map(|(name, child)| (name.as_str(), child)),
                        )
                    })
                })
            }
            Kind::CcToolchainVariables(vars) => self.variable_ref(value, vars),
            Kind::CcHeaderInfo(header) => self.header_ref(value, header),
            Kind::CppFragment(fragment) => self.node_ref(
                value,
                Key::CppFragment(fragment.clone()),
                Node::IndependentCppFragment(fragment.clone()),
            ),
            Kind::Depset(depset) => self.depset_ref(value, depset.clone()),
            Kind::PackageSpecificationInfo(info) => {
                let mut bytes = [0u8; package_receipt::MAX_BODY_BYTES];
                value.record(8, |row| {
                    let mut allowed = self.package_work;
                    if self.completion.active() {
                        allowed = allowed.min(row.remaining_visits().saturating_mul(256));
                    }
                    let offered = allowed;
                    let body = package_receipt::encode(info, &mut bytes, &mut allowed);
                    let spent = offered - allowed;
                    self.package_work -= spent;
                    if self.completion.active() {
                        row.charge_shape_visits(spent.div_ceil(256))?;
                    }
                    if let Some(body) = body
                        && row.can_end_with_bytes_field(body.len(), 0)
                    {
                        return row.field(1, |value| value.bytes(body));
                    }
                    self.native.get_or_insert(CppOmissionSite::Native("PackageSpecificationInfo"));
                    self.mark_omission();
                    row.field(2, |value| value.absent())
                })
            }
            // Typed omission marker for values without a registered codec here.
            kind => {
                let value_type = retained.value_type().as_str();
                let site = match kind {
                    Kind::Provider(_) => "provider",
                    _ => value_type,
                };
                self.native.get_or_insert(CppOmissionSite::Native(site));
                self.mark_omission();
                value.record(7, |row| row.field(1, |value| value.text(value_type)))
            }
        }
    }

    fn definition(&mut self, value: GraphReceiptValue<'_>, node: &Node, owner: bool) -> Written {
        match node {
            Node::Variable(vars, prior) => self.variable(value, vars, *prior),
            Node::VariableAlias => value.record(24, |_| Ok(())),
            Node::Container(container) => self.container(value, container),
            Node::Depset(depset) => self.depset(value, depset),
            Node::Header(header) => self.header(value, header),
            Node::ToolchainFeatures(features) => value.record(18, |row| {
                write_toolchain_model(row, 1, features.model())
            }),
            Node::DeclaredCppFragment(action) => value.record(21, |row| {
                // The authenticated CppCompile declaration's field 9 owns
                // the fragment occurrence and canonical configuration.
                row.field(1, |value| value.u32(*action))
            }),
            Node::IndependentCppFragment(fragment) => value.record(22, |row| {
                row.field(1, |value| value.bytes(super::cpp_fragment_configuration(fragment)))
            }),
            Node::Original(origin) if owner => self.original_definition(value, origin),
            Node::Original(origin) => self.omit_original(value, origin),
        }
    }

    fn original_definition(
        &mut self,
        value: GraphReceiptValue<'_>,
        origin: &PublishedValueRef,
    ) -> Written {
        let arena = origin.arena();
        match origin.node() {
            PublishedNode::Leaf(leaf) if leaf.scalar().is_some() => value.record(9, |row| {
                row.field(1, |value| match leaf.scalar().expect("checked C++ scalar") {
                    PublishedScalar::None => value.absent(),
                    PublishedScalar::Boolean(boolean) => value.boolean(boolean),
                    PublishedScalar::String(text) => value.text(text),
                })
            }),
            PublishedNode::SourceArtifact(file) => value.record(10, |row| {
                row.field(1, |value| {
                    let artifact = arena.source_artifact(file).map_err(|_| INVALID_ORIGINAL)?;
                    self.value(value, artifact)
                })
            }),
            PublishedNode::Native(atom) if atom.value().original_origin().is_none() => {
                if let AnalysisValueKind::CcToolchainFeatures(features) = atom.value().kind() {
                    value.record(19, |row| {
                        row.field(1, |value| self.node_ref(
                            value,
                            Key::ToolchainFeatures(features.occurrence().clone()),
                            Node::ToolchainFeatures(features.clone()),
                        ))
                    })
                } else {
                    value.record(10, |row| row.field(1, |value| self.value(value, atom.value())))
                }
            }
            PublishedNode::List(edges) => self.original_sequence(value, 11, origin, *edges),
            PublishedNode::Tuple(edges) => self.original_sequence(value, 12, origin, *edges),
            PublishedNode::Dictionary(edges) => self.original_sequence(value, 13, origin, *edges),
            PublishedNode::Set(edges) => self.original_sequence(value, 14, origin, *edges),
            PublishedNode::Struct { names, values } => value.record(15, |row| {
                row.field(1, |value| value.sequence(names.len(), |items| {
                    for name in &**names {
                        items.item(|value| value.text(name))?;
                    }
                    Ok(())
                }))?;
                row.field(2, |value| self.original_edges(value, origin, *values))
            }),
            PublishedNode::Provider(provider) if provider.files_to_run.is_none() => {
                value.record(16, |row| {
                    row.field(1, |value| write_provider_identity(value, provider.identity.as_ref()))?;
                    row.field(2, |value| value.boolean(provider.has_schema))?;
                    row.field(3, |value| value.sequence(provider.names.len(), |items| {
                        for name in provider.names.iter() {
                            items.item(|value| value.text(name))?;
                        }
                        Ok(())
                    }))?;
                    row.field(4, |value| self.original_edges(value, origin, provider.values))
                })
            }
            PublishedNode::Depset(set) => {
                let occurrence = self.depset_ordinal(set.occurrence.clone())?;
                let successors = arena.depset_inputs(set).map_err(|_| INVALID_ORIGINAL)?;
                value.record(17, |row| {
                    row.field(1, |value| value.u32(occurrence))?;
                    row.field(2, |value| value.u32(depset_order(set.order)))?;
                    row.field(3, |value| value.text(set.element_type.as_str()))?;
                    row.field(4, |value| value.u64(set.depth as u64))?;
                    row.field(5, |value| value.sequence(successors.len(), |items| {
                        for input in successors.iter() {
                            let child = arena.resolve(input.edge()).map_err(|_| INVALID_ORIGINAL)?;
                            items.item(|value| value.record(if input.is_transitive() { 2 } else { 1 }, |row| {
                                row.field(1, |value| self.original_ref(value, &child))
                            }))?;
                        }
                        Ok(())
                    }))
                })
            }
            PublishedNode::Function(function) => {
                let (owner, source) = match pinned_pic_witness(
                    origin,
                    function,
                    &mut self.portable_callbacks,
                ) {
                    Ok(witness) => witness,
                    Err(reason) => {
                        #[cfg(all(test, feature = "native-probe-observer"))]
                        if self.dynamic_runtime_callback.is_none()
                            && pinned_dynamic_runtime_callback(origin, function)
                        {
                            self.dynamic_runtime_callback = Some((self.written, origin.clone()));
                        }
                        self.first_function_refusal.get_or_insert_with(|| {
                            CppFunctionRefusal::new(self.written, reason, origin, function)
                        });
                        return self.omit_original(value, origin);
                    }
                };
                self.write_pic(value, origin, function, &owner, &source)
            }
            PublishedNode::Cell { contents } if origin.original_slot().is_none() => {
                self.original_aliases.mark();
                value.record(25, |row| {
                    row.field(1, |value| self.original_optional_ref(value, origin, *contents))
                })
            }
            PublishedNode::Intrinsic(intrinsic) if origin.original_slot().is_some() => {
                self.original_aliases.mark();
                self.original_intrinsic(value, origin, intrinsic)
            }
            PublishedNode::CcVariables(variables) => self.original_variable(value, origin, variables),
            // Configured Targets and other hidden metadata stay explicit.
            _ => self.omit_original(value, origin),
        }
    }

    fn write_pic(
        &mut self,
        value: GraphReceiptValue<'_>,
        origin: &PublishedValueRef,
        function: &PublishedFunction,
        owner: &[u8; 32],
        source: &[u8; 32],
    ) -> Written {
        // Signature, span and empty captures/globals are part of the
        // pinned tag. The dependency retains its shared DAG ordinal.
        value.record(20, |row| {
            row.field(1, |value| value.bytes(owner))?;
            row.field(2, |value| value.bytes(source))?;
            row.field(3, |value| match function.symbol.name() {
                FunctionSymbolName::Local(ordinal) => value.u64(*ordinal),
                FunctionSymbolName::Exported(name) => value.text(name),
            })?;
            row.field(4, |value| self.original_edges(value, origin, function.code.dependencies))
        })
    }

    fn omit_original(&mut self, value: GraphReceiptValue<'_>, origin: &PublishedValueRef) -> Written {
        let value_type = origin.value_type().as_str();
        let site = match origin.node() {
            PublishedNode::Provider(_) => "provider",
            PublishedNode::SourceArtifact(_) => "source_artifact",
            _ => value_type,
        };
        self.original.get_or_insert(CppOmissionSite::Original(site));
        self.mark_omission();
        value.record(8, |row| row.field(1, |value| value.text(value_type)))
    }

    fn original_sequence(
        &mut self,
        value: GraphReceiptValue<'_>,
        tag: u16,
        origin: &PublishedValueRef,
        range: PublishedEdgeRange,
    ) -> Written {
        value.record(tag, |row| row.field(1, |value| self.original_edges(value, origin, range)))
    }

    fn original_edges(
        &mut self,
        value: GraphReceiptValue<'_>,
        origin: &PublishedValueRef,
        range: PublishedEdgeRange,
    ) -> Written {
        let arena = origin.arena();
        let children = arena.edges(range).map_err(|_| INVALID_ORIGINAL)?;
        value.sequence(children.len(), |items| {
            for edge in children.iter() {
                let child = arena.resolve(edge).map_err(|_| INVALID_ORIGINAL)?;
                items.item(|value| self.original_ref(value, &child))?;
            }
            Ok(())
        })
    }

    fn original_variable(
        &mut self,
        value: GraphReceiptValue<'_>,
        origin: &PublishedValueRef,
        vars: &PublishedCcVariables,
    ) -> Written {
        self.original_aliases.mark();
        // A Variable ID names the inner alias across both native and frozen
        // rows. The exact original descriptor always supplies its own body.
        let inner = self.node_id(Key::Variable(vars.occurrence.clone()), Node::VariableAlias)?;
        value.record(23, |row| {
            row.field(1, |value| value.u32(inner))?;
            row.field(2, |value| value.u32(variable_kind(vars.kind)))?;
            row.field(3, |value| match vars.parent {
                Some(edge) => {
                    let parent = origin.arena().resolve(edge).map_err(|_| INVALID_ORIGINAL)?;
                    if !matches!(parent.node(), PublishedNode::CcVariables(_)) {
                        return Err(INVALID_ORIGINAL);
                    }
                    value.present(|value| self.original_ref(value, &parent))
                }
                None => value.absent(),
            })?;
            row.field(4, |value| value.sequence(vars.locals.len(), |items| {
                for (name, edge) in vars.locals.iter() {
                    items.item(|value| value.record(1, |row| {
                        row.field(1, |value| value.text(name))?;
                        row.field(2, |value| self.original_child_ref(value, origin, *edge))
                    }))?;
                }
                Ok(())
            }))?;
            row.field(5, |value| value.sequence(vars.seed.len(), |items| {
                for (name, seed) in vars.seed.iter() {
                    items.item(|value| value.record(1, |row| {
                        row.field(1, |value| value.text(name))?;
                        row.field(2, |value| match seed {
                            PublishedVariableSeed::Value(edge) => value.record(1, |row| {
                                row.field(1, |value| self.original_child_ref(value, origin, *edge))
                            }),
                            PublishedVariableSeed::Sequence(edges) => {
                                self.original_sequence(value, 2, origin, *edges)
                            }
                            PublishedVariableSeed::Missing => value.absent(),
                            PublishedVariableSeed::Error(text) => value.record(3, |row| {
                                row.field(1, |value| value.text(text))
                            }),
                        })
                    }))?;
                }
                Ok(())
            }))
        })
    }

    fn original_intrinsic(
        &mut self,
        value: GraphReceiptValue<'_>,
        origin: &PublishedValueRef,
        intrinsic: &PublishedIntrinsic,
    ) -> Written {
        value.record(26, |row| {
            row.field(1, |value| value.text(intrinsic.api.canonical()))?;
            row.field(2, |value| value.u32(intrinsic.api.version()))?;
            row.field(3, |value| {
                value.sequence(intrinsic.parameters.len(), |items| {
                    for parameter in intrinsic.parameters.iter() {
                        let mode = match parameter.mode {
                            CallableParameterMode::PositionalOnly => 1,
                            CallableParameterMode::PositionalOrNamed => 2,
                            CallableParameterMode::NamedOnly => 3,
                            CallableParameterMode::Args => 4,
                            CallableParameterMode::Kwargs => 5,
                        };
                        items.item(|value| {
                            value.record(1, |row| {
                                row.field(1, |value| value.text(&parameter.name))?;
                                row.field(2, |value| value.u32(mode))?;
                                row.field(3, |value| match parameter.requirement {
                                    PublishedParameterRequirement::Required => {
                                        value.record(1, |_| Ok(()))
                                    }
                                    PublishedParameterRequirement::Optional => {
                                        value.record(2, |_| Ok(()))
                                    }
                                    PublishedParameterRequirement::Defaulted(edge) => {
                                        value.record(3, |row| {
                                            row.field(1, |value| {
                                                self.original_child_ref(value, origin, edge)
                                            })
                                        })
                                    }
                                    PublishedParameterRequirement::Variadic => {
                                        value.record(4, |_| Ok(()))
                                    }
                                })?;
                                row.field(4, |value| {
                                    self.original_optional_ref(value, origin, parameter.annotation)
                                })
                            })
                        })?;
                    }
                    Ok(())
                })
            })?;
            row.field(4, |value| {
                self.original_optional_ref(value, origin, intrinsic.return_annotation)
            })?;
            row.field(5, |value| {
                self.original_optional_ref(value, origin, intrinsic.receiver)
            })
        })
    }

    fn original_optional_ref(
        &mut self,
        value: GraphReceiptValue<'_>,
        origin: &PublishedValueRef,
        edge: Option<PublishedEdge>,
    ) -> Written {
        match edge {
            Some(edge) => value.present(|value| self.original_child_ref(value, origin, edge)),
            None => value.absent(),
        }
    }

    fn original_child_ref(
        &mut self,
        value: GraphReceiptValue<'_>,
        origin: &PublishedValueRef,
        edge: PublishedEdge,
    ) -> Written {
        let child = origin.arena().resolve(edge).map_err(|_| INVALID_ORIGINAL)?;
        self.original_ref(value, &child)
    }

    fn named<'a>(
        &mut self,
        value: GraphReceiptValue<'_>,
        fields: impl ExactSizeIterator<Item = (&'a str, &'a AnalysisValue)>,
    ) -> Written {
        value.sequence(fields.len(), |items| {
            for (name, child) in fields {
                items.item(|value| {
                    value.record(1, |row| {
                        row.field(1, |value| value.text(name))?;
                        row.field(2, |value| self.value(value, child))
                    })
                })?;
            }
            Ok(())
        })
    }

    fn sequence(&mut self, value: GraphReceiptValue<'_>, values: &[AnalysisValue]) -> Written {
        value.sequence(values.len(), |items| {
            for child in values {
                items.item(|value| self.value(value, child))?;
            }
            Ok(())
        })
    }

    fn variable(&mut self, value: GraphReceiptValue<'_>, vars: &CcToolchainVariables, prior: Option<u32>) -> Written {
        let vars = vars.model();
        value.record(1, |row| {
            row.field(1, |value| value.u32(variable_kind(vars.kind)))?;
            row.field(2, |value| match &vars.parent {
                Some(parent) => value.present(|value| self.variable_ref(value, parent)),
                None => value.absent(),
            })?;
            row.field(3, |value| {
                self.named(
                    value,
                    vars.locals
                        .iter()
                        .map(|(name, child)| (name.as_str(), child)),
                )
            })?;
            row.field(4, |value| {
                value.sequence(vars.cache.len(), |items| {
                    for (name, entry) in &vars.cache {
                        items.item(|value| {
                            value.record(1, |row| {
                                row.field(1, |value| value.text(name))?;
                                row.field(2, |value| match entry {
                                    CcVariableCacheEntry::Value(child) => value.record(1, |row| {
                                        row.field(1, |value| self.value(value, child))
                                    }),
                                    CcVariableCacheEntry::Sequence(children) => value
                                        .record(2, |row| {
                                            row.field(1, |value| self.sequence(value, children))
                                        }),
                                    CcVariableCacheEntry::Missing => value.absent(),
                                    CcVariableCacheEntry::Error(message) => value
                                        .record(3, |row| row.field(1, |value| value.text(message))),
                                })
                            })
                        })?;
                    }
                    Ok(())
                })
            })?;
            if let Some(alias) = prior {
                row.field(5, |value| value.u32(alias))?;
            }
            Ok(())
        })
    }

    fn container(&mut self, value: GraphReceiptValue<'_>, container: &AnalysisValue) -> Written {
        match container.kind() {
            AnalysisValueKind::List(children) => value.record(2, |row| {
                row.field(1, |value| self.sequence(value, children))
            }),
            AnalysisValueKind::Tuple(children) => value.record(3, |row| {
                row.field(1, |value| self.sequence(value, children))
            }),
            AnalysisValueKind::Dictionary(entries) => value.record(4, |row| {
                row.field(1, |value| {
                    value.sequence(entries.len(), |items| {
                        for (key, child) in entries {
                            items.item(|value| {
                                value.record(1, |row| {
                                    row.field(1, |value| self.value(value, key))?;
                                    row.field(2, |value| self.value(value, child))
                                })
                            })?;
                        }
                        Ok(())
                    })
                })
            }),
            AnalysisValueKind::Struct(fields) => value.record(5, |row| {
                row.field(1, |value| {
                    self.named(
                        value,
                        fields.iter().map(|(name, child)| (name.as_str(), child)),
                    )
                })
            }),
            _ => unreachable!("container key requires a native container"),
        }
    }

    fn depset_ordinal(
        &mut self,
        occurrence: AnalysisDepsetOccurrence,
    ) -> Result<u32, GraphReceiptError> {
        let ordinal = match self.depset_occurrences.get_index_of(&occurrence) {
            Some(id) => id,
            None => {
                let id = self.depset_occurrences.len();
                if id == MAX_NODES {
                    return Err(GraphReceiptError::Limit(GraphReceiptLimit::Rows));
                }
                self.depset_occurrences.insert(occurrence, ());
                id
            }
        };
        Ok(ordinal as u32)
    }

    fn depset(&mut self, value: GraphReceiptValue<'_>, depset: &AnalysisDepset) -> Written {
        let occurrence = self.depset_ordinal(depset.occurrence())?;
        value.record(6, |row| {
            row.field(1, |value| value.u32(occurrence))?;
            row.field(2, |value| value.u32(depset_order(depset.order())))?;
            row.field(3, |value| value.text(depset.element_type().as_str()))?;
            row.field(4, |value| {
                let successors = depset.successors();
                value.sequence(successors.len(), |items| {
                    for successor in successors {
                        items.item(|value| match successor {
                            AnalysisDepsetSuccessor::Direct(child) => value
                                .record(1, |row| row.field(1, |value| self.value(value, child))),
                            AnalysisDepsetSuccessor::Transitive(child) => value.record(2, |row| {
                                row.field(1, |value| self.depset_ref(value, child))
                            }),
                        })?;
                    }
                    Ok(())
                })
            })
        })
    }

    fn header(&mut self, value: GraphReceiptValue<'_>, header: &CcHeaderInfo) -> Written {
        let header = header.model();
        value.record(7, |row| {
            for (index, file) in [
                &header.header_module,
                &header.pic_header_module,
                &header.separate_module,
                &header.separate_pic_module,
            ]
            .into_iter()
            .enumerate()
            {
                row.field(index as u16 + 1, |value| match file {
                    Some(file) => value.present(|value| write_field_artifact(value, file)),
                    None => value.absent(),
                })?;
            }
            for (index, files) in [
                &header.modular_public_headers,
                &header.modular_private_headers,
                &header.textual_headers,
                &header.separate_module_headers,
            ]
            .into_iter()
            .enumerate()
            {
                row.field(index as u16 + 5, |value| {
                    value.sequence(files.len(), |items| {
                        for file in files {
                            items.item(|value| write_field_artifact(value, file))?;
                        }
                        Ok(())
                    })
                })?;
            }
            row.field(9, |value| {
                value.sequence(header.deps.len(), |items| {
                    for child in &header.deps {
                        items.item(|value| self.header_ref(value, child))?;
                    }
                    Ok(())
                })
            })
        })
    }
}

#[test]
fn cpp_value_omissions_record_first_sites_during_existing_definition_walk() {
    use std::sync::Arc;

    use slug_build_api_v2::AnalysisArtifactRoot;
    use slug_build_api_v2::FilesToRunProvider;
    use slug_build_api_v2::cc_variables::CcVariablesModel;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_identity_v2::CanonicalLabel;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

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

    let mut builder = PublishedValueArenaBuilder::new();
    let node = builder.reserve().unwrap();
    let empty = builder.append_edges(&[]).unwrap();
    builder.set_node(node, PublishedNode::List(empty)).unwrap();
    builder
        .set_original_slot(node, PublishedRootSlot::new(0).unwrap())
        .unwrap();
    let arena = builder.seal(Arc::new(Originals)).unwrap();
    let original = AnalysisValue::with_original_origin(
        AnalysisValue::list(Vec::new()),
        arena.value(node).unwrap(),
    )
    .unwrap();
    let executable = CanonicalLabel::parse("@@//:compiler").unwrap();
    let context = AnalysisValue::tuple(vec![
        original,
        AnalysisValue::artifact_root(AnalysisArtifactRoot::Source(
            executable.package().repo().clone(),
        )),
    ]);
    let vars = CcToolchainVariables::new(CcVariablesModel {
        kind: CcVariablesKind::Map,
        occurrence: CcVariablesOccurrence::new(),
        parent: None,
        locals: Box::new([]),
        cache: Box::new([]),
    });
    let empty = ArtifactInputs::new(Vec::new());
    let input = ArtifactInputs::new(vec![ArtifactInputSource::FilesToRun(
        FilesToRunProvider::single_executable_without_support(AnalysisArtifact::Source(executable)),
    )]);
    let fresh_parent = AnalysisValue::tuple(vec![context.clone()]);
    let complete = AnalysisValue::tuple(vec![AnalysisValue::boolean(true)]);
    let capture = |with_proof: bool| {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_omission_sites_test",
            GraphReceiptLimits::new(4, 1024, 8192, 16),
        )
        .unwrap();
        let mut values = CppValues::new().unwrap();
        if !with_proof {
            values.coverage = None;
        }
        let files_to_run = CppOmissionSite::FilesToRun {
            role: "cache_key",
            launch: "executable",
        };
        for (ordinal, context, cache_key, expected_sites, omission) in [
            (
                1,
                &context,
                &input,
                &[
                    CppOmissionSite::Original("list"),
                    CppOmissionSite::Native("root"),
                    files_to_run,
                ][..],
                Some("cpp_compile_retained_recipe"),
            ),
            (
                2,
                &context,
                &empty,
                &[][..],
                Some("cpp_compile_prior_descriptor"),
            ),
            (
                3,
                &fresh_parent,
                &empty,
                &[][..],
                Some("cpp_compile_prior_descriptor"),
            ),
            (4, &complete, &empty, &[][..], None),
        ] {
            writer
                .record(ordinal, |row| {
                    row.field(1, |value| {
                        values.write(
                            value,
                            &vars,
                            context,
                            [&empty, cache_key, &empty, &empty, &empty],
                            None,
                        )
                    })
                })
                .unwrap();
            assert_eq!(
                values.take_omission_sites().collect::<Vec<_>>(),
                expected_sites
            );
            assert_eq!(
                values.recipe_omission(),
                if with_proof {
                    omission
                } else {
                    Some("cpp_compile_recipe_proof_unavailable")
                }
            );
        }
        writer.finish().unwrap()
    };
    assert_eq!(capture(true), capture(false));
}

#[cfg(test)]
pub(in crate::runtime) fn owner_contexts_for_test(
    contexts: &[&ConfiguredActionOwnerContext],
) -> (slug_query_v2::receipt::GraphReceiptDigest, Vec<Option<&'static str>>) {
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Aquery,
        "cpp_owner_context_test",
        GraphReceiptLimits::new(8, 16_384, 4 << 20, 16),
    ).unwrap();
    let mut values = CppValues::new().unwrap();
    let mut omissions = Vec::new();
    let mut remaining = (16_384, 4 << 20);
    for (ordinal, context) in contexts.iter().enumerate() {
        assert!(additional_owner_context(context));
        writer
            .try_supplement_within(OWNER_SUPPLEMENT, &mut remaining, |row| {
                values.write_additional_owner(
                    row,
                    ordinal as u32,
                    context,
                    &mut CppOwnerPhase::Frame,
                )
            })
            .unwrap()
            .unwrap();
        omissions.push(values.recipe_omission());
    }
    (writer.finish().unwrap(), omissions)
}

#[cfg(test)]
pub(in crate::runtime) fn check_cpp_pic_callback_for_test(
    origin: &PublishedValueRef,
    admitted: bool,
) {
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    let mut values = CppValues::new().unwrap();
    let mut writer = GraphReceiptWriter::new(
        GraphReceiptVerb::Aquery,
        "cpp_pic_callback_test",
        GraphReceiptLimits::new(1, 128, 4096, 16),
    )
    .unwrap();
    values.coverage.as_mut().unwrap().begin(0);
    writer
        .record(1, |row| {
            row.field(1, |value| values.original_ref(value, origin))?;
            row.field(2, |value| values.write_definitions(value, true))
        })
        .unwrap();
    let written = values.written;
    values.coverage.as_mut().unwrap().finish(written);
    assert_eq!(values.recipe_omission().is_none(), admitted);
    assert_eq!(values.take_function_refusal().is_none(), admitted);
    writer.finish().unwrap();
    if admitted {
        let PublishedNode::Function(function) = origin.node() else {
            unreachable!()
        };
        let mut changed = function.clone();
        changed.code.definition.end += 1;
        assert!(pinned_pic_witness(origin, &changed, &mut values.portable_callbacks).is_err());

        let mut foreign = function.clone();
        let mut source = foreign.code.source.data().clone();
        source.root.source = slug_build_api_v2::ModuleSourceOrigin::Workspace(PIC_MEMBER.into());
        foreign.code.source = slug_build_api_v2::CallableSourceAuthority::new(source).unwrap();
        assert!(pinned_pic_witness(origin, &foreign, &mut values.portable_callbacks).is_err());

        let mut edited = function.clone();
        let mut source = edited.code.source.data().clone();
        std::sync::Arc::make_mut(&mut source.reachable)[0].source_digest[0] ^= 1;
        edited.code.source = slug_build_api_v2::CallableSourceAuthority::new(source).unwrap();
        assert!(pinned_pic_witness(origin, &edited, &mut values.portable_callbacks).is_err());

        let mut empty = BzlWitnessBudget::without_mapping_memo(0, 0);
        assert!(pinned_pic_witness(origin, function, &mut empty).is_err());
    }
}

#[test]
fn cpp_owner_frames_keep_declaration_depth_and_retire_a_refused_tail() {
    use slug_build_api_v2::cc_features::CcExecOs;
    use slug_build_api_v2::cc_features::CcExpandable;
    use slug_build_api_v2::cc_features::CcFeature;
    use slug_build_api_v2::cc_features::CcFlagGroup;
    use slug_build_api_v2::cc_features::CcFlagSet;
    use slug_build_api_v2::cc_features::CcStringChunk;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    let model = |nested| {
        let group = |expandables| CcFlagGroup {
            expandables,
            iterate_over: None,
            expand_if_available: None,
            expand_if_not_available: None,
            expand_if_true: None,
            expand_if_false: None,
            expand_if_equal: None,
        };
        let mut contents: Box<[CcExpandable]> =
            Box::new([CcExpandable::Flag(Box::new([CcStringChunk::Literal(
                "-fPIC".into(),
            )]))]);
        for _ in 0..nested {
            contents = Box::new([CcExpandable::Group(group(contents))]);
        }
        CcToolchainFeatures::new(
            vec![CcFeature {
                name: "supports_pic".into(),
                enabled: true,
                flag_sets: Box::new([CcFlagSet {
                    actions: ["c++-compile".into()].into_iter().collect(),
                    with_features: Default::default(),
                    flag_groups: Box::new([group(contents)]),
                }]),
                env_sets: Box::new([]),
                requires: Box::new([]),
                implies: Box::new([]),
                provides: Box::new([]),
            }],
            Vec::new(),
            Vec::new(),
            "tools",
            CcExecOs::Linux,
        )
        .unwrap()
    };
    let new_writer = || {
        GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_owner_frame_test",
            GraphReceiptLimits::new(1, 4096, 65_536, 16),
        )
        .unwrap()
    };
    let add_model = |values: &mut CppValues, model: CcToolchainFeatures| {
        values.nodes.insert(
            Key::ToolchainFeatures(model.occurrence().clone()),
            Node::ToolchainFeatures(model),
        );
    };
    let old_frame = |values: &mut CppValues, row: &mut GraphReceiptRecord<'_>| {
        row.field(1, |value| {
            value.sequence(1, |items| {
                items.item(|value| {
                    value.record(1, |row| {
                        row.field(1, |value| value.u32(0))?;
                        row.field(2, |value| {
                            value.record(1, |owner| {
                                owner.field(2, |value| values.write_definitions(value, true))
                            })
                        })
                    })
                })
            })
        })
    };
    let refusal = Err(GraphReceiptError::Limit(GraphReceiptLimit::Depth));
    let fits = model(2);
    let mut declarations = new_writer();
    assert!(
        declarations
            .record(1, |row| {
                row.field(1, |value| {
                    value.record(1, |body| write_toolchain_model(body, 1, fits.model()))
                })
            })
            .is_ok()
    );
    let mut old = new_writer();
    let mut values = CppValues::new().unwrap();
    add_model(&mut values, fits.clone());
    assert_eq!(
        old.try_supplement_within(1, &mut (4096, 65_536), |row| old_frame(&mut values, row))
            .unwrap(),
        refusal,
    );
    let digest = |attempt_refusal| {
        let mut writer = new_writer();
        writer
            .record(1, |row| row.field(1, |value| value.u32(0)))
            .unwrap();
        let mut remaining = (4096, 65_536);
        let mut values = CppValues::new().unwrap();
        add_model(&mut values, fits.clone());
        let write_frame = |values: &mut CppValues,
                           row: &mut GraphReceiptRecord<'_>,
                           action,
                           phase: &mut CppOwnerPhase| {
            row.field(1, |value| value.u32(action))?;
            row.field(2, |value| value.absent())?;
            values.write_owner_definitions(row, phase)
        };
        let mut phase = CppOwnerPhase::Frame;
        writer
            .try_supplement_within(OWNER_SUPPLEMENT, &mut remaining, |row| {
                write_frame(&mut values, row, 0, &mut phase)
            })
            .unwrap()
            .unwrap();
        assert_eq!(values.written, 1);
        if attempt_refusal {
            add_model(&mut values, model(3));
            let before = remaining;
            assert_eq!(
                writer
                    .try_supplement_within(OWNER_SUPPLEMENT, &mut remaining, |row| {
                        write_frame(&mut values, row, 1, &mut phase)
                    })
                    .unwrap(),
                refusal
            );
            assert_eq!(phase, CppOwnerPhase::Definitions);
            assert!(remaining.0 < before.0 && remaining.1 < before.1);
        }
        let digest = writer.finish().unwrap();
        assert_eq!(digest.rows, 1);
        digest
    };
    assert_eq!(digest(true), digest(false));
}

#[test]
fn cpp_fragments_share_only_exact_declared_occurrences_across_owner_rows() {
    use std::sync::Arc;

    use slug_build_api_v2::cc_variables::CcVariablesModel;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_configuration_v2::CppFragmentProjection;
    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::SlugConfiguration;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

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

    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap();
    let fragment = RetainedCppFragment::new(
        CppFragmentProjection::new(SlugConfiguration::default_target(&host).unwrap()).unwrap(),
    );
    let independent = RetainedCppFragment::new(fragment.projection().clone());
    assert_ne!(fragment, independent);
    assert_eq!(
        super::cpp_fragment_configuration(&fragment),
        super::cpp_fragment_configuration(&independent)
    );

    let digest = |declared: &RetainedCppFragment, captured: &RetainedCppFragment| {
        let mut values = CppValues::new().unwrap();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_fragment_owner_test",
            GraphReceiptLimits::new(1, 8192, 1 << 20, 16),
        )
        .unwrap();
        let vars = CcToolchainVariables::new(CcVariablesModel {
            kind: CcVariablesKind::Map,
            occurrence: CcVariablesOccurrence::new(),
            parent: None,
            locals: Box::new([]),
            cache: Box::new([]),
        });
        let empty = ArtifactInputs::new(Vec::new());
        writer
            .record(1, |row| {
                row.field(1, |value| {
                    values.write(
                        value,
                        &vars,
                        &AnalysisValue::none(),
                        [&empty; 5],
                        Some((524, declared)),
                    )
                })
            })
            .unwrap();
        let found = |values: &CppValues, value: &RetainedCppFragment| {
            values.nodes.get_index_of(&Key::CppFragment(value.clone()))
        };
        let declared_id = found(&values, declared).unwrap();
        assert!(matches!(
            values.nodes.get_index(declared_id),
            Some((_, Node::DeclaredCppFragment(524)))
        ));

        let mut arena = PublishedValueArenaBuilder::new();
        let id = arena.reserve().unwrap();
        let atom = arena
            .native_atom(AnalysisValue::cpp_fragment(captured.clone()))
            .unwrap();
        arena.set_node(id, PublishedNode::Native(atom)).unwrap();
        arena
            .set_original_slot(id, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let original = arena.seal(Arc::new(Originals)).unwrap().value(id).unwrap();
        values.coverage.as_mut().unwrap().begin(values.written);
        writer
            .try_supplement_within(OWNER_SUPPLEMENT, &mut (4096, 1 << 20), |row| {
                row.field(1, |value| value.u32(524))?;
                row.field(2, |value| values.original_ref(value, &original))?;
                values.write_definition_fields(row, OWNER_DEFINITION_FIELD, true, None)
            })
            .unwrap()
            .unwrap();
        values.coverage.as_mut().unwrap().finish(values.written);
        assert_eq!(values.recipe_omission(), None);
        let captured_id = found(&values, captured).unwrap();
        assert_eq!(captured_id == declared_id, captured == declared);
        if captured != declared {
            assert!(
                matches!(values.nodes.get_index(captured_id), Some((_, Node::IndependentCppFragment(value))) if captured == value)
            );
        }
        writer.finish().unwrap()
    };
    let shared = digest(&fragment, &fragment.clone());
    assert_eq!(shared, digest(&independent, &independent));
    assert_ne!(shared, digest(&fragment, &independent));
}

#[test]
fn cpp_owner_feature_models_keep_native_aliases_across_sealed_rows() {
    use std::sync::Arc;

    use slug_build_api_v2::cc_features::CcExecOs;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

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
    }

    let model = |directory| CcToolchainFeatures::new(
        Vec::new(), Vec::new(), Vec::new(), directory, CcExecOs::Linux,
    ).unwrap();
    let digest = |inputs: [&CcToolchainFeatures; 2]| {
        let mut builder = PublishedValueArenaBuilder::new();
        let rows = inputs.map(|features| {
            let node = builder.reserve().unwrap();
            let value = AnalysisValue::cc_toolchain_features(features.clone());
            let retained = builder.native_atom(value).unwrap();
            builder.set_node(node, PublishedNode::Native(retained)).unwrap();
            builder
                .set_original_slot(node, PublishedRootSlot::new(node.index()).unwrap())
                .unwrap();
            node
        });
        let arena = builder.seal(Arc::new(Originals(rows.len()))).unwrap();
        let roots = rows.map(|node| arena.value(node).unwrap());
        assert_eq!(roots.each_ref().map(|row| row.original_slot().unwrap().index()), [0, 1]);
        let mut values = CppValues::new().unwrap();
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_toolchain_features_test",
            GraphReceiptLimits::new(1, 512, 8192, 16),
        ).unwrap();
        values.coverage.as_mut().unwrap().begin(0);
        writer.record(1, |row| {
            row.field(1, |value| value.sequence(roots.len(), |items| {
                for root in &roots {
                    items.item(|value| values.original_ref(value, root))?;
                }
                Ok(())
            }))?;
            row.field(2, |value| values.write_definitions(value, true))
        }).unwrap();
        values.coverage.as_mut().unwrap().finish(values.written);
        assert_eq!(values.recipe_omission(), None);
        writer.finish().unwrap()
    };
    let original = model("tools/cc");
    let independent = model("tools/cc");
    let changed = model("tools/other");
    let baseline = digest([&original, &original]);
    assert_eq!(baseline, digest([&original, &original.clone()]));
    assert_eq!(baseline, digest([&independent, &independent]));
    assert_ne!(baseline, digest([&original, &independent]));
    assert_ne!(baseline, digest([&changed, &changed]));
}

#[test]
fn cpp_recipe_coverage_link_boundary_preserves_existing_proofs() {
    let bytes = RecipeCoverage::fixed_bytes() + size_of::<CoverageLink>();
    assert!(RecipeCoverage::new(RecipeCoverage::fixed_bytes() - 1).is_none());
    let mut proof = RecipeCoverage::new(bytes).unwrap();
    proof.begin(0);
    proof.reference(0);
    proof.nodes[0].mask = MISSING;
    proof.finish(1);
    assert_eq!(proof.nodes[ACTION].mask, MISSING);
    assert_eq!(proof.links.len(), 1);

    // The additional edge makes only this proof unavailable. The existing
    // definition remains known and is checked on a later independent row.
    proof.begin(1);
    proof.reference(1);
    proof.reference(2);
    proof.finish(3);
    assert_eq!(proof.nodes[ACTION].mask, UNKNOWN);
    assert_eq!(proof.nodes[1].mask, UNKNOWN);
    assert_eq!(proof.nodes[0].mask, MISSING);

    proof.begin(3);
    proof.reference(0);
    proof.finish(3);
    assert_eq!(proof.nodes[ACTION].mask, MISSING | PRIOR);
    proof.begin(3);
    proof.reference(1);
    proof.finish(3);
    assert_eq!(proof.nodes[ACTION].mask, UNKNOWN | PRIOR);
}

#[test]
fn cpp_values_reuses_independently_lowered_empty_variables() {
    use slug_build_api_v2::cc_variables::CcVariablesModel;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    let occurrence = CcVariablesOccurrence::new();
    let lower = |occurrence,
                 cache: Box<
        [(
            compact_str::CompactString,
            CcVariableCacheEntry<AnalysisValue>,
        )],
    >| {
        CcToolchainVariables::new(CcVariablesModel {
            kind: CcVariablesKind::Map,
            occurrence,
            parent: None,
            locals: Box::new([]),
            cache,
        })
    };
    let first = lower(occurrence.clone(), Box::new([]));
    let independently_lowered = lower(occurrence.clone(), Box::new([]));
    assert_eq!(first.occurrence(), independently_lowered.occurrence());
    assert!(!std::ptr::eq(first.model(), independently_lowered.model()));

    let capture = |second: &CcToolchainVariables| -> Result<_, GraphReceiptError> {
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_empty_variables_test",
            GraphReceiptLimits::new(2, 512, 8192, 16),
        )?;
        let mut values = CppValues::new()?;
        let empty_inputs = ArtifactInputs::new(Vec::new());
        for (tag, root) in [(1, &first), (2, second)] {
            writer.record(tag, |row| {
                row.field(1, |value| {
                    values.write(value, root, &AnalysisValue::none(), [&empty_inputs; 5], None)
                })
            })?;
        }
        Ok((writer.finish()?.sha256, values.written))
    };
    let shared = capture(&first).unwrap();
    assert_eq!(shared.1, 1);
    assert_eq!(capture(&independently_lowered).unwrap(), shared);
    let distinct = lower(CcVariablesOccurrence::new(), Box::new([]));
    let (different_digest, definitions) = capture(&distinct).unwrap();
    assert_eq!(definitions, 2);
    assert_ne!(different_digest, shared.0);

    let changed = lower(
        occurrence,
        Box::new([("probe".into(), CcVariableCacheEntry::Missing)]),
    );
    assert_eq!(
        capture(&changed).unwrap_err(),
        GraphReceiptError::Unsupported("C++ variable occurrence bodies"),
    );
}

#[test]
fn cpp_original_variables_preserve_frozen_and_native_occurrences() {
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::cc_variables::CcVariablesModel;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    #[derive(Debug)]
    struct Originals([usize; 4]);
    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn std::any::Any { self }
        fn root_count(&self) -> usize { self.0.len() }
        fn imported_arenas(&self) -> &[PublishedValueArena] { &[] }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            self.0.get(slot.index()).copied().and_then(NonZeroUsize::new)
        }
    }

    let digest = |raw_alias, split_inner, changed, native_first, short| {
        let native = CcToolchainVariables::new(CcVariablesModel {
            kind: CcVariablesKind::Map,
            occurrence: CcVariablesOccurrence::new(),
            parent: None,
            locals: Box::new([]),
            cache: Box::new([]),
        });
        let mut builder = PublishedValueArenaBuilder::new();
        let [first, second, parent, child] = std::array::from_fn(|_| builder.reserve().unwrap());
        let value = builder.none_leaf().unwrap();
        builder.set_node(child, value).unwrap();
        let edge = PublishedEdge::Local(child);
        let sequence = builder.append_edges(&[edge, edge]).unwrap();
        builder.set_node(parent, PublishedNode::CcVariables(PublishedCcVariables {
            kind: CcVariablesKind::Single,
            occurrence: CcVariablesOccurrence::new(),
            parent: None,
            locals: Arc::from([]),
            seed: Arc::from([]),
        })).unwrap();
        for (index, id) in [first, second].into_iter().enumerate() {
            builder.set_node(id, PublishedNode::CcVariables(PublishedCcVariables {
                kind: CcVariablesKind::Map,
                occurrence: if index == 1 && split_inner {
                    CcVariablesOccurrence::new()
                } else {
                    native.occurrence().clone()
                },
                parent: Some(PublishedEdge::Local(parent)),
                locals: Arc::from([("a".into(), edge)]),
                seed: Arc::from([
                    ("a".into(), PublishedVariableSeed::Value(edge)),
                    ("b".into(), PublishedVariableSeed::Sequence(sequence)),
                    ("c".into(), PublishedVariableSeed::Missing),
                    ("d".into(), PublishedVariableSeed::Error(if index == 1 && changed {
                        "changed".into()
                    } else {
                        "same".into()
                    })),
                ]),
            })).unwrap();
        }
        for id in [first, second, parent, child] {
            builder.set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap()).unwrap();
        }
        let arena = builder.seal(Arc::new(Originals([1, if raw_alias { 1 } else { 2 }, 3, 4]))).unwrap();
        let mut values = CppValues::new().unwrap();
        if short {
            values.original_alias_bytes = 0;
        }
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery, "cpp_original_variables_test",
            GraphReceiptLimits::new(1, 2048, 16384, 16),
        ).unwrap();
        writer.record(1, |row| row.field(1, |value| value.u32(42))).unwrap();
        let baseline = writer.finished_usage().unwrap();
        let mut remaining = (1024, 8192);
        let frames = if native_first {
            [None, Some(first), Some(second)]
        } else {
            [Some(first), None, Some(second)]
        };
        for frame in frames {
            values.coverage.as_mut().unwrap().begin(values.written);
            let mut phase = CppOwnerPhase::Frame;
            let outcome = writer.try_supplement_within(OWNER_SUPPLEMENT, &mut remaining, |row| {
                row.field(1, |value| match frame {
                    Some(id) => values.original_ref(value, &arena.value(id).unwrap()),
                    None => values.variable_ref(value, &native),
                })?;
                values.write_owner_definitions(row, &mut phase)
            }).unwrap();
            if short && frame.is_some() {
                assert_eq!(outcome, Err(GraphReceiptError::Limit(GraphReceiptLimit::Bytes)));
                assert_eq!(phase, CppOwnerPhase::FrozenAliases);
                assert_eq!(writer.finished_usage().unwrap(), baseline);
                assert!(remaining.0 < 1024);
                return writer.finish().unwrap();
            }
            outcome.unwrap();
            values.coverage.as_mut().unwrap().finish(values.written);
            assert_eq!(values.recipe_omission(), None);
        }
        let key = Key::Variable(native.occurrence().clone());
        assert_eq!(matches!(values.nodes.get(&key), Some(Node::VariableAlias)), !native_first);
        assert_eq!(
            values.nodes.contains_key(&Key::VariableBody(native.occurrence().clone())),
            !native_first,
        );
        writer.finish().unwrap()
    };
    let shared = digest(true, false, false, true, false);
    assert_eq!(shared, digest(true, false, false, true, false));
    let split = digest(false, false, false, true, false);
    assert_ne!(shared, split);
    assert_ne!(shared, digest(true, false, true, true, false));
    assert_ne!(split, digest(false, true, false, true, false));
    assert_eq!(digest(false, false, false, false, false).rows, 1);
    assert_eq!(digest(false, false, false, false, true).rows, 1);
}

#[test]
fn cpp_callable_rows_preserve_frozen_and_synthetic_aliases() {
    use std::num::NonZeroUsize;
    use std::sync::Arc;

    use slug_build_api_v2::NativeCallableApiId;
    use slug_build_api_v2::published_value::PublishedOriginalBinding;
    use slug_build_api_v2::published_value::PublishedParameter;
    use slug_build_api_v2::published_value::PublishedRootSlot;
    use slug_build_api_v2::published_value::PublishedValueArena;
    use slug_build_api_v2::published_value::PublishedValueArenaBuilder;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    #[derive(Debug)]
    struct Originals([usize; 3]);

    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn root_count(&self) -> usize {
            self.0.len()
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            self.0
                .get(slot.index())
                .copied()
                .and_then(NonZeroUsize::new)
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum AliasLane { Joined, Split, Completion, LateCompletion }
    let frame = |shared_cell: bool, shared_frozen, swap_parameters, bounds: (usize, usize), lane: AliasLane| {
        let mut graph = PublishedValueArenaBuilder::new();
        let [payload, first, second, cell, alternate] =
            std::array::from_fn(|_| graph.reserve().unwrap());
        let empty = graph.none_leaf().unwrap();
        graph.set_node(payload, empty).unwrap();
        let payload_edge = PublishedEdge::Local(payload);
        for (slot, id) in [payload, first, second].into_iter().enumerate() {
            graph
                .set_original_slot(id, PublishedRootSlot::new(slot).unwrap())
                .unwrap();
        }
        for id in [cell, alternate] {
            graph
                .set_node(
                    id,
                    PublishedNode::Cell {
                        contents: Some(payload_edge),
                    },
                )
                .unwrap();
        }

        let mut parameters = [
            PublishedParameter {
                name: "first".into(),
                mode: CallableParameterMode::NamedOnly,
                requirement: PublishedParameterRequirement::Required,
                annotation: None,
            },
            PublishedParameter {
                name: "second".into(),
                mode: CallableParameterMode::NamedOnly,
                requirement: PublishedParameterRequirement::Defaulted(payload_edge),
                annotation: None,
            },
        ];
        if swap_parameters {
            parameters.swap(0, 1);
        }
        // This exercises the definition writer's typed signature, not native
        // registration. Genuine wrapper certification remains in Analysis.
        let native = PublishedIntrinsic {
            api: NativeCallableApiId::new("test.cpp.callable", 1).unwrap(),
            parameters: parameters.into(),
            return_annotation: None,
            receiver: Some(payload_edge),
        };
        graph
            .set_node(first, PublishedNode::Intrinsic(native.clone()))
            .unwrap();
        graph
            .set_node(second, PublishedNode::Intrinsic(native))
            .unwrap();
        let arena = graph
            .seal(Arc::new(Originals([
                1,
                2,
                if shared_frozen { 2 } else { 3 },
            ])))
            .unwrap();
        let other = if shared_cell { cell } else { alternate };
        let roots = [cell, other, first, second].map(|id| arena.value(id).unwrap());
        assert!(roots[..2].iter().all(|cell| cell.original_slot().is_none()));

        let mut values = CppValues::new().unwrap();
        if lane == AliasLane::Completion {
            values.bookmark_primary();
            let mut rewind = values.completion_rewind_work(values.completion.bookmark().unwrap()).unwrap();
            values.begin_owner_completion(&mut rewind).unwrap();
            assert_eq!(rewind, 0);
        }
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_callable_rows_test",
            GraphReceiptLimits::new(1, 2048, 8192, 16),
        )
        .unwrap();
        writer
            .record(1, |row| row.field(1, |value| value.u32(42)))
            .unwrap();
        let mut remaining = bounds;
        let mut phase = CppOwnerPhase::Frame;
        let single = [0..roots.len()];
        let split_ranges = [0..1, 1..2, 2..3, 3..4];
        let ranges = if lane == AliasLane::Joined { &single[..] } else { &split_ranges[..] };
        for (index, range) in ranges.iter().enumerate() {
            if lane == AliasLane::LateCompletion && index == 2 {
                assert_eq!(values.original_aliases.first(), Some(2));
                assert_eq!(values.original_aliases.frozen, None);
                values.bookmark_primary();
                let mut rewind = values.completion_rewind_work(values.completion.bookmark().unwrap()).unwrap();
                values.begin_owner_completion(&mut rewind).unwrap();
                assert_eq!(rewind, 0);
            }
            let before = writer.current_digest().unwrap();
            let aliases = values.original_aliases;
            values.coverage.as_mut().unwrap().begin(values.written);
            let inputs = &roots[range.clone()];
            let mut aliases_written = false;
            let result = writer
                .try_supplement_within(OWNER_SUPPLEMENT, &mut remaining, |row| {
                    row.field(1, |value| {
                        value.sequence(inputs.len(), |items| {
                            for root in inputs {
                                items.item(|value| values.original_ref(value, root))?;
                            }
                            Ok(())
                        })
                    })?;
                    values.write_owner_definitions(row, &mut phase)?;
                    aliases_written = true;
                    Ok(())
                })
                .unwrap();
            if let Err(error) = result {
                let after = writer.current_digest().unwrap();
                assert_eq!(after.sha256, before.sha256);
                assert_eq!((after.visits, after.encoded_bytes, after.rows),
                    (before.visits, before.encoded_bytes, before.rows));
                // A late outer record refusal discards the entire private
                // completion attempt, even if its alias body finished.
                if !aliases_written && aliases.frozen.is_some() {
                    assert_eq!(values.original_aliases, aliases);
                }
                assert!(bounds.0 - remaining.0 > 0);
                return Err(error);
            }
            values.coverage.as_mut().unwrap().finish(values.written);
            assert_eq!(values.recipe_omission(), None);
            if values.completion.active() {
                assert_eq!(values.original_aliases.first(), Some(values.written));
                let frozen = values.nodes.values().filter(|node| {
                    matches!(node, Node::Original(origin) if origin.original_slot().is_some())
                }).count();
                assert_eq!(values.original_aliases.frozen.map(usize::from), Some(frozen));
            }
        }
        let spent = (bounds.0 - remaining.0, bounds.1 - remaining.1);
        assert_eq!(values.written, if shared_cell { 4 } else { 5 });
        Ok((writer.finish().unwrap().sha256, spent))
    };

    let ample = (1024, 8192);
    let (digest, exact) = frame(true, true, false, ample, AliasLane::Joined).unwrap();
    assert_eq!(frame(true, true, false, exact, AliasLane::Joined).unwrap(), (digest, exact));
    assert_ne!(frame(false, true, false, ample, AliasLane::Joined).unwrap().0, digest);
    assert_ne!(frame(true, false, false, ample, AliasLane::Joined).unwrap().0, digest);
    assert_ne!(frame(true, true, true, ample, AliasLane::Joined).unwrap().0, digest);
    for (budget, limit) in [
        ((exact.0 - 1, exact.1), GraphReceiptLimit::Visits),
        ((exact.0, exact.1 - 1), GraphReceiptLimit::Bytes),
    ] {
        assert_eq!(
            frame(true, true, false, budget, AliasLane::Joined),
            Err(GraphReceiptError::Limit(limit))
        );
    }

    // Split the admitted synthetic/frozen aliases into ordered owner
    // frames. The repeated synthetic root introduces no new definition.
    let (legacy, old) = frame(true, true, false, ample, AliasLane::Split).unwrap();
    let (compact, used) = frame(true, true, false, ample, AliasLane::Completion).unwrap();
    assert_eq!(compact, legacy);
    // Frames add [2, 0, 1, 1] definitions. The count replaces scans of 2,
    // 3 and 4 rows without changing the raw-alias replay.
    assert_eq!(used, (old.0 - (2 + 3 + 4), old.1));
    assert_eq!(frame(true, true, false, used, AliasLane::Completion).unwrap(), (compact, used));
    assert_eq!(frame(true, true, false, (used.0 - 1, used.1), AliasLane::Completion),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits)));
    let (split_frozen, _) = frame(true, false, false, ample, AliasLane::Completion).unwrap();
    assert_ne!(split_frozen, compact);
    assert_eq!(frame(true, false, false, ample, AliasLane::Split).unwrap().0, split_frozen);
    let (late, late_used) = frame(true, true, false, ample, AliasLane::LateCompletion).unwrap();
    assert_eq!(late, legacy);
    // Two prior definitions had no count; the third frame still pays that
    // prefix scan. The fourth frame can use the committed count.
    assert_eq!(late_used, (old.0 - (1 + 4), old.1));
}

#[test]
fn cpp_values_digest_tracks_shared_aliases_and_typed_cache_entries() {
    use slug_build_api_v2::ProviderId;
    use slug_build_api_v2::ProviderOccurrence;
    use slug_build_api_v2::cc_variables::CcVariablesModel;
    use slug_query_v2::receipt::GraphReceiptLimits;
    use slug_query_v2::receipt::GraphReceiptVerb;
    use slug_query_v2::receipt::GraphReceiptWriter;

    let capture = |share, error| {
        let list = || AnalysisValue::list(vec![AnalysisValue::string("same")]);
        let local = list();
        let parent = CcToolchainVariables::new(CcVariablesModel {
            kind: CcVariablesKind::Single,
            occurrence: CcVariablesOccurrence::new(),
            parent: None,
            locals: Box::new([]),
            cache: Box::new([]),
        });
        let vars = CcToolchainVariables::new(CcVariablesModel {
            kind: CcVariablesKind::Map,
            occurrence: CcVariablesOccurrence::new(),
            parent: Some(parent.clone()),
            locals: Box::new([("shared".into(), local.clone())]),
            cache: Box::new([(
                "probe".into(),
                if error {
                    CcVariableCacheEntry::Error("unavailable".into())
                } else {
                    CcVariableCacheEntry::Missing
                },
            )]),
        });
        let context = AnalysisValue::provider(ProviderOccurrence::new(
            ProviderIdentity::user(
                ProviderId::new(
                    "@@rules_cc+//cc/private:cc_info.bzl",
                    "CcCompilationContextInfo",
                )
                .unwrap(),
            ),
            [
                ("child", if share { local } else { list() }),
                ("parent", AnalysisValue::cc_toolchain_variables(parent)),
            ],
        ));
        let mut writer = GraphReceiptWriter::new(
            GraphReceiptVerb::Aquery,
            "cpp_values_test",
            GraphReceiptLimits::new(2, 4096, 1 << 20, 16),
        )
        .unwrap();
        let mut values = CppValues::new().unwrap();
        let empty_inputs = ArtifactInputs::new(Vec::new());
        for ordinal in 1..=2 {
            writer
                .record(ordinal, |row| {
                    row.field(1, |value| {
                        values.write(value, &vars, &context, [&empty_inputs; 5], None)
                    })
                })
                .unwrap();
            assert_eq!(values.nodes.len(), if share { 3 } else { 4 });
            assert_eq!(values.written, values.nodes.len());
        }
        writer.finish().unwrap().sha256
    };
    assert_eq!(capture(true, false), capture(true, false));
    assert_ne!(capture(true, false), capture(false, false));
    assert_ne!(capture(true, false), capture(true, true));
}


#[test]
fn configured_cpp_escrow_owner_reuse_requires_the_exact_live_owner() {
    use std::any::Any;
    use std::hash::Hasher;
    use std::sync::Arc;

    use slug_build_api_v2::published_value::StructuralFunctionOwnerPart;

    #[derive(Debug, allocative::Allocative)]
    struct OwnerPart(u8);

    impl StructuralFunctionOwnerPart for OwnerPart {
        fn as_any(&self) -> &dyn Any {
            self
        }

        fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
            other.as_any().downcast_ref::<Self>().is_some_and(|part| self.0 == part.0)
        }

        fn hash_part(&self, state: &mut dyn Hasher) {
            state.write_u8(self.0);
        }

        fn retained_bytes(&self) -> usize {
            0
        }
    }

    let new_owner = || FunctionEvaluationOwner::new(
        FunctionOwnerDomain::ConfiguredRule, Arc::new(OwnerPart(1)), Arc::new(OwnerPart(2)),
    ).unwrap();
    let first = new_owner();
    let alias = first.clone();
    let equal = new_owner();
    assert_eq!(first, equal);

    let mut cache = CompleteCallableProof { owner: None };
    let mut budget = WitnessBudget::new(6, 64);
    let emit = |_: &FunctionEvaluationOwner, budget: &mut WitnessBudget| {
        budget.charge(2, 32)?;
        Ok([7; 32])
    };
    assert_eq!(cache.owner_digest(&first, &mut budget, emit), Ok([7; 32]));
    assert_eq!(cache.owner_digest(&alias, &mut budget, |_, _| panic!("same exact owner")), Ok([7; 32]));
    assert_eq!(cache.owner_digest(&equal, &mut budget, emit), Err(WitnessError::Limit));
    assert_eq!(budget.remaining(), (1, 32));
    assert_eq!(cache.owner_digest(&alias, &mut budget, |_, _| panic!("refusal preserves prior")), Ok([7; 32]));
    assert_eq!(budget.remaining(), (0, 32));
}

#[test]
fn cpp_completion_reuses_only_paid_primary_prefix_without_stale_masks() {
    let make_depset = |name| {
        let source = AnalysisArtifact::Source(slug_identity_v2::CanonicalLabel::parse(name).unwrap());
        AnalysisDepset::new(DepsetOrder::Default, vec![AnalysisValue::artifact(source)], Vec::new())
            .unwrap()
    };
    let first = make_depset("@@//src:first");
    let late = make_depset("@@//src:late");
    let insert = |values: &mut CppValues, set: &AnalysisDepset| {
        let node = values.node_id(Key::Depset(set.node_identity()), Node::Depset(set.clone())).unwrap();
        let occurrence = values.depset_ordinal(set.occurrence()).unwrap();
        (node, occurrence)
    };
    let mut values = CppValues::new().unwrap();
    assert_eq!(insert(&mut values, &first), (0, 0));
    values.written = 1;
    values.bookmark_primary();
    let primary = values.completion.bookmark().unwrap();

    assert_eq!(insert(&mut values, &late), (1, 1));
    let coverage = values.coverage.as_mut().unwrap();
    coverage.begin(1);
    coverage.reference(1);
    coverage.nodes[1].mask = MISSING;
    coverage.finish(2);
    // The failed legacy frame may still own a suffix whose final row was
    // registered before its definition bytes reached the ordinary writer.
    values.original_aliases.advance(1, None);
    let mut exact = values.completion_rewind_work(primary).unwrap();
    let mut short = exact - 1;
    assert_eq!(
        values.begin_owner_completion(&mut short),
        Err(GraphReceiptError::Limit(GraphReceiptLimit::Visits))
    );
    assert_eq!(short, exact - 1);
    assert_eq!((values.nodes.len(), values.depset_occurrences.len()), (2, 2));
    assert_eq!(values.original_aliases.first(), Some(1));
    assert!(values.completion.bookmark().is_some());
    assert_eq!(values.recipe_omission(), Some("cpp_compile_retained_recipe"));

    values.begin_owner_completion(&mut exact).unwrap();
    assert_eq!(exact, 0);
    assert_eq!((values.written, values.nodes.len(), values.depset_occurrences.len()), (1, 1, 1));
    assert_eq!(values.original_aliases, OriginalAliasProgress::default());
    assert!(values.completion.bookmark().is_none());
    assert_eq!(insert(&mut values, &first), (0, 0));
    assert_eq!(insert(&mut values, &late), (1, 1));
    let coverage = values.coverage.as_mut().unwrap();
    assert_eq!((coverage.nodes[1].mask, coverage.nodes[1].incoming), (0, NO_LINK));
    coverage.begin(1);
    coverage.reference(1);
    coverage.finish(2);
    assert_eq!(values.recipe_omission(), None);
}
