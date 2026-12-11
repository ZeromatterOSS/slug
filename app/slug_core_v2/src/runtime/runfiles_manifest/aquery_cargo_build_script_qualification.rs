use std::collections::BTreeSet;

use serde_json::Value;
use serde_json::json;

use super::bazel;
use super::cargo_build_script_fields as cargo_fields;
use super::edges;
use super::fixture;
use super::slug_edges;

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
    let mut bazel_projection = None;
    let accepted = fixture::prepared_aquery(TARGET, |bytes| {
        bazel_projection = Some(bazel::collect_bazel_cargo_fields(bytes).unwrap());
    });
    let (bazel_graph, bazel_fields) = bazel_projection.unwrap();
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
