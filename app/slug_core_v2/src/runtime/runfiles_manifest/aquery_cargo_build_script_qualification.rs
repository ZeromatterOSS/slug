use std::collections::BTreeSet;

use serde_json::Value;
use serde_json::json;

use super::bazel;
use super::cargo_build_script_fields as cargo_fields;
use super::edges;
use super::fixture;
use super::slug_edges;

#[path = "aquery_rustc_args_inventory.rs"]
mod rustc_args_inventory;

#[test]
#[ignore = "requires the pinned bounded Bazel 9.2 action graph with command-line fields"]
fn bazel_cache_build_script_declared_fields_match_grammar() {
    let (graph, fields) =
        bazel::collect_bazel_cargo_fields(&fixture::bazel_graph(&fixture::manifest()))
            .expect("invalid pinned Bazel graph");
    let fields = fields.expect("could not read the pinned Bazel cache-leaf fields");
    let receipt = fields
        .with_fields(None, |fields| {
            cargo_fields::compare_cargo_build_script_fields(
                cargo_fields::OWNER,
                fields,
                fields,
                |action| configured_owner(&graph, action),
            )
        })
        .expect("could not bind exact Bazel action artifacts");
    assert!(
        receipt.matched > 0 && receipt.differing == 0 && receipt.unsupported == 0,
        "{receipt:?}"
    );
}

#[test]
#[ignore = "requires the protected self-workspace and pinned Bazel action graph with command-line fields"]
fn installed_production_cache_build_script_fields() {
    const TARGET: &str = "//app/slug_cli_v2:slug";
    let manifest = fixture::manifest();
    let (bazel_graph, bazel_fields) =
        bazel::collect_bazel_cargo_fields(&fixture::bazel_graph(&manifest)).unwrap();
    let accepted = if fixture::is_installed_bootstrap(&manifest) {
        fixture::prepared_bootstrap_aquery(&manifest)
    } else {
        fixture::prepared_aquery_from_manifest(&manifest, TARGET)
    };
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let (slug_graph, slug_fields) = slug_edges::collect_slug_cargo_fields(evaluation).unwrap();
    let (edge_report, counterparts) =
        edges::compare_generated_edges_and_pair(&bazel_graph, &slug_graph).unwrap();
    let generated_equal = edge_report["edges_equal"].as_bool().unwrap();
    let compare = || -> Result<cargo_fields::FieldComparison, String> {
        if !generated_equal {
            return Err("whole-graph generated and status memberships differ".into());
        }
        let left = bazel_fields.as_ref().map_err(Clone::clone)?;
        let right = slug_fields.as_ref().map_err(Clone::clone)?;
        if counterparts.get(left.action) != Some(&right.action) {
            return Err("the captured cache-leaf actions do not share a pairing".into());
        }
        if selected_sources(&bazel_graph, left.action)
            != selected_sources(&slug_graph, right.action)
        {
            return Err("the paired cache-leaf declared source memberships differ".into());
        }
        Ok(left.with_fields(Some(&counterparts), |left| {
            right.with_fields(None, |right| {
                cargo_fields::compare_cargo_build_script_fields(
                    cargo_fields::OWNER,
                    left,
                    right,
                    |action| configured_owner(&slug_graph, action),
                )
            })
        })??)
    };
    let (argv_equal, matched, differing, unsupported, first_issue) = match compare() {
        Ok(fields) => (
            fields.ordered_argv_equal,
            fields.matched,
            fields.differing,
            fields.unsupported,
            fields.first_issue.map_or(Value::Null, |issue| {
                json!({
                    "section": issue.section,
                    "ordinal": issue.ordinal,
                    "reason": issue.reason,
                })
            }),
        ),
        Err(reason) => (
            false,
            0,
            0,
            1,
            json!({
                "section": "qualification",
                "reason": reason.chars().take(160).collect::<String>(),
            }),
        ),
    };
    let receipt = json!({
        "owner": cargo_fields::OWNER,
        "mnemonic": cargo_fields::FAMILY,
        "paired_actions": counterparts.len(),
        "whole_generated_edges_equal": generated_equal,
        "whole_source_edges_equal": edge_report["source_exec_paths"]["edges_equal"],
        "ordered_argv_equal": argv_equal,
        "declared_fields_equal": matched != 0 && differing == 0 && unsupported == 0,
        "matched_fields": matched,
        "different_fields": differing,
        "unsupported": unsupported,
        "first_issue": first_issue,
    });
    println!("\nSLUG_CARGO_BUILD_SCRIPT_FIELDS {receipt}");
}

#[test]
#[ignore = "requires the reviewed installed Bootstrap workspace and retained inputs"]
fn installed_bootstrap_cache_build_script_mapped_operand() {
    use crate::runtime::aquery_receipt::check_cargo_callback_for_test;

    let manifest = fixture::manifest();
    assert!(fixture::is_installed_bootstrap(&manifest));
    let inspect_terminal = manifest.get("inspect_aquery_terminal").is_some_and(|value| {
        value.as_bool().expect("inspect_aquery_terminal must be a boolean")
    });
    let inspect_rustc_slots = manifest
        .get("inspect_rustc_args_slots")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("inspect_rustc_args_slots must be a boolean")
        });
    let accepted = fixture::prepared_bootstrap_aquery_with_terminal_receipt(
        &manifest,
        inspect_terminal,
    );
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let evidence = super::pinned_cargo_action(evaluation).and_then(|(ordinal, action)| {
        let (metrics, callback) = check_cargo_callback_for_test(evaluation, action, ordinal)?;
        let (join, operand_supplement) = super::cargo_provider_reports(ordinal, metrics);
        Ok((join, operand_supplement, callback))
    });
    let (matched, mut report) = match evidence {
        Ok((join, operand_supplement, callback)) => {
            let matched = callback.is_ok();
            let callback = match callback {
                Ok(digest) => json!({"matched": true, "sha256": hex::encode(digest)}),
                Err(refusal) => json!({"matched": false, "refusal": refusal}),
            };
            (
                matched,
                json!({
                    "join": join,
                    "operand_supplement": operand_supplement,
                    "callback": callback,
                }),
            )
        }
        Err(refusal) => (
            false,
            json!({
                "join": {"matched": false, "refusal": refusal},
                "operand_supplement": null,
                "callback": {"matched": false, "refusal": "cargo_callback_operand_unavailable"},
            }),
        ),
    };
    if inspect_rustc_slots {
        report["rustc_args_slots"] = rustc_args_inventory::observe(evaluation)
            .unwrap_or_else(|reason| json!({"status": "refused", "reason": reason}));
    }
    if inspect_terminal {
        report["aquery_terminal"] = match accepted.terminal().render_terminal() {
            Ok((stdout, stderr)) => {
                drop(stdout);
                terminal_receipt_status(evaluation, &stderr)
                    .unwrap_or_else(|reason| json!({"status": "unavailable", "reason": reason}))
            }
            Err(_) => json!({"status": "unavailable", "reason": "terminal_render_refused"}),
        };
    }
    println!("\nSLUG_CARGO_MAPPED_OPERAND {report}");
    assert!(matched, "pinned installed Cargo callback proof refused");
}

fn terminal_receipt_status(
    evaluation: &super::BuildCommandEvaluation,
    stderr: &str,
) -> Result<Value, &'static str> {
    const RECEIPT: &str = "slug_graph_receipt";
    const OMISSIONS: &str = "slug_graph_omissions";
    const PREREQUISITES: &str = "slug_aquery_prerequisites";
    if stderr.len() > 16 << 10 {
        return Err("terminal_diagnostics_bound");
    }
    let mut usage = serde_json::Map::new();
    let mut omissions = Value::Null;
    let mut membership = None;
    let mut declaration_hash = None;
    for line in stderr.lines().filter(|line| {
        line.starts_with(r#"{"slug_graph_receipt":"#)
            || line.starts_with(r#"{"slug_graph_omissions":"#)
            || line.starts_with(r#"{"slug_aquery_prerequisites":"#)
    }) {
        let mut envelope: Value =
            serde_json::from_str(line).map_err(|_| "terminal_diagnostics_json")?;
        if let Some(section) = envelope.get(RECEIPT) {
            let name = section["section"].as_str().ok_or("terminal_diagnostics_section")?;
            if !matches!(
                name,
                "configurations" | "aquery_declarations" | "aquery_action_fields" | "aquery_authored_args"
            ) {
                return Err("terminal_diagnostics_section");
            }
            if name == "aquery_declarations" {
                declaration_hash = section["sha256"].as_str().map(str::to_owned);
            }
            let numbers = ["rows", "visits", "encoded_bytes"].map(|key| section[key].as_u64());
            let [Some(rows), Some(visits), Some(bytes)] = numbers else {
                return Err("terminal_diagnostics_usage");
            };
            let counts = json!({"rows": rows, "visits": visits, "encoded_bytes": bytes});
            if usage.insert(name.to_owned(), counts).is_some() {
                return Err("terminal_diagnostics_duplicate");
            }
        } else if let Some(row) = envelope.get_mut(OMISSIONS) {
            if !omissions.is_null() {
                return Err("terminal_diagnostics_duplicate");
            }
            omissions = row.take();
        } else if let Some(row) = envelope.get(PREREQUISITES) {
            if membership.is_some() {
                return Err("terminal_diagnostics_duplicate");
            }
            let membership_row = (
                row["count"].as_u64(),
                row["sha256"].as_str(),
                row["declarations_sha256"].as_str(),
            );
            let (Some(count), Some(sha256), Some(declarations)) = membership_row else {
                return Err("terminal_diagnostics_membership");
            };
            if row["version"].as_u64() != Some(1)
                || !(1..=4096).contains(&count)
                || sha256.len() != 64
                || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err("terminal_diagnostics_membership");
            }
            membership = Some((count, sha256.to_owned(), declarations.to_owned()));
        }
    }
    if !usage.contains_key("aquery_declarations") {
        return Err("terminal_diagnostics_missing");
    }
    let (members, build_membership) = match membership {
        Some((count, digest, declaration)) if declaration_hash.as_deref() == Some(declaration.as_str()) => (
            Some(count),
            build_membership_status(evaluation, count, &digest)
                .unwrap_or_else(|reason| json!({"matched": false, "reason": reason})),
        ),
        Some(_) => return Err("terminal_diagnostics_membership_anchor"),
        None => (None, Value::Null),
    };
    let cpp = omissions["samples"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|sample| {
            let reason = sample["reason"].as_str()?;
            if !reason.starts_with("cpp_") || reason.len() > 48 {
                return None;
            }
            let ordinal = sample["ordinal"].as_u64()?;
            Some(json!({"ordinal": ordinal, "reason": reason}))
        })
        .take(4)
        .collect::<Vec<_>>();
    Ok(json!({
        "status": "observed",
        "cpp": cpp,
        "prerequisites": {
            "phase": omissions["prerequisite_capture_phase"],
            "reason": omissions["prerequisite_capture_refusal"],
            "settlement": omissions["prerequisite_capture_settlement"],
            "members": members,
            "build_membership": build_membership,
        },
        "section_usage": usage,
    }))
}

fn build_membership_status(
    evaluation: &super::BuildCommandEvaluation,
    aquery_count: u64,
    aquery_sha256: &str,
) -> Result<Value, &'static str> {
    let plan = evaluation
        .requested_action_prerequisites()
        .map_err(|_| "build_requested_plan")?;
    if !(1..=4096).contains(&plan.actions().len()) {
        return Err("build_producer_bound");
    }
    let mut members = plan.actions().iter()
        .map(|action| action.bootstrap_producer_sha256())
        .collect::<Result<Vec<_>, _>>()?;
    let (count, sha256) = crate::runtime::aquery_receipt::prerequisite_commitment_for_test(&mut members)
        .map_err(|_| "build_prerequisite_commitment")?;
    let sha256 = hex::encode(sha256);
    Ok(json!({
        "matched": count as u64 == aquery_count && sha256 == aquery_sha256,
        "build_count": count,
        "build_sha256": sha256,
        "aquery_sha256": aquery_sha256,
    }))
}

fn configured_owner(graph: &edges::EdgeGraph, action: usize) -> Option<(usize, usize)> {
    let producer = graph.actions.get(action)?;
    Some((producer.owner_id, producer.config_id))
}

fn selected_sources(graph: &edges::EdgeGraph, action: usize) -> BTreeSet<&str> {
    graph.actions[action]
        .source_inputs
        .iter()
        .map(|&source| graph.source_paths[source as usize].as_str())
        .collect()
}
