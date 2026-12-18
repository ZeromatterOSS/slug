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

#[test]
#[ignore = "requires the reviewed installed Bootstrap workspace and retained inputs"]
fn installed_bootstrap_cache_build_script_mapped_operand() {
    let manifest = fixture::manifest();
    assert!(fixture::is_installed_bootstrap(&manifest));
    check_bootstrap_aquery(&manifest, |inspect_terminal| {
        fixture::prepared_bootstrap_aquery_with_terminal_receipt(&manifest, inspect_terminal)
    });
}

pub(super) fn check_bootstrap_aquery(
    manifest: &Value,
    prepare: impl FnOnce(bool) -> crate::runtime::AcceptedCommand<crate::runtime::PreparedAqueryText<'static>>,
) {
    use crate::runtime::aquery_receipt::CargoCallbackProbe;
    use crate::runtime::aquery_receipt::check_cargo_callback_for_test;

    let require_terminal = manifest
        .get("require_aquery_terminal_proof")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("require_aquery_terminal_proof must be a boolean")
        });
    let inspect_rustc_range = manifest
        .get("inspect_rustc_args_slots")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("inspect_rustc_args_slots must be a boolean")
        });
    let require_cache_extern = manifest
        .get("require_cache_rustc_extern")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("require_cache_rustc_extern must be a boolean")
        });
    let inspect_cache_extern = require_cache_extern
        || manifest
            .get("inspect_cache_rustc_extern")
            .is_some_and(|value| {
                value
                    .as_bool()
                    .expect("inspect_cache_rustc_extern must be a boolean")
            });
    let require_cache_rustc_mapper_pair = manifest
        .get("require_cache_rustc_mapper_pair")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("require_cache_rustc_mapper_pair must be a boolean")
        });
    let inspect_cache_rustc_mapper_pair = require_cache_rustc_mapper_pair
        || manifest
            .get("inspect_cache_rustc_mapper_pair")
            .is_some_and(|value| {
                value
                    .as_bool()
                    .expect("inspect_cache_rustc_mapper_pair must be a boolean")
            });
    assert!(
        usize::from(inspect_rustc_range)
            + usize::from(inspect_cache_extern)
            + usize::from(inspect_cache_rustc_mapper_pair)
            <= 1,
        "one selected Rustc observation per Aquery render",
    );
    let inspect_rustc =
        inspect_rustc_range || inspect_cache_extern || inspect_cache_rustc_mapper_pair;
    let require_dirname_binding = manifest
        .get("require_rustc_dirname_binding")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("require_rustc_dirname_binding must be a boolean")
        });
    let expanded_terminal = manifest.get("inspect_expanded_terminal_work")
        .is_some_and(|value| value.as_bool().expect("inspect_expanded_terminal_work must be a boolean"));
    assert!(!expanded_terminal || (require_terminal && require_dirname_binding),
        "expanded terminal comparison requires the ordinary Cargo, prerequisites and dirname proof");
    let inspect_terminal = manifest
        .get("inspect_aquery_terminal")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("inspect_aquery_terminal must be a boolean")
        })
        || require_terminal
        || inspect_rustc
        || require_dirname_binding;
    let accepted = prepare(inspect_terminal);
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let selected = super::pinned_cargo_action(evaluation);
    let cargo_ordinal = selected.as_ref().ok().map(|(ordinal, _)| *ordinal);
    let evidence = selected.and_then(|(ordinal, action)| {
        let (metrics, callback) = check_cargo_callback_for_test(evaluation, action, ordinal)?;
        let (join, operand_supplement) = super::cargo_provider_reports(ordinal, metrics);
        Ok((ordinal, join, operand_supplement, callback))
    });
    let (matched, expected_callback, mut report) = match evidence {
        Ok((ordinal, join, operand_supplement, (callback, balance))) => {
            let expected = callback
                .as_ref()
                .ok()
                .map(|digest| (ordinal, digest.witness));
            let callback = match callback {
                Ok(digest) => {
                    json!({"matched": true, "sha256": hex::encode(digest.section), "balance": balance})
                }
                Err(refusal) => json!({"matched": false, "refusal": refusal, "balance": balance}),
            };
            (
                expected.is_some(),
                expected,
                json!({
                    "join": join,
                    "operand_supplement": operand_supplement,
                    "callback": callback,
                }),
            )
        }
        Err(refusal) => (
            false,
            None,
            json!({
                "join": {"matched": false, "refusal": refusal},
                "operand_supplement": null,
                "callback": {"matched": false, "refusal": "cargo_callback_operand_unavailable"},
            }),
        ),
    };
    let mut rustc_auxiliary = None;
    if inspect_terminal {
        let terminal = accepted.terminal();
        let mut probe = cargo_ordinal.map(CargoCallbackProbe::new);
        let mut rustc_range = Err("rustc_call_unbound");
        let bootstrap_request = if inspect_rustc_range || require_dirname_binding {
            super::rustc_crate_root::pinned_dirname_request(evaluation)
        } else {
            Err("rustc_call_unbound")
        };
        let expected_dirname = bootstrap_request.as_ref().ok().map(|request| request.ordinal);
        let rustc_probe = if inspect_rustc || expanded_terminal {
            let request = if inspect_cache_rustc_mapper_pair {
                super::rustc_crate_root::pinned_cache_mapper_pair_request(evaluation)
            } else if inspect_cache_extern {
                super::rustc_crate_root::pinned_cache_extern_request(evaluation)
            } else {
                bootstrap_request
            };
            match request {
                Ok(request) => Some((request, &mut rustc_range)),
                Err(reason) => {
                    rustc_range = Err(reason);
                    None
                }
            }
        } else {
            None
        };
        let baseline = if expanded_terminal {
            let repeated_request = rustc_probe.as_ref().map(|(request, _)| *request);
            let mut old_probe = CargoCallbackProbe::new(cargo_ordinal.expect("selected Cargo action"));
            old_probe.observe_terminal_work(false);
            let mut old_range = Err("rustc_call_unbound");
            let rendered = terminal.render_terminal_inner(Some(&mut old_probe),
                repeated_request.map(|request| (request, &mut old_range)), None);
            rendered.ok().and_then(|(stdout, stderr)| {
                use sha2::Digest as _;
                let stdout_sha: [u8;32] = sha2::Sha256::digest(stdout.as_bytes()).into();
                drop(stdout);
                let mut proof = terminal_receipt_status(evaluation, &stderr, expected_callback, expected_dirname).ok()?;
                append_cargo_normalized_observation(&mut proof, &stderr, &old_probe);
                Some((old_probe, stdout_sha, expanded_range_digest(&old_range)?, proof))
            })
        } else { None };
        if expanded_terminal {
            probe.as_mut().expect("selected Cargo action").observe_terminal_work(true);
        }
        let rendered = terminal.render_terminal_inner(probe.as_mut(), rustc_probe, None);
        let render_succeeded = rendered.is_ok();
        let mut expanded_stdout = None;
        report["aquery_terminal"] = match rendered {
            Ok((stdout, stderr)) => {
                if expanded_terminal {
                    use sha2::Digest as _;
                    expanded_stdout = Some(<[u8;32]>::from(sha2::Sha256::digest(stdout.as_bytes())));
                }
                drop(stdout);
                let mut terminal = terminal_receipt_status(evaluation, &stderr, expected_callback, expected_dirname)
                    .unwrap_or_else(|reason| json!({"status": "unavailable", "reason": reason}));
                if terminal["status"] == "observed" && let Some(probe) = probe.as_ref() {
                    append_cargo_normalized_observation(&mut terminal, &stderr, probe);
                }
                terminal
            }
            Err(_) => json!({"status": "unavailable", "reason": "terminal_render_refused"}),
        };
        if expanded_terminal {
            let compared = (|| {
                let (old_probe, old_stdout, old_range, before) = baseline?;
                let new_probe = probe.as_ref()?;
                let new_stdout = expanded_stdout?;
                let new_range = expanded_range_digest(&rustc_range)?;
                let after = &report["aquery_terminal"];
                let mut comparison = old_probe.compare_terminal_work(new_probe)?;
                let required_proofs = terminal_proof_matches(&before) && terminal_proof_matches(after)
                    && before["prerequisites"] == after["prerequisites"]
                    && before["rustc_dirname_binding"]["matched"] == true
                    && after["rustc_dirname_binding"]["matched"] == true
                    && ["ordinal", "escrow", "spent"].into_iter().all(|key|
                        before["rustc_dirname_binding"][key] == after["rustc_dirname_binding"][key]);
                let required = [&before, after].map(|proof| json!({
                    "prerequisites": proof["prerequisites"]["build_membership"],
                    "dirname": [proof["rustc_dirname_binding"]["ordinal"].clone(),
                        proof["rustc_dirname_binding"]["escrow"].clone(), proof["rustc_dirname_binding"]["spent"].clone()],
                }));
                let normalized = [&before, after].map(|proof| proof["cargo_normalized_operand_admission"].clone());
                let normalized_positive = before.get("cargo_normalized_operand_refusal").is_none()
                    && after.get("cargo_normalized_operand_refusal").is_none()
                    && normalized[0].is_array()
                    && normalized[1][4][1].as_u64().is_some_and(|n| n != 0);
                let same_stdout = old_stdout == new_stdout;
                let range_equal = old_range == new_range;
                let preserved = required_proofs && normalized_positive && same_stdout && range_equal
                    && ["required_equal", "prior_members", "callback_equal", "mapper_preserved", "roots_equal",
                        "recipe_conservation", "cpp_conservation", "fixed_coverage"].into_iter().all(|key| comparison[key] == true);
                comparison["stdout_sha256"] = json!([old_stdout,new_stdout].map(hex::encode));
                comparison["range_sha256"] = json!([old_range,new_range].map(hex::encode));
                comparison["same_stdout"] = json!(same_stdout);
                comparison["range_equal"] = json!(range_equal);
                comparison["prior_required_proofs"] = json!(required_proofs);
                comparison["proofs"] = json!(required);
                comparison["normalized"] = json!(normalized);
                comparison["normalized_positive"] = json!(normalized_positive);
                comparison["preserved"] = json!(preserved);
                comparison["qualified"] = json!(preserved && comparison["positive"] == true);
                Some(comparison)
            })();
            let comparison = compared.unwrap_or_else(|| json!({"version": 1, "scope": "clean_post_required_aquery", "qualified": false, "reason": "capture"}));
            if comparison.to_string().len() <= 3072 {
                println!("SLUG_AQUERY_EXPANDED_TERMINAL_WORK {comparison}");
            } else {
                println!("SLUG_AQUERY_EXPANDED_TERMINAL_WORK_REFUSAL report_bound");
            }
        }
        if inspect_rustc {
            let field = if inspect_cache_rustc_mapper_pair {
                "cache_rustc_mapper_pair"
            } else if inspect_cache_extern {
                "cache_rustc_extern"
            } else {
                "rustc_dirname_range"
            };
            report[field] = if render_succeeded {
                rustc_range
                    .map(|mut observation| {
                        rustc_auxiliary = observation.report.as_object_mut()
                            .and_then(|row| row.remove("auxiliary"));
                        observation.report
                    })
                    .unwrap_or_else(|reason| json!({"status": "refused", "reason": reason}))
            } else {
                json!({"status": "refused", "reason": "terminal_render_refused"})
            };
        }
        if let Some(probe) = probe {
            report["aquery_terminal"]["cargo_callback_probe"] = json!({
                "pass_entered": probe.pass_entered,
                "before": probe.before,
                "after": probe.after,
                "phase": probe.phase,
                "outcome": probe.outcome,
            });
        }
    }
    println!("\nSLUG_CARGO_MAPPED_OPERAND {report}");
    if let Some(auxiliary) = rustc_auxiliary {
        let encoded = auxiliary.to_string();
        if encoded.len() <= 1536 {
            println!("SLUG_CACHE_RUSTC_AUX {encoded}");
        } else {
            println!(r#"SLUG_CACHE_RUSTC_AUX {{"status":"refused","reason":"auxiliary_byte_limit"}}"#);
        }
    }
    assert!(matched, "pinned installed Cargo callback proof refused");
    if inspect_rustc_range {
        assert_eq!(
            report["rustc_dirname_range"]["status"], "observed",
            "pinned Rustc dirname range proof refused",
        );
    }
    if require_cache_extern {
        let observed = &report["cache_rustc_extern"];
        assert_eq!(observed["status"], "observed");
        assert_eq!(observed["retained_cache_mapper"]["input_role"], "spawn_input");
        assert!(matches!(
            observed["contributor_projection"]["branch"].as_str(),
            Some("metadata" | "objects"),
        ));
    }
    if require_cache_rustc_mapper_pair {
        let pair = &report["cache_rustc_mapper_pair"];
        assert_eq!(
            pair["status"], "observed",
            "pinned cache Rustc mapper pair refused"
        );
        let extern_call = &pair["extern"];
        let dirname_call = &pair["dirname"];
        for field in [
            "parameter_path",
            "parameter_digest",
            "argv_sha256",
            "declarations_sha256",
        ] {
            assert!(
                extern_call[field]
                    .as_str()
                    .is_some_and(|text| !text.is_empty())
            );
            assert_eq!(
                extern_call[field], dirname_call[field],
                "Rustc pair disagrees at {field}"
            );
        }
        for call in [extern_call, dirname_call] {
            assert_eq!(call["action"].as_u64(), Some(274));
            assert_eq!(call["output"].as_u64(), Some(0));
            assert_eq!(call["retained_cache_mapper"]["input_role"], "spawn_input");
        }
        assert_eq!(extern_call["coordinate"], json!([2, 19]));
        assert_eq!(dirname_call["coordinate"], json!([2, 20]));
        assert_eq!(extern_call["argv_range"], json!([95, 102]));
        assert_eq!(dirname_call["argv_range"], json!([102, 208]));
        assert_eq!(extern_call["parameter_lines"], json!([20, 27]));
        assert_eq!(dirname_call["parameter_lines"], json!([27, 133]));
        assert_eq!(extern_call["contributor_projection"]["branch"], "metadata");
        let dirname = &dirname_call["contributor_projection"];
        assert_eq!(dirname["contributors"].as_u64(), Some(106));
        assert_eq!(dirname["directories"].as_u64(), Some(106));
        assert_eq!(
            extern_call["retained_cache_mapper"]["input_role_counts"],
            json!([7, 0, 0]),
            "pinned cache Rustc metadata mapper must prove its seven object fallbacks",
        );
    }
    if require_dirname_binding {
        assert_eq!(
            report["aquery_terminal"]["rustc_dirname_binding"]["matched"].as_bool(),
            Some(true),
            "selected Rustc authored dirname binding was not committed",
        );
    }
    if require_terminal {
        assert!(
            terminal_proof_matches(&report["aquery_terminal"]),
            "terminal Cargo callback or Build/Aquery prerequisites were not proved",
        );
    }
}

fn expanded_range_digest(range: &Result<crate::runtime::aquery_receipt::RustcCallRangeObservation, &'static str>) -> Option<[u8;32]> {
    use sha2::Digest as _;
    let range = range.as_ref().ok()?;
    let report = &range.report;
    let observed = |row: &Value| row["status"] == "observed" && row["contributor_projection"]["status"] == "observed";
    if report["status"] != "observed" || if report.get("extern").is_some() {
        !observed(&report["extern"]) || !observed(&report["dirname"])
    } else { !observed(report) } { return None; }
    let encoded = report.to_string();
    if encoded.len() > 8192 { return None; }
    Some(sha2::Sha256::digest(encoded.as_bytes()).into())
}

fn terminal_proof_matches(terminal: &Value) -> bool {
    terminal["cargo_callback"]["matched"] == true
        && terminal["prerequisites"]["build_membership"]["matched"] == true
}

fn terminal_cargo_status(
    callback: Option<Value>,
    expected: Option<(u32, [u8; 32])>,
    authored_hash: Option<&str>,
) -> Result<Value, &'static str> {
    let Some(row) = callback else {
        return Ok(json!({"matched": false, "reason": "missing_callback_commit"}));
    };
    let Some([ordinal, witness, authored]) = row.as_array().map(Vec::as_slice) else {
        return Err("terminal_diagnostics_cargo_callback");
    };
    let Some(ordinal) = ordinal
        .as_u64()
        .filter(|&ordinal| ordinal < super::inventory::MAX_ACTIONS as u64)
    else {
        return Err("terminal_diagnostics_cargo_callback");
    };
    let (Some(witness), Some(authored)) = (witness.as_str(), authored.as_str()) else {
        return Err("terminal_diagnostics_cargo_callback");
    };
    if [witness, authored].iter().any(|digest| {
        digest.len() != 64
            || !digest
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    }) {
        return Err("terminal_diagnostics_cargo_callback");
    }
    if authored_hash != Some(authored) {
        return Err("terminal_diagnostics_cargo_anchor");
    }
    let matched = expected.is_some_and(|(expected_ordinal, expected_witness)| {
        u64::from(expected_ordinal) == ordinal && hex::encode(expected_witness) == witness
    });
    Ok(json!({
        "matched": matched, "ordinal": ordinal,
        "witness_sha256": witness, "authored_sha256": authored,
    }))
}

#[test]
fn terminal_cargo_requires_selected_witness_and_build_membership() {
    let witness = [7; 32];
    let authored = "ab".repeat(32);
    let expected = Some((519, witness));
    let commit = || json!([519, hex::encode(witness), authored]);
    let callback = terminal_cargo_status(Some(commit()), expected, Some(&authored)).unwrap();
    let mut terminal = json!({"cargo_callback": callback});
    assert!(!terminal_proof_matches(&terminal));
    terminal["prerequisites"]["build_membership"] = json!({"matched": true});
    assert!(terminal_proof_matches(&terminal));
    for evidence in [
        terminal_cargo_status(None, expected, Some(&authored)),
        terminal_cargo_status(Some(commit()), None, Some(&authored)),
        terminal_cargo_status(Some(commit()), Some((520, witness)), Some(&authored)),
        terminal_cargo_status(Some(commit()), Some((519, [8; 32])), Some(&authored)),
    ] {
        terminal["cargo_callback"] = evidence.unwrap();
        assert!(!terminal_proof_matches(&terminal));
    }
    assert_eq!(
        terminal_cargo_status(Some(commit()), expected, None),
        Err("terminal_diagnostics_cargo_anchor"),
    );
}

const RUSTC_DIRNAME_BINDING_PREFIX: &str = r#"{"slug_aquery_rustc_dirname_binding":"#;

fn terminal_rustc_dirname_binding(
    line: Option<&str>,
    expected: Option<usize>,
    authored_hash: Option<&str>,
) -> Result<Value, &'static str> {
    const SHAPE: &str = "terminal_diagnostics_rustc_dirname_binding";
    let Some(line) = line else {
        return Ok(Value::Null);
    };
    if line.len() > 384 {
        return Err(SHAPE);
    }
    let envelope: Value = serde_json::from_str(line).map_err(|_| SHAPE)?;
    let row = &envelope["slug_aquery_rustc_dirname_binding"];
    if row["version"].as_u64() != Some(1) {
        return Err(SHAPE);
    }
    let ordinal = row["action"]
        .as_u64()
        .filter(|&n| n < super::inventory::MAX_ACTIONS as u64)
        .ok_or(SHAPE)?;
    let committed = row["committed"].as_bool().ok_or(SHAPE)?;
    let [escrow_visits, escrow_bytes] = dirname_binding_balance(&row["escrow"]).ok_or(SHAPE)?;
    let [visits, bytes] = dirname_binding_balance(&row["spent"]).ok_or(SHAPE)?;
    let saved_framing = escrow_bytes.checked_sub(escrow_visits).ok_or(SHAPE)?;
    let mapped_calls = saved_framing / 5;
    if saved_framing % 5 != 0
        || !(2 * mapped_calls..=3 * mapped_calls).contains(&escrow_visits)
        || visits > escrow_visits
        || bytes > escrow_bytes
        || (committed && (visits == 0 || bytes == 0))
    {
        return Err(SHAPE);
    }
    let hash = row["authored_sha256"]
        .as_str()
        .filter(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
        .ok_or(SHAPE)?;
    if Some(hash) != authored_hash {
        return Err("terminal_diagnostics_rustc_dirname_anchor");
    }
    // Core writes exactly this canonical line. Reject duplicate, reordered,
    // alternate or unknown members before the protected pass consumes it.
    if line
        != format!(
            concat!(
                r#"{{"slug_aquery_rustc_dirname_binding":{{"version":1,"action":{},"committed":{}"#,
                r#","escrow":[{},{}],"spent":[{},{}],"authored_sha256":"{}"}}}}"#,
            ),
            ordinal, committed, escrow_visits, escrow_bytes, visits, bytes, hash,
        )
    {
        return Err(SHAPE);
    }
    Ok(json!({
        "matched": committed && expected.is_some_and(|expected| expected as u64 == ordinal),
        "ordinal": ordinal, "committed": committed, "authored_sha256": hash,
        "escrow": [escrow_visits, escrow_bytes], "spent": [visits, bytes],
    }))
}

fn dirname_binding_balance(row: &Value) -> Option<[u64; 2]> {
    let [visits, bytes] = row.as_array()?.as_slice() else {
        return None;
    };
    Some([
        visits.as_u64().filter(|&n| n <= crate::runtime::aquery_receipt::TERMINAL_VISITS as u64)?,
        bytes.as_u64().filter(|&n| n <= 64 << 20)?,
    ])
}

#[test]
fn terminal_rustc_dirname_binding_requires_exact_anchor_and_commit() {
    let hash = "ab".repeat(32);
    let line = format!(
        r#"{{"slug_aquery_rustc_dirname_binding":{{"version":1,"action":1,"committed":true,"escrow":[20,70],"spent":[10,30],"authored_sha256":"{hash}"}}}}"#,
    );
    let parse = |line: Option<&str>, ordinal, anchor: Option<&str>| {
        terminal_rustc_dirname_binding(line, ordinal, anchor)
    };
    assert_eq!(
        parse(Some(&line), Some(1), Some(&hash)).unwrap()["matched"],
        true
    );
    assert_eq!(
        parse(Some(&line), Some(2), Some(&hash)).unwrap()["matched"],
        false
    );
    assert_eq!(parse(None, Some(1), Some(&hash)).unwrap(), Value::Null);
    assert_eq!(
        parse(Some(&line), Some(1), None),
        Err("terminal_diagnostics_rustc_dirname_anchor"),
    );
    assert_eq!(
        parse(Some(&line), Some(1), Some(&"cd".repeat(32))),
        Err("terminal_diagnostics_rustc_dirname_anchor"),
    );
    let refused = line.replace("committed\":true", "committed\":false");
    assert_eq!(
        parse(Some(&refused), Some(1), Some(&hash)).unwrap()["matched"],
        false
    );
    for bad in [
        line.replace("\"action\":1", "\"action\":true"),
        line.replace("\"action\":1", "\"action\":1,\"action\":1"),
        line.replace("[10,30]", "[21,30]"),
        line.replace("[20,70]", "[20,69]"),
        line.replace("[10,30]", "[0,0]"),
        format!("{line}{}", " ".repeat(384)),
    ] {
        assert!(parse(Some(&bad), Some(1), Some(&hash)).is_err());
    }
}

fn terminal_receipt_status(
    evaluation: &super::BuildCommandEvaluation,
    stderr: &str,
    expected_callback: Option<(u32, [u8; 32])>,
    expected_dirname: Option<usize>,
) -> Result<Value, &'static str> {
    if stderr.len() > 16 << 10 {
        return Err("terminal_diagnostics_bound");
    }
    const SECTION: &str = "slug_graph_receipt";
    const PREREQUISITES: &str = "slug_aquery_prerequisites";
    const CALLBACK: &str = "slug_test_cargo_callback";
    let mut declaration = None;
    let mut authored = None;
    let mut prerequisites = None;
    let mut callback = None;
    let mut dirname_binding = None;
    for line in stderr.lines().filter(|line| {
        line.starts_with(r#"{"slug_graph_receipt":"#)
            || line.starts_with(r#"{"slug_aquery_prerequisites":"#)
            || line.starts_with(r#"{"slug_test_cargo_callback":"#)
            || line.starts_with(RUSTC_DIRNAME_BINDING_PREFIX)
    }) {
        if line.starts_with(RUSTC_DIRNAME_BINDING_PREFIX) {
            if dirname_binding.replace(line).is_some() {
                return Err("terminal_diagnostics_duplicate");
            }
            continue;
        }
        let row: Value = serde_json::from_str(line).map_err(|_| "terminal_diagnostics_json")?;
        let object = row.as_object().filter(|row| row.len() == 1)
            .ok_or("terminal_diagnostics_envelope")?;
        let (key, value) = object.iter().next().expect("single envelope");
        let previous = match key.as_str() {
            SECTION => {
                if value["verb"] != "aquery"
                    || value["version"].as_u64()
                        != Some(u64::from(slug_query_v2::receipt::GRAPH_RECEIPT_VERSION))
                {
                    return Err("terminal_diagnostics_section");
                }
                match value["section"].as_str() {
                    Some("aquery_declarations") => declaration.replace(terminal_digest(&value["sha256"])?),
                    Some("aquery_authored_args") => authored.replace(terminal_digest(&value["sha256"])?),
                    Some("configurations" | "aquery_action_fields") => None,
                    _ => return Err("terminal_diagnostics_section"),
                }.map(|_| Value::Null)
            }
            PREREQUISITES if line.len() <= 256 => prerequisites.replace(value.clone()),
            CALLBACK if line.len() <= 256 => callback.replace(value.clone()),
            _ => return Err("terminal_diagnostics_envelope"),
        };
        if previous.is_some() {
            return Err("terminal_diagnostics_duplicate");
        }
    }
    let cargo_callback = terminal_cargo_status(callback, expected_callback, authored.as_deref())?;
    let (members, build_membership) = if let Some(row) = prerequisites {
        let sha256 = terminal_digest(&row["sha256"])?;
        if row["version"].as_u64() != Some(1)
            || declaration.as_deref() != Some(terminal_digest(&row["declarations_sha256"])?.as_str())
        {
            return Err("terminal_diagnostics_membership_anchor");
        }
        let count = row["count"].as_u64().filter(|count| (1..=4096).contains(count))
            .ok_or("terminal_diagnostics_membership")?;
        (
            Some(count),
            build_membership_status(evaluation, count, &sha256)
                .unwrap_or_else(|reason| json!({"matched": false, "reason": reason})),
        )
    } else {
        (None, json!({"matched": false, "reason": "missing_prerequisite_commit"}))
    };
    Ok(json!({
        "status": "observed",
        "cargo_callback": cargo_callback,
        "rustc_dirname_binding": terminal_rustc_dirname_binding(
            dirname_binding, expected_dirname, authored.as_deref(),
        )?,
        "prerequisites": {"members": members, "build_membership": build_membership},
    }))
}

// The existing terminal proof is complete before this optional observation.
// A malformed or omitted diagnostic can only refuse normalized qualification.
fn append_cargo_normalized_observation(
    terminal: &mut Value,
    stderr: &str,
    probe: &crate::runtime::aquery_receipt::CargoCallbackProbe,
) {
    if probe.normalized_admission.is_none() {
        return;
    }
    let observation = (|| {
        const REFUSAL: &str = "terminal_diagnostics_cargo_normalized_omissions";
        const KEY: &str = "slug_graph_omissions";
        if stderr.len() > 16 << 10 {
            return Err(REFUSAL);
        }
        let mut lines = stderr.lines().filter(|line| {
            line.starts_with(r#"{"slug_graph_omissions":"#)
        });
        let omissions = if let Some(line) = lines.next() {
            if line.len() > 2048 || lines.next().is_some() {
                return Err(REFUSAL);
            }
            let envelope: Value = serde_json::from_str(line).map_err(|_| REFUSAL)?;
            match envelope {
                Value::Object(mut row) if row.len() == 1 => Some(row.remove(KEY).ok_or(REFUSAL)?),
                _ => return Err(REFUSAL),
            }
        } else {
            None
        };
        terminal_cargo_normalized_status(omissions.as_ref(), probe)
    })();
    match observation {
        Ok(Some(normalized)) => {
            terminal["cargo_normalized_operand_admission"] = normalized;
            if probe.normalized_counts[0] != 0 {
                terminal["cargo_normalized_operand_proofs"] = json!(probe.normalized_counts);
            }
        }
        Ok(None) => {}
        Err(reason) => terminal["cargo_normalized_operand_refusal"] = json!(reason),
    }
}

fn terminal_cargo_normalized_status(
    omissions: Option<&Value>,
    probe: &crate::runtime::aquery_receipt::CargoCallbackProbe,
) -> Result<Option<Value>, &'static str> {
    use crate::runtime::aquery_receipt::valid_cargo_normalized_admission;
    const REFUSAL: &str = "terminal_diagnostics_cargo_normalized_operand_counts";
    let Some((eligible, settled, before, after)) = probe.normalized_admission else {
        return Ok(None);
    };
    let [legacy_attempted, legacy_operands] = probe.legacy_counts;
    let legacy_refused = legacy_attempted.checked_sub(legacy_operands).ok_or(REFUSAL)?;
    let counts = probe.normalized_counts;
    if !valid_cargo_normalized_admission(eligible, settled, before, after, counts, legacy_refused) {
        return Err(REFUSAL);
    }
    if legacy_attempted != 0 {
        let omissions = omissions.ok_or(REFUSAL)?;
        if omissions["version"].as_u64() != Some(u64::from(slug_query_v2::receipt::GRAPH_RECEIPT_VERSION))
            || omissions["verb"] != "aquery"
        {
            return Err(REFUSAL);
        }
        let census = &omissions["map_each_depset_only"]["cargo"];
        if census["operand_proofs"] != json!(probe.legacy_counts)
            || (counts[0] != 0 && census["normalized_operand_proofs"] != json!(counts))
            || (counts[0] == 0 && !census["normalized_operand_proofs"].is_null())
        {
            return Err(REFUSAL);
        }
    } else if eligible != 0 || counts != [0; 3] {
        return Err(REFUSAL);
    }
    Ok(Some(json!([eligible, settled, before, after, counts])))
}

#[test]
fn terminal_cargo_normalized_counts_require_same_paid_render() {
    use crate::runtime::aquery_receipt::CargoCallbackProbe;
    let mut probe = CargoCallbackProbe::new(519);
    assert_eq!(terminal_cargo_normalized_status(None, &probe), Ok(None));
    probe.legacy_counts = [3, 1];
    probe.normalized_counts = [2, 1, 1];
    probe.normalized_admission = Some((2, true, (30, 100), (10, 20)));
    let mut omissions = json!({
        "version": slug_query_v2::receipt::GRAPH_RECEIPT_VERSION,
        "verb": "aquery",
        "map_each_depset_only": {"cargo": {
            "operand_proofs": [3, 1], "normalized_operand_proofs": [2, 1, 1],
        }},
    });
    assert_eq!(terminal_cargo_normalized_status(Some(&omissions), &probe),
        Ok(Some(json!([2, true, [30, 100], [10, 20], [2, 1, 1]]))));
    assert!(terminal_cargo_normalized_status(None, &probe).is_err());
    let prior = json!({
        "status": "observed",
        "cargo_callback": {"matched": true, "ordinal": 519},
        "prerequisites": {"members": 2571, "build_membership": {"matched": true}},
        "rustc_dirname_binding": {"matched": true},
    });
    let line = json!({"slug_graph_omissions": omissions}).to_string();
    let mut report = prior.clone();
    append_cargo_normalized_observation(&mut report, &line, &probe);
    assert!(terminal_proof_matches(&report));
    assert_eq!(report["rustc_dirname_binding"], prior["rustc_dirname_binding"]);
    assert_eq!(report["cargo_normalized_operand_proofs"], json!([2, 1, 1]));
    assert_eq!(report["cargo_normalized_operand_admission"],
        json!([2, true, [30, 100], [10, 20], [2, 1, 1]]));
    let duplicate = format!("{line}\n{line}");
    let oversized = format!("{line}{}", " ".repeat(2048));
    for invalid in ["", r#"{"slug_graph_omissions":"#, &duplicate, &oversized] {
        let mut report = prior.clone();
        append_cargo_normalized_observation(&mut report, invalid, &probe);
        assert!(report["cargo_normalized_operand_refusal"].is_string());
        assert!(report["cargo_normalized_operand_admission"].is_null());
        assert!(report["cargo_normalized_operand_proofs"].is_null());
        report.as_object_mut().unwrap().remove("cargo_normalized_operand_refusal");
        assert_eq!(report, prior);
        assert!(terminal_proof_matches(&report));
    }
    omissions["map_each_depset_only"]["cargo"]["normalized_operand_proofs"] = json!([2, 2, 1]);
    assert!(terminal_cargo_normalized_status(Some(&omissions), &probe).is_err());
    let mut report = prior.clone();
    append_cargo_normalized_observation(
        &mut report, &json!({"slug_graph_omissions": omissions}).to_string(), &probe,
    );
    assert!(report["cargo_normalized_operand_refusal"].is_string());
    assert!(report["cargo_normalized_operand_admission"].is_null());
    assert!(report["cargo_normalized_operand_proofs"].is_null());
    report.as_object_mut().unwrap().remove("cargo_normalized_operand_refusal");
    assert_eq!(report, prior);
    probe.normalized_counts = [0; 3];
    probe.normalized_admission = Some((2, true, (0, 100), (0, 100)));
    omissions["map_each_depset_only"]["cargo"]
        .as_object_mut().unwrap().remove("normalized_operand_proofs");
    assert_eq!(terminal_cargo_normalized_status(Some(&omissions), &probe),
        Ok(Some(json!([2, true, [0, 100], [0, 100], [0, 0, 0]]))));
}

fn terminal_digest(value: &Value) -> Result<String, &'static str> {
    value.as_str().filter(|value| {
        value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    }).map(str::to_owned).ok_or("terminal_diagnostics_digest")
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
    let mut members = plan
        .actions()
        .iter()
        .map(|action| action.bootstrap_producer_sha256())
        .collect::<Result<Vec<_>, _>>()?;
    let (count, sha256) =
        crate::runtime::aquery_receipt::prerequisite_commitment_for_test(&mut members)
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
