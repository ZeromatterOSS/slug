//! Result and invalidation proof for the pinned Rust toolchain owner fixture.

use std::fs;

use slug_analysis_v2::ConfiguredRunfilesSupportActionView;
use slug_analysis_v2::ConfiguredSpawnActionView;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::ProviderId;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::ProviderOccurrence;

use super::*;
use crate::runtime::TerminalOutput;
use crate::runtime::capture_cquery_starlark_file;
use crate::runtime::format_cquery_starlark_file;
use crate::runtime::publish_cquery_starlark_file;

const PROVIDERS: &str = "@@rules_rust+//rust/private:providers.bzl";

fn provider_field<'a>(provider: &'a ProviderOccurrence, name: &str) -> AnalysisValueKind<'a> {
    provider
        .field(name)
        .unwrap_or_else(|| panic!("missing pinned provider field {name}"))
        .kind()
}

fn check_crate_info(analysis: &ConfiguredNodeResult, edition: &str) {
    let crate_id = ProviderId::new(PROVIDERS, "CrateInfo").unwrap();
    let crate_info = analysis
        .providers()
        .user(&crate_id)
        .expect("the pinned rules_rust CrateInfo");
    let AnalysisValueKind::Label(owner) = provider_field(crate_info, "owner") else {
        panic!("CrateInfo owner must be a label");
    };
    assert!(owner.bazel_natural_cmp(analysis.key().label()).is_eq());
    for (name, expected) in [("name", "probe"), ("type", "bin"), ("edition", edition)] {
        assert!(
            matches!(provider_field(crate_info, name), AnalysisValueKind::String(actual) if actual == expected),
            "CrateInfo {name} differs from the pinned fixture"
        );
    }
    for (name, expected) in [("root", "pkg/main.rs"), ("output", "pkg/probe")] {
        assert!(
            matches!(provider_field(crate_info, name), AnalysisValueKind::Artifact(actual) if actual.short_path() == expected),
            "CrateInfo {name} differs from the pinned fixture"
        );
    }

    let AnalysisValueKind::Depset(deps) = provider_field(crate_info, "deps") else {
        panic!("CrateInfo deps must be a depset");
    };
    let dep_variant = ProviderIdentity::user(ProviderId::new(PROVIDERS, "DepVariantInfo").unwrap());
    let crate_identity = ProviderIdentity::user(crate_id);
    let mut owners = Vec::new();
    for dep in deps.to_list() {
        let AnalysisValueKind::Provider(dep) = dep.kind() else {
            panic!("CrateInfo dependency must be a provider");
        };
        assert!(dep.identity() == &dep_variant);
        let dependency = match provider_field(dep, "crate_info") {
            AnalysisValueKind::None => continue,
            AnalysisValueKind::Provider(dependency) => dependency,
            _ => panic!("DepVariantInfo crate_info must be a provider or None"),
        };
        assert!(dependency.identity() == &crate_identity);
        let AnalysisValueKind::Label(owner) = provider_field(dependency, "owner") else {
            panic!("dependency CrateInfo owner must be a label");
        };
        owners.push(owner.to_string());
    }
    owners.sort_unstable();
    assert!(owners == ["@@//pkg:support"], "CrateInfo dependency owners");

    let AnalysisValueKind::Depset(data) = provider_field(crate_info, "data") else {
        panic!("CrateInfo data must be a depset");
    };
    let data = data.to_list();
    assert!(
        matches!(data.as_slice(), [file] if matches!(file.kind(), AnalysisValueKind::Artifact(file) if file.short_path() == "pkg/data.txt")),
        "CrateInfo data short paths"
    );
}

fn check_action_outputs([rustc, symlink_tree, runfiles_tree]: [&ConfiguredAction; 3]) {
    let rustc = ConfiguredSpawnActionView::from_configured_action(rustc).unwrap();
    assert!(
        rustc
            .spec()
            .outputs()
            .iter()
            .map(|output| output.root_relative_path())
            .eq(["pkg/probe"]),
        "Rustc output"
    );
    for (action, expected) in [
        (symlink_tree, "pkg/probe.runfiles/MANIFEST"),
        (runfiles_tree, "pkg/probe.runfiles"),
    ] {
        let action = ConfiguredRunfilesSupportActionView::from_configured_action(action).unwrap();
        assert!(
            action.output().root_relative_path() == expected,
            "runfiles output"
        );
    }
}

fn check_formatter(
    accepted: crate::runtime::AcceptedCommand<CqueryCommandTerminal>,
    (name, source): &(String, String),
    case: &str,
    edition: &str,
) {
    // The pinned Bazel crate_info rows captured in expected/oracle.json.
    let expected = format!(
        "label=@@//pkg:probe owner=@@//pkg:probe name=probe type=bin edition={edition} \
         root=pkg/main.rs output=pkg/probe deps=[\"@@//pkg:support\"] data=[\"pkg/data.txt\"]\n"
    );
    let mut formatter_exact = false;
    let projected = accepted.project(|terminal| {
        let evaluation = terminal.result.as_ref().as_ref().ok().unwrap();
        let output = format_cquery_starlark_file(evaluation, name, source);
        formatter_exact = output == TerminalOutput::new(0, expected.clone(), String::new());
        output
    });
    let (_terminal, exit_code, stdout, stderr) =
        publish_cquery_starlark_file(projected).into_parts();
    let exact = formatter_exact && exit_code == 0 && stdout == expected;
    let matched_digest = exact.then(|| hex::encode(sha2::Sha256::digest(stdout.as_bytes())));
    println!(
        "WP425_RUST_FORMATTER {case} {edition} exact={exact} exit={exit_code} stdout_bytes={} published_stderr_bytes={} matched_stdout_sha256={matched_digest:?}",
        stdout.len(),
        stderr.len(),
    );
    assert!(
        exact,
        "{case} formatter differs from the pinned Bazel CrateInfo row"
    );
}

#[test]
#[ignore = "four actual sequential Rust cqueries, each under native policy; staged sources and finite supervisor required"]
fn native_original_rust_toolchain_action_edition_comparison() {
    rust_edition_comparison(false);
}

#[test]
#[ignore = "four actual sequential Rust cqueries with metered formatting; staged sources and finite supervisor required"]
fn native_original_rust_toolchain_formatter_edition_comparison() {
    rust_edition_comparison(true);
}

#[test]
#[ignore = "one pinned Rust cquery with the existing source-only staged input JSON"]
fn native_original_rust_library_glob_reuses_selected_source_target_definitions() {
    let config_path = std::env::var_os("SLUG_NATIVE_RUST_INPUTS").expect("staged Rust inputs");
    let config = read_config(Path::new(&config_path)).unwrap();
    let staged = Path::new(config["workspace"].as_str().unwrap());
    verify_inputs(&config, staged);
    let owned = tempfile::tempdir().unwrap();
    let workspace = owned.path();
    for relative in OWNER_FILES {
        let destination = workspace.join(relative);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::copy(staged.join(relative), destination).unwrap();
    }
    verify_inputs(&config, workspace);

    // The original pinned rust_library performs glob(), analyzes each source
    // target and publishes the exact compile_data_targets field. This width
    // exceeds the required field codec's 256-member admission.
    const FILES: usize = 257;
    let build = workspace.join("pkg/BUILD.bazel");
    let initial = fs::read_to_string(&build).unwrap();
    let source = r#"srcs = ["lib.rs"],"#;
    assert_eq!(initial.matches(source).count(), 1);
    fs::write(
        &build,
        initial.replace(
            source,
            &format!("{source}\n    compile_data = glob([\"*.proof\"]),"),
        ),
    )
    .unwrap();
    for index in 0..FILES {
        fs::write(
            workspace.join(format!("pkg/row-{index:03}.proof")),
            "glob input\n",
        )
        .unwrap();
    }
    let resources = bank();
    let baseline = resources.snapshot().retained_bytes;
    let mut runtime =
        WorkspaceRuntime::new(workspace, crate::runtime::ProcessHostOwner::native()).unwrap();
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    let (mut root, inputs) = rust_cquery_request(&runtime, &config);
    root.expression = QueryExpression::parse("deps(//pkg:support, 1)").unwrap();
    root.roots = Arc::from([CqueryRootTarget {
        requested: Arc::from("//pkg:support"),
        canonical: CanonicalLabel::parse("@@//pkg:support").unwrap(),
    }]);
    root.literal_roots = Arc::from([(Arc::from("//pkg:support"), 0)]);
    root.include_implicit = false;
    let driven = runtime.drive_command(inputs, root).unwrap();
    let evaluation = driven
        .accepted
        .terminal_for_test()
        .result
        .as_ref()
        .as_ref()
        .unwrap();
    assert_eq!(
        evaluation
            .analyses()
            .filter(|analysis| {
                matches!(
                    analysis.kind(),
                    slug_analysis_v2::ConfiguredNodeKind::SourceFile
                ) && analysis.key().label().target().as_str().ends_with(".proof")
            })
            .count(),
        FILES
    );
    let stderr = evaluation.bootstrap_graph_receipt_stderr().unwrap();
    let row = stderr
        .lines()
        .find(|line| line.starts_with(r#"{"slug_graph_crate_source_targets":"#))
        .unwrap();
    let value: Value = serde_json::from_str(row).unwrap();
    assert_eq!(value["slug_graph_crate_source_targets"]["proved"], 1);
    assert_eq!(value["slug_graph_crate_source_targets"]["unprojected"], 0);
    assert_eq!(
        value["slug_graph_crate_source_targets"]["first_gates"],
        serde_json::json!({
            "not_attempted": 0,
            "writer_limit": 0,
            "original": 0,
            "shape": 0,
            "selected_file": 0,
        }),
    );
    drop(driven);
    let retired = runtime.dice.observe_processor_retirement();
    drop(runtime);
    retired
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("retire the DICE repository projections");
    let cleanup = resources.snapshot();
    assert_eq!(cleanup.native_fds, 0);
    assert_eq!(cleanup.backing_bytes, 0);
    assert_eq!(cleanup.retained_bytes, baseline);
}

#[test]
#[ignore = "one pinned Rust cquery using the existing staged input JSON"]
fn native_original_rust_library_reuses_complete_native_compile_data() {
    let config_path = std::env::var_os("SLUG_NATIVE_RUST_INPUTS").expect("staged Rust inputs");
    let config = read_config(Path::new(&config_path)).unwrap();
    let staged = Path::new(config["workspace"].as_str().unwrap());
    verify_inputs(&config, staged);
    let owned = tempfile::tempdir().unwrap();
    let workspace = owned.path();
    for relative in OWNER_FILES {
        let destination = workspace.join(relative);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::copy(staged.join(relative), destination).unwrap();
    }
    verify_inputs(&config, workspace);
    fs::write(
        workspace.join("pkg/receipt_default.bzl"),
        r#"
Unknown = provider(fields = ["value"])

def _input(ctx):
    providers = [DefaultInfo(files = depset([ctx.file.src]))]
    if ctx.attr.extra:
        providers.append(Unknown(value = True))
    if ctx.attr.extra_group:
        providers.append(OutputGroupInfo(extra = depset([ctx.file.src])))
    return providers

receipt_default = rule(implementation = _input, attrs = {
    "src": attr.label(allow_single_file = True, mandatory = True),
    "extra": attr.bool(),
    "extra_group": attr.bool(),
})
"#,
    )
    .unwrap();
    let build = workspace.join("pkg/BUILD.bazel");
    let original = fs::read_to_string(&build).unwrap();
    fs::write(&build, format!(r#"load("@rules_rust//rust:defs.bzl", _receipt_rust_library = "rust_library")
load(":receipt_default.bzl", "receipt_default")
{original}
receipt_default(name = "native_input", src = ":data.txt")
receipt_default(name = "unknown_input", src = ":data.txt", extra = True)
receipt_default(name = "group_input", src = ":data.txt", extra_group = True)
_receipt_rust_library(name = "receipt_exact", srcs = ["lib.rs"], compile_data = [":native_input"])
_receipt_rust_library(name = "receipt_unknown", srcs = ["lib.rs"], compile_data = [":unknown_input"])
_receipt_rust_library(name = "receipt_group", srcs = ["lib.rs"], compile_data = [":group_input"])
filegroup(name = "receipt_graph", srcs = [":receipt_exact", ":receipt_unknown", ":receipt_group"])
"#)).unwrap();
    let resources = bank();
    let baseline = resources.snapshot().retained_bytes;
    let mut runtime =
        WorkspaceRuntime::new(workspace, crate::runtime::ProcessHostOwner::native()).unwrap();
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    let (mut root, inputs) = rust_cquery_request(&runtime, &config);
    let label = "//pkg:receipt_graph";
    root.expression = QueryExpression::parse("deps(//pkg:receipt_graph, 3)").unwrap();
    root.roots = vec![CqueryRootTarget {
        requested: Arc::from(label),
        canonical: CanonicalLabel::parse("@@//pkg:receipt_graph").unwrap(),
    }]
    .into();
    root.literal_roots = [(Arc::from(label), 0)].into_iter().collect();
    root.include_implicit = false;
    let driven = runtime.drive_command(inputs, root).unwrap();
    let evaluation = driven
        .accepted
        .terminal_for_test()
        .result
        .as_ref()
        .as_ref()
        .unwrap();
    let stderr = evaluation.bootstrap_graph_receipt_stderr().unwrap();
    let row = stderr
        .lines()
        .find(|line| line.starts_with(r#"{"slug_graph_crate_source_targets":"#))
        .unwrap();
    let value: Value = serde_json::from_str(row).unwrap();
    let proof = &value["slug_graph_crate_source_targets"];
    assert_eq!(proof["proved"], 1, "{row}");
    assert_eq!(proof["unprojected"], 2, "{row}");
    assert_eq!(proof["first_gates"]["shape"], 2, "{row}");
    drop(driven);
    let retired = runtime.dice.observe_processor_retirement();
    drop(runtime);
    retired
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let cleanup = resources.snapshot();
    assert_eq!(cleanup.native_fds, 0);
    assert_eq!(cleanup.backing_bytes, 0);
    assert_eq!(cleanup.retained_bytes, baseline);
}

fn rust_edition_comparison(with_formatter: bool) {
    let config_path = std::env::var_os("SLUG_NATIVE_RUST_INPUTS").expect("staged Rust inputs");
    let config = read_config(Path::new(&config_path)).unwrap();
    let staged = Path::new(config["workspace"].as_str().unwrap());
    verify_inputs(&config, staged);

    // Mutate only the six-file test copy. Registry and distdir stay pinned.
    let owned = tempfile::tempdir().unwrap();
    let workspace = owned.path();
    for relative in OWNER_FILES {
        let destination = workspace.join(relative);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::copy(staged.join(relative), destination).unwrap();
    }
    verify_inputs(&config, workspace);
    let formatter = with_formatter.then(|| {
        capture_cquery_starlark_file(&workspace.join(FORMATTER_FILE))
            .expect("capture the verified original Rust formatter")
    });
    let module = workspace.join("MODULE.bazel");
    let edition_a = fs::read_to_string(&module).unwrap();
    let token = "edition = \"2024\"";
    assert_eq!(edition_a.matches(token).count(), 1);
    let edition_b = edition_a.replacen(token, "edition = \"2021\"", 1);

    let resources = bank();
    let baseline = resources.snapshot().retained_bytes;
    let mut runtime =
        WorkspaceRuntime::new(workspace, crate::runtime::ProcessHostOwner::native()).unwrap();
    #[cfg(feature = "native-probe-observer")]
    let profile = phase_profile::InstalledProfile::attach(&mut runtime).unwrap();
    runtime
        .enable_general_repository_workspaces_for_test(resources.clone(), limits())
        .unwrap();
    let (root, inputs) = rust_cquery_request(&runtime, &config);
    let mut initial: Option<[ConfiguredAction; 3]> = None;
    for (case, edition, replacement) in [
        ("initial", "2024", None),
        ("warm", "2024", None),
        ("changed", "2021", Some(edition_b.as_str())),
        ("restored", "2024", Some(edition_a.as_str())),
    ] {
        if let Some(replacement) = replacement {
            fs::write(&module, replacement).unwrap();
        }
        let trace = Arc::new(Mutex::new(Trace::default()));
        let before = resources.snapshot();
        let before_claims = runtime
            .repository_materializer
            .claim_inventory_for_test()
            .unwrap_or_default();
        let driven = match runtime.drive_command(
            inputs.clone(),
            ObservedCquery {
                inner: root.clone(),
                trace: trace.clone(),
            },
        ) {
            Ok(driven) => driven,
            Err(error) => {
                let stage = runtime.native_demand_sessions.workspace_stage();
                let after = resources.snapshot();
                let after_claims = runtime
                    .repository_materializer
                    .claim_inventory_for_test()
                    .unwrap_or_default();
                let (computes, attempt, operations) = {
                    let trace = trace.lock().unwrap();
                    let event = trace
                        .events
                        .iter()
                        .rev()
                        .find(|event| event["event"] == "progress_refused");
                    let operations = event
                        .and_then(|event| event["needs"]["operations"].as_array())
                        .into_iter()
                        .flatten()
                        .filter_map(|row| row["kind"].as_str())
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    (
                        trace.computes,
                        event.and_then(|event| event["attempt"].as_u64()),
                        operations,
                    )
                };
                // Retirement and rollback are part of the gate even on refusal.
                drop(initial);
                drop(runtime);
                let cleanup = resources.snapshot();
                println!(
                    "WP425_RUST_EDITION {case} {edition} refused {stage} computes={computes} attempt={attempt:?} operations={operations:?} error={} before={before:?} after={after:?} cleanup={cleanup:?}",
                    native_error(&error)
                );
                #[cfg(feature = "native-probe-observer")]
                {
                    let (_, progress) = profile.finish();
                    println!(
                        "WP425_RUST_BANK_REFUSAL {}",
                        json!({
                            "retained": progress["last_retained_admission_refusal"],
                            "backing": progress["last_backing_admission_refusal"],
                            "source_inventory": progress["last_source_bootstrap_backing_inventory"],
                            "closed_quotas": progress["closed_archive_quotas"],
                        })
                    );
                }
                assert_eq!(cleanup.native_fds, 0);
                assert_eq!(cleanup.backing_bytes, 0);
                assert_eq!(cleanup.retained_bytes, baseline);
                assert_eq!(after.native_fds, before.native_fds);
                assert_eq!(after.backing_bytes, before.backing_bytes);
                println!(
                    "WP425_RUST_CLAIM_ROLLBACK before={before_claims:?} after={after_claims:?}"
                );
                let mut before_controls = before_claims.domain_bytes;
                let mut after_controls = after_claims.domain_bytes;
                for (before, after) in [
                    (before_claims.general, after_claims.general),
                    (before_claims.source, after_claims.source),
                ] {
                    assert_eq!((before.dead_rows, after.dead_rows), (0, 0));
                    assert_eq!(before.live_rows, after.live_rows);
                    assert_eq!(before.live_row_bytes, after.live_row_bytes);
                    before_controls += before.capacity_bytes;
                    after_controls += after.capacity_bytes;
                }
                assert_eq!(
                    after.retained_bytes.checked_sub(after_controls).unwrap(),
                    before.retained_bytes.checked_sub(before_controls).unwrap(),
                );
                panic!("{case} command failed");
            }
        };
        let evaluation = driven
            .accepted
            .terminal_for_test()
            .result
            .as_ref()
            .as_ref()
            .unwrap_or_else(|error| panic!("{case} terminal failed: {}", terminal_leaf(error)));
        assert_eq!(
            rust_probe_projection(evaluation, edition),
            Some(expected_rust_probe_projection()),
            "{case} action projection"
        );
        let analysis = evaluation.analyses().next().unwrap();
        check_crate_info(analysis, edition);
        let selected = rust_probe_actions(analysis).collect::<Vec<_>>();
        let actions: [&ConfiguredAction; 3] = selected.try_into().expect("three selected actions");
        check_action_outputs(actions);
        if let Some(initial) = &initial {
            for (index, (action, original)) in actions.into_iter().zip(initial).enumerate() {
                if edition == "2021" {
                    // The wider configured context also holds ToolchainInfo.
                    // Compare actual payloads across the changed edition.
                    assert!(
                        (**action == **original) == (index != 0),
                        "{case} {} payload identity",
                        action.mnemonic()
                    );
                } else {
                    assert!(action == original, "{case} {} identity", action.mnemonic());
                }
            }
        } else {
            initial = Some(actions.map(Clone::clone));
        }
        let attempts = driven.attempts;
        if let Some(formatter) = &formatter {
            check_formatter(driven.accepted, formatter, case, edition);
        } else {
            drop(driven);
        }
        let expected_module = if edition == "2021" {
            &edition_b
        } else {
            &edition_a
        };
        assert!(fs::read(&module).unwrap() == expected_module.as_bytes());
        for relative in OWNER_FILES
            .into_iter()
            .filter(|path| *path != "MODULE.bazel")
        {
            assert!(
                fs::read(workspace.join(relative)).unwrap()
                    == fs::read(staged.join(relative)).unwrap()
            );
        }
        println!(
            "WP425_RUST_EDITION {case} {edition} accepted attempts={attempts} bank={:?}",
            resources.snapshot()
        );
    }

    verify_inputs(&config, workspace);
    verify_inputs(&config, staged);
    drop(initial);
    drop(runtime);
    let snapshot = resources.snapshot();
    assert_eq!(snapshot.native_fds, 0);
    assert_eq!(snapshot.backing_bytes, 0);
    assert_eq!(snapshot.retained_bytes, baseline);
    #[cfg(feature = "native-probe-observer")]
    {
        let (_, progress) = profile.finish();
        println!(
            "WP425_RUST_SEALED_QUOTAS {}",
            progress["closed_archive_quotas"]
        );
    }
}
