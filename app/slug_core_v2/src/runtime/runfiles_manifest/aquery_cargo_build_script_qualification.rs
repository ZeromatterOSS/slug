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
    let manifest = fixture::manifest();
    assert!(fixture::is_installed_bootstrap(&manifest));
    check_bootstrap_aquery(&manifest, |inspect_terminal| {
        fixture::prepared_bootstrap_aquery_with_terminal_receipt(&manifest, inspect_terminal)
    });
}

#[test]
#[ignore = "requires the reviewed installed Bootstrap workspace and retained inputs"]
fn installed_bootstrap_retained_cquery_then_aquery() {
    let manifest = fixture::manifest();
    assert!(fixture::is_installed_bootstrap(&manifest));
    let inputs = fixture::bootstrap_inputs(&manifest);
    // The first command and its accepted evaluation leave this helper before
    // opening the next command. Only the ordinary runtime cache survives.
    fixture::check_bootstrap_cquery(&inputs);
    check_bootstrap_aquery(&manifest, |inspect_terminal| {
        inputs.prepare_bootstrap_aquery(inspect_terminal)
    });
    println!("SLUG_INSTALLED_RETAINED_CQUERY_AQUERY 2");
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
    let inspect_terminal = manifest
        .get("inspect_aquery_terminal")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("inspect_aquery_terminal must be a boolean")
        })
        || require_terminal;
    let inspect_rustc_slots = manifest
        .get("inspect_rustc_args_slots")
        .is_some_and(|value| {
            value
                .as_bool()
                .expect("inspect_rustc_args_slots must be a boolean")
        });
    let require_dirname_binding = manifest.get("require_rustc_dirname_binding")
        .is_some_and(|value| value.as_bool().expect("require_rustc_dirname_binding must be a boolean"));
    let require_cache_rustc_roles = manifest.get("require_cache_rustc_roles")
        .is_some_and(|value| value.as_bool().expect("require_cache_rustc_roles must be a boolean"));
    let inspect_cache_rustc_roles = require_cache_rustc_roles || manifest.get("inspect_cache_rustc_roles")
        .is_some_and(|value| value.as_bool().expect("inspect_cache_rustc_roles must be a boolean"));
    let require_cache_rustc_extern = manifest.get("require_cache_rustc_extern")
        .is_some_and(|value| value.as_bool().expect("require_cache_rustc_extern must be a boolean"));
    let inspect_cache_rustc_extern = require_cache_rustc_extern || manifest.get("inspect_cache_rustc_extern")
        .is_some_and(|value| value.as_bool().expect("inspect_cache_rustc_extern must be a boolean"));
    let require_cache_rustc_mapper_pair = manifest.get("require_cache_rustc_mapper_pair")
        .is_some_and(|value| value.as_bool().expect("require_cache_rustc_mapper_pair must be a boolean"));
    let inspect_cache_rustc_mapper_pair = require_cache_rustc_mapper_pair
        || manifest.get("inspect_cache_rustc_mapper_pair")
            .is_some_and(|value| value.as_bool().expect("inspect_cache_rustc_mapper_pair must be a boolean"));
    let inspect_cache_rustc_owner = manifest.get("inspect_cache_rustc_owner")
        .is_some_and(|value| value.as_bool().expect("inspect_cache_rustc_owner must be a boolean"));
    assert!(usize::from(inspect_rustc_slots) + usize::from(inspect_cache_rustc_roles)
        + usize::from(inspect_cache_rustc_extern) + usize::from(inspect_cache_rustc_mapper_pair) <= 1,
        "one selected Rustc observation per ordinary Aquery render");
    let inspect_rustc_range = inspect_rustc_slots || inspect_cache_rustc_roles
        || inspect_cache_rustc_extern || inspect_cache_rustc_mapper_pair;
    let expanded_terminal = manifest.get("inspect_expanded_terminal_work")
        .is_some_and(|value| value.as_bool().expect("inspect_expanded_terminal_work must be a boolean"));
    assert!(!expanded_terminal || (require_terminal && require_dirname_binding),
        "expanded terminal comparison requires the ordinary Cargo, prerequisites and dirname proof");
    let inspect_terminal = inspect_terminal || inspect_rustc_range
        || require_dirname_binding || inspect_cache_rustc_owner;
    let accepted = prepare(inspect_terminal);
    let evaluation = accepted.terminal().evaluation.as_ref().as_ref().unwrap();
    let selected = super::pinned_cargo_action(evaluation);
    let cargo_ordinal = selected.as_ref().ok().map(|(ordinal, _)| *ordinal);
    #[cfg(feature = "native-probe-observer")]
    let cargo_action = selected.as_ref().ok().map(|(_, action)| *action);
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
    if inspect_rustc_slots {
        report["rustc_args_slots"] = match rustc_args_inventory::observe(evaluation) {
            Ok((inventory, _)) => inventory,
            Err(reason) => json!({"status": "refused", "reason": reason}),
        };
    }
    let rustc_request = if inspect_rustc_slots || require_dirname_binding {
        super::rustc_crate_root::pinned_dirname_request(evaluation)
    } else {
        Err("rustc_call_unbound")
    };
    let expected_dirname = rustc_request.as_ref().ok().map(|request| request.ordinal());
    let mut rustc_auxiliary = None;
    let rustc_request = if inspect_cache_rustc_mapper_pair {
        super::rustc_crate_root::pinned_cache_mapper_pair_request(evaluation)
    } else if inspect_cache_rustc_extern {
        super::rustc_crate_root::pinned_cache_extern_request(evaluation)
    } else if inspect_cache_rustc_roles {
        super::rustc_crate_root::pinned_cache_dirname_request(evaluation)
    } else {
        rustc_request
    };
    if inspect_terminal {
        let terminal = accepted.terminal();
        let mut probe = cargo_ordinal.map(CargoCallbackProbe::new);
        if expanded_terminal {
            probe.as_mut().expect("selected Cargo scope").observe_terminal_work(false);
        }
        let repeated_request = rustc_request.as_ref().ok().copied();
        let mut baseline_stdout = None;
        let mut baseline_range = None;
        let mut rustc_range = Err("rustc_call_unbound");
        let rustc_probe = if inspect_rustc_range {
            match rustc_request {
                Ok(request) => Some((request, &mut rustc_range)),
                Err(reason) => {
                    rustc_range = Err(reason);
                    None
                }
            }
        } else {
            None
        };
        let mut cache_owner = json!({"result": {"status": "unavailable"}});
        let cache_owner_probe = if inspect_cache_rustc_owner {
            Some((super::rustc_crate_root::pinned_cache_owner_scope(evaluation), &mut cache_owner))
        } else {
            None
        };
        let rendered = terminal.render_terminal_inner(probe.as_mut(), rustc_probe, cache_owner_probe, None);
        if inspect_cache_rustc_owner {
            report["cache_rustc_owner"] = cache_owner;
        }
        let render_succeeded = rendered.is_ok();
        report["aquery_terminal"] = match rendered {
            Ok((stdout, stderr)) => {
                if expanded_terminal {
                    use sha2::Digest as _;
                    let digest: [u8; 32] = sha2::Sha256::digest(stdout.as_bytes()).into();
                    baseline_stdout = Some(digest);
                }
                drop(stdout);
                terminal_receipt_status(
                    evaluation, &stderr, expected_callback, expected_dirname, probe.as_ref(),
                )
                .unwrap_or_else(|reason| json!({"status": "unavailable", "reason": reason}))
            }
            Err(_) => json!({"status": "unavailable", "reason": "terminal_render_refused"}),
        };
        if inspect_rustc_range {
            let field = if inspect_cache_rustc_mapper_pair {
                "cache_rustc_mapper_pair"
            } else if inspect_cache_rustc_extern {
                "cache_rustc_extern"
            } else if inspect_cache_rustc_roles {
                "cache_rustc_dirname_roles"
            } else {
                "rustc_dirname_range"
            };
            report[field] = if render_succeeded {
                rustc_range
                    .map(|mut observation| {
                        if expanded_terminal {
                            baseline_range = expanded_range_digest(&observation.report);
                        }
                        rustc_auxiliary = observation.report.as_object_mut()
                            .and_then(|row| row.remove("auxiliary"));
                        observation.report
                    })
                    .unwrap_or_else(|reason| json!({"status": "refused", "reason": reason}))
            } else {
                json!({"status": "refused", "reason": "terminal_render_refused"})
            };
        }
        if expanded_terminal {
            use sha2::Digest as _;
            let before = probe.as_ref().expect("baseline Cargo probe");
            let mut expanded = CargoCallbackProbe::new(cargo_ordinal.expect("selected Cargo action"));
            expanded.observe_terminal_work(true);
            let mut expanded_range = Err("rustc_call_unbound");
            let range = if inspect_rustc_range {
                repeated_request.map(|request| (request, &mut expanded_range))
            } else {
                None
            };
            let result = terminal.render_terminal_inner(Some(&mut expanded), range, None, None);
            let compared = result.ok().and_then(|(stdout, stderr)| {
                let stdout_sha: [u8; 32] = sha2::Sha256::digest(stdout.as_bytes()).into();
                drop(stdout);
                let diagnostic = terminal_receipt_status(
                    evaluation, &stderr, expected_callback, expected_dirname, Some(&expanded),
                ).ok()?;
                Some((before.compare_terminal_work(&expanded)?, diagnostic, [baseline_stdout?, stdout_sha]))
            });
            if let Some((mut comparison, expanded_report, stdout_sha)) = compared {
                let same_stdout = stdout_sha[0] == stdout_sha[1];
                let baseline = &report["aquery_terminal"];
                let required = terminal_proof_matches(baseline) && terminal_proof_matches(&expanded_report)
                    && baseline["prerequisites"]["build_membership"] == expanded_report["prerequisites"]["build_membership"]
                    && baseline["rustc_dirname_binding"]["matched"] == true
                    && expanded_report["rustc_dirname_binding"]["matched"] == true
                    && ["ordinal", "escrow", "spent"].into_iter().all(|key|
                        baseline["rustc_dirname_binding"][key] == expanded_report["rustc_dirname_binding"][key]);
                let prior_members = comparison["members"].as_array().unwrap().iter().all(|row| row[2] == 0);
                let candidate_range = expanded_range.as_ref().ok().and_then(|row| expanded_range_digest(&row.report));
                let range_equal = if inspect_rustc_range {
                    baseline_range.is_some() && baseline_range == candidate_range
                } else {
                    baseline_range.is_none() && candidate_range.is_none()
                };
                comparison["range_sha256"] = json!([baseline_range.map(hex::encode), candidate_range.map(hex::encode)]);
                comparison["range_requested"] = json!(inspect_rustc_range);
                comparison["range_equal"] = json!(range_equal);
                let old_usage = &baseline["section_usage"];
                let new_usage = &expanded_report["section_usage"];
                let same_required_usage = ["configurations", "aquery_declarations"].into_iter()
                    .all(|name| !old_usage[name].is_null() && old_usage[name] == new_usage[name]);
                let coverage = comparison["coverage"].as_array().unwrap();
                let nonincreasing = coverage[0].as_array().unwrap().iter()
                    .zip(coverage[1].as_array().unwrap()).all(|(old, new)| {
                        old.as_u64().zip(new.as_u64()).is_some_and(|(old, new)| new <= old)
                    });
                let prior_cpp = baseline["cpp_completion"].is_null() || !expanded_report["cpp_completion"].is_null();
                let preserved = same_stdout && required && prior_members && same_required_usage && nonincreasing && prior_cpp
                    && comparison["required_equal"] == true && comparison["callback_equal"] == true
                    && comparison["mapper_preserved"] == true && comparison["roots_equal"] == true
                    && comparison["recipe_conservation"] == true && comparison["cpp_conservation"] == true
                    && comparison["fixed_coverage"] == true && range_equal;
                comparison["coverage_nonincreasing"] = json!(nonincreasing);
                comparison["prior_cpp_completion"] = json!(prior_cpp);
                comparison["same_stdout"] = json!(same_stdout);
                comparison["stdout_sha256"] = json!(stdout_sha.map(hex::encode));
                comparison["same_required_usage"] = json!(same_required_usage);
                comparison["prior_required_proofs"] = json!(required);
                comparison["preserved"] = json!(preserved);
                comparison["section_usage"] = json!([old_usage, new_usage]);
                comparison["literal_escrow"] = json!([baseline["rustc_authored_pool"]["escrow"], expanded_report["rustc_authored_pool"]["escrow"]]);
                comparison["cpp_completion"] = json!([!baseline["cpp_completion"].is_null(), !expanded_report["cpp_completion"].is_null()]);
                comparison["cpp_budget"] = json!([baseline["cpp_completion_budget"], expanded_report["cpp_completion_budget"]]);
                comparison["cpp_refusal"] = json!([baseline["cpp_completion_refusal"], expanded_report["cpp_completion_refusal"]]);
                if comparison.to_string().len() <= 3072 {
                    println!("SLUG_AQUERY_EXPANDED_TERMINAL_WORK {comparison}");
                } else {
                    println!("SLUG_AQUERY_EXPANDED_TERMINAL_WORK_REFUSAL report_bound");
                }
            } else {
                println!("SLUG_AQUERY_EXPANDED_TERMINAL_WORK_REFUSAL capture");
            }
        }
        if let Some(probe) = probe {
            report["aquery_terminal"]["cargo_callback_probe"] = json!({
                "pass_entered": probe.pass_entered,
                "before": probe.before,
                "after": probe.after,
                "phase": probe.phase,
                "outcome": probe.outcome,
            });
            #[cfg(feature = "native-probe-observer")]
            {
                if let Some(after_pass) = probe.after_pass {
                    report["aquery_terminal"]["cargo_callback_probe"]["after_pass"] =
                        json!(after_pass);
                }
                if render_succeeded
                    && let Some((owner, callable, topology)) = cargo_action
                        .and_then(|action| probe.canonical_owner_probe(action, expected_callback))
                {
                    report["aquery_terminal"]["cargo_canonical_owner"] = owner;
                    if let Some(callable) = callable {
                        report["aquery_terminal"]["cargo_canonical_callable_refusal"] = callable;
                    }
                    if let Some(topology) = topology {
                        report["aquery_terminal"]["cargo_canonical_topology"] = topology;
                    }
                }
            }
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
    if inspect_rustc_slots {
        assert_eq!(
            report["rustc_dirname_range"]["status"],
            "observed",
            "pinned Rustc dirname range proof refused",
        );
    }
    if require_cache_rustc_roles {
        assert_eq!(report["cache_rustc_dirname_roles"]["retained_cache_mapper"]["input_role"],
            "spawn_input", "pinned cache Rustc declared dirname role proof refused");
    }
    if require_cache_rustc_extern {
        let extern_frame = &report["cache_rustc_extern"];
        assert_eq!(extern_frame["retained_cache_mapper"]["input_role"], "spawn_input");
        assert!(matches!(extern_frame["contributor_projection"]["branch"].as_str(), Some("metadata" | "objects")),
            "pinned cache Rustc extern branch or declared input proof refused");
    }
    if require_cache_rustc_mapper_pair {
        let pair = &report["cache_rustc_mapper_pair"];
        assert_eq!(pair["status"], "observed", "pinned cache Rustc mapper pair refused");
        let extern_call = &pair["extern"];
        let dirname_call = &pair["dirname"];
        for field in ["parameter_path", "parameter_digest", "argv_sha256", "declarations_sha256"] {
            assert!(extern_call[field].as_str().is_some_and(|text| !text.is_empty()));
            assert_eq!(extern_call[field], dirname_call[field], "Rustc pair disagrees at {field}");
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

fn expanded_range_digest(report: &Value) -> Option<[u8; 32]> {
    use sha2::Digest as _;
    let encoded = serde_json::to_vec(report).ok()?;
    (encoded.len() <= 12 << 10).then(|| sha2::Sha256::digest(encoded).into())
}

pub(super) fn paired_terminal_diagnostics(
    evaluation: &super::BuildCommandEvaluation,
    stderr: Option<&str>,
    expected_callback: Option<(u32, [u8; 32])>,
    probe: Option<&crate::runtime::aquery_receipt::CargoCallbackProbe>,
    expected_dirname: usize,
    #[cfg(feature = "native-probe-observer")] cargo_action: Option<&slug_analysis_v2::ConfiguredAction>,
) -> Value {
    let Some(stderr) = stderr else {
        return json!({"status": "unavailable", "reason": "terminal_render_refused"});
    };
    let mut terminal = match terminal_receipt_status(
        evaluation, stderr, expected_callback, Some(expected_dirname), probe,
    ) {
        Ok(terminal) => terminal,
        Err(reason) => return json!({"status": "unavailable", "reason": reason}),
    };
    #[cfg(feature = "native-probe-observer")]
    let (canonical, callable, topology) = probe
        .and_then(|probe| {
            cargo_action.and_then(|action| probe.canonical_owner_probe(action, expected_callback))
        })
        .map_or((None, None, None), |(owner, refusal, topology)| {
            (Some(owner), refusal, topology)
        });
    #[cfg(not(feature = "native-probe-observer"))]
    let (canonical, callable, topology) = (None::<Value>, None::<Value>, None::<Value>);
    let mut report = json!({
        "status": "observed",
        "cpp_runtime_owner": terminal["cpp_runtime_owner"].take(),
        "cargo_callback": terminal["cargo_callback"].take(),
        "rustc_dirname_binding": terminal["rustc_dirname_binding"].take(),
        "build_membership": terminal["prerequisites"]["build_membership"].take(),
        "rustc_authored_pool": terminal["rustc_authored_pool"].take(),
        "cargo_phase": probe.map(|probe| [probe.phase, probe.outcome]),
        "cargo_canonical_owner": canonical,
    });
    if let Some(callable) = callable {
        report["cargo_canonical_callable_refusal"] = callable;
    }
    if let Some(topology) = topology {
        report["cargo_canonical_topology"] = topology;
    }
    if let Some(work) = terminal.get_mut("rustc_recipe_work") {
        report["rustc_recipe_work"] = work.take();
    }
    if let Some(cohort) = terminal.get_mut("cargo_operand_cohort") {
        report["cargo_operand_cohort"] = cohort.take();
    }
    if let Some(normalized) = terminal.get_mut("cargo_normalized_operand_proofs") {
        report["cargo_normalized_operand_proofs"] = normalized.take();
    }
    if let Some(admission) = terminal.get_mut("cargo_normalized_operand_admission") {
        report["cargo_normalized_operand_admission"] = admission.take();
    }
    if let Some(budget) = terminal.get_mut("cpp_completion_budget") {
        report["cpp_completion_budget"] = budget.take();
    }
    if let Some(locator) = terminal.get_mut("cpp_original_locator") {
        report["cpp_original_locator"] = locator.take();
    }
    if let Some(completion) = terminal.get_mut("cpp_completion") {
        report["cpp_completion"] = completion.take();
    }
    if let Some(refusal) = terminal.get_mut("cpp_completion_refusal") {
        report["cpp_completion_refusal"] = refusal.take();
    }
    if let Some(stop) = terminal.get_mut("cpp_configured_callback_stop") {
        report["cpp_configured_callback_stop"] = stop.take();
    }
    if let Some(error) = terminal.get_mut("cpp_configured_callback_stop_error") {
        report["cpp_configured_callback_stop_error"] = error.take();
    }
    report
}

fn valid_cpp_callable_budget(value: &Value) -> bool {
    let Some(
        [
            slot,
            component,
            work,
            bytes,
            requested_work,
            requested_bytes,
        ],
    ) = value.as_array().map(Vec::as_slice)
    else {
        return false;
    };
    let [
        Some(slot),
        Some(work),
        Some(bytes),
        Some(need_work),
        Some(need_bytes),
    ] = [slot, work, bytes, requested_work, requested_bytes].map(Value::as_u64)
    else {
        return false;
    };
    let component = match component.as_str() {
        Some("callable_count") => slot == 2 && need_bytes == 9,
        Some("owner_digest") => slot <= 1 && need_bytes == 41,
        Some("symbol_tag") => slot <= 1 && need_bytes == 2,
        Some("creation_ordinal") => slot <= 1 && need_bytes == 17,
        Some(
            "owner_header"
            | "root_key"
            | "root_environment"
            | "row_header"
            | "row_fields"
            | "row_source"
            | "row_edges"
            | "reference_payload"
            | "reference_descriptor"
            | "reference_ordinal"
            | "mapping"
            | "symbol_name",
        ) => slot <= 1,
        _ => false,
    };
    component
        && work <= 32_768
        && bytes <= 1 << 20
        && need_work == 1
        && (1..=(64 << 20) + 9).contains(&need_bytes)
        && (need_work > work || need_bytes > bytes)
}

fn valid_original_charge_refusal(row: &Value, work: &Value, bytes: &Value) -> bool {
    let Some([site, have_work, have_bytes, need_work, need_bytes, extra @ ..]) =
        row.as_array().map(Vec::as_slice)
    else {
        return false;
    };
    let [
        Some(work),
        Some(bytes),
        Some(have_work),
        Some(have_bytes),
        Some(need_work),
        Some(need_bytes),
    ] = [work, bytes, have_work, have_bytes, need_work, need_bytes].map(Value::as_u64)
    else {
        return false;
    };
    let progress = match extra {
        [] => true,
        [progress] if site.as_str() == Some("prefix_replay") => {
            let Some([completed, target, materialized]) = progress.as_array().map(Vec::as_slice)
            else {
                return false;
            };
            let [Some(completed), Some(target)] = [completed, target].map(Value::as_u64) else {
                return false;
            };
            let rows = slug_build_api_v2::published_value::NODE_LIMIT as u64;
            completed < target
                && target < rows
                && (materialized.is_null() || materialized.as_u64().is_some_and(|count| count <= rows))
        }
        _ => false,
    };
    progress
        && matches!(
            site.as_str(),
            Some("prefix_init" | "prefix_replay" | "dense_peak" | "dense_init" | "dense_replay")
        )
        && have_work <= work
        && have_bytes <= bytes
        && (need_work > have_work || need_bytes > have_bytes)
}

fn valid_cpp_mixed_budget(row: &Value, codec: &Value) -> bool {
    let Some(
        [
            stage,
            entry_work,
            entry_bytes,
            spent_work,
            spent_bytes,
            work,
            bytes,
            extra @ ..,
        ],
    ) = row.as_array().map(Vec::as_slice)
    else {
        return false;
    };
    let refusal_bound = match extra {
        [] => true,
        [refusal] => {
            stage == "original_body"
                && codec == "limit"
                && valid_original_charge_refusal(refusal, work, bytes)
        }
        _ => false,
    };
    refusal_bound
        && matches!(
            stage.as_str(),
            Some(
                "mixed_root_table"
                    | "native_rows"
                    | "native_tuple"
                    | "original_registry"
                    | "original_body"
                    | "parent_digest"
            )
        )
        && [
            (entry_work, spent_work, work, 32_768),
            (entry_bytes, spent_bytes, bytes, 1 << 20),
        ]
        .into_iter()
        .all(|(entry, spent, left, cap)| {
            let [Some(entry), Some(spent), Some(left)] = [entry, spent, left].map(Value::as_u64)
            else {
                return false;
            };
            entry <= cap && entry.checked_sub(spent) == Some(left)
        })
}

fn valid_cpp_runtime_owner(row: &Value) -> bool {
    let Some(
        [
            ordinal,
            definition,
            selection,
            owner,
            callback,
            capture,
            phase,
            codec,
            extra @ ..,
        ],
    ) = row.as_array().map(Vec::as_slice)
    else {
        return false;
    };
    let budget_bound = match extra {
        [] => true,
        [budget] => {
            selection.as_str() == Some("selected")
                && owner.as_bool() == Some(true)
                && match phase.as_str() {
                    Some("callable") => {
                        codec.as_str() == Some("limit") && valid_cpp_callable_budget(budget)
                    }
                    Some("mixed_values") => {
                        valid_cpp_mixed_budget(budget, codec)
                            && (codec.as_str() != Some("ok")
                                || (budget[0] == "parent_digest"
                                    && budget[3] == 1
                                    && budget[4] == 41))
                    }
                    _ => false,
                }
        }
        _ => false,
    };
    let alias = |value: &Value| {
        matches!(
            value.as_str(),
            Some(
                "same_descriptor"
                    | "same_frozen"
                    | "distinct_frozen"
                    | "no_shared_proof"
                    | "no_original"
                    | "alias_limit"
                    | "alias_invalid"
            )
        )
    };
    let selection_bound = match selection.as_str() {
        Some("selected") => {
            (owner.is_boolean() || owner.is_null())
                && alias(callback)
                && (alias(capture) || capture.as_str() == Some("capture_shape"))
        }
        Some(
            "no_context" | "selection_limit" | "no_cc_selection" | "ambiguous_cc" | "cc_carrier",
        ) => {
            owner.is_null()
                && callback.as_str() == Some("not_inspected")
                && capture.as_str() == Some("not_inspected")
        }
        _ => false,
    };
    selection_bound
        && budget_bound
        && ordinal.as_u64().is_some_and(|value| value < 8192)
        && definition.as_u64().is_some_and(|value| value < 4096)
        && matches!(
            phase.as_str(),
            Some(
                "owner"
                    | "key"
                    | "implementation"
                    | "callable"
                    | "attributes"
                    | "group_topology"
                    | "topology_toolchain"
                    | "group_context"
                    | "group_toolchain"
                    | "platform_runfiles"
                    | "default_context"
                    | "default_toolchain"
                    | "dependency_metadata"
                    | "source_values"
                    | "mixed_values"
            )
        )
        && match codec.as_str() {
            Some("ok") => matches!(phase.as_str(), Some("source_values" | "mixed_values")),
            Some("unsupported" | "limit" | "invalid") => true,
            _ => false,
        }
}

fn valid_cpp_original_locator(row: &Value, owner: &Value) -> bool {
    use slug_build_api_v2::published_value::{EDGE_LIMIT, NODE_LIMIT};

    let Some([ordinal, definition, coordinates @ ..]) = row.as_array().map(Vec::as_slice) else {
        return false;
    };
    let refusal = &owner[8][7];
    let progress = &refusal[5];
    if ordinal != &owner[0] || definition != &owner[1] || refusal[0] != "prefix_replay"
        || !progress[1].is_u64()
    {
        return false;
    }
    let bounded = |value: &Value, limit: usize| value.as_u64().is_some_and(|n| n < limit as u64);
    let digest = |value: &Value| value.as_str().is_some_and(|hex| {
        hex.len() == 64 && hex.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    });
    match coordinates {
        [] => true,
        [dependency, mixed, key, provider, requested, slot, imports, steps] => {
            let Some(steps) = steps.as_array() else { return false; };
            requested == &progress[1]
                && bounded(dependency, 4096)
                && mixed.as_u64().zip(dependency.as_u64()).is_some_and(|(mixed, dependency)| mixed <= dependency)
                && digest(key)
                && digest(provider)
                && bounded(requested, NODE_LIMIT)
                && bounded(slot, NODE_LIMIT)
                && steps.len() <= 24
                && imports.as_u64().is_some_and(|imports| imports <= steps.len() as u64)
                && steps.iter().all(|step| {
                    step.as_u64().is_some_and(|step| (step & !(1 << 31)) < EDGE_LIMIT as u64)
                })
        }
        _ => false,
    }
}

#[test]
fn cpp_original_locator_is_bounded_and_bound_to_the_refused_row() {
    let owner = json!([
        524, 106, "selected", true, "same_frozen", "same_descriptor", "mixed_values", "limit",
        ["original_body", 2984, 271513, 2982, 9416, 2, 262097,
         ["prefix_replay", 2, 262097, 4, 0, [464, 1039, null]]],
    ]);
    let mut locator = json!([
        524, 106, 25, 4, "a".repeat(64), "b".repeat(64), 1039, 1039, 1, [1u32 << 31, 3],
    ]);
    assert!(valid_cpp_original_locator(&locator, &owner));
    assert!(valid_cpp_original_locator(&json!([524, 106]), &owner));
    locator[6] = json!(1040);
    assert!(!valid_cpp_original_locator(&locator, &owner));
    locator[6] = json!(1039);
    locator[9] = json!([1u64 << 32]);
    assert!(!valid_cpp_original_locator(&locator, &owner));
    locator[9] = json!(vec![(1u32 << 31) | ((1u32 << 19) - 1); 24]);
    assert!(valid_cpp_original_locator(&locator, &owner));
    assert!(json!({"slug_test_cpp_original_locator": locator}).to_string().len() <= 512);
}

#[test]
fn cpp_runtime_owner_fixture_requires_bound_statuses() {
    assert!(valid_cpp_runtime_owner(&json!([
        524,
        106,
        "selected",
        true,
        "same_descriptor",
        "same_frozen",
        "default_toolchain",
        "unsupported",
    ])));
    assert!(valid_cpp_runtime_owner(&json!([
        524,
        106,
        "no_context",
        null,
        "not_inspected",
        "not_inspected",
        "source_values",
        "unsupported",
    ])));
    let mut limit = json!([
        524,
        106,
        "selected",
        true,
        "same_frozen",
        "same_descriptor",
        "callable",
        "limit",
        [0, "row_source", 22, 7, 1, 19],
    ]);
    assert!(valid_cpp_runtime_owner(&limit));
    limit[8] = json!([1, "reference_payload", 0, 233, 1, 8]);
    assert!(valid_cpp_runtime_owner(&limit));
    for bad in [
        json!([1, "row_source", 22, 19, 1, 19]),
        json!([2, "row_source", 22, 7, 1, 19]),
        json!([0, "row_source", 32_769, 7, 1, 19]),
        json!([0, "owner_digest", 22, 7, 1, 19]),
        json!([0, "raw", 22, 7, 1, 19]),
    ] {
        limit[8] = bad;
        assert!(!valid_cpp_runtime_owner(&limit));
    }
    limit[8] = json!([0, "row_source", 22, 7, 1, 19]);
    limit[6] = json!("implementation");
    assert!(!valid_cpp_runtime_owner(&limit));

    limit[6] = json!("mixed_values");
    limit[8] = json!([
        "original_registry",
        32_768,
        1 << 20,
        12,
        42,
        32_756,
        (1 << 20) - 42
    ]);
    assert!(valid_cpp_runtime_owner(&limit));
    assert!(
        json!({"slug_test_cpp_runtime_owner": limit})
            .to_string()
            .len()
            <= 256
    );
    for invalid in [
        json!(["raw", 12, 22, 12, 2, 0, 20]),
        json!(["native_rows", 32_769, 22, 12, 2, 32_757, 20]),
        json!(["native_tuple", 12, (1 << 20) + 1, 12, 2, 0, (1 << 20) - 1]),
        json!(["original_body", 12, 22, 12, 2, 0, 19]),
        json!(["parent_digest", 12, 22, 13, 2, 0, 20]),
    ] {
        limit[8] = invalid;
        assert!(!valid_cpp_runtime_owner(&limit));
    }
    limit[8] = json!([
        "original_body",
        922,
        213_637,
        34,
        580,
        888,
        213_057,
        ["prefix_init", 888, 213_057, 889, 900],
    ]);
    assert!(valid_cpp_runtime_owner(&limit));
    assert!(
        json!({"slug_test_cpp_runtime_owner": limit})
            .to_string()
            .len()
            <= 256
    );
    limit[8][7] = json!(["prefix_replay", 888, 213_057, 889, 0, [65_534, 65_535, 65_536]]);
    assert!(valid_cpp_runtime_owner(&limit));
    assert!(json!({"slug_test_cpp_runtime_owner": limit}).to_string().len() <= 256);
    limit[8][7] = json!(["prefix_replay", 888, 213_057, 889, 0, [65_534, 65_535, null]]);
    assert!(valid_cpp_runtime_owner(&limit));
    assert!(json!({"slug_test_cpp_runtime_owner": limit}).to_string().len() <= 256);
    for invalid in [
        json!(["prefix_init", 888, 213_057, 889, 0, [3, 4, 1]]),
        json!(["prefix_replay", 888, 213_057, 889, 0, [4, 4, null]]),
        json!(["prefix_replay", 888, 213_057, 889, 0, [4, 5, false]]),
        json!(["prefix_replay", 888, 213_057, 889, 0, [4, 4, 1]]),
        json!(["prefix_replay", 888, 213_057, 889, 0, [4, 65_536, 1]]),
        json!(["prefix_replay", 888, 213_057, 889, 0, [4, 5, 65_537]]),
        json!(["prefix_init", 889, 213_057, 900, 900]),
        json!(["prefix_init", 888, 213_058, 900, 900]),
        json!(["prefix_init", 888, 213_057, 888, 900]),
        json!(["unknown", 888, 213_057, 900, 900]),
    ] {
        limit[8][7] = invalid;
        assert!(!valid_cpp_runtime_owner(&limit));
    }
    limit[7] = json!("ok");
    limit[8] = json!(["parent_digest", 1, 41, 1, 41, 0, 0]);
    assert!(valid_cpp_runtime_owner(&limit));
    limit[8][0] = json!("original_body");
    assert!(!valid_cpp_runtime_owner(&limit));
    for row in [
        json!([
            524,
            106,
            "no_context",
            true,
            "same_descriptor",
            "same_frozen",
            "source_values",
            "unsupported"
        ]),
        json!([
            524,
            106,
            "selected",
            true,
            "same_descriptor",
            "unknown",
            "source_values",
            "unsupported"
        ]),
        json!([
            524,
            4096,
            "selected",
            true,
            "same_descriptor",
            "same_frozen",
            "source_values",
            "unsupported"
        ]),
        json!([
            524,
            106,
            "selected",
            true,
            "same_descriptor",
            "same_frozen",
            "default_toolchain",
            "ok"
        ]),
    ] {
        assert!(!valid_cpp_runtime_owner(&row));
    }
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
    ] {
        assert!(parse(Some(&bad), Some(1), Some(&hash)).is_err());
    }
}

fn terminal_receipt_status(
    evaluation: &super::BuildCommandEvaluation,
    stderr: &str,
    expected_callback: Option<(u32, [u8; 32])>,
    expected_dirname: Option<usize>,
    probe: Option<&crate::runtime::aquery_receipt::CargoCallbackProbe>,
) -> Result<Value, &'static str> {
    use crate::runtime::aquery_receipt::{MAX_BYTES, MAX_VISITS, TERMINAL_VISITS};
    let visit_limit = probe.map_or(TERMINAL_VISITS, |probe| probe.terminal_visit_limit());
    const RECEIPT: &str = "slug_graph_receipt";
    const OMISSIONS: &str = "slug_graph_omissions";
    const PREREQUISITES: &str = "slug_aquery_prerequisites";
    const DYNAMIC_RUNTIME_OWNER: &str = "slug_test_cpp_runtime_owner";
    const ORIGINAL_LOCATOR: &str = "slug_test_cpp_original_locator";
    const CARGO_CALLBACK: &str = "slug_test_cargo_callback";
    if stderr.len() > 16 << 10 {
        return Err("terminal_diagnostics_bound");
    }
    let mut usage = serde_json::Map::new();
    let mut omissions = Value::Null;
    let mut membership = None;
    let mut declaration_hash = None;
    let mut authored_hash = None;
    let mut fields_hash = None;
    let mut cargo_callback = None;
    let mut rustc_dirname_binding = None;
    let mut dynamic_runtime = Value::Null;
    let mut original_locator = None;
    for line in stderr.lines().filter(|line| {
        line.starts_with(r#"{"slug_graph_receipt":"#)
            || line.starts_with(r#"{"slug_graph_omissions":"#)
            || line.starts_with(r#"{"slug_aquery_prerequisites":"#)
            || line.starts_with(r#"{"slug_test_cpp_runtime_owner":"#)
            || line.starts_with(r#"{"slug_test_cpp_original_locator":"#)
            || line.starts_with(r#"{"slug_test_cargo_callback":"#)
            || line.starts_with(RUSTC_DIRNAME_BINDING_PREFIX)
    }) {
        if line.starts_with(RUSTC_DIRNAME_BINDING_PREFIX) {
            if rustc_dirname_binding.replace(line).is_some() {
                return Err("terminal_diagnostics_duplicate");
            }
            continue;
        }
        let mut envelope: Value =
            serde_json::from_str(line).map_err(|_| "terminal_diagnostics_json")?;
        if let Some(section) = envelope.get(RECEIPT) {
            let name = section["section"]
                .as_str()
                .ok_or("terminal_diagnostics_section")?;
            if !matches!(
                name,
                "configurations"
                    | "aquery_declarations"
                    | "aquery_action_fields"
                    | "aquery_authored_args"
            ) {
                return Err("terminal_diagnostics_section");
            }
            if name == "aquery_declarations" {
                declaration_hash = section["sha256"].as_str().map(str::to_owned);
            } else if section["verb"] == "aquery"
                && section["version"].as_u64()
                    == Some(u64::from(slug_query_v2::receipt::GRAPH_RECEIPT_VERSION))
            {
                if name == "aquery_authored_args" {
                    authored_hash = section["sha256"].as_str().map(str::to_owned);
                } else if name == "aquery_action_fields" {
                    fields_hash = section["sha256"].as_str().map(str::to_owned);
                }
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
        } else if let Some(row) = envelope.get_mut(CARGO_CALLBACK) {
            if cargo_callback.is_some() || line.len() > 256 {
                return Err("terminal_diagnostics_cargo_callback");
            }
            cargo_callback = Some(row.take());
        } else if let Some(row) = envelope.get_mut(DYNAMIC_RUNTIME_OWNER) {
            if !dynamic_runtime.is_null() || line.len() > 256 || !valid_cpp_runtime_owner(row) {
                return Err("terminal_diagnostics_cpp_runtime_owner");
            }
            dynamic_runtime = row.take();
        } else if let Some(row) = envelope.get_mut(ORIGINAL_LOCATOR) {
            if original_locator.is_some() || line.len() > 512 {
                return Err("terminal_diagnostics_cpp_original_locator");
            }
            original_locator = Some(row.take());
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
    if original_locator.as_ref().is_some_and(|row| !valid_cpp_original_locator(row, &dynamic_runtime)) {
        return Err("terminal_diagnostics_cpp_original_locator");
    }
    {
        let mut visits = 0u64;
        let mut required_visits = 0u64;
        let mut bytes = 0u64;
        for (name, section) in &usage {
            let work = section["visits"].as_u64().ok_or("terminal_diagnostics_usage")?;
            visits = visits.checked_add(work).ok_or("terminal_diagnostics_usage")?;
            if name != "aquery_authored_args" {
                required_visits = required_visits.checked_add(work).ok_or("terminal_diagnostics_usage")?;
            }
            bytes = bytes.checked_add(section["encoded_bytes"].as_u64().ok_or("terminal_diagnostics_usage")?)
                .ok_or("terminal_diagnostics_usage")?;
            if section["rows"].as_u64().is_none_or(|rows| rows > MAX_VISITS as u64) {
                return Err("terminal_diagnostics_usage");
            }
        }
        if required_visits > MAX_VISITS as u64 || visits > visit_limit as u64 || bytes > MAX_BYTES as u64 {
            return Err("terminal_diagnostics_usage");
        }
    }
    if !usage.contains_key("aquery_declarations") {
        return Err("terminal_diagnostics_missing");
    }
    let (members, build_membership) = match membership {
        Some((count, digest, declaration))
            if declaration_hash.as_deref() == Some(declaration.as_str()) =>
        {
            (
                Some(count),
                build_membership_status(evaluation, count, &digest)
                    .unwrap_or_else(|reason| json!({"matched": false, "reason": reason})),
            )
        }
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
    let walk_work = &omissions["prerequisite_walk_work"];
    if !walk_work.is_null()
        && !walk_work
            .as_array()
            .is_some_and(|values| match values.as_slice() {
                [quoted, spent] => quoted
                    .as_u64()
                    .zip(spent.as_u64())
                    .is_some_and(|(quoted, spent)| spent <= quoted && quoted <= 1_374_552),
                _ => false,
            })
    {
        return Err("terminal_diagnostics_walk_work");
    }
    let membership_routes = &omissions["prerequisite_provider_membership"];
    if !membership_routes.is_null()
        && !membership_routes
            .as_array()
            .is_some_and(|counts| match counts.as_slice() {
                [singleton, fallback] => singleton.as_u64().zip(fallback.as_u64()).is_some_and(
                    |(singleton, fallback)| {
                        singleton
                            .checked_add(fallback)
                            .is_some_and(|total| (1..=2_000_000).contains(&total))
                    },
                ),
                _ => false,
            })
    {
        return Err("terminal_diagnostics_provider_membership");
    }
    let coupled_hits = &omissions["prerequisite_family_coupled_hits"];
    if !coupled_hits.is_null()
        && (!coupled_hits
            .as_u64()
            .is_some_and(|count| (1..=4_096).contains(&count))
            || walk_work.is_null()
            || !omissions["prerequisite_capture_balances"][1].is_array())
    {
        return Err("terminal_diagnostics_family_coupled_hits");
    }
    let family_refusal = omissions["prerequisite_family_refusal"].clone();
    if !family_refusal.is_null() {
        let fields = family_refusal
            .as_array()
            .ok_or("terminal_diagnostics_family")?;
        let [ordinal, family, visits, lengths] = fields.as_slice() else {
            return Err("terminal_diagnostics_family");
        };
        if omissions["prerequisite_capture_phase"].as_str() != Some("family")
            || !ordinal.as_u64().is_some_and(|value| value < 8_192)
            || !matches!(
                family.as_str(),
                Some(
                    "artifact_symlink"
                        | "symlink_tree"
                        | "runfiles_tree"
                        | "source_symlink_manifest"
                        | "repo_mapping_manifest"
                )
            )
            || !visits.as_u64().is_some_and(|value| value <= 2_000_000)
            || !lengths.as_array().is_some_and(|lengths| {
                lengths.len() == 4
                    && lengths
                        .iter()
                        .all(|length| length.as_u64().is_some_and(|value| value <= 4_096))
            })
        {
            return Err("terminal_diagnostics_family");
        }
    }
    let rustc_file_shapes = omissions.get("rustc_mixed_file_shapes");
    if let Some(shapes) = rustc_file_shapes {
        let Some([neither, evaluator, raw, both, subset]) = shapes.as_array().map(Vec::as_slice)
        else {
            return Err("terminal_diagnostics_rustc_files");
        };
        let [Some(neither), Some(evaluator), Some(raw), Some(both), Some(subset)] =
            [neither, evaluator, raw, both, subset].map(|shape| shape.as_u64().filter(|n| *n <= 8192))
        else {
            return Err("terminal_diagnostics_rustc_files");
        };
        let total = neither + evaluator + raw + both;
        if total == 0
            || subset > evaluator
            || !omissions["authored_blocker_groups"]["mixed"]
                .as_u64()
                .is_some_and(|mixed| total <= mixed && mixed <= 8192)
        {
            return Err("terminal_diagnostics_rustc_files");
        }
    }
    let mut terminal = json!({
        "status": "observed",
        "cargo_callback": terminal_cargo_status(
            cargo_callback, expected_callback, authored_hash.as_deref(),
        )?,
        "rustc_dirname_binding": terminal_rustc_dirname_binding(
            rustc_dirname_binding, expected_dirname, authored_hash.as_deref(),
        )?,
        "cpp": cpp,
        "cpp_owner": omissions["cpp_owner"],
        "cpp_runtime_owner": dynamic_runtime,
        "rustc_mixed_file_shapes": rustc_file_shapes,
        "prerequisites": {
            "phase": omissions["prerequisite_capture_phase"],
            "reason": omissions["prerequisite_capture_refusal"],
            "settlement": omissions["prerequisite_capture_settlement"],
            "balances": omissions["prerequisite_capture_balances"],
            "walk_work": walk_work,
            "provider_work": omissions["prerequisite_provider_work"],
            "provider_membership": membership_routes,
            "family_refusal": family_refusal,
            "family_coupled_hits": coupled_hits,
            "members": members,
            "build_membership": build_membership,
        },
        "rustc_authored_pool": terminal_rustc_authored_pool(stderr, authored_hash.as_deref())
            .unwrap_or_else(|reason| json!({"status":"unavailable", "reason":reason})),
        "section_usage": usage,
    });
    if let Some(locator) = original_locator {
        terminal["cpp_original_locator"] = locator;
    }
    let authored_usage = &terminal["section_usage"]["aquery_authored_args"];
    let writer_used = authored_usage["visits"].as_u64()
        .zip(authored_usage["encoded_bytes"].as_u64())
        .map(|(visits, bytes)| [visits, bytes]);
    if let Some(work) = terminal_rustc_recipe_work(
        stderr, authored_hash.as_deref(), fields_hash.as_deref(),
        terminal["section_usage"]["aquery_declarations"]["rows"].as_u64(), writer_used, visit_limit as u64,
    )? {
        terminal["rustc_recipe_work"] = work;
    }
    let completion = terminal_cpp_completion(
        stderr, fields_hash.as_deref(), &omissions["cpp_owner"],
    )?;
    let escrow = &terminal["rustc_authored_pool"]["escrow"];
    let budget = terminal_cpp_completion_budget(
        probe.and_then(|probe| probe.cpp_completion_budget),
        probe.and_then(|probe| probe.after_pass),
        escrow, visit_limit,
    )?;
    let committed = completion.is_some();
    let refusal = terminal_cpp_completion_refusal(
        stderr, escrow, committed,
        budget.map(|[_, literal, ordinary]| [literal[0] + ordinary[0], literal[1] + ordinary[1]]),
    )?;
    if let Some([ordinary_offer, literal, ordinary]) = budget {
        if !committed && refusal.is_none() {
            return Err("terminal_diagnostics_cpp_completion_budget");
        }
        terminal["cpp_completion_budget"] = json!({
            "ordinary_offered": ordinary_offer,
            "literal_spent": literal,
            "ordinary_spent": ordinary,
        });
    }
    let actions = terminal["section_usage"]["aquery_declarations"]["rows"].as_u64();
    if let Some(cohort) = probe.and_then(|probe| {
        probe.operand_cohort(authored_hash.as_deref(), &omissions, usize::try_from(actions?).ok()?)
    }) {
        let normalized = &omissions["map_each_depset_only"]["cargo"]["normalized_operand_proofs"];
        if let Some(counts) = normalized.as_array() {
            let [attempted, operands, callbacks] = counts.as_slice() else {
                return Err("terminal_diagnostics_cargo_normalized_operand_counts");
            };
            let (Some(attempted), Some(operands), Some(callbacks)) =
                (attempted.as_u64(), operands.as_u64(), callbacks.as_u64())
            else {
                return Err("terminal_diagnostics_cargo_normalized_operand_counts");
            };
            let legacy_attempted = cohort["counts"][0].as_u64().unwrap_or(0);
            let legacy_operands = cohort["counts"][1].as_u64().unwrap_or(0);
            let deferred = cohort["stopped"][3].as_u64().unwrap_or(0);
            if attempted == 0 || callbacks > operands || operands > attempted
                || attempted > deferred
                || legacy_attempted.checked_sub(legacy_operands).is_none_or(|left| attempted > left)
            {
                return Err("terminal_diagnostics_cargo_normalized_operand_counts");
            }
            terminal["cargo_normalized_operand_proofs"] = normalized.clone();
        } else if !normalized.is_null() {
            return Err("terminal_diagnostics_cargo_normalized_operand_counts");
        }
        let probe = probe.ok_or("terminal_diagnostics_cargo_normalized_operand_counts")?;
        let (eligible, settled, before, after) = probe.normalized_admission
            .ok_or("terminal_diagnostics_cargo_normalized_operand_counts")?;
        let counts = probe.normalized_counts;
        if (counts[0] != 0 && normalized != &json!(counts))
            || (counts[0] == 0 && !normalized.is_null())
            || !crate::runtime::aquery_receipt::valid_cargo_normalized_admission(
                eligible, settled, before, after, counts,
                cohort["stopped"][3].as_u64().unwrap_or(0) as usize,
            )
        {
            return Err("terminal_diagnostics_cargo_normalized_operand_counts");
        }
        terminal["cargo_normalized_operand_admission"] = json!([eligible, settled, before, after, counts]);
        terminal["cargo_operand_cohort"] = cohort;
    }
    match terminal_cpp_configured_callback_stop(stderr, refusal.as_ref(), actions, visit_limit as u64) {
        Ok(stop) => {
            if let Some(stop) = stop {
                terminal["cpp_configured_callback_stop"] = stop;
            }
            if let Some(completion) = completion {
                terminal["cpp_completion"] = completion;
            }
        }
        Err(reason) => {
            // Reject the C++ observation without erasing the independently
            // validated authored binding and Build prerequisite membership.
            terminal["cpp_configured_callback_stop_error"] = json!(reason);
        }
    }
    if let Some(refusal) = refusal {
        terminal["cpp_completion_refusal"] = refusal;
    }
    Ok(terminal)
}

fn terminal_cpp_completion_budget(
    observed: Option<[[usize; 2]; 3]>,
    prior: Option<(usize, usize)>,
    escrow: &Value,
    visit_limit: usize,
) -> Result<Option<[[u64; 2]; 3]>, &'static str> {
    use crate::runtime::aquery_receipt::MAX_BYTES;

    const SHAPE: &str = "terminal_diagnostics_cpp_completion_budget";
    let Some([offered, literal, ordinary]) = observed else {
        return Ok(None);
    };
    let limits = dirname_binding_balance(escrow).ok_or(SHAPE)?;
    if offered == [0, 0] || prior != Some((offered[0], offered[1])) {
        return Err(SHAPE);
    }
    let [offered, literal, ordinary] = [offered, literal, ordinary].map(|pair| pair.map(|n| n as u64));
    for (axis, aggregate_limit) in [visit_limit, MAX_BYTES].into_iter().enumerate() {
        let limit = limits[axis];
        if offered[axis].checked_add(limit).is_none_or(|sum| sum > aggregate_limit as u64)
            || literal[axis] > limit
            || ordinary[axis] > offered[axis]
            || ordinary[axis] != 0 && literal[axis] != limit
        {
            return Err(SHAPE);
        }
    }
    Ok(Some([offered, literal, ordinary]))
}

fn terminal_cpp_completion_refusal(
    stderr: &str,
    escrow: &Value,
    committed: bool,
    settled: Option<[u64; 2]>,
) -> Result<Option<Value>, &'static str> {
    const PREFIX: &str = r#"{"slug_test_cpp_completion_refusal":"#;
    const SHAPE: &str = "terminal_diagnostics_cpp_completion_refusal";
    let mut lines = stderr.lines().filter(|line| line.starts_with(PREFIX));
    let Some(line) = lines.next() else {
        return Ok(None);
    };
    if committed || lines.next().is_some() || line.len() > 192 {
        return Err(SHAPE);
    }
    let envelope: Value = serde_json::from_str(line).map_err(|_| SHAPE)?;
    let row = &envelope["slug_test_cpp_completion_refusal"];
    let Some([phase, reason, visits, bytes]) = row.as_array().map(Vec::as_slice) else {
        return Err(SHAPE);
    };
    let (Some(phase), Some(reason), Some(visits), Some(bytes)) =
        (phase.as_str(), reason.as_str(), visits.as_u64(), bytes.as_u64())
    else {
        return Err(SHAPE);
    };
    let [visit_limit, byte_limit] = dirname_binding_balance(escrow).ok_or(SHAPE)?;
    let paid = settled.map_or(visits <= visit_limit && bytes <= byte_limit, |spent| {
        spent == [visits, bytes]
    });
    if !matches!(phase, "scan" | "setup" | "primary" | "rewind" | "frame" | "context"
        | "definitions" | "configured_callback" | "frozen_aliases"
        | "owner_coverage" | "seal" | "outer_link")
        || !matches!(reason, "invalid_section" | "field_order" | "sequence_length"
            | "row_limit" | "visit_limit" | "byte_limit" | "depth_limit" | "unsupported_field"
            | "witness_limit")
        || !paid
        || line != format!(
            r#"{{"slug_test_cpp_completion_refusal":["{phase}","{reason}",{visits},{bytes}]}}"#,
        )
    {
        return Err(SHAPE);
    }
    Ok(Some(row.clone()))
}

fn terminal_cpp_configured_callback_stop(
    stderr: &str,
    refusal: Option<&Value>,
    actions: Option<u64>,
    visit_limit: u64,
) -> Result<Option<Value>, &'static str> {
    const PREFIX: &str = r#"{"slug_test_cpp_configured_callback_stop":"#;
    const SHAPE: &str = "terminal_diagnostics_cpp_configured_callback_stop";
    let mut lines = stderr.lines().filter(|line| line.starts_with(PREFIX));
    let Some(line) = lines.next() else {
        return Ok(None);
    };
    if lines.next().is_some() || line.len() > 288 {
        return Err(SHAPE);
    }
    let envelope: Value = serde_json::from_str(line).map_err(|_| SHAPE)?;
    let row = &envelope["slug_test_cpp_configured_callback_stop"];
    let Some([total, action, definition, part, offered, spent, owner]) =
        row.as_array().map(Vec::as_slice)
    else {
        return Err(SHAPE);
    };
    let Some([phase, reason, visits, wire]) = refusal.and_then(Value::as_array).map(Vec::as_slice)
    else {
        return Err(SHAPE);
    };
    let [visits, wire] = [visits.as_u64().ok_or(SHAPE)?, wire.as_u64().ok_or(SHAPE)?];
    let read_pair = |value: &Value| -> Result<[u64; 2], &'static str> {
        let Some([a, b]) = value.as_array().map(Vec::as_slice) else { return Err(SHAPE) };
        Ok([a.as_u64().ok_or(SHAPE)?, b.as_u64().ok_or(SHAPE)?])
    };
    let [work_cap, preimage_cap] = read_pair(offered)?;
    let [work, preimage] = read_pair(spent)?;
    if phase != "configured_callback"
        || !matches!(part.as_str(), Some("descriptor" | "owner" | "source" | "wire"))
        || (matches!(reason.as_str(), Some("witness_limit" | "unsupported_field"))
            && part == "wire")
        || read_pair(total)? != [visits, wire]
        || !action.as_u64().zip(actions).is_some_and(|(id, count)| id < count)
        || !definition.as_u64().is_some_and(|id| id < 4096)
        || work_cap > visit_limit || preimage_cap > 8 << 20
        || work > work_cap.min(visits) || preimage > preimage_cap
    {
        return Err(SHAPE);
    }
    if !owner.is_null() {
        let Some([phase, entry, left, failed]) = owner.as_array().map(Vec::as_slice) else {
            return Err(SHAPE);
        };
        let [entry_work, entry_bytes] = read_pair(entry)?;
        let [left_work, left_bytes] = read_pair(left)?;
        if part != "owner"
            || !matches!(phase.as_str(), Some(
                "owner" | "key" | "implementation" | "callable" | "attributes"
                    | "group_topology" | "topology_toolchain" | "group_context"
                    | "group_toolchain" | "platform_runfiles" | "default_context"
                    | "default_toolchain" | "dependency_metadata" | "source_values"
                    | "mixed_values" | "mixed_root_table" | "native_rows" | "native_tuple"
                    | "original_registry" | "original_body" | "parent_digest"
            ))
            || entry_work > work_cap || entry_bytes > preimage_cap
            || [left_work, left_bytes] != [work_cap - work, preimage_cap - preimage]
            || !entry_work.checked_sub(left_work).is_some_and(|paid| paid <= work)
            || !entry_bytes.checked_sub(left_bytes).is_some_and(|paid| paid <= preimage)
        {
            return Err(SHAPE);
        }
        if !failed.is_null() {
            let Some([site, available, requested]) = failed.as_array().map(Vec::as_slice) else {
                return Err(SHAPE);
            };
            let [have_work, have_bytes] = read_pair(available)?;
            let [need_work, need_bytes] = read_pair(requested)?;
            let named = match phase.as_str() {
                Some("callable") => matches!(site.as_str(), Some(
                    "callable_count" | "owner_digest" | "symbol_tag" | "symbol_name"
                        | "creation_ordinal" | "owner_header" | "root_key" | "root_environment"
                        | "row_header" | "row_fields" | "row_source" | "row_edges"
                        | "reference_payload" | "reference_descriptor" | "reference_ordinal"
                        | "mapping"
                )),
                Some("original_registry") => match site.as_str() {
                    Some("registry_scratch") => have_bytes <= 1 << 20 && need_work == 0
                        && have_work == left_work && left_bytes == entry_bytes,
                    Some("registry_init") => [have_work, have_bytes] == [left_work, left_bytes]
                        && need_work > 0 && left_bytes == entry_bytes,
                    _ => false,
                },
                Some("original_body") => match site.as_str() {
                    Some("prefix_init" | "prefix_replay" | "dense_peak" | "dense_init" | "dense_replay") => true,
                    Some("prefix_replay_row") => [need_work, need_bytes] == [1, 0],
                    Some("prefix_replay_dense_children" | "prefix_replay_packed_children"
                        | "prefix_replay_toolchain_names" | "prefix_replay_provider_names") => {
                        need_work != 0 && need_bytes == 0
                    }
                    _ => false,
                },
                _ => false,
            };
            if !named || reason != "witness_limit"
                || have_work > entry_work
                || (site != "registry_scratch" && have_bytes > entry_bytes)
                || (need_work <= have_work && need_bytes <= have_bytes)
            {
                return Err(SHAPE);
            }
        }
    }
    if line != format!(r#"{{"slug_test_cpp_configured_callback_stop":{row}}}"#) {
        return Err(SHAPE);
    }
    Ok(Some(row.clone()))
}

#[test]
fn terminal_cpp_configured_callback_stop_requires_the_exact_completion_failure() {
    let line = r#"{"slug_test_cpp_configured_callback_stop":[[96328,442722],524,106,"owner",[19000,1048576],[19000,150932],["original_body",[8855,932192],[0,897644],["prefix_replay",[0,897644],[1,8]]]]}"#;
    let refusal = json!(["configured_callback", "witness_limit", 96328, 442722]);
    let parse = |line: &str| terminal_cpp_configured_callback_stop(line, Some(&refusal), Some(4027), 2_000_000);
    assert!(parse(line).unwrap().is_some());
    assert!(terminal_cpp_configured_callback_stop(line, None, Some(4027), 2_000_000).is_err());
    for bad in [
        line.replace("96328", "96327"),
        line.replace(",524,", ",4027,"),
        line.replace(",106,", ",4096,"),
        line.replace("prefix_replay", "unknown"),
        line.replace("original_body", "original_registry"),
        line.replace("[1,8]", "[0,0]"),
        line.replace("[19000,150932]", "[19001,150932]"),
    ] {
        assert!(parse(&bad).is_err());
    }
    assert!(parse(&format!("{line}\n{line}")).is_err());

    for (site, requested) in [
        ("prefix_replay_row", 1),
        ("prefix_replay_dense_children", 2),
        ("prefix_replay_packed_children", 2),
        ("prefix_replay_toolchain_names", 12),
        ("prefix_replay_provider_names", 12),
    ] {
        let typed = line.replace(
            r#"["prefix_replay",[0,897644],[1,8]]"#,
            &format!(r#"["{site}",[0,897644],[{requested},0]]"#),
        );
        assert_eq!(parse(&typed).unwrap().unwrap()[6][3][0], site);
        assert!(parse(&typed.replace(site, "prefix_replay_foreign")).is_err());
        assert!(parse(&typed.replace(&format!("[{requested},0]"), "[1,1]")).is_err());
    }
    let wrong_row_debit = line.replace("prefix_replay", "prefix_replay_row").replace("[1,8]", "[2,0]");
    assert!(parse(&wrong_row_debit).is_err());

    let init = r#"{"slug_test_cpp_configured_callback_stop":[[95963,442722],957,205,"owner",[17632,6972225],[17267,417291],["original_registry",[366,6554934],[365,6554934],["registry_init",[365,6554934],[529,20176]]]]}"#;
    let refusal = json!(["configured_callback", "witness_limit", 95963, 442722]);
    let parse = |line: &str| terminal_cpp_configured_callback_stop(line, Some(&refusal), Some(4027), 2_000_000);
    assert!(parse(init).unwrap().is_some());
    let scratch = init.replace(
        r#"["registry_init",[365,6554934],[529,20176]]"#,
        r#"["registry_scratch",[365,20175],[0,20176]]"#,
    );
    assert!(parse(&scratch).unwrap().is_some());
    assert!(parse(&scratch.replace("[365,20175]", "[365,20176]")).is_err());
    assert!(parse(&init.replace("[529,20176]", "[365,20176]")).is_err());
}

#[test]
fn terminal_cpp_completion_refusal_is_bounded_by_the_elected_escrow() {
    let line = r#"{"slug_test_cpp_completion_refusal":["configured_callback","witness_limit",1000,200]}"#;
    let escrow = json!([1000, 200]);
    let parse = |text: &str| terminal_cpp_completion_refusal(text, &escrow, false, None);
    assert_eq!(parse("").unwrap(), None);
    assert_eq!(parse(line).unwrap().unwrap()[2], 1000);
    assert!(parse(&line.replace("1000", "1001")).is_err());
    assert!(parse(&line.replace("configured_callback", "authored_receipt")).is_err());
    let rewind = r#"{"slug_test_cpp_completion_refusal":["rewind","visit_limit",1000,200]}"#;
    assert_eq!(parse(rewind).unwrap().unwrap()[0], "rewind");
    assert!(parse(&format!("{line}\n{line}")).is_err());
    assert!(terminal_cpp_completion_refusal(line, &escrow, true, None).is_err());
}

#[test]
fn terminal_cpp_completion_checks_both_prior_balances_and_exact_debits() {
    let escrow = json!([1000, 200]);
    let offer = |observation, prior| terminal_cpp_completion_budget(observation, prior, &escrow, 2_000_000);
    let exact = [[40, 300], [1000, 200], [3, 50]];
    let prior = Some((40, 300));
    assert_eq!(offer(None, None), Ok(None));
    assert_eq!(offer(Some(exact), prior), Ok(Some([[40, 300], [1000, 200], [3, 50]])));
    assert!(offer(Some(exact), Some((41, 300))).is_err());
    assert!(offer(Some(exact), Some((40, 301))).is_err());
    assert!(offer(Some(exact), None).is_err());
    assert!(offer(Some([[40, 300], [999, 200], [3, 50]]), prior).is_err());
    assert!(offer(Some([[40, 300], [1000, 199], [3, 50]]), prior).is_err());
    assert!(offer(Some([[40, 300], [1000, 200], [41, 50]]), prior).is_err());
    assert!(offer(Some([[40, 300], [1000, 200], [3, 301]]), prior).is_err());

    let line = r#"{"slug_test_cpp_completion_refusal":["primary","byte_limit",1003,250]}"#;
    assert!(terminal_cpp_completion_refusal(line, &escrow, false, None).is_err());
    assert!(terminal_cpp_completion_refusal(line, &escrow, false, Some([1003, 250])).is_ok());
    assert!(terminal_cpp_completion_refusal(line, &escrow, false, Some([1002, 250])).is_err());
    assert!(terminal_cpp_completion_refusal(line, &escrow, false, Some([1003, 249])).is_err());
}

fn terminal_cpp_completion(
    stderr: &str,
    fields: Option<&str>,
    legacy: &Value,
) -> Result<Option<Value>, &'static str> {
    const PREFIX: &str = r#"{"slug_aquery_cpp_completion":"#;
    const SHAPE: &str = "terminal_diagnostics_cpp_completion";
    let mut lines = stderr.lines().filter(|line| line.starts_with(PREFIX));
    let Some(line) = lines.next() else {
        return Ok(None);
    };
    if lines.next().is_some() || line.len() > 256 {
        return Err(SHAPE);
    }
    let envelope: Value = serde_json::from_str(line).map_err(|_| SHAPE)?;
    let row = &envelope["slug_aquery_cpp_completion"];
    let cohort = row["cohort"].as_u64().ok_or(SHAPE)?;
    let closed = row["legacy_closed"].as_u64().ok_or(SHAPE)?;
    let recovered = row["recovered"].as_u64().ok_or(SHAPE)?;
    let hash = row["fields_sha256"].as_str().ok_or(SHAPE)?;
    if !(1..=8192).contains(&cohort)
        || closed >= cohort
        || recovered != cohort - closed
        || legacy["primary"].as_u64() != Some(0)
        || legacy["queued"].as_u64() != Some(cohort)
        || legacy["closed"].as_u64() != Some(closed)
        || fields != Some(hash)
        || hash.len() != 64
        || !hash.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        || line != format!(
            concat!(
                r#"{{"slug_aquery_cpp_completion":{{"version":1,"cohort":{},"legacy_closed":{},"#,
                r#""recovered":{},"remaining":0,"fields_sha256":"{}"}}}}"#,
            ),
            cohort, closed, recovered, hash,
        )
    {
        return Err(SHAPE);
    }
    Ok(Some(row.clone()))
}

#[test]
fn terminal_cpp_completion_binds_final_fields_and_counts_only_unclosed_rows() {
    let hash = "cd".repeat(32);
    let line = |closed: u64, recovered: u64| format!(
        concat!(
            r#"{{"slug_aquery_cpp_completion":{{"version":1,"cohort":8,"legacy_closed":{},"#,
            r#""recovered":{},"remaining":0,"fields_sha256":"{}"}}}}"#,
        ),
        closed, recovered, hash,
    );
    let legacy = |closed| json!({"primary": 0, "queued": 8, "closed": closed});
    let parse = |text: &str, closed| terminal_cpp_completion(text, Some(&hash), &legacy(closed));
    assert_eq!(parse("", 0), Ok(None));
    assert_eq!(parse(&line(0, 8), 0).unwrap().unwrap()["remaining"], 0);
    let partial = line(3, 5);
    assert_eq!(parse(&partial, 3).unwrap().unwrap()["recovered"], 5);
    assert!(parse(&partial, 2).is_err());
    assert!(parse(&line(3, 8), 3).is_err());
    assert!(parse(&partial.replace(r#""remaining":0"#, r#""remaining":1"#), 3).is_err());
    assert!(parse(&format!("{partial}\n{partial}"), 3).is_err());
    assert!(terminal_cpp_completion(&partial, Some("wrong"), &legacy(3)).is_err());
}

fn terminal_rustc_recipe_work(
    stderr: &str,
    authored: Option<&str>,
    fields: Option<&str>,
    actions: Option<u64>,
    writer_used: Option<[u64; 2]>,
    visit_limit: u64,
) -> Result<Option<Value>, &'static str> {
    const KEY: &str = "slug_test_aquery_rustc_recipe_work";
    const PREFIX: &str = r#"{"slug_test_aquery_rustc_recipe_work":"#;
    const INVALID: &str = "terminal_diagnostics_rustc_recipe_work";
    let mut rows = stderr.lines().filter(|line| line.starts_with(PREFIX));
    let Some(line) = rows.next() else {
        return Ok(None);
    };
    if line.len() > 512 || rows.next().is_some() {
        return Err(INVALID);
    }
    let envelope: Value = serde_json::from_str(line).map_err(|_| INVALID)?;
    let row = &envelope[KEY];
    let [action, offered, spent, stage, outcome, body, authored_hash, fields_hash, writer] =
        row.as_array().map(Vec::as_slice).ok_or(INVALID)?
    else {
        return Err(INVALID);
    };
    let pools = |row: &Value| -> Result<[[u64; 2]; 2], &'static str> {
        let [literal, ordinary] = row.as_array().map(Vec::as_slice).ok_or(INVALID)? else {
            return Err(INVALID);
        };
        let parse = |row: &Value| -> Result<[u64; 2], &'static str> {
            let [visits, bytes] = row.as_array().map(Vec::as_slice).ok_or(INVALID)? else {
                return Err(INVALID);
            };
            Ok([
                visits.as_u64().filter(|&value| value <= visit_limit).ok_or(INVALID)?,
                bytes.as_u64().filter(|&value| value <= 64 << 20).ok_or(INVALID)?,
            ])
        };
        Ok([parse(literal)?, parse(ordinary)?])
    };
    let initial = pools(offered)?;
    let charged = pools(spent)?;
    let [used, headroom] = pools(writer)?;
    if Some(used) != writer_used {
        return Err(INVALID);
    }
    for (dimension, section_limit) in [visit_limit, 64 << 20].into_iter().enumerate() {
        if used[dimension] + headroom[dimension] > section_limit
            || initial[0][dimension] + initial[1][dimension] > headroom[dimension]
            || charged[0][dimension] > initial[0][dimension]
            || charged[1][dimension] > initial[1][dimension]
            || (charged[1][dimension] != 0 && charged[0][dimension] != initial[0][dimension])
        {
            return Err(INVALID);
        }
    }
    let stage = stage.as_str().ok_or(INVALID)?;
    let outcome = outcome.as_str().ok_or(INVALID)?;
    let valid = match stage {
        "prerequisites" => outcome == "unavailable" && charged == [[0; 2]; 2],
        "frozen_original" => outcome == "limit" && !body.is_null(),
        "unjoined_file_roles" => outcome == "body_observed" && charged != [[0; 2]; 2],
        "declaration" | "operand_collection" | "workspace_setup" | "operand_graph"
        | "file_producer" | "callback_owner" | "callback_source" => {
            matches!(outcome, "limit" | "unprojected" | "invalid")
        }
        _ => false,
    };
    if !valid
        || !action.as_u64().is_some_and(|ordinal| actions.is_some_and(|count| ordinal < count))
        || authored_hash.as_str().is_none() || authored_hash.as_str() != authored
        || fields_hash.as_str().is_none() || fields_hash.as_str() != fields
        || (!body.is_null()
            && !((stage == "operand_graph" && outcome == "unprojected" || stage == "frozen_original")
                && body.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 32
                    && s.bytes().all(|c| c.is_ascii_lowercase() || c == b'_'))))
        || line != format!("{{\"{KEY}\":{row}}}")
    {
        return Err(INVALID);
    }
    Ok(Some(row.clone()))
}

#[test]
fn terminal_rustc_recipe_work_requires_paid_balance_and_both_receipt_anchors() {
    let authored = "12".repeat(32);
    let fields = "34".repeat(32);
    let row = json!([274, [[5, 80], [10, 100]], [[5, 60], [2, 0]],
        "operand_graph", "unprojected", "depset", authored, fields, [[140, 2048], [15, 180]]]);
    let line = format!("{{\"slug_test_aquery_rustc_recipe_work\":{row}}}");
    let read = |line: &str| terminal_rustc_recipe_work(
        line, Some(&authored), Some(&fields), Some(275), Some([140, 2048]), 2_000_000,
    );
    assert_eq!(read(&line).unwrap(), Some(row));
    assert_eq!(read("").unwrap(), None);
    assert!(read(&line.replace("[[5,60],[2,0]]", "[[4,60],[2,0]]")).is_err());
    assert!(read(&line.replace("[[5,60],[2,0]]", "[[5,60],[11,0]]")).is_err());
    assert!(read(&line.replace("unprojected", "body_observed")).is_err());
    assert!(read(&line.replace("operand_graph", "frozen_original")
        .replace("unprojected", "limit").replace("depset", "prefix_replay")).is_ok());
    assert!(read(&line.replace("operand_graph", "frozen_original")
        .replace("unprojected", "limit").replace(r#""depset""#, "null")).is_err());
    assert!(read(&line.replace(&authored, &fields)).is_err());
    assert!(read(&line.replace("[140,2048]", "[141,2048]")).is_err());
    assert!(read(&line.replace("[15,180]", "[14,180]")).is_err());
    assert!(read(&line.replace("[15,180]", "[15,179]")).is_err());
    assert!(read(&line.replace("[15,180]", "[2000000,180]")).is_err());
    assert!(read(&format!("{line}\n{line}")).is_err());
}

fn terminal_rustc_authored_pool(
    stderr: &str,
    authored: Option<&str>,
) -> Result<Value, &'static str> {
    const PREFIX: &str = r#"{"slug_aquery_rustc_authored_pool":"#;
    const SHAPE: &str = "terminal_diagnostics_rustc_authored_pool";
    let mut lines = stderr.lines().filter(|line| line.starts_with(PREFIX));
    let Some(line) = lines.next() else {
        return Ok(Value::Null);
    };
    if lines.next().is_some() || line.len() > 256 {
        return Err(SHAPE);
    }
    let envelope: Value = serde_json::from_str(line).map_err(|_| SHAPE)?;
    let row = &envelope["slug_aquery_rustc_authored_pool"];
    let [visits, bytes] = dirname_binding_balance(&row["escrow"]).ok_or(SHAPE)?;
    let hash = row["authored_sha256"].as_str().ok_or(SHAPE)?;
    // Full literal calls save eight visits and 22 bytes. Other atoms save
    // two visits and seven bytes. Both counts must be nonnegative integers.
    let full_delta = (7 * (visits / 2)).checked_sub(bytes).ok_or(SHAPE)?;
    if visits == 0
        || visits % 2 != 0
        || full_delta % 6 != 0
        || full_delta / 6 > visits / 8
        || row["version"].as_u64() != Some(1)
        || authored != Some(hash)
        || hash.len() != 64
        || !hash
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        || line
            != format!(
                r#"{{"slug_aquery_rustc_authored_pool":{{"version":1,"escrow":[{},{}],"authored_sha256":"{}"}}}}"#,
                visits, bytes, hash,
            )
    {
        return Err(SHAPE);
    }
    Ok(row.clone())
}

#[test]
fn terminal_rustc_authored_pool_requires_exact_savings_and_authored_anchor() {
    let hash = "cd".repeat(32);
    let line = format!(
        r#"{{"slug_aquery_rustc_authored_pool":{{"version":1,"escrow":[10,29],"authored_sha256":"{hash}"}}}}"#
    );
    let parse = |line: &str| terminal_rustc_authored_pool(line, Some(&hash));
    assert_eq!(parse(&line).unwrap()["escrow"], json!([10, 29]));
    assert!(terminal_rustc_authored_pool(&line, Some("not this hash")).is_err());
    assert!(parse(&line.replace("[10,29]", "[10,30]")).is_err());
    assert!(parse(&format!("{line}\n{line}")).is_err());
    assert_eq!(parse("").unwrap(), Value::Null);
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
