//! Pure command evidence from native accepted execution and publication metadata.

use std::collections::BTreeMap;
use std::fmt::Write;

use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_core_v2::error::json_escape;
use slug_core_v2::runtime::MAX_BOOTSTRAP_ACTIONS;
use slug_core_v2::runtime::PreparedActionPlan;
use slug_core_v2::runtime::RequestedActionResult;

use crate::ActionChainRemoteResult;
use crate::ActionChainStepResult;
use crate::ReapiDigest;
use crate::RemoteExecutionError;

/// Render accepted Build evidence without executing, reading or materializing anything.
/// Publication groups, rather than producer cooutputs, determine materialized digests.
pub fn requested_build_success_json(
    accepted: &RequestedActionResult<ActionChainRemoteResult>,
    runtime_mode: &str,
    invalidated_files: Option<usize>,
) -> Result<String, RemoteExecutionError> {
    let evaluation = accepted.inputs().evaluation().map_err(|error| {
        RemoteExecutionError::Protocol(format!(
            "successful requested result retained an error: {error}"
        ))
    })?;
    let results = accepted
        .output()
        .map_or(&[][..], ActionChainRemoteResult::results);
    let materialized = materialized_digests(
        results,
        accepted
            .published_outputs()
            .iter()
            .map(|group| (group.action_index(), group.outputs().outputs())),
    )?;
    let mut json = success_json(
        evaluation.analyzed_target_count(),
        evaluation.declared_action_count(),
        results,
        &materialized,
        runtime_mode,
        invalidated_files,
    );
    if accepted.is_installed_bootstrap_build() {
        append_bootstrap_receipt(&mut json, bootstrap_receipt(accepted, results));
    }
    Ok(json)
}

const SLUG_OWNER: &str = "@@//app/slug_cli_v2:slug";
const SLUG_OUTPUT: &str = "app/slug_cli_v2/slug";

struct BootstrapBuildReceipt<'a> {
    // The success line's action_digests array is in the same checked plan order.
    cache_hits: Vec<bool>,
    producer: usize,
    output_path: &'a str,
    digest: &'a ReapiDigest,
}

fn append_bootstrap_receipt(
    json: &mut String,
    receipt: Result<BootstrapBuildReceipt<'_>, &'static str>,
) {
    // A missing witness leaves the accepted Build outcome and outputs intact.
    assert!(json.ends_with("}\n"));
    json.truncate(json.len() - 2);
    json.push_str(r#","bootstrap_receipt":{"version":1,"#);
    match receipt {
        Ok(receipt) => {
            write!(
                json,
                r#""planned_actions":{},"cache_hits_by_action":["#,
                receipt.cache_hits.len(),
            )
            .unwrap();
            for (index, hit) in receipt.cache_hits.into_iter().enumerate() {
                if index != 0 {
                    json.push(',');
                }
                json.push_str(if hit { "true" } else { "false" });
            }
            write!(
                json,
                r#"],"published_output":{{"producer":{},"owner":"{SLUG_OWNER}","path":"{}","kind":"file","wire_executable":true,"digest":"{}"}}"#,
                receipt.producer,
                json_escape(receipt.output_path),
                receipt.digest,
            )
            .unwrap();
        }
        Err(reason) => write!(json, r#""incomplete":"{}""#, json_escape(reason)).unwrap(),
    }
    json.push_str("}}\n");
}

fn bootstrap_receipt<'a>(
    accepted: &'a RequestedActionResult<ActionChainRemoteResult>,
    results: &'a [ActionChainStepResult],
) -> Result<BootstrapBuildReceipt<'a>, &'static str> {
    let Ok(PreparedActionPlan::Requested(plan)) = accepted.inputs().plan() else {
        return Err("expected a requested action plan");
    };
    let hits = bootstrap_cache_hits(plan.actions().len(), results)?;

    let [AnalysisArtifact::Derived { owner, output }] = plan.selection().artifacts() else {
        return Err("expected one selected derived Slug executable");
    };
    let [Some(producer)] = plan.artifact_producers() else {
        return Err("selected Slug executable has no exact producer");
    };
    let action = plan
        .actions()
        .get(*producer)
        .ok_or("selected Slug producer is out of range")?
        .action();
    let configured_owner = action.context().owner();
    let label = configured_owner.label();
    if !label.package().repo().is_root()
        || label.package().package().as_str() != "app/slug_cli_v2"
        || label.target().as_str() != "slug"
        || configured_owner.artifact_owner() != *owner
        || action.mnemonic() != "Rustc"
        || !action.outputs().contains(output)
        || output.kind() != ActionOutputKind::File
        || output.root_relative_path() != SLUG_OUTPUT
        || output.path().len() > 4096
    {
        return Err("selected output differs from the Slug Rustc declaration");
    }
    let [group] = accepted.published_outputs() else {
        return Err("expected one exact Slug publication group");
    };
    if group.action_index() != *producer
        || group.outputs().outputs() != std::slice::from_ref(output)
    {
        return Err("published output differs from selected Slug producer");
    }
    let outcome = results[*producer]
        .remote()
        .ok_or("selected Slug producer has no regular-file receipt")?;
    let mut files = outcome
        .result
        .output_files()
        .iter()
        .filter(|file| file.path() == output.path());
    let file = files.next().ok_or("selected Slug worker file is absent")?;
    if files.next().is_some() || !file.is_executable() || file.digest().size_bytes() == 0 {
        return Err("selected Slug worker file lacks exact executable metadata");
    }

    Ok(BootstrapBuildReceipt {
        cache_hits: hits,
        producer: *producer,
        output_path: output.path(),
        digest: file.digest(),
    })
}

fn bootstrap_cache_hits(
    planned: usize,
    results: &[ActionChainStepResult],
) -> Result<Vec<bool>, &'static str> {
    if planned == 0 || planned > MAX_BOOTSTRAP_ACTIONS || planned != results.len() {
        return Err("worker outcomes differ from the bounded plan");
    }
    results
        .iter()
        .map(|result| {
            let evidence = &result
                .worker_receipt()
                .ok_or("planned step lacks worker evidence")?
                .evidence;
            if evidence.executor_boundary != "reapi"
                || evidence.reapi_actions != 1
                || evidence.direct_local_actions != 0
            {
                return Err("planned step lacks exact REAPI evidence");
            }
            match (evidence.ac_hits, evidence.ac_misses) {
                (1, 0) => Ok(true),
                (0, 1) => Ok(false),
                _ => Err("planned step lacks exact cache disposition"),
            }
        })
        .collect()
}

fn materialized_digests<'a>(
    results: &'a [ActionChainStepResult],
    groups: impl IntoIterator<Item = (usize, &'a [ActionOutput])>,
) -> Result<Vec<&'a ReapiDigest>, RemoteExecutionError> {
    let mut digests = Vec::new();
    for (index, outputs) in groups {
        let completed = results.get(index).ok_or_else(|| {
            RemoteExecutionError::Protocol("published producer has no result".into())
        })?;
        for output in outputs {
            if let Some(file) = completed.local_file() {
                if output != file.output() || output.kind() != ActionOutputKind::File {
                    return Err(RemoteExecutionError::Protocol(
                        "published local manifest differs from result".into(),
                    ));
                }
                digests.push(file.digest());
                continue;
            }
            if let ActionChainStepResult::ArtifactSymlink(alias) = completed {
                if output != alias.output() || output.kind() != ActionOutputKind::File {
                    return Err(RemoteExecutionError::Protocol(
                        "published artifact symlink differs from result".into(),
                    ));
                }
                digests.push(alias.digest());
                continue;
            }
            if let Some(tree) = completed.runfiles_tree_output() {
                if output != tree || output.kind() != ActionOutputKind::RunfilesTree {
                    return Err(RemoteExecutionError::Protocol(
                        "published runfiles tree differs from result".into(),
                    ));
                }
                continue;
            }
            let result = &completed
                .remote()
                .expect("all local variants handled")
                .result;
            match output.kind() {
                ActionOutputKind::File => {
                    let file = result
                        .output_files()
                        .iter()
                        .find(|file| file.path() == output.path())
                        .ok_or_else(|| {
                            RemoteExecutionError::Protocol(
                                "published file has no verified result".into(),
                            )
                        })?;
                    digests.push(file.digest());
                }
                ActionOutputKind::Directory => {
                    let tree = result
                        .output_directories()
                        .iter()
                        .find(|tree| tree.path() == output.path())
                        .ok_or_else(|| {
                            RemoteExecutionError::Protocol(
                                "published directory has no verified result".into(),
                            )
                        })?;
                    digests.extend(tree.files().iter().map(|file| file.digest()));
                }
                _ => {
                    return Err(RemoteExecutionError::Protocol(
                        "unsupported published output kind".into(),
                    ));
                }
            }
        }
    }
    Ok(digests)
}

fn digest_json<'a>(digests: impl IntoIterator<Item = &'a ReapiDigest>) -> String {
    digests
        .into_iter()
        .map(|digest| format!("\"{}\"", json_escape(&digest.to_string())))
        .collect::<Vec<_>>()
        .join(",")
}

fn success_json(
    analyzed_target_count: usize,
    declared_action_count: usize,
    results: &[ActionChainStepResult],
    materialized: &[&ReapiDigest],
    runtime_mode: &str,
    invalidated_files: Option<usize>,
) -> String {
    let mut reapi_actions = 0;
    let mut direct_local_actions = 0;
    let mut ac_hits = 0;
    let mut ac_misses = 0;
    let mut platform_properties = BTreeMap::new();
    // Local runfiles metadata launches no subprocess; direct_local_actions keeps
    // its existing meaning and does not count manifest or virtual-tree completion.
    for result in results
        .iter()
        .filter_map(ActionChainStepResult::worker_receipt)
    {
        reapi_actions += result.evidence.reapi_actions;
        direct_local_actions += result.evidence.direct_local_actions;
        ac_hits += result.evidence.ac_hits;
        ac_misses += result.evidence.ac_misses;
        platform_properties.extend(result.platform_properties.iter());
    }
    let action_digests = digest_json(
        results
            .iter()
            .filter_map(ActionChainStepResult::worker_receipt)
            .map(|result| &result.action_digest),
    );
    let uploaded_digests = digest_json(
        results
            .iter()
            .filter_map(ActionChainStepResult::worker_receipt)
            .flat_map(|result| &result.evidence.uploaded_digests),
    );
    let materialized_outputs = digest_json(materialized.iter().copied());
    let platform_properties = platform_properties
        .iter()
        .map(|(key, value)| format!("\"{}\":\"{}\"", json_escape(key), json_escape(value)))
        .collect::<Vec<_>>()
        .join(",");
    let invalidated = invalidated_files.map_or_else(String::new, |count| {
        format!(",\"invalidated_files\":{count}")
    });
    format!(
        "{{\"success\":true,\"command\":\"build\",\"analyzed_target_count\":{analyzed_target_count},\"declared_action_count\":{declared_action_count},\"reapi_actions\":{reapi_actions},\"direct_local_actions\":{direct_local_actions},\"ac_hits\":{ac_hits},\"ac_misses\":{ac_misses},\"action_digests\":[{action_digests}],\"uploaded_digests\":[{uploaded_digests}],\"materialized_outputs\":[{materialized_outputs}],\"platform_properties\":{{{platform_properties}}},\"runtime_mode\":\"{}\"{invalidated},\"completed_boundary\":\"reapi_native_execution\"}}\n",
        json_escape(runtime_mode),
    )
}

#[cfg(test)]
mod tests;
