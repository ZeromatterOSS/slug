//! Public requested Build publishes executable runfiles and durable source backing.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use slug_core_v2::runtime::AcceptedCommand;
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

#[path = "runfiles_fixture.rs"]
mod authored;

struct Fixture {
    root: PathBuf,
    runtime: Option<WorkspaceRuntime>,
    module: String,
}
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "slug-runfiles-chain-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let module = authored::write(&root);
        let runtime = Some(WorkspaceRuntime::new(&root, ProcessHostOwner::native()).unwrap());
        let fixture = Self {
            root,
            runtime,
            module,
        };
        fixture
    }
    fn content(&self, bytes: &str) {
        authored::content(&self.root, &self.module, bytes);
    }
    fn publish(
        &self,
        targets: &[&str],
        transport: &ActionChainReapiTransport,
    ) -> AcceptedCommand<Result<RequestedActionResult<ActionChainRemoteResult>, BuildCommandError>>
    {
        self.runtime
            .as_ref()
            .unwrap()
            .execute_and_publish_requested_actions_with_repository_environment(
                &targets
                    .iter()
                    .map(|target| TargetPattern::parse(target).unwrap())
                    .collect::<Vec<_>>(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[format!("file://{}/empty-registry", self.root.display())],
                Default::default(),
                Default::default(),
                transport,
            )
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Only fixture-owned real directories: never follow/chmod a link target.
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

#[test]
#[ignore = "requires supervised fresh verifying NativeLink and Linux publication"]
fn nativelink_requested_binary_runfiles_backing_change_restore_survives_shutdown() {
    let mut fixture = Fixture::new();
    let endpoint = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT").unwrap();
    let transport = ActionChainReapiTransport::new(
        RemoteConfig::from_args(&[&format!("--remote_executor={endpoint}")]).unwrap(),
    )
    .unwrap();
    let mut root = None;
    let mut original = None;
    for (iteration, (content, hits)) in [("aaa", 0), ("aaa", 2), ("bbb", 1), ("aaa", 2)]
        .into_iter()
        .enumerate()
    {
        if iteration >= 2 {
            fixture.content(content);
        }
        drop(
            fixture
                .publish(&["//:one"], &transport)
                .project(|accepted| {
                    let accepted = accepted.as_ref().unwrap();
                    let output = accepted.output().unwrap();
                    assert!(output.selected().is_none());
                    assert_eq!(output.results().len(), 6);
                    assert_eq!(
                        output
                            .results()
                            .iter()
                            .filter(|result| result.remote().is_some())
                            .count(),
                        2
                    );
                    assert_eq!(
                        output
                            .results()
                            .iter()
                            .filter(|result| matches!(result, ActionChainStepResult::Manifest(_)))
                            .count(),
                        2
                    );
                    assert_eq!(
                        output
                            .results()
                            .iter()
                            .filter(|result| matches!(
                                result,
                                ActionChainStepResult::SymlinkTree(_)
                            ))
                            .count(),
                        1
                    );
                    assert_eq!(
                        output
                            .results()
                            .iter()
                            .filter(|result| matches!(
                                result,
                                ActionChainStepResult::RunfilesTree { .. }
                            ))
                            .count(),
                        1
                    );
                    assert!(
                        output
                            .results()
                            .iter()
                            .filter_map(ActionChainStepResult::remote)
                            .all(|remote| remote.output_blobs.is_empty())
                    );
                    let json: serde_json::Value = serde_json::from_str(
                        &requested_build_success_json(accepted, "one-shot", None).unwrap(),
                    )
                    .unwrap();
                    assert_eq!(json["reapi_actions"], 2, "iteration {iteration}: {json}");
                    assert_eq!(json["direct_local_actions"], 0);
                    assert_eq!(json["ac_hits"], hits, "iteration {iteration}: {json}");
                    assert_eq!(json["ac_misses"], 2 - hits, "iteration {iteration}: {json}");
                    assert_eq!(json["action_digests"].as_array().unwrap().len(), 2);
                    root = Some(
                        accepted
                            .published_outputs()
                            .iter()
                            .find(|group| {
                                group
                                    .outputs()
                                    .outputs()
                                    .iter()
                                    .any(|output| output.root_relative_path() == "binary")
                            })
                            .unwrap()
                            .outputs()
                            .root()
                            .to_owned(),
                    );
                    TerminalOutput::new(0, String::new(), String::new())
                }),
        );
        let paths = authored::check_tree(&fixture.root, root.as_ref().unwrap(), content.as_bytes());
        if let Some(original) = &original {
            assert_eq!(original == &paths, content == "aaa");
        } else {
            original = Some(paths);
        }
    }
    drop(fixture.runtime.take());
    authored::check_tree(&fixture.root, root.as_ref().unwrap(), b"aaa");
}

#[test]
#[ignore = "requires a fresh verifying NativeLink worker with slug-native-support-abi=linux-x86_64-v1 and the pinned native support image"]
fn nativelink_native_support_worker_executes_and_reuses_repo_mapping() {
    let mut fixture = Fixture::new();
    let (transport, worker) = native_support_worker::fixture_transport();
    let mut cold_digest = None;
    let mut publication = None;

    for warm in [false, true] {
        drop(fixture.publish(&["//:one"], &transport).project(|accepted| {
            let accepted = accepted.as_ref().unwrap();
            let plan = accepted.inputs().plan().unwrap();
            let results = accepted.output().unwrap().results();
            assert_eq!(plan.actions().len(), 6);
            assert_eq!(plan.actions().len(), results.len());
            let mut mappings = plan.actions().iter().enumerate().filter_map(|(index, step)| {
                let spec = step.action().runfiles_support_spec()?;
                matches!(spec, RunfilesSupportActionSpec::RepoMappingManifest { .. })
                    .then_some((index, spec))
            });
            let (index, spec) = mappings.next().expect("requested tree needs a repo mapping");
            assert!(mappings.next().is_none());
            assert_eq!(spec.output().root_relative_path(), "binary.repo_mapping");
            let expected = spec.repo_mapping_manifest_bytes().unwrap();
            let csv = std::str::from_utf8(&expected).unwrap();
            assert!(csv.lines().any(|line| line == ",generated,+repo+generated"));

            let receipt = results[index].remote().expect("repo mapping must cross REAPI");
            let [file] = receipt.result.output_files() else {
                panic!("repo mapping must return one regular CAS file");
            };
            assert_eq!(file.path(), spec.output().path());
            assert_eq!(file.digest(), &ReapiDigest::of_bytes(&expected));
            assert!(receipt.result.output_directories().is_empty());
            assert!(receipt.output_blobs.is_empty());
            assert_eq!(receipt.platform_properties["slug-native-support-abi"], "linux-x86_64-v1");
            assert_eq!(receipt.evidence.reapi_actions, 1);
            assert_eq!(receipt.evidence.direct_local_actions, 0);
            assert_eq!(receipt.evidence.ac_hits, u64::from(warm));
            assert_eq!(receipt.evidence.ac_misses, u64::from(!warm));

            // Derive the worker ABI input from the independently rendered CSV.
            let mut recipe = b"SLUGRM\x01\0".to_vec();
            recipe.extend_from_slice(&u32::try_from(csv.lines().count()).unwrap().to_le_bytes());
            for line in csv.lines() {
                let fields: Vec<_> = line.split(',').collect();
                assert_eq!(fields.len(), 3);
                for field in fields {
                    recipe.extend_from_slice(&u16::try_from(field.len()).unwrap().to_le_bytes());
                    recipe.extend_from_slice(field.as_bytes());
                }
            }
            let uploads = &receipt.evidence.uploaded_digests;
            assert_eq!(uploads.contains(&worker), !warm);
            assert_eq!(uploads.contains(&ReapiDigest::of_bytes(&recipe)), !warm);
            if warm {
                assert_eq!(cold_digest.as_ref(), Some(&receipt.action_digest));
                assert!(uploads.is_empty());
            } else {
                cold_digest = Some(receipt.action_digest.clone());
            }

            let mut tree_consumes_mapping = false;
            for (ordinal, (step, result)) in plan.actions().iter().zip(results).enumerate() {
                match step.action().runfiles_support_spec() {
                    Some(RunfilesSupportActionSpec::SourceSymlinkManifest { .. }) => {
                        assert!(matches!(result, ActionChainStepResult::Manifest(_)));
                    }
                    Some(RunfilesSupportActionSpec::SymlinkTree { .. }) => {
                        assert!(matches!(result, ActionChainStepResult::SymlinkTree(_)));
                    }
                    Some(RunfilesSupportActionSpec::RunfilesTree { .. }) => {
                        assert!(matches!(result, ActionChainStepResult::RunfilesTree { .. }));
                        assert!(index < ordinal);
                        tree_consumes_mapping = step.inputs().iter().any(|input| {
                            input.producer() == Some(index)
                                && matches!(input.artifact(), AnalysisArtifact::Derived { output, .. }
                                    if output == spec.output())
                        });
                    }
                    _ => {}
                }
            }
            assert!(tree_consumes_mapping);
            assert_eq!(results.iter().filter_map(ActionChainStepResult::remote).count(), 3);

            let outputs = accepted.published_outputs().iter().find(|group| {
                group.outputs().outputs().iter().any(|output| output == spec.output())
            }).expect("verified repository mapping was published");
            publication = Some((outputs.outputs().root().to_owned(), expected));
            TerminalOutput::new(0, String::new(), String::new())
        }));

        let (root, expected) = publication.as_ref().unwrap();
        assert_eq!(
            fs::read(root.join("binary.repo_mapping")).unwrap(),
            *expected
        );
        assert_eq!(
            fs::read(root.join("binary.runfiles/_repo_mapping")).unwrap(),
            *expected
        );
        authored::check_tree(&fixture.root, root, b"aaa");
    }
    drop(fixture.runtime.take());
    let (root, expected) = publication.unwrap();
    assert_eq!(
        fs::read(root.join("binary.runfiles/_repo_mapping")).unwrap(),
        expected
    );
}

#[test]
#[ignore = "requires supervised fresh verifying NativeLink and Linux publication"]
fn nativelink_requested_manifest_root_publishes_complete_runfiles_backing() {
    let fixture = Fixture::new();
    let endpoint = std::env::var("SLUG_V2_NATIVELINK_ENDPOINT").unwrap();
    let transport = ActionChainReapiTransport::new(
        RemoteConfig::from_args(&[&format!("--remote_executor={endpoint}")]).unwrap(),
    )
    .unwrap();
    let mut root = None;
    drop(
        fixture
            .publish(&["//:binary.runfiles/MANIFEST"], &transport)
            .project(|accepted| {
                let accepted = accepted.as_ref().unwrap();
                let plan = accepted.inputs().plan().unwrap();
                let artifacts = plan.requested().unwrap().selection().artifacts();
                assert_eq!(artifacts.len(), 1);
                assert_eq!(artifacts[0].short_path(), "binary.runfiles/MANIFEST");
                assert_eq!(
                    artifacts[0].path(),
                    format!("{}/binary.runfiles/MANIFEST", artifacts[0].root().path())
                );
                let manifest =
                    accepted
                        .published_outputs()
                        .iter()
                        .find(|group| {
                            group.outputs().outputs().iter().any(|output| {
                                output.root_relative_path() == "binary.runfiles/MANIFEST"
                            })
                        })
                        .unwrap();
                root = Some(manifest.outputs().root().to_owned());
                let json: serde_json::Value = serde_json::from_str(
                    &requested_build_success_json(accepted, "one-shot", None).unwrap(),
                )
                .unwrap();
                assert_eq!(json["reapi_actions"], 2);
                assert_eq!(json["direct_local_actions"], 0);
                TerminalOutput::new(0, String::new(), String::new())
            }),
    );
    authored::check_tree(&fixture.root, root.as_ref().unwrap(), b"aaa");
}
