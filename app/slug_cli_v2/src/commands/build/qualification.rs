use std::fs::OpenOptions;
use std::io::Read;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use slug_core_v2::runtime::InstalledBuildQualification;
use slug_reapi_v2::ReapiDigest;

use super::*;

const TARGET: &str = "//starlark-rust/starlark_syntax:starlark_syntax";
const GENERATED: &str = "starlark-rust/starlark_syntax/build_script.out_dir";
const GRAMMAR: &str = "starlark-rust/starlark_syntax/src/syntax/grammar.lalrpop";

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

#[test]
#[ignore = "requires the locked installed fixture and a fresh verifying NativeLink"]
fn installed_lalrpop_build_executes_generated_tree_and_rustc() {
    qualify_installed_lalrpop_build(false);
}

#[test]
#[ignore = "requires the locked installed fixture, pinned native support worker, and fresh verifying NativeLink"]
fn installed_lalrpop_build_executes_every_step_with_native_support_worker() {
    qualify_installed_lalrpop_build(true);
}

fn qualify_installed_lalrpop_build(use_native_worker: bool) {
    let workspace = std::env::current_dir().unwrap();
    let args =
        std::env::var("SLUG_INSTALLED_BUILD_ARGUMENTS").expect("set fixture Build arguments");
    let mut args: Vec<String> =
        serde_json::from_str(&args).expect("invalid fixture Build arguments");
    args.push(TARGET.to_owned());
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
    let (transport, worker_digest) = if use_native_worker {
        let (bytes, digest) = pinned_image(
            "SLUG_V2_NATIVE_SUPPORT_WORKER",
            "SLUG_V2_NATIVE_SUPPORT_WORKER_DIGEST",
            2 * 1024 * 1024,
        );
        (
            ActionChainReapiTransport::with_native_support_worker(remote, bytes, &digest).unwrap(),
            Some(digest),
        )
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
        cquery_admission: Some(include_bytes!(env!("SLUG_CQUERY_ADMISSION_FILE"))),
    }
    .new_runtime(&workspace)
    .unwrap();
    let accepted = runtime
        .qualify_installed_build(
            InstalledBuildQualification::StarlarkSyntax,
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
            let outcomes = result.output().expect("missing worker results").results();
            assert_eq!(steps.len(), outcomes.len());
            let remote_count = if let Some(worker_digest) = &worker_digest {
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
                eprintln!(
                    "INSTALLED_LALRPOP_NATIVE_SUPPORT worker={worker_digest} actions={worker_actions} ac_misses={misses}"
                );
                outcomes.len()
            } else {
                outcomes
                    .iter()
                    .filter(|outcome| outcome.remote().is_some())
                    .count()
            };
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
