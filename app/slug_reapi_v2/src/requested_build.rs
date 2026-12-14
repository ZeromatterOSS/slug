//! Pure command evidence from native accepted execution and publication metadata.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write;
use std::io::Write as _;

use slug_build_api_v2::ActionOutput;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::AnalysisConfiguredTargetKey;
use slug_core_v2::error::json_escape;
use slug_core_v2::runtime::MAX_BOOTSTRAP_ACTIONS;
use slug_core_v2::runtime::PreparedActionPlan;
use slug_core_v2::runtime::RequestedActionResult;
use slug_reapi_cache_v2::digest::ReapiDigestWriter;

use crate::ActionChainRemoteResult;
use crate::ActionChainStepResult;
use crate::ActionResult;
use crate::GeneratedDirectory;
use crate::ReapiDigest;
use crate::RemoteExecutionError;
use crate::action_chain::bootstrap_output_commitment;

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
const MAX_PUBLICATION_PATH_BYTES: usize = 512 * 1024;
// Bound one streamed layout preimage across all selected publications. The
// protected physical walk covers 16 MiB of paths and 65,536 entry frames.
const DIRECTORY_PATH_DOMAIN: &[u8] = b"slug.bootstrap-publication-paths\0\x01";
const MAX_PUBLICATION_LAYOUT_BYTES: u64 = (16 << 20)
    + 65_536 * size_of::<u64>() as u64
    + MAX_BOOTSTRAP_ACTIONS as u64 * (DIRECTORY_PATH_DOMAIN.len() + 2 * size_of::<u64>()) as u64;

struct BootstrapPublication<'a> {
    producer: usize,
    output: &'a ActionOutput,
    kind: &'static str,
    physical_kind: &'static str,
    materialized_start: usize,
    materialized_count: usize,
    directory_paths: Option<ReapiDigest>,
}

struct BootstrapBuildReceipt<'a> {
    // The success line's action_digests array is in the same checked plan order.
    cache_hits: Vec<bool>,
    producer_fingerprints: Vec<[u8; 32]>,
    producer_outputs: Result<Vec<ReapiDigest>, &'static str>,
    producer: usize,
    output_path: &'a str,
    digest: &'a ReapiDigest,
    publications: Vec<BootstrapPublication<'a>>,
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
            json.push_str(r#"],"producer_sha256":["#);
            for (index, fingerprint) in receipt.producer_fingerprints.iter().enumerate() {
                if index != 0 {
                    json.push(',');
                }
                json.push('"');
                for byte in fingerprint {
                    write!(json, "{byte:02x}").unwrap();
                }
                json.push('"');
            }
            json.push(']');
            match receipt.producer_outputs {
                Ok(outputs) => {
                    json.push_str(r#","producer_output_sha256":["#);
                    for (index, commitment) in outputs.iter().enumerate() {
                        if index != 0 {
                            json.push(',');
                        }
                        write!(json, "\"{}\"", commitment.hash()).unwrap();
                    }
                    json.push(']');
                }
                Err(reason) => {
                    write!(
                        json,
                        r#","producer_output_incomplete":"{}""#,
                        json_escape(reason)
                    )
                    .unwrap();
                }
            }
            write!(
                json,
                r#","published_output":{{"producer":{},"owner":"{SLUG_OWNER}","path":"{}","kind":"file","wire_executable":true,"digest":"{}"}}"#,
                receipt.producer,
                json_escape(receipt.output_path),
                receipt.digest,
            )
            .unwrap();
            json.push_str(r#","published_outputs":["#);
            for (index, row) in receipt.publications.iter().enumerate() {
                if index != 0 {
                    json.push(',');
                }
                write!(
                    json,
                    r#"{{"producer":{},"path":"{}","kind":"{}","physical_kind":"{}","materialized_start":{},"materialized_count":{}"#,
                    row.producer,
                    json_escape(row.output.path()),
                    row.kind,
                    row.physical_kind,
                    row.materialized_start,
                    row.materialized_count,
                )
                .unwrap();
                if let Some(layout) = &row.directory_paths {
                    write!(json, r#","directory_paths_sha256":"{}""#, layout.hash()).unwrap();
                }
                json.push('}');
            }
            json.push(']');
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
    let producer_fingerprints = plan
        .actions()
        .iter()
        .map(|step| step.bootstrap_producer_sha256())
        .collect::<Result<Vec<_>, _>>()?;
    if producer_fingerprints.iter().collect::<BTreeSet<_>>().len() != producer_fingerprints.len() {
        return Err("bootstrap producer fingerprints are not unique");
    }

    let producer_outputs = plan
        .actions()
        .iter()
        .zip(results)
        .zip(&producer_fingerprints)
        .map(|((step, result), producer)| {
            bootstrap_output_commitment(step.action().outputs(), result, producer)
        })
        .collect::<Result<Vec<_>, _>>();
    let publications = bootstrap_publications(
        accepted
            .published_outputs()
            .iter()
            .map(|group| (group.action_index(), group.outputs().outputs())),
        results,
        |index, output| {
            plan.actions()
                .get(index)
                .is_some_and(|step| step.action().outputs().contains(output))
        },
    )?;
    let (producer, owner, output) = selected_slug_output(
        plan.selection().artifacts(),
        plan.artifact_producers(),
        &publications,
    )?;
    let action = plan.actions()[producer].action();
    if action.context().owner().artifact_owner() != *owner || action.mnemonic() != "Rustc" {
        return Err("selected output differs from the Slug Rustc declaration");
    }
    let outcome = results[producer]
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
        producer_fingerprints,
        producer_outputs,
        producer,
        output_path: output.path(),
        digest: file.digest(),
        publications,
    })
}

fn selected_slug_output<'a>(
    artifacts: &'a [AnalysisArtifact],
    producers: &[Option<usize>],
    publications: &[BootstrapPublication<'_>],
) -> Result<(usize, &'a AnalysisConfiguredTargetKey, &'a ActionOutput), &'static str> {
    if artifacts.len() != producers.len() {
        return Err("selected artifacts differ from their producer table");
    }
    let by_path: BTreeMap<_, _> = publications
        .iter()
        .map(|row| (row.output.path(), row))
        .collect();
    if by_path.len() != publications.len() {
        return Err("duplicate bootstrap publication path");
    }
    let mut executable = None;
    for (artifact, &producer) in artifacts.iter().zip(producers) {
        let AnalysisArtifact::Derived { owner, output } = artifact else {
            if producer.is_some() {
                return Err("nonderived selected artifact has a producer");
            }
            continue;
        };
        let producer = producer.ok_or("selected derived artifact has no producer")?;
        let row = by_path
            .get(output.path())
            .filter(|row| row.producer == producer && row.output == output)
            .ok_or("selected derived artifact differs from publication")?;
        let label = owner.label();
        if label.package().repo().is_root()
            && label.package().package().as_str() == "app/slug_cli_v2"
            && label.target().as_str() == "slug"
            && output.kind() == ActionOutputKind::File
            && output.root_relative_path() == SLUG_OUTPUT
        {
            if row.physical_kind != "file" {
                return Err("selected Slug executable is not a published regular file");
            }
            if executable.replace((producer, owner, output)).is_some() {
                return Err("multiple selected Slug executables");
            }
        }
    }
    executable.ok_or("missing exact selected Slug executable")
}

fn bootstrap_publications<'a>(
    groups: impl IntoIterator<Item = (usize, &'a [ActionOutput])>,
    results: &[ActionChainStepResult],
    declared: impl Fn(usize, &ActionOutput) -> bool,
) -> Result<Vec<BootstrapPublication<'a>>, &'static str> {
    let mut publications = Vec::new();
    let mut path_bytes = 0usize;
    let mut materialized_start = 0usize;
    let mut layout_bytes = MAX_PUBLICATION_LAYOUT_BYTES;
    for (producer, outputs) in groups {
        let result = results
            .get(producer)
            .ok_or("published producer has no result")?;
        if outputs.is_empty() {
            return Err("empty bootstrap publication group");
        }
        for output in outputs {
            let len = output.path().len();
            if publications.len() >= MAX_BOOTSTRAP_ACTIONS
                || len > 4096
                || len > MAX_PUBLICATION_PATH_BYTES - path_bytes
            {
                return Err("bootstrap publication inventory exceeds its bound");
            }
            path_bytes += len;
            if !declared(producer, output) {
                return Err("bootstrap publication differs from declared producer");
            }
            let (kind, physical_kind) = match output.kind() {
                ActionOutputKind::File => match result {
                    ActionChainStepResult::ArtifactSymlink(_)
                    | ActionChainStepResult::SymlinkTree(_)
                    | ActionChainStepResult::NativeSymlinkTree { .. } => ("file", "symlink"),
                    _ => ("file", "file"),
                },
                ActionOutputKind::Directory => ("directory", "directory"),
                ActionOutputKind::RunfilesTree => ("runfiles_tree", "directory"),
                ActionOutputKind::Symlink => return Err("unsupported bootstrap declaration kind"),
            };
            let (materialized_count, directory_paths) =
                if output.kind() == ActionOutputKind::Directory {
                    let directory = result.remote()
                        .and_then(|remote| verified_directory(&remote.result, output))
                        .ok_or("bootstrap publication lacks a verified directory")?;
                    let layout = bootstrap_directory_paths(directory, layout_bytes)?;
                    layout_bytes -= layout.size_bytes();
                    (directory.files().len(), Some(layout))
                } else {
                    let count = materialized_digests(results, [(producer, std::slice::from_ref(output))])
                        .map_err(|_| "bootstrap publication lacks verified output evidence")?
                        .len();
                    (count, None)
                };
            publications.push(BootstrapPublication {
                producer,
                output,
                kind,
                physical_kind,
                materialized_start,
                materialized_count,
                directory_paths,
            });
            materialized_start = materialized_start
                .checked_add(materialized_count)
                .ok_or("bootstrap publication digest count overflow")?;
        }
    }
    Ok(publications)
}

fn verified_directory<'a>(
    result: &'a ActionResult,
    output: &ActionOutput,
) -> Option<&'a GeneratedDirectory> {
    result.output_directories().iter().find(|tree| tree.path() == output.path())
}

fn bootstrap_directory_paths(
    tree: &GeneratedDirectory,
    limit: u64,
) -> Result<ReapiDigest, &'static str> {
    fn write_paths<'a>(
        frame: &mut ReapiDigestWriter,
        paths: impl ExactSizeIterator<Item = &'a str>,
    ) -> std::io::Result<()> {
        frame.write_all(&(paths.len() as u64).to_be_bytes())?;
        for path in paths {
            frame.write_all(&(path.len() as u64).to_be_bytes())?;
            frame.write_all(path.as_bytes())?;
        }
        Ok(())
    }

    // Exact relative directories, then regular-file paths. The verified
    // file digests are in the same leaf order in the outer Build receipt.
    let mut frame = ReapiDigestWriter::new(limit);
    frame.write_all(DIRECTORY_PATH_DOMAIN)
        .and_then(|()| write_paths(&mut frame, tree.directories().iter().map(String::as_str)))
        .and_then(|()| write_paths(&mut frame, tree.files().iter().map(|file| file.path())))
        .map_err(|_| "bootstrap directory layout exceeds its bound")?;
    Ok(frame.finish())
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
                    let tree = verified_directory(result, output)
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
