//! Bounded observations of two Rustc recipes in the accepted Bootstrap fixture.

use std::num::NonZeroUsize;

use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use slug_analysis_v2::ConfigurationKind;
use slug_analysis_v2::ConfiguredNodeKind;
use slug_analysis_v2::ConfiguredSpawnActionView;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisDepsetSuccessor;
use slug_build_api_v2::AnalysisValue;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::CallableNode;
use slug_build_api_v2::ProviderCollection;
use slug_build_api_v2::ProviderId;
use slug_build_api_v2::PublishedNode;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedScalarValue;
use slug_build_api_v2::RetainedVectorSource;
use slug_build_api_v2::published_value::PublishedValueIdentity;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_identity_v2::CanonicalLabel;
use starlark_map::small_map::SmallMap;

use super::super::BuildCommandEvaluation;
use super::super::pinned_rules_rust_file_mapper_inventory;
use crate::runtime::aquery_receipt::RustcCallRangeRequest;
use crate::runtime::aquery_receipt::pinned_crate_dirname_mapper;
use crate::runtime::aquery_receipt::pinned_stdlib_declared_input;
use crate::runtime::aquery_receipt::selected_bootstrap_rustc;

const BOOTSTRAP: &str = "@@//app/slug_cli_v2:slug";
const CACHE_LEAF: &str = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2";
const MAX_DECLARATIONS: usize = 8192;
const MAX_RECIPE_VISITS: usize = 4096;
const MAX_REPORTED_SLOTS: usize = 32;
const MAX_JOIN_NODES: usize = 4_096;
const MAX_JOIN_SLOTS: usize = 8_192;
const MAX_JOIN_SCRATCH: usize = 1 << 20;

pub(super) fn observe(
    evaluation: &BuildCommandEvaluation,
) -> Result<(Value, Option<RustcCallRangeRequest<'_>>), &'static str> {
    let labels = [BOOTSTRAP, CACHE_LEAF].map(|label| CanonicalLabel::parse(label).unwrap());
    let requested = evaluation
        .sole_requested_analysis()?
        .configured_target_key()
        .ok_or("requested_configured_owner")?;
    if requested.label() != &labels[0] {
        return Err("requested_bootstrap_owner");
    }

    let mut selected = [None; 2];
    let mut crate_rows = CrateRows::new();
    let mut ordinal = 0;
    for (owner_index, node) in evaluation.analyses().enumerate() {
        if owner_index == MAX_DECLARATIONS {
            return Err("configured_owner_bound");
        }
        if node.configured_target_key().is_some()
            && let Some(rows) = crate_rows.as_mut()
        {
            rows.remember(node.providers());
        }
        for action in node.actions() {
            if ordinal == MAX_DECLARATIONS {
                return Err("action_bound");
            }
            let action_ordinal = ordinal;
            ordinal += 1;
            let owner = action.context().owner();
            let Some(target) = labels.iter().position(|label| label == owner.label()) else {
                continue;
            };
            if owner.configuration().kind() != ConfigurationKind::Target
                || !action
                    .spawn_spec()
                    .is_some_and(|spec| spec.mnemonic() == "Rustc")
            {
                continue;
            }
            if node.kind() != &ConfiguredNodeKind::Rule
                || node.configured_target_key() != Some(owner)
                || node.actual_configured_target() != Some(owner)
            {
                return Err("rustc_configured_owner");
            }
            let view = ConfiguredSpawnActionView::from_configured_action(action)?;
            if selected[target]
                .replace((action_ordinal, view, node.providers()))
                .is_some()
            {
                return Err("ambiguous_configured_rustc");
            }
        }
    }
    let [
        Some((bootstrap_action, bootstrap, bootstrap_providers)),
        Some((cache_action, cache, cache_providers)),
    ] = selected
    else {
        return Err("missing_configured_rustc");
    };
    if bootstrap.owner() != requested
        || !selected_bootstrap_rustc(bootstrap.owner(), bootstrap.spec())
    {
        return Err("bootstrap_rustc_primary");
    }
    let selected_action = bootstrap.action();
    let (bootstrap, bootstrap_join, bootstrap_call) = observe_recipe(
        BOOTSTRAP, bootstrap_action, bootstrap, bootstrap_providers, false, crate_rows.as_ref(),
    )?;
    let (cache_leaf, cache_join, _) = observe_recipe(
        CACHE_LEAF, cache_action, cache, cache_providers, true, crate_rows.as_ref(),
    )?;
    let request = bootstrap_call.map(|call| RustcCallRangeRequest::bootstrap(selected_action, bootstrap_action, call));
    Ok((json!({
        "status": "observed",
        "bootstrap": bootstrap,
        "cache_leaf": cache_leaf,
        "crate_dirname_join": [crate_rows.as_ref().map(|rows| rows.unanchored), bootstrap_join, cache_join],
        "bootstrap_stdlib_bindings": pinned_rules_rust_file_mapper_inventory(evaluation)
            .unwrap_or_else(|reason| json!({"matched": false, "reason": reason})),
    }), request))
}

fn observe_recipe(
    label: &'static str,
    action: usize,
    view: ConfiguredSpawnActionView<'_>,
    providers: &ProviderCollection,
    inspect_wrapper: bool,
    crate_rows: Option<&CrateRows>,
) -> Result<(Value, CrateJoinRow, Option<[usize; 2]>), &'static str> {
    let mut remaining = MAX_RECIPE_VISITS;
    let mut slots = Vec::new();
    let mut wrapper = None;
    let mut rustc_mappers = Vec::new();
    let dep_crates = dep_crate_fields(providers);
    let mut dirname = None;
    let mut ambiguous_dirname = false;
    let mut closed_dirname = false;
    let mut record = |segment, call, item: Option<usize>, kind: &'static str| {
        if slots.len() == MAX_REPORTED_SLOTS {
            return Err("rustc_args_slot_bound");
        }
        slots.push(json!({"segment": segment, "call": call, "item": item, "kind": kind}));
        Ok(())
    };
    let spec = view.spec();
    let segments = spec.command_line().segments();
    debit(&mut remaining, segments.len())?;
    for (segment, value) in segments.iter().enumerate() {
        let RetainedCommandLineSegment::ArgsSnapshot(snapshot) = value else {
            continue;
        };
        let calls = snapshot.recipe().calls();
        debit(&mut remaining, calls.len())?;
        for (call, arg) in calls.iter().enumerate() {
            let vector = match arg {
                RetainedArgCall::Scalar(arg) => {
                    if workspace_status(arg.authored_parts().1) {
                        record(segment, call, None, "workspace_status_argument")?;
                    }
                    continue;
                }
                RetainedArgCall::AddAll(vector) | RetainedArgCall::AddJoined(vector) => vector,
            };
            let source = vector.source();
            if inspect_wrapper
                && matches!(arg, RetainedArgCall::AddAll(_))
                && vector.options().before_each.as_deref() == Some("--arg-file")
                && wrapper.replace(([segment, call], source)).is_some()
            {
                return Err("ambiguous_wrapper_arg_file");
            }
            if let RetainedVectorSource::Mapped {
                inputs,
                mapper,
                registration_location,
            } = source
                && let CallableNode::Function(function) = mapper.published_callable().node()
            {
                let code = &function.code;
                let name = code.name.as_str();
                if matches!(
                    name,
                    "_get_crate_root_path"
                        | "_crate_to_link_flag"
                        | "_crate_to_link_flag_metadata"
                        | "_get_crate_dirname"
                ) && code.source.data().root.label.to_string()
                    == "@@rules_rust+//rust/private:rustc.bzl"
                {
                    if rustc_mappers.len() == 4 {
                        return Err("rustc_mapper_sample_bound");
                    }
                    let registration = registration_location
                        .as_deref()
                        .map(|location| hex::encode(Sha256::digest(location.as_bytes())));
                    rustc_mappers.push(json!({
                        "coordinate": [segment, call],
                        "name": name,
                        "span": [code.definition.start, code.definition.end],
                        "source_fingerprint": hex::encode(code.source.data().fingerprint),
                        "registration_sha256": registration,
                        "captures": function.capture_names.len(),
                        "operand": crate_mapper_operand(inputs, dep_crates),
                    }));
                    if name == "_get_crate_dirname" {
                        let options = vector.options();
                        let callable = pinned_crate_dirname_mapper(mapper.published_callable());
                        let original = if matches!(arg, RetainedArgCall::AddAll(_))
                            && options.uniquify
                            && options.format_each.as_deref() == Some("-Ldependency=%s")
                            && options.omit_if_empty
                            && options.expand_directories
                            && options.arg_name.is_none()
                            && options.before_each.is_none()
                            && options.join_with.is_none()
                            && options.format_joined.is_none()
                            && options.terminate_with.is_none()
                            && callable.is_some()
                        {
                            crate_dirname_original(inputs, dep_crates)
                        } else {
                            None
                        };
                        closed_dirname = callable == Some(true);
                        ambiguous_dirname |= dirname.replace(([segment, call], original)).is_some();
                    }
                }
            }
            // Optional supplements may separately prove these primary Args omissions.
            let kind = match source {
                RetainedVectorSource::Sequence(values) => {
                    debit(&mut remaining, values.len())?;
                    for (item, value) in values.iter().enumerate() {
                        if workspace_status(value) {
                            record(segment, call, Some(item), "workspace_status_argument")?;
                        }
                    }
                    continue;
                }
                RetainedVectorSource::Depset(depset) => match depset.element_type() {
                    AnalysisValueType::Artifact => "file_depset_origin_unknown",
                    AnalysisValueType::Empty => "empty_depset_origin_unknown",
                    AnalysisValueType::String => "string_depset",
                    AnalysisValueType::Integer => "integer_depset",
                    _ => "other_depset",
                },
                RetainedVectorSource::EvaluatorFileDepset(_) => "file_depset_origin_unknown",
                RetainedVectorSource::Mapped { inputs, .. } => match inputs {
                    RetainedArgsInputs::Sequence(_) => "map_each_sequence",
                    RetainedArgsInputs::Depset(_) | RetainedArgsInputs::PublishedDepset(_) => {
                        "map_each_depset"
                    }
                },
            };
            record(segment, call, None, kind)?;
        }
    }
    let mut report = json!({
        "action": action,
        "owner": label,
        "configuration_sha256": hex::encode(Sha256::digest(
            view.owner().configuration().complete_identity_bytes()
        )),
        "base_omission_slots": slots,
        "rustc_mappers": rustc_mappers,
    });
    if inspect_wrapper {
        report["wrapper_arg_file"] = if let Some((coordinate, source)) = wrapper {
            let occurrence = match source.authored_file_depset() {
                None => json!({
                    "status": "unverified",
                    "reason": "authored_file_occurrence_unavailable",
                }),
                Some(root) => match pinned_stdlib_declared_input(spec.inputs(), root, &mut 8192) {
                    Ok((route, node)) if root.shares_occurrence_with(&node) => json!({
                        "status": "same_occurrence",
                        "source": route.source,
                        "transitive_slots": route.path(),
                    }),
                    Ok(_) => json!({
                        "status": "unverified",
                        "reason": "declared_occurrence_mismatch",
                    }),
                    Err(reason) => json!({"status": "unverified", "reason": reason}),
                },
            };
            json!({"coordinate": coordinate, "declared_input_depset": occurrence})
        } else {
            json!({"status": "unverified", "reason": "missing_wrapper_arg_file"})
        };
    }
    let call = match (dirname, ambiguous_dirname, closed_dirname) {
        (Some((coordinate, Some(_))), false, true) => Some(coordinate),
        _ => None,
    };
    let join = crate_dirname_join(action, dirname, ambiguous_dirname, crate_rows);
    Ok((report, join, call))
}

fn dep_crate_fields(providers: &ProviderCollection) -> Option<[&AnalysisValue; 2]> {
    if providers.len() > 64 {
        return None;
    }
    let mut matching = providers.occurrences().filter(|provider| {
        provider.identity().user_id().is_some_and(|id| {
            id.source_label() == "@@rules_rust+//rust/private:providers.bzl"
                && id.exported_name() == "DepInfo"
        })
    });
    let dep_info = matching.next()?;
    if matching.next().is_some() {
        return None;
    }
    Some([
        dep_info.field("direct_crates")?,
        dep_info.field("transitive_crates")?,
    ])
}

fn crate_mapper_operand(inputs: &RetainedArgsInputs, fields: Option<[&AnalysisValue; 2]>) -> Value {
    let (native, original) = match inputs {
        RetainedArgsInputs::Sequence(items) => {
            let crate_root_tuple = matches!(items.as_ref(), [value]
                if matches!(value.kind(), AnalysisValueKind::Tuple([file, path])
                    if matches!(file.kind(), AnalysisValueKind::Artifact(AnalysisArtifact::Derived { .. }))
                        && matches!(path.kind(), AnalysisValueKind::String(""))));
            return json!({"sequence_slots": items.len(), "derived_file_empty_path": crate_root_tuple});
        }
        RetainedArgsInputs::Depset(native) => (native, None),
        RetainedArgsInputs::PublishedDepset(input) => (input.depset(), Some(input.original())),
    };
    let native_children = native.successors();
    let mut report = json!({
        "depset_slots": native_children.len(),
        "original": match original.map(|root| root.node()) {
            Some(PublishedNode::Depset(_)) => "sealed_depset",
            Some(PublishedNode::Native(_)) => "sealed_native",
            Some(_) => "other",
            None => "absent",
        },
    });
    let Some([direct, transitive]) = fields else {
        return report;
    };
    let (AnalysisValueKind::Depset(direct_set), AnalysisValueKind::Depset(transitive_set)) =
        (direct.kind(), transitive.kind())
    else {
        return report;
    };
    let mut children = native_children;
    report["native_provider_route"] = json!(if native.shares_occurrence_with(direct_set) {
        "direct"
    } else if native.shares_occurrence_with(transitive_set) {
        "transitive"
    } else if children.len() == 2
        && [direct_set, transitive_set].into_iter().all(|expected| {
            matches!(children.next(), Some(AnalysisDepsetSuccessor::Transitive(child))
            if child.shares_occurrence_with(expected))
        })
    {
        "direct_then_transitive"
    } else {
        "different_occurrence"
    });
    if let Some(original) = original {
        let same_original = |value: &AnalysisValue| {
            value
                .original_origin()
                .is_some_and(|provider| original.same_original(provider))
        };
        report["same_original_provider_root"] =
            json!([same_original(direct), same_original(transitive)]);
        if let PublishedNode::Depset(set) = original.node()
            && let Ok(edges) = original.arena().depset_inputs(set)
            && edges.len() == 2
        {
            report["same_original_provider_children"] =
                json!([direct, transitive].into_iter().zip(edges.iter()).all(
                    |(provider, edge)| {
                        edge.is_transitive()
                            && provider.original_origin().is_some_and(|provider| {
                                original
                                    .arena()
                                    .resolve(edge.edge())
                                    .is_ok_and(|child| child.same_original(provider))
                            })
                    }
                ));
        }
    }
    report
}

fn crate_dirname_original<'a>(
    inputs: &'a RetainedArgsInputs,
    fields: Option<[&AnalysisValue; 2]>,
) -> Option<&'a PublishedValueRef> {
    let RetainedArgsInputs::PublishedDepset(operand) = inputs else {
        return None;
    };
    let [_, field] = fields?;
    let AnalysisValueKind::Depset(projected) = field.kind() else {
        return None;
    };
    let original = operand.original();
    (matches!(original.node(), PublishedNode::Depset(_))
        && operand.depset().shares_occurrence_with(projected)
        && original.same_original(field.original_origin()?))
    .then_some(original)
}

type DescriptorRows = SmallMap<PublishedValueIdentity, usize>;
type AnchoredRows = SmallMap<NonZeroUsize, ()>;
type DepsetRows = SmallMap<PublishedValueIdentity, ()>;

struct CrateRows {
    id: ProviderId,
    descriptors: DescriptorRows,
    anchors: AnchoredRows,
    unanchored: usize,
}

impl CrateRows {
    fn new() -> Option<Self> {
        let bytes = DescriptorRows::storage_bytes_for_capacity(MAX_DECLARATIONS)?
            .checked_add(AnchoredRows::storage_bytes_for_capacity(MAX_DECLARATIONS)?)?
            .checked_add(DepsetRows::storage_bytes_for_capacity(MAX_JOIN_NODES)?)?;
        if bytes > MAX_JOIN_SCRATCH {
            return None;
        }
        Some(Self {
            id: ProviderId::new("@@rules_rust+//rust/private:providers.bzl", "CrateInfo").ok()?,
            descriptors: DescriptorRows::with_capacity(MAX_DECLARATIONS),
            anchors: AnchoredRows::with_capacity(MAX_DECLARATIONS),
            unanchored: 0,
        })
    }

    fn remember(&mut self, providers: &ProviderCollection) {
        let Some(provider) = providers.user(&self.id) else {
            return;
        };
        let Some(original) = provider.original_origin() else {
            self.unanchored += 1;
            return;
        };
        let key = original.identity();
        let count = self.descriptors.entry(key).or_insert(0);
        *count += 1;
        if let Some(anchor) = frozen_anchor(original) {
            self.anchors.insert(anchor, ());
        } else {
            self.unanchored += 1;
        }
    }

    fn direct_kind(&self, value: &PublishedValueRef) -> JoinKind {
        if !matches!(value.node(), PublishedNode::Provider(row)
            if row.identity.as_ref().user_id() == Some(&self.id)
                && row.has_schema && row.files_to_run.is_none())
        {
            return JoinKind::Unsupported;
        }
        if let Some(&count) = self.descriptors.get(&value.identity()) {
            return if count == 1 { JoinKind::ExactOne } else { JoinKind::ExactMany };
        }
        match frozen_anchor(value) {
            Some(anchor) if self.anchors.contains_key(&anchor) => JoinKind::FrozenOnly,
            Some(_) => JoinKind::NoIndexedMatch,
            None => JoinKind::Unavailable,
        }
    }
}

fn frozen_anchor(value: &PublishedValueRef) -> Option<NonZeroUsize> {
    value.arena().originals().anchored_occurrence(value.original_slot()?)
}

#[repr(usize)]
enum JoinKind {
    ExactOne,
    ExactMany,
    FrozenOnly,
    NoIndexedMatch,
    Unavailable,
    Unsupported,
}

const JOIN_COMPLETE: usize = 0;
const JOIN_UNBOUND: usize = 1;
const JOIN_QUOTA: usize = 2;
const JOIN_INVALID: usize = 3;
const JOIN_UNSUPPORTED: usize = 4;

// Action, segment, call, state, opened nodes, visited slots, then JoinKind
// counts. Unavailable coordinates are null. The counts are per raw slot,
// including repeated edges, and never serve as typed receipt coverage.
type CrateJoinRow = [Option<usize>; 12];

fn crate_dirname_join(
    action: usize,
    candidate: Option<([usize; 2], Option<&PublishedValueRef>)>,
    ambiguous: bool,
    crate_rows: Option<&CrateRows>,
) -> CrateJoinRow {
    let mut report = [Some(0); 12];
    report[0] = Some(action);
    let position = candidate.filter(|_| !ambiguous).map(|(coordinate, _)| coordinate);
    report[1] = position.map(|[segment, _]| segment);
    report[2] = position.map(|[_, call]| call);
    let status = match (candidate, crate_rows) {
        (Some((_, Some(root))), Some(rows)) if !ambiguous => {
            walk_crate_dirname(root, rows, &mut report).err().unwrap_or(JOIN_COMPLETE)
        }
        (Some((_, Some(_))), None) if !ambiguous => JOIN_QUOTA,
        _ => JOIN_UNBOUND,
    };
    report[3] = Some(status);
    report
}

fn walk_crate_dirname(
    root: &PublishedValueRef,
    crate_rows: &CrateRows,
    report: &mut CrateJoinRow,
) -> Result<(), usize> {
    let mut nodes = DepsetRows::with_capacity(MAX_JOIN_NODES);
    nodes.insert(root.identity(), ());
    let mut next = 0;
    let mut visited = 0;
    let mut counts = [0; 6];
    let result = (|| {
        while let Some((node, _)) = nodes.get_index(next) {
            let node = node.value().clone();
            let PublishedNode::Depset(set) = node.node() else {
                return Err(JOIN_INVALID);
            };
            let slots = node.arena().depset_inputs(set).map_err(|_| JOIN_INVALID)?;
            if slots.len() > MAX_JOIN_SLOTS - visited {
                return Err(JOIN_QUOTA);
            }
            next += 1;
            for slot in slots.iter() {
                visited += 1;
                let child = node.arena().resolve(slot.edge()).map_err(|_| JOIN_INVALID)?;
                if slot.is_transitive() {
                    if !matches!(child.node(), PublishedNode::Depset(_)) {
                        counts[JoinKind::Unsupported as usize] += 1;
                        continue;
                    }
                    let key = child.identity();
                    if !nodes.contains_key(&key) {
                        if nodes.len() == MAX_JOIN_NODES {
                            return Err(JOIN_QUOTA);
                        }
                        nodes.insert(key, ());
                    }
                } else {
                    counts[crate_rows.direct_kind(&child) as usize] += 1;
                }
            }
        }
        if counts[JoinKind::Unsupported as usize] == 0 {
            Ok(())
        } else {
            Err(JOIN_UNSUPPORTED)
        }
    })();
    report[4] = Some(next);
    report[5] = Some(visited);
    for (out, count) in report[6..].iter_mut().zip(counts) {
        *out = Some(count);
    }
    result
}

fn debit(remaining: &mut usize, visits: usize) -> Result<(), &'static str> {
    *remaining = remaining
        .checked_sub(visits)
        .ok_or("rustc_args_visit_bound")?;
    Ok(())
}

fn workspace_status(value: &RetainedScalarValue) -> bool {
    matches!(
        value,
        RetainedScalarValue::Artifact(AnalysisArtifact::WorkspaceStatus(_))
    )
}
