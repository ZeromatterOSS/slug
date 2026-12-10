//! Requested artifact aliases retain backing provenance through execution/publication.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use slug_core_v2::runtime::AcceptedCommand;
use slug_core_v2::runtime::ActionChainOutputTransport;
use slug_core_v2::runtime::BuildCommandError;
use slug_core_v2::runtime::BzlmodCommandPolicyKey;
use slug_core_v2::runtime::BzlmodEnvironmentPolicyKey;
use slug_core_v2::runtime::LockfileMode;
use slug_core_v2::runtime::ProcessHostOwner;
use slug_core_v2::runtime::RequestedActionResult;
use slug_core_v2::runtime::TargetPattern;
use slug_core_v2::runtime::TerminalOutput;
use slug_core_v2::runtime::WorkspaceRuntime;

use super::*;

#[path = "artifact_symlink_fixture.rs"]
mod authored;
#[path = "artifact_symlink_cas_tests.rs"]
mod cas_tests;

struct Fixture {
    root: PathBuf,
    runtime: Option<WorkspaceRuntime>,
    module: String,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "slug-artifact-symlink-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let module = authored::write(&root);
        let runtime = Some(WorkspaceRuntime::new(&root, ProcessHostOwner::native()).unwrap());
        Self {
            root,
            runtime,
            module,
        }
    }
    fn content(&self, bytes: &str) {
        authored::content(&self.root, &self.module, bytes);
    }
    fn run<T: ActionChainOutputTransport>(
        &self,
        targets: &[&str],
        transport: &T,
        publish: bool,
    ) -> Result<
        AcceptedCommand<Result<RequestedActionResult<T::Output>, BuildCommandError>>,
        BuildCommandError,
    > {
        let targets = targets
            .iter()
            .map(|value| TargetPattern::parse(value).unwrap())
            .collect::<Vec<_>>();
        let registry = [format!("file://{}/empty-registry", self.root.display())];
        let command = BzlmodCommandPolicyKey::from_flags(None, false).unwrap();
        let environment =
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap();
        let runtime = self.runtime.as_ref().unwrap();
        if publish {
            runtime.execute_and_publish_requested_actions_with_repository_environment(
                &targets,
                command,
                environment,
                LockfileMode::Update,
                &registry,
                Default::default(),
                Default::default(),
                transport,
            )
        } else {
            runtime.execute_requested_actions_with_repository_environment(
                &targets,
                command,
                environment,
                LockfileMode::Update,
                &registry,
                Default::default(),
                Default::default(),
                transport,
            )
        }
    }
    fn paths(&self, inputs: &PreparedActionChainInputs) -> Vec<(String, PathBuf)> {
        inputs
            .evaluation()
            .unwrap()
            .analyses()
            .filter(|node| !node.actions().is_empty())
            .flat_map(|node| {
                let root = slug_core_v2::runtime::configured_output_root(
                    &self.root,
                    node.actions()[0].outputs()[0].root(),
                );
                node.actions().iter().flat_map(move |action| {
                    let root = root.clone();
                    action.outputs().iter().map(move |output| {
                        (
                            output.root_relative_path().to_owned(),
                            root.join(output.root_relative_path()),
                        )
                    })
                })
            })
            .collect()
    }
    fn assert_absent(&self, inputs: &PreparedActionChainInputs, selected_consumers: bool) {
        for (name, path) in self.paths(inputs) {
            if selected_consumers && name.ends_with("_consumer.out") {
                continue;
            }
            assert!(
                fs::symlink_metadata(&path).is_err(),
                "unrequested output installed: {}",
                path.display()
            );
        }
        assert!(!self.root.join("bazel-out/.slug-runfiles-sources").exists());
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.runtime.take();
        fn writable(path: &Path) {
            let Ok(metadata) = path.symlink_metadata() else {
                return;
            };
            if !metadata.is_dir() {
                return;
            }
            fs::set_permissions(
                path,
                fs::Permissions::from_mode(metadata.permissions().mode() | 0o700),
            )
            .unwrap();
            for entry in fs::read_dir(path).unwrap() {
                writable(&entry.unwrap().path());
            }
        }
        writable(&self.root);
        fs::remove_dir_all(&self.root).unwrap();
    }
}
fn transport(endpoint: &str) -> ActionChainReapiTransport {
    ActionChainReapiTransport::new(
        RemoteConfig::from_args(&[&format!("--remote_executor={endpoint}")]).unwrap(),
    )
    .unwrap()
}
fn remote_transport() -> ActionChainReapiTransport {
    transport(&std::env::var("SLUG_V2_NATIVELINK_ENDPOINT").unwrap())
}

#[test]
fn source_artifact_alias_execute_permission_changes_without_backend() {
    let fixture = Fixture::new();
    let transport = transport("grpc://127.0.0.1:1");
    let mut paths = Vec::new();
    let script = fixture.root.join("tools/source_script");
    let expected = ReapiDigest::of_bytes(&fs::read(&script).unwrap());
    for mode in [0o755, 0o644, 0o655, 0o744] {
        fs::set_permissions(&script, fs::Permissions::from_mode(mode)).unwrap();
        for target in ["//:direct_exec", "//:nested_exec"] {
            let result = fixture.run(&[target], &transport, false);
            if mode & 0o100 == 0 {
                let error = result.unwrap_err().to_string();
                assert!(
                    error.contains("executable"),
                    "{target} mode {mode:o}: {error}"
                );
                continue;
            }
            drop(result.unwrap().project(|accepted| {
                let accepted = accepted.as_ref().unwrap();
                assert!(accepted.published_outputs().is_empty());
                let output = accepted.output().unwrap();
                assert_eq!(
                    output.results().len(),
                    if target == "//:direct_exec" { 1 } else { 2 }
                );
                for step in output.results() {
                    let ActionChainStepResult::ArtifactSymlink(alias) = step else {
                        panic!("source alias fabricated remote work: {step:?}");
                    };
                    assert_eq!(alias.digest(), &expected);
                    assert!(alias.is_executable());
                }
                paths.extend(
                    fixture
                        .paths(accepted.inputs())
                        .into_iter()
                        .map(|(_, path)| path),
                );
                fixture.assert_absent(accepted.inputs(), false);
                TerminalOutput::new(0, String::new(), String::new())
            }));
        }
    }
    for path in paths {
        assert!(fs::symlink_metadata(path).is_err());
    }
}

#[test]
#[ignore = "requires supervised fresh verifying NativeLink"]
fn nativelink_artifact_alias_consumers_restore_without_tool_publication() {
    let fixture = Fixture::new();
    let transport = remote_transport();
    let mut original = None;
    for (iteration, bytes) in ["aaa", "aaa", "bbb", "aaa"].into_iter().enumerate() {
        if iteration >= 2 {
            fixture.content(bytes);
        }
        drop(
            fixture
                .run(
                    &["//:source_consumer", "//:generated_consumer"],
                    &transport,
                    true,
                )
                .unwrap()
                .project(|accepted| {
                    let accepted = accepted.as_ref().unwrap();
                    let output = accepted.output().unwrap();
                    let remotes = output
                        .results()
                        .iter()
                        .filter_map(ActionChainStepResult::remote)
                        .collect::<Vec<_>>();
                    assert_eq!(
                        remotes.len(),
                        4,
                        "one shared producer, one nonexecutable script write, two consumers"
                    );
                    assert_eq!(
                        remotes
                            .iter()
                            .map(|remote| remote.evidence.ac_hits)
                            .sum::<u64>(),
                        [0, 4, 1, 4][iteration]
                    );
                    let digests = remotes
                        .iter()
                        .map(|remote| remote.action_digest.clone())
                        .collect::<Vec<_>>();
                    if let Some(original) = &original {
                        assert_eq!(original == &digests, bytes == "aaa");
                    } else {
                        original = Some(digests);
                    }
                    let plan = accepted.inputs().plan().unwrap();
                    let script_path = plan
                        .actions()
                        .iter()
                        .flat_map(|step| step.action().outputs())
                        .find(|output| output.root_relative_path() == "tools/generated_script")
                        .unwrap()
                        .path();
                    let script = remotes
                        .iter()
                        .flat_map(|remote| remote.result.output_files())
                        .find(|file| file.path() == script_path)
                        .unwrap();
                    assert!(
                        !script.is_executable(),
                        "remote-only generated modefalse target is deliberate"
                    );
                    let alias = output
                        .results()
                        .iter()
                        .find_map(|step| match step {
                            ActionChainStepResult::ArtifactSymlink(alias)
                                if alias.output().root_relative_path()
                                    == "tools/generated_binary" =>
                            {
                                Some(alias)
                            }
                            _ => None,
                        })
                        .unwrap();
                    assert_eq!(alias.digest(), script.digest());
                    assert!(alias.is_executable());
                    for group in accepted.published_outputs() {
                        for out in group.outputs().outputs() {
                            assert!(out.path().ends_with("_consumer.out"));
                            assert_eq!(
                                fs::read(group.outputs().root().join(out.root_relative_path()))
                                    .unwrap(),
                                bytes.as_bytes().repeat(3)
                            );
                        }
                    }
                    assert_eq!(
                        accepted
                            .published_outputs()
                            .iter()
                            .map(|group| group.outputs().outputs().len())
                            .sum::<usize>(),
                        2
                    );
                    fixture.assert_absent(accepted.inputs(), true);
                    TerminalOutput::new(0, String::new(), String::new())
                }),
        );
    }
}

#[test]
#[ignore = "requires supervised fresh verifying NativeLink and Linux publication"]
fn nativelink_artifact_alias_publication_replacement_and_manifest_backing_survive_shutdown() {
    let mut fixture = Fixture::new();
    let transport = remote_transport();
    let mut bin = None;
    // Only the alias to the public MANIFEST is requested. Its virtual tree and
    // transitive alias backing must nevertheless complete and publish together.
    drop(
        fixture
            .run(&["//:manifest_alias"], &transport, true)
            .unwrap()
            .project(|accepted| {
                let accepted = accepted.as_ref().unwrap();
                let requested = accepted.inputs().plan().unwrap();
                let artifacts = requested.requested().unwrap().selection().artifacts();
                assert_eq!(artifacts.len(), 1);
                assert_eq!(artifacts[0].short_path(), "manifest.alias");
                assert_eq!(
                    artifacts[0].path(),
                    format!("{}/manifest.alias", artifacts[0].root().path())
                );
                assert!(
                    accepted
                        .output()
                        .unwrap()
                        .results()
                        .iter()
                        .any(|step| matches!(step, ActionChainStepResult::RunfilesTree { .. }))
                );
                bin = accepted
                    .published_outputs()
                    .iter()
                    .find(|group| {
                        group
                            .outputs()
                            .outputs()
                            .iter()
                            .any(|out| out.root_relative_path() == "manifest.alias")
                    })
                    .map(|group| group.outputs().root().to_owned());
                TerminalOutput::new(0, String::new(), String::new())
            }),
    );
    let bin = bin.unwrap();
    authored::check_manifest_alias(&fixture.root, &bin, b"aaa");
    let source_mode = fs::metadata(fixture.root.join("input"))
        .unwrap()
        .permissions()
        .mode();
    for regular in [true, false] {
        authored::replace_host_alias(&fixture.root, regular);
        drop(
            fixture
                .run(&["//:aliases"], &transport, true)
                .unwrap()
                .project(|accepted| {
                    accepted.as_ref().unwrap();
                    TerminalOutput::new(0, String::new(), String::new())
                }),
        );
        assert_eq!(
            fs::symlink_metadata(bin.join("host.alias"))
                .unwrap()
                .file_type()
                .is_symlink(),
            !regular
        );
        assert_eq!(
            fs::read(bin.join("host.alias")).unwrap(),
            if regular {
                b"replacement".as_slice()
            } else {
                b"aaa"
            }
        );
        assert_eq!(fs::read(fixture.root.join("input")).unwrap(), b"aaa");
        assert_eq!(
            fs::metadata(fixture.root.join("input"))
                .unwrap()
                .permissions()
                .mode(),
            source_mode
        );
    }
    drop(fixture.runtime.take());
    authored::check_manifest_alias(&fixture.root, &bin, b"aaa");
}

#[test]
#[ignore = "requires a fresh verifying NativeLink worker with slug-native-support-abi=linux-x86_64-v1 and the pinned native support image"]
fn nativelink_native_support_worker_executes_and_reuses_artifact_symlinks() {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Component;

    use artifact_symlink::FileBacking;

    let digest =
        ReapiDigest::parse(&std::env::var("SLUG_V2_NATIVE_SUPPORT_WORKER_DIGEST").unwrap())
            .unwrap();
    assert!((64..=2 * 1024 * 1024).contains(&digest.size_bytes()));
    let image_path = std::env::var_os("SLUG_V2_NATIVE_SUPPORT_WORKER").unwrap();
    let image = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(image_path)
        .unwrap();
    let metadata = image.metadata().unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.len(), digest.size_bytes());
    let mut bytes = Vec::new();
    image
        .take(digest.size_bytes() + 1)
        .read_to_end(&mut bytes)
        .unwrap();
    let endpoint = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT").unwrap();
    let config = RemoteConfig::from_args(&[&format!("--remote_executor={endpoint}")]).unwrap();
    let transport =
        ActionChainReapiTransport::with_native_support_worker(config, bytes, &digest).unwrap();

    let mut fixture = Fixture::new();
    let mut cold_receipts = None;
    let mut bin = None;
    for warm in [false, true] {
        drop(
            fixture
                .run(&["//:manifest_alias"], &transport, true)
                .unwrap()
                .project(|accepted| {
                    let accepted = accepted.as_ref().unwrap();
                    let inputs = accepted.inputs();
                    let plan = inputs.plan().unwrap();
                    let results = accepted.output().unwrap().results();
                    assert_eq!(plan.actions().len(), results.len());
                    let mut receipts = BTreeMap::new();
                    let mut worker_uploads = 0;
                    let mut source_backed = false;
                    let mut generated_backed = false;
                    let mut local_backed = false;

                    for (ordinal, (step, result)) in plan.actions().iter().zip(results).enumerate()
                    {
                        if step.action().symlink_spec().is_none() {
                            continue;
                        }
                        let ActionChainStepResult::ArtifactSymlink(alias) = result else {
                            panic!("planned alias lost its typed result");
                        };
                        let receipt = alias.worker_receipt().expect("alias must cross REAPI");
                        let link = receipt
                            .result
                            .artifact_symlink()
                            .expect("verified worker link");
                        assert_eq!(link.path(), alias.output().path());
                        assert!(receipt.result.output_files().is_empty());
                        assert!(receipt.result.output_directories().is_empty());
                        assert_eq!(
                            receipt.platform_properties["slug-native-support-abi"],
                            "linux-x86_64-v1"
                        );
                        assert_eq!(receipt.evidence.reapi_actions, 1);
                        assert_eq!(receipt.evidence.direct_local_actions, 0);
                        assert_eq!(receipt.evidence.ac_hits, u64::from(warm));
                        assert_eq!(receipt.evidence.ac_misses, u64::from(!warm));
                        worker_uploads +=
                            usize::from(receipt.evidence.uploaded_digests.contains(&digest));

                        // Resolve the verified wire spelling independently of the lowering.
                        let [input] = step.inputs() else {
                            panic!("artifact alias must have one planned input");
                        };
                        let mut target = Path::new(link.path()).parent().unwrap().to_path_buf();
                        for part in Path::new(link.target()).components() {
                            match part {
                                Component::ParentDir => assert!(target.pop()),
                                Component::Normal(part) => target.push(part),
                                _ => panic!("worker link target is not contained and relative"),
                            }
                        }
                        assert_eq!(target, Path::new(input.artifact().path().as_ref()));

                        let mut terminal = input;
                        let mut consumer = ordinal;
                        while let Some(producer) = terminal.producer() {
                            assert!(producer < consumer);
                            let ActionChainStepResult::ArtifactSymlink(upstream) =
                                &results[producer]
                            else {
                                break;
                            };
                            assert_eq!(alias.digest(), upstream.digest());
                            let [next] = plan.actions()[producer].inputs() else {
                                panic!("upstream alias must have one planned input");
                            };
                            terminal = next;
                            consumer = producer;
                        }
                        match (alias.backing(), terminal.producer(), terminal.artifact()) {
                            (FileBacking::Source(index), None, AnalysisArtifact::Source(label)) => {
                                let source = inputs.sources().nth(*index).unwrap();
                                assert_eq!(source.label(), label);
                                let hash: String = source
                                    .digest()
                                    .sha256()
                                    .iter()
                                    .map(|byte| format!("{byte:02x}"))
                                    .collect();
                                assert_eq!(
                                    alias.digest(),
                                    &ReapiDigest::new(hash, source.digest().size_bytes()).unwrap()
                                );
                                source_backed = true;
                            }
                            (
                                FileBacking::GeneratedCas,
                                Some(producer),
                                AnalysisArtifact::Derived { output, .. },
                            ) => {
                                let generated = results[producer]
                                    .remote()
                                    .unwrap()
                                    .result
                                    .output_files()
                                    .iter()
                                    .find(|file| file.path() == output.path())
                                    .unwrap();
                                assert_eq!(alias.digest(), generated.digest());
                                generated_backed = true;
                            }
                            (
                                FileBacking::Local(bytes),
                                Some(producer),
                                AnalysisArtifact::Derived { output, .. },
                            ) => {
                                let manifest = results[producer].local_file().unwrap();
                                assert_eq!(manifest.output(), output);
                                assert_eq!(manifest.bytes(), bytes.as_ref());
                                assert_eq!(alias.digest(), manifest.digest());
                                local_backed = true;
                            }
                            _ => panic!("alias lost the terminal backing of its planned target"),
                        }
                        assert!(
                            receipts
                                .insert(
                                    alias.output().root_relative_path().to_owned(),
                                    (receipt.action_digest.clone(), link.target().to_owned()),
                                )
                                .is_none()
                        );
                    }

                    assert!(source_backed && generated_backed && local_backed);
                    assert!(receipts.contains_key("tools/source_binary"));
                    assert!(receipts.contains_key("manifest.alias"));
                    assert_eq!(worker_uploads, usize::from(!warm));
                    if warm {
                        assert_eq!(cold_receipts.as_ref(), Some(&receipts));
                    } else {
                        cold_receipts = Some(receipts);
                    }
                    bin = accepted
                        .published_outputs()
                        .iter()
                        .find(|group| {
                            group
                                .outputs()
                                .outputs()
                                .iter()
                                .any(|output| output.root_relative_path() == "manifest.alias")
                        })
                        .map(|group| group.outputs().root().to_owned());
                    TerminalOutput::new(0, String::new(), String::new())
                }),
        );
    }
    drop(fixture.runtime.take());
    authored::check_manifest_alias(&fixture.root, &bin.unwrap(), b"aaa");
}
