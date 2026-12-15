//! Bounded observations of two Rustc recipes in the accepted Bootstrap fixture.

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
use slug_build_api_v2::PublishedNode;
use slug_build_api_v2::RetainedArgCall;
use slug_build_api_v2::RetainedArgsInputs;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedScalarValue;
use slug_build_api_v2::RetainedVectorSource;
use slug_identity_v2::CanonicalLabel;

use super::super::BuildCommandEvaluation;
use super::super::pinned_rules_rust_file_mapper_inventory;
use crate::runtime::aquery_receipt::pinned_stdlib_declared_input;
use crate::runtime::aquery_receipt::selected_bootstrap_rustc;

const BOOTSTRAP: &str = "@@//app/slug_cli_v2:slug";
const CACHE_LEAF: &str = "@@//app/slug_reapi_cache_v2:slug_reapi_cache_v2";
const MAX_DECLARATIONS: usize = 8192;
const MAX_RECIPE_VISITS: usize = 4096;
const MAX_REPORTED_SLOTS: usize = 32;

pub(super) fn observe(evaluation: &BuildCommandEvaluation) -> Result<Value, &'static str> {
    let labels = [BOOTSTRAP, CACHE_LEAF].map(|label| CanonicalLabel::parse(label).unwrap());
    let requested = evaluation
        .sole_requested_analysis()?
        .configured_target_key()
        .ok_or("requested_configured_owner")?;
    if requested.label() != &labels[0] {
        return Err("requested_bootstrap_owner");
    }

    let mut selected = [None; 2];
    let mut ordinal = 0;
    for (owner_index, node) in evaluation.analyses().enumerate() {
        if owner_index == MAX_DECLARATIONS {
            return Err("configured_owner_bound");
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
    Ok(json!({
        "status": "observed",
        "bootstrap": observe_recipe(BOOTSTRAP, bootstrap_action, bootstrap, bootstrap_providers, false)?,
        "cache_leaf": observe_recipe(CACHE_LEAF, cache_action, cache, cache_providers, true)?,
        "bootstrap_stdlib_bindings": pinned_rules_rust_file_mapper_inventory(evaluation)
            .unwrap_or_else(|reason| json!({"matched": false, "reason": reason})),
    }))
}

fn observe_recipe(
    label: &'static str,
    action: usize,
    view: ConfiguredSpawnActionView<'_>,
    providers: &ProviderCollection,
    inspect_wrapper: bool,
) -> Result<Value, &'static str> {
    let mut remaining = MAX_RECIPE_VISITS;
    let mut slots = Vec::new();
    let mut wrapper = None;
    let mut rustc_mappers = Vec::new();
    let dep_crates = dep_crate_fields(providers);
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
    Ok(report)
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
