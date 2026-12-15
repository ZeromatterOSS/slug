use std::fs::OpenOptions;
use std::io::Read;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use slug_core_v2::runtime::InstalledBuildQualification;
use slug_core_v2::runtime::RequestedActionResult;
use slug_reapi_v2::ActionChainRemoteResult;
use slug_reapi_v2::ReapiDigest;

use super::*;

const LALRPOP_TARGET: &str = "//starlark-rust/starlark_syntax:starlark_syntax";
const SLUG_TARGET: &str = "//app/slug_cli_v2:slug";
const GENERATED: &str = "starlark-rust/starlark_syntax/build_script.out_dir";
const GRAMMAR: &str = "starlark-rust/starlark_syntax/src/syntax/grammar.lalrpop";

type InstalledBuildResult = RequestedActionResult<ActionChainRemoteResult>;

fn pinned_image(path_env: &str, digest_env: &str, max_bytes: u64) -> (Vec<u8>, ReapiDigest) {
    let name = std::env::var_os(path_env).unwrap_or_else(|| panic!("set {path_env}"));
    let expected = ReapiDigest::parse(
        &std::env::var(digest_env).unwrap_or_else(|_| panic!("set {digest_env}")),
    )
    .unwrap();
    assert!((1..=max_bytes).contains(&expected.size_bytes()));
    let path = Path::new(&name);
    assert!(path.is_absolute());
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .unwrap();
    let metadata = file.metadata().unwrap();
    assert!(metadata.is_file());
    assert_eq!(expected.size_bytes(), metadata.len());
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(metadata.len() + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    expected
        .verify_bytes(&bytes)
        .unwrap_or_else(|_| panic!("image differs from {digest_env}"));
    (bytes, expected)
}

fn qualification_remote(args: &[String]) -> RemoteConfig {
    let remote =
        RemoteConfig::from_args(&args.iter().map(String::as_str).collect::<Vec<_>>()).unwrap();
    let address: SocketAddr = remote
        .executor
        .as_deref()
        .and_then(|endpoint| endpoint.strip_prefix("grpc://"))
        .expect("set a supervised loopback NativeLink executor")
        .parse()
        .unwrap();
    assert!(address.ip().is_loopback() && address.port() != 0);
    assert_eq!(remote.cache, remote.executor);
    assert!(remote.instance_name.is_none() && remote.headers.is_empty());
    remote
}

fn pinned_native_transport(remote: RemoteConfig) -> (ActionChainReapiTransport, ReapiDigest) {
    let (bytes, digest) = pinned_image(
        "SLUG_V2_NATIVE_SUPPORT_WORKER",
        "SLUG_V2_NATIVE_SUPPORT_WORKER_DIGEST",
        2 * 1024 * 1024,
    );
    (
        ActionChainReapiTransport::with_native_support_worker(remote, bytes, &digest).unwrap(),
        digest,
    )
}

#[test]
#[ignore = "requires the locked installed fixture and a fresh verifying NativeLink"]
fn installed_lalrpop_build_executes_generated_tree_and_rustc() {
    qualify_installed_build(InstalledBuildQualification::StarlarkSyntax, false);
}

#[test]
#[ignore = "requires the locked installed fixture, pinned native support worker, and fresh verifying NativeLink"]
fn installed_lalrpop_build_executes_every_step_with_native_support_worker() {
    qualify_installed_build(InstalledBuildQualification::StarlarkSyntax, true);
}

#[test]
#[ignore = "requires the locked installed fixture, pinned native support worker, and fresh verifying NativeLink"]
fn installed_slug_build_executes_every_step_and_publishes_executable() {
    qualify_installed_build(InstalledBuildQualification::Slug, true);
}

fn qualify_installed_build(target: InstalledBuildQualification, use_native_worker: bool) {
    let target_pattern = match target {
        InstalledBuildQualification::StarlarkSyntax => LALRPOP_TARGET,
        InstalledBuildQualification::Slug => SLUG_TARGET,
    };
    let workspace = std::env::current_dir().unwrap();
    let args =
        std::env::var("SLUG_INSTALLED_BUILD_ARGUMENTS").expect("set fixture Build arguments");
    let mut args: Vec<String> =
        serde_json::from_str(&args).expect("invalid fixture Build arguments");
    args.push(target_pattern.to_owned());
    let request = BuildRequest::parse_at_workspace(&args, &workspace).unwrap();
    assert_eq!(request.targets.len(), 1);
    assert!(matches!(request.registry_urls.as_slice(), [url] if url.starts_with("file:///")));
    let archives = ArchiveDistdirPolicy::from_request_with_cache(
        &workspace,
        &request.distdirs,
        request.repository_cache.as_deref(),
    )
    .unwrap();
    let repository_environment =
        super::super::repository_environment::capture_repository_environment_from(
            &workspace,
            &request.repository_environment_overrides,
            [],
        )
        .unwrap();
    let remote = qualification_remote(&args);
    let (transport, worker_digest) = if use_native_worker {
        let (transport, digest) = pinned_native_transport(remote);
        (transport, Some(digest))
    } else {
        (ActionChainReapiTransport::new(remote).unwrap(), None)
    };
    let (helper, _) = pinned_image(
        "SLUG_INSTALLED_BUILD_HELPER",
        "SLUG_INSTALLED_BUILD_HELPER_DIGEST",
        1024 * 1024,
    );
    let runtime = RuntimeStartup::Installed {
        helper: Box::leak(helper.into_boxed_slice()),
        assets: super::super::InstalledAssets::Repository {
            admission: Some(include_bytes!(env!("SLUG_CQUERY_ADMISSION_FILE"))),
        },
    }
    .new_runtime(&workspace)
    .unwrap();
    let accepted = runtime
        .qualify_installed_build(
            target,
            request.bzlmod_policy,
            normalize_bzlmod_environment_value(None).unwrap(),
            request.lockfile_mode,
            &request.registry_urls,
            repository_environment,
            request.configuration_overlay,
            archives,
            &transport,
        )
        .unwrap_or_else(|error| panic!("installed Build preparation: {error}"));
    let published = accepted
        .project(|result| {
            let result = result
                .as_ref()
                .unwrap_or_else(|error| panic!("installed Build execution: {error}"));
            if target == InstalledBuildQualification::Slug {
                let remote_count = verify_remote_steps(result, worker_digest.as_ref(), target);
                verify_slug_result(result, remote_count);
                return TerminalOutput::new(0, String::new(), String::new());
            }
            let plan = result.inputs().plan().unwrap();
            let steps = plan.actions();
            let (producer, step) = steps
                .iter()
                .enumerate()
                .find(|(_, step)| {
                    step.action().mnemonic() == "CargoBuildScriptRun"
                        && step
                            .action()
                            .outputs()
                            .iter()
                            .any(|output| output.root_relative_path() == GENERATED)
                        && step.inputs().iter().any(|input| {
                            input.producer().is_none() && input.artifact().path() == GRAMMAR
                        })
                })
                .expect("missing LALRPOP generation from the declared grammar source");
            let tree = step
                .action()
                .outputs()
                .iter()
                .find(|output| output.root_relative_path() == GENERATED)
                .unwrap();
            let mut consumers = steps.iter().enumerate().filter(|(_, step)| {
                let owner = step.action().context().owner();
                step.action().mnemonic() == "Rustc"
                    && owner.label().package().repo().is_root()
                    && owner.label().package().package().as_str() == "starlark-rust/starlark_syntax"
                    && owner.label().target().as_str() == "starlark_syntax"
                    && owner.configuration()
                        == steps[producer].action().context().owner().configuration()
                    && step.action().outputs().iter().any(|output| {
                        Path::new(output.path())
                            .extension()
                            .is_some_and(|extension| extension == "rlib")
                    })
                    && step.inputs().iter().any(|input| {
                        input.producer() == Some(producer) && input.artifact().path() == tree.path()
                    })
            });
            let (consumer, _) = consumers
                .next()
                .expect("missing Rustc consuming the actual LALRPOP tree");
            assert!(
                consumers.next().is_none(),
                "ambiguous LALRPOP Rustc consumer"
            );
            let remote_count = verify_remote_steps(result, worker_digest.as_ref(), target);
            let outcomes = result.output().expect("missing worker results").results();
            let generation = outcomes[producer]
                .remote()
                .expect("generation must cross REAPI");
            let rustc = outcomes[consumer].remote().expect("Rustc must cross REAPI");
            for remote in [generation, rustc] {
                assert_eq!(remote.evidence.ac_misses, 1);
                assert_eq!(remote.evidence.ac_hits, 0);
                assert_eq!(remote.evidence.reapi_actions, 1);
            }
            let generated = generation
                .result
                .output_directories()
                .iter()
                .find(|directory| directory.path() == tree.path())
                .expect("worker omitted the generated output tree");
            assert!(generated.files().iter().any(|file| {
                file.path() == "syntax/grammar.rs" && file.digest().size_bytes() > 0
            }));
            let published = result
                .published_outputs()
                .iter()
                .find(|group| group.action_index() == consumer)
                .expect("Rustc selected output was not published")
                .outputs();
            assert!(published.outputs().iter().any(|output| {
                let path = published.root().join(output.root_relative_path());
                path.extension()
                    .is_some_and(|extension| extension == "rlib")
                    && path
                        .symlink_metadata()
                        .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
            }));
            eprintln!(
                "INSTALLED_LALRPOP_BUILD planned={} remote={} generator={} rustc={} tree={}",
                steps.len(),
                remote_count,
                generation.action_digest,
                rustc.action_digest,
                generated.tree_digest(),
            );
            TerminalOutput::new(0, String::new(), String::new())
        })
        .publish();
    assert_eq!(published.into_parts().1, 0);
}

fn verify_remote_steps(
    result: &InstalledBuildResult,
    worker_digest: Option<&ReapiDigest>,
    target: InstalledBuildQualification,
) -> usize {
    let plan = result.inputs().plan().unwrap();
    let steps = plan.actions();
    let outcomes = result.output().expect("missing worker results").results();
    assert_eq!(steps.len(), outcomes.len());
    if let Some(worker_digest) = worker_digest {
        let mut worker_actions = 0;
        let mut worker_uploads = 0;
        let mut misses = 0;
        for (index, (step, outcome)) in steps.iter().zip(outcomes).enumerate() {
            let action = step.action();
            let receipt = outcome.worker_receipt().unwrap_or_else(|| {
                panic!("step {index} {} has no REAPI receipt", action.mnemonic())
            });
            let evidence = &receipt.evidence;
            assert_eq!(evidence.executor_boundary, "reapi");
            assert_eq!(evidence.reapi_actions, 1);
            assert_eq!(evidence.direct_local_actions, 0);
            assert_eq!(evidence.ac_hits + evidence.ac_misses, 1);
            misses += evidence.ac_misses;
            if action.runfiles_support_spec().is_some()
                || action.symlink_spec().is_some()
                || action.solib_symlink_spec().is_some()
            {
                assert_eq!(
                    receipt.platform_properties["slug-native-support-abi"],
                    "linux-x86_64-v1",
                    "step {index} {}",
                    action.mnemonic(),
                );
                worker_actions += 1;
                worker_uploads += evidence
                    .uploaded_digests
                    .iter()
                    .filter(|digest| *digest == worker_digest)
                    .count();
            }
        }
        assert!(worker_actions > 0);
        assert_eq!(worker_uploads, 1);
        let marker = match target {
            InstalledBuildQualification::StarlarkSyntax => "INSTALLED_LALRPOP_NATIVE_SUPPORT",
            InstalledBuildQualification::Slug => "INSTALLED_SLUG_NATIVE_SUPPORT",
        };
        eprintln!("{marker} worker={worker_digest} actions={worker_actions} ac_misses={misses}");
        outcomes.len()
    } else {
        outcomes
            .iter()
            .filter(|outcome| outcome.remote().is_some())
            .count()
    }
}

fn verify_slug_result(result: &InstalledBuildResult, remote_count: usize) {
    const SLUG_OUTPUT: &str = "app/slug_cli_v2/slug";
    const MAX_EXECUTABLE_BYTES: u64 = 256 * 1024 * 1024;

    let plan = result.inputs().plan().unwrap();
    let steps = plan.actions();
    let mut binaries = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| {
            let action = step.action();
            let owner = action.context().owner().label();
            action.mnemonic() == "Rustc"
                && owner.package().repo().is_root()
                && owner.package().package().as_str() == "app/slug_cli_v2"
                && owner.target().as_str() == "slug"
        })
        .flat_map(|(index, step)| {
            step.action()
                .outputs()
                .iter()
                .filter(|output| output.root_relative_path() == SLUG_OUTPUT)
                .map(move |output| (index, output))
        });
    let (index, output) = binaries
        .next()
        .expect("missing the exact Slug Rustc output");
    assert!(binaries.next().is_none(), "ambiguous Slug Rustc output");

    let rustc = result.output().unwrap().results()[index]
        .remote()
        .expect("Slug Rustc must cross REAPI");
    assert_eq!(rustc.evidence.ac_misses, 1);
    assert_eq!(rustc.evidence.ac_hits, 0);
    let expected = rustc
        .result
        .output_files()
        .iter()
        .find(|file| file.path() == output.path())
        .expect("worker omitted the declared Slug executable");
    assert!(expected.is_executable());
    let digest = expected.digest();
    let size = digest.size_bytes();
    assert!((64..=MAX_EXECUTABLE_BYTES).contains(&size));

    let published = result
        .published_outputs()
        .iter()
        .find(|group| group.action_index() == index && group.outputs().outputs().contains(output))
        .expect("the requested Slug executable was not published")
        .outputs();
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(published.root().join(SLUG_OUTPUT))
        .unwrap();
    let metadata = file.metadata().unwrap();
    assert!(metadata.is_file() && metadata.permissions().mode() & 0o100 != 0);
    assert_eq!(metadata.len(), size);
    let mut bytes = vec![0; usize::try_from(size).unwrap()];
    file.read_exact(&mut bytes).unwrap();
    assert_eq!(file.read(&mut [0]).unwrap(), 0);
    digest
        .verify_bytes(&bytes)
        .expect("published Slug differs from the verified REAPI result");
    assert_eq!(&bytes[..7], b"\x7fELF\x02\x01\x01");
    assert!(matches!(&bytes[16..20], [2 | 3, 0, 62, 0]));
    eprintln!(
        "INSTALLED_SLUG_BUILD planned={} remote={remote_count} rustc={} executable={digest}",
        steps.len(),
        rustc.action_digest,
    );
}

/// This reports an independently executed prerequisite closure. Its local
/// ordinals do not identify positions from the historical full build.
#[test]
#[ignore = "requires the protected installed bootstrap profile and fresh verifying NativeLink"]
fn installed_bootstrap_replays_selected_producer() {
    replay_selected_producer(false);
}

#[test]
#[ignore = "requires the protected bootstrap volatile-basename profile and fresh verifying NativeLink"]
fn installed_bootstrap_excludes_rustix_volatile_probe() {
    replay_selected_producer(true);
}

const RUSTIX_OWNER: &str = "@@rules_rust++crate+slug_crates__rustix-1.1.4//:rustix";
const RUSTIX_BUILD_SCRIPT: &str = "@@rules_rust++crate+slug_crates__rustix-1.1.4//:_bs";
const RUSTIX_PRIMARY: &str =
    "external/rules_rust++crate+slug_crates__rustix-1.1.4/librustix-2329616618.rlib";

fn replay_selected_producer(exclude_probe: bool) {
    use serde_json::json;
    use slug_core_v2::runtime::WorkspaceRuntime;

    const MAX_ACTIONS: usize = 4_096;
    const MAX_INPUTS: usize = 4_096;
    const MAX_PATH: usize = 4_096;
    const MAX_INPUT_PATH_BYTES: usize = 128 << 10;
    const MAX_RECEIPT_BYTES: usize = 512 << 10;

    let expected_digest = (!exclude_probe).then(|| {
        let expected = std::env::var("SLUG_BOOTSTRAP_PRODUCER_SHA256")
            .expect("set the exact bootstrap producer SHA-256");
        assert!(
            ReapiDigest::new(&expected, 0).is_ok(),
            "invalid producer SHA-256"
        );
        std::array::from_fn(|i| u8::from_str_radix(&expected[2 * i..2 * i + 2], 16).unwrap())
    });
    let requested_tree_leaf = std::env::var("SLUG_BOOTSTRAP_SELECTED_TREE_LEAF").ok();
    if let Some(name) = &requested_tree_leaf {
        assert!(!name.is_empty() && name.len() <= 256);
        assert!(name != "." && name != ".." && !name.contains(['/', '\0']));
    }
    let workspace = std::env::current_dir().unwrap();
    let args =
        std::env::var("SLUG_INSTALLED_BUILD_ARGUMENTS").expect("set fixture Build arguments");
    assert!(
        args.len() <= 32 << 10,
        "fixture Build arguments exceed their bound"
    );
    let mut args: Vec<String> =
        serde_json::from_str(&args).expect("invalid fixture Build arguments");
    for flag in [
        "--//app/slug_cli_v2:bootstrap_release=true",
        "--//app/slug_cli_v2:bootstrap_admission=@platforms//slug_bootstrap_profile:admission.tsv",
        "--//app/slug_cli_v2:bootstrap_worker_pin=@platforms//slug_bootstrap_profile:worker.digest",
        "--compilation_mode=opt",
        "--@rules_rust//rust/toolchain/channel=nightly",
        "--lockfile_mode=off",
    ] {
        assert!(
            args.iter().any(|arg| arg == flag),
            "missing protected Build flag {flag}"
        );
    }
    args.push(SLUG_TARGET.to_owned());
    let request = BuildRequest::parse_at_workspace(&args, &workspace).unwrap();
    assert_eq!(request.targets.len(), 1);
    assert!(matches!(request.registry_urls.as_slice(), [overlay, base]
        if overlay != base && overlay.starts_with("file:///") && base.starts_with("file:///")));
    assert!(request.repository_cache.is_some() && !request.distdirs.is_empty());
    let archives = ArchiveDistdirPolicy::from_request_with_cache(
        &workspace,
        &request.distdirs,
        request.repository_cache.as_deref(),
    )
    .unwrap();
    let repository_environment =
        super::super::repository_environment::capture_repository_environment(
            &workspace,
            &request.repository_environment_overrides,
        )
        .unwrap();
    let environment_value = capture_bzlmod_allow_yanked_versions().unwrap();
    let environment_policy =
        normalize_bzlmod_environment_value(environment_value.as_deref()).unwrap();
    let (transport, worker_digest) = pinned_native_transport(qualification_remote(&args));
    let (helper, _) = pinned_image(
        "SLUG_INSTALLED_BUILD_HELPER",
        "SLUG_INSTALLED_BUILD_HELPER_DIGEST",
        1024 * 1024,
    );
    let runtime = WorkspaceRuntime::new_for_installed_bootstrap_daemon(
        &workspace,
        Box::leak(helper.into_boxed_slice()),
        include_bytes!(env!("SLUG_CQUERY_ADMISSION_FILE")),
    )
    .unwrap();
    let accepted = match expected_digest {
        Some(expected) => runtime.qualify_installed_bootstrap_producer(
            expected,
            request.bzlmod_policy,
            environment_policy,
            request.lockfile_mode,
            &request.registry_urls,
            repository_environment,
            request.configuration_overlay,
            archives,
            &transport,
        ),
        None => runtime.qualify_installed_bootstrap_exec_rustc(
            RUSTIX_OWNER,
            0,
            RUSTIX_PRIMARY,
            request.bzlmod_policy,
            environment_policy,
            request.lockfile_mode,
            &request.registry_urls,
            repository_environment,
            request.configuration_overlay,
            archives,
            &transport,
        ),
    }
    .unwrap_or_else(|error| panic!("selected bootstrap producer replay failed: {error}"));
    let (_, code, receipt, _) = accepted
        .project(|result| {
            assert!(result.published_outputs().is_none());
            let plan = result.inputs().plan().unwrap();
            assert!(plan.requested().is_none());
            let steps = plan.actions();
            let outcomes = result.output().results();
            assert!((1..=MAX_ACTIONS).contains(&steps.len()));
            assert_eq!(outcomes.len(), steps.len());
            let selected_ordinal = steps.len() - 1;
            let step = &steps[selected_ordinal];
            let current_digest = step.bootstrap_producer_sha256().unwrap();
            let legacy_format = expected_digest.is_some_and(|expected| expected != current_digest);
            let selected_digest = if legacy_format {
                step.bootstrap_producer_sha256_for_diagnostic(true).unwrap()
            } else {
                current_digest
            };
            if let Some(expected) = expected_digest {
                assert_eq!(selected_digest, expected);
            }
            assert!(std::ptr::eq(
                result.output().selected().unwrap(),
                &outcomes[selected_ordinal]
            ));

            let mut action_digests = Vec::with_capacity(steps.len());
            let mut producer_digests = Vec::with_capacity(steps.len());
            let mut worker_actions = 0;
            let mut worker_uploads = 0;
            for (index, (step, outcome)) in steps.iter().zip(outcomes).enumerate() {
                let remote = outcome
                    .worker_receipt()
                    .unwrap_or_else(|| panic!("step {index} has no REAPI receipt"));
                let evidence = &remote.evidence;
                assert_eq!(evidence.executor_boundary, "reapi");
                assert_eq!(evidence.reapi_actions, 1);
                assert_eq!(evidence.direct_local_actions, 0);
                assert_eq!(evidence.ac_hits, 0);
                assert_eq!(evidence.ac_misses, 1);
                let action = step.action();
                if action.runfiles_support_spec().is_some()
                    || action.symlink_spec().is_some()
                    || action.solib_symlink_spec().is_some()
                {
                    worker_actions += 1;
                    assert_eq!(
                        remote.platform_properties["slug-native-support-abi"],
                        "linux-x86_64-v1"
                    );
                    worker_uploads += evidence
                        .uploaded_digests
                        .iter()
                        .filter(|digest| *digest == &worker_digest)
                        .count();
                }
                action_digests.push(remote.action_digest.to_string());
                producer_digests.push(producer_hex(
                    step.bootstrap_producer_sha256_for_diagnostic(legacy_format).unwrap(),
                ));
            }
            assert_eq!(worker_uploads, usize::from(worker_actions != 0));

            let action = step.action();
            let owner = action.context().owner();
            let label = owner.label().to_string();
            let remote = outcomes[selected_ordinal]
                .remote()
                .expect("Rustc has no remote output proof");
            let files = remote.result.output_files();
            assert_eq!(action.mnemonic(), "Rustc");
            assert!(label.len() <= MAX_PATH);
            assert!((1..=64).contains(&action.outputs().len()));
            assert_eq!(files.len(), action.outputs().len());
            assert!(remote.result.output_directories().is_empty());
            let outputs = action
                .outputs()
                .iter()
                .map(|output| {
                    assert!(output.path().len() <= MAX_PATH);
                    let file = files
                        .iter()
                        .find(|file| file.path() == output.path())
                        .expect("missing declared Rustc output");
                    json!({"path": output.path(), "kind": format!("{:?}", output.kind()),
                "metadata": format!("{:?}", output.metadata()),
                "digest": file.digest().to_string(), "executable": file.is_executable()})
                })
                .collect::<Vec<_>>();
            assert!(step.inputs().len() <= MAX_INPUTS);
            let mut path_bytes = 0;
            let inputs = step
                .inputs()
                .iter()
                .map(|input| {
                    let path = input.artifact().path();
                    path_bytes += path.len();
                    assert!(path.len() <= MAX_PATH && path_bytes <= MAX_INPUT_PATH_BYTES);
                    assert!(
                        input
                            .producer()
                            .is_none_or(|producer| producer < selected_ordinal)
                    );
                    let producer_output_leaf = requested_tree_leaf.as_deref().zip(input.producer())
                        .and_then(|(name, index)| {
                            let remote = outcomes[index].remote()?;
                            let tree = remote.result.output_directories().iter()
                                .find(|tree| tree.path() == path)?;
                            let file = tree.files().iter().find(|file| file.path() == name)?;
                            Some(json!({"path": name, "digest": file.digest().to_string(),
                                "executable": file.is_executable(), "tree_digest": tree.tree_digest().to_string()}))
                        });
                    json!({"path": path, "producer": input.producer(), "producer_output_leaf": producer_output_leaf})
                })
                .collect::<Vec<_>>();
            let rustix_probe = exclude_probe.then(|| {
                assert_eq!(label, RUSTIX_OWNER);
                assert_eq!(step.bootstrap_owner_ordinal(), 0);
                assert_eq!(format!("{:?}", owner.configuration().kind()), "Exec");
                assert_eq!(action.outputs().iter().filter(|output|
                    output.root_relative_path() == RUSTIX_PRIMARY).count(), 1);
                rustix_probe_exclusion(step, steps, outcomes)
            });
            let mut receipt = json!({
                "producer_sha256": producer_hex(selected_digest), "selected_ordinal": selected_ordinal,
                "action_digests": action_digests, "producer_digests": producer_digests,
                "owner": label, "owner_ordinal": step.bootstrap_owner_ordinal(),
                "configuration_kind": format!("{:?}", owner.configuration().kind()),
                "mnemonic": action.mnemonic(), "outputs": outputs, "inputs": inputs,
                "ac_misses": steps.len(), "direct_local_actions": 0,
            });
            if let Some(probe) = rustix_probe {
                receipt["rustix_probe_exclusion"] = probe;
            }
            let receipt = receipt.to_string();
            assert!(receipt.len() <= MAX_RECEIPT_BYTES);
            TerminalOutput::new(0, receipt, String::new())
        })
        .publish()
        .into_parts();
    assert_eq!(code, 0);
    println!("\nSLUG_BOOTSTRAP_SELECTED_PRODUCER {receipt}");
}

fn producer_hex(digest: [u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut output = String::with_capacity(64);
    for byte in digest {
        write!(output, "{byte:02x}").unwrap();
    }
    output
}

fn rustix_probe_exclusion(
    selected: &slug_core_v2::runtime::PlannedAction,
    steps: &[slug_core_v2::runtime::PlannedAction],
    outcomes: &[slug_reapi_v2::ActionChainStepResult],
) -> serde_json::Value {
    use serde_json::json;

    const VOLATILE: &str = "config.log:config.log.old:config.status:Makefile:Makefile.config:config.cache:commit_hash:rustix_test_can_compile";
    let selected_output = selected
        .action()
        .outputs()
        .iter()
        .find(|output| output.root_relative_path() == RUSTIX_PRIMARY)
        .expect("missing selected Rustix output");
    let parent = selected_output.path().rsplit_once('/').unwrap().0;
    let tree_path = format!("{parent}/_bs.out_dir");
    let selected_input_producer = |path: &str| {
        let mut inputs = selected
            .inputs()
            .iter()
            .filter(|input| input.artifact().path() == path);
        let index = inputs
            .next()
            .expect("missing exact Rustix declared input")
            .producer()
            .expect("expected a generated Rustix input");
        assert!(inputs.next().is_none(), "ambiguous Rustix input");
        assert!(
            index < steps.len() - 1,
            "Rustix input must precede its consumer"
        );
        index
    };
    let producer = selected_input_producer(&tree_path);
    let upstream = &steps[producer];
    let script = upstream.action();
    assert_eq!(
        script.context().owner().label().to_string(),
        RUSTIX_BUILD_SCRIPT
    );
    assert_eq!(script.mnemonic(), "CargoBuildScriptRun");
    assert_eq!(
        script
            .outputs()
            .iter()
            .filter(|output| output.path() == tree_path)
            .count(),
        1
    );
    let worker = outcomes[producer]
        .remote()
        .expect("Rustix build script lacks a worker receipt");
    let mut trees = worker
        .result
        .output_directories()
        .iter()
        .filter(|tree| tree.path() == tree_path);
    let tree = trees
        .next()
        .expect("verified producer omitted the exact Rustix OUT_DIR tree");
    assert!(
        trees.next().is_none(),
        "ambiguous verified Rustix OUT_DIR tree"
    );
    assert!(
        !has_rustix_probe(tree.files()),
        "volatile Rustix compiler probe survived in the verified output tree"
    );

    let spawn = script
        .spawn_spec()
        .expect("Rustix build script has no typed Spawn");
    let fixed = |key| {
        spawn
            .environment()
            .declared_fixed()
            .find(|(name, _)| *name == key)
            .expect("missing exact Rustix build-script environment slot")
            .1
    };
    assert_eq!(fixed("RULES_RUST_OUT_DIR_VOLATILE_BASENAMES"), VOLATILE);
    let sysroot = fixed("CARGO_ENCODED_RUSTFLAGS")
        .strip_prefix("--sysroot=${pwd}/")
        .and_then(|value| value.strip_suffix(r"\x1f--cap-lints=allow"))
        .filter(|root| {
            !root.contains(['\\', '\0'])
                && !root.split('/').any(|part| matches!(part, "" | "." | ".."))
        })
        .expect("Rustix must preserve its exact sysroot and cap-lints flags");
    let tool_producer = |key, leaf| {
        let path = fixed(key);
        assert_eq!(path, format!("{sysroot}/bin/{leaf}"));
        let mut inputs = upstream
            .inputs()
            .iter()
            .filter(|input| input.artifact().path() == path);
        let index = inputs
            .next()
            .expect("missing exact Rustix build-script tool")
            .producer()
            .expect("Rustix sysroot tool must have a configured producer");
        assert!(inputs.next().is_none(), "ambiguous Rustix sysroot tool");
        assert!(index < producer);
        index
    };
    let rustc = tool_producer("RUSTC", "rustc");
    let rustdoc = tool_producer("RUSTDOC", "rustdoc");
    assert_eq!(
        steps[rustc].action().context().owner(),
        steps[rustdoc].action().context().owner()
    );

    // The flags carry the cfg result. The env file is a different generated
    // input. Expose their distinct verified result rows for matched replays.
    let side_output = |suffix: &str| {
        let path = format!("{parent}/_bs.{suffix}");
        assert_eq!(selected_input_producer(&path), producer);
        let mut files = worker
            .result
            .output_files()
            .iter()
            .filter(|file| file.path() == path);
        let file = files
            .next()
            .expect("worker omitted the Rustix build-script side output");
        assert!(files.next().is_none());
        json!({"path": file.path(), "digest": file.digest().to_string(), "executable": file.is_executable()})
    };
    json!({
        "declared_tree": tree_path, "producer_ordinal": producer,
        "producer_sha256": producer_hex(upstream.bootstrap_producer_sha256().unwrap()),
        "action_digest": worker.action_digest.to_string(),
        "tree_digest": tree.tree_digest().to_string(), "root_digest": tree.root_digest().to_string(),
        "regular_files": tree.files().len(), "probe_present": false,
        "cfg_flags": side_output("flags"), "rustc_environment": side_output("env"),
        "rustc_producer": rustc, "rustdoc_producer": rustdoc,
    })
}

fn has_rustix_probe(files: &[slug_reapi_v2::GeneratedOutput]) -> bool {
    files
        .iter()
        .any(|file| file.path().rsplit('/').next() == Some("rustix_test_can_compile"))
}

#[test]
fn rustix_volatile_probe_check_uses_complete_regular_file_basenames() {
    use slug_reapi_v2::GeneratedOutput;
    let file = |path| GeneratedOutput::new(path, ReapiDigest::of_bytes(b"same"), false);
    assert!(!has_rustix_probe(&[]));
    assert!(!has_rustix_probe(&[file(
        "nested/rustix_test_can_compile.conf"
    )]));
    assert!(has_rustix_probe(&[file("nested/rustix_test_can_compile")]));
    assert!(has_rustix_probe(&[file("rustix_test_can_compile")]));
}
