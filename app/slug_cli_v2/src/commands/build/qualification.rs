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

fn pinned_helper() -> &'static [u8] {
    const MAX_BYTES: u64 = 1024 * 1024;
    let name =
        std::env::var_os("SLUG_INSTALLED_BUILD_HELPER").expect("set the release helper path");
    let path = Path::new(&name);
    assert!(path.is_absolute());
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .unwrap();
    let metadata = file.metadata().unwrap();
    assert!(metadata.is_file() && (1..=MAX_BYTES).contains(&metadata.len()));
    let expected = ReapiDigest::parse(
        &std::env::var("SLUG_INSTALLED_BUILD_HELPER_DIGEST")
            .expect("set the release helper digest"),
    )
    .unwrap();
    assert_eq!(expected.size_bytes(), metadata.len());
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(metadata.len() + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    expected
        .verify_bytes(&bytes)
        .expect("release helper digest changed");
    Box::leak(bytes.into_boxed_slice())
}

#[test]
#[ignore = "requires the locked installed fixture and a fresh verifying NativeLink"]
fn installed_lalrpop_build_executes_generated_tree_and_rustc() {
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
    let transport = ActionChainReapiTransport::new(remote).unwrap();
    let runtime = RuntimeStartup::Installed {
        helper: pinned_helper(),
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
                outcomes
                    .iter()
                    .filter(|outcome| outcome.remote().is_some())
                    .count(),
                generation.action_digest,
                rustc.action_digest,
                generated.tree_digest(),
            );
            TerminalOutput::new(0, String::new(), String::new())
        })
        .publish();
    assert_eq!(published.into_parts().1, 0);
}
