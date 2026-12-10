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
fn nativelink_native_support_worker_executes_and_reuses_runfiles_manifests() {
    fn append_field(recipe: &mut Vec<u8>, field: &str) {
        recipe.extend_from_slice(&u16::try_from(field.len()).unwrap().to_le_bytes());
        recipe.extend_from_slice(field.as_bytes());
    }

    let mut fixture = Fixture::new();
    let (transport, worker) = native_support_worker::fixture_transport();
    let mut cold_digests = None;
    let mut cold_tree = None;
    let mut cold_metadata = None;
    let mut publication = None;

    for warm in [false, true] {
        drop(
            fixture
                .publish(&["//:one"], &transport)
                .project(|accepted| {
                    let accepted = accepted.as_ref().unwrap();
                    let inputs = accepted.inputs();
                    let plan = inputs.plan().unwrap();
                    let results = accepted.output().unwrap().results();
                    assert_eq!(plan.actions().len(), 6);
                    assert_eq!(plan.actions().len(), results.len());
                    let remotes = || {
                        results
                            .iter()
                            .filter_map(ActionChainStepResult::worker_receipt)
                    };
                    assert_eq!(remotes().count(), plan.actions().len());
                    let uploads =
                        || remotes().flat_map(|receipt| &receipt.evidence.uploaded_digests);
                    assert_eq!(
                        uploads().filter(|digest| *digest == &worker).count(),
                        usize::from(!warm)
                    );

                    let [
                        (mapping_index, mapping_digest, mapping),
                        (source_index, source_digest, source),
                    ] = [
                        ("binary.repo_mapping", false),
                        ("binary.runfiles_manifest", true),
                    ]
                    .map(|(path, source)| {
                        let mut manifests =
                            plan.actions()
                                .iter()
                                .enumerate()
                                .filter_map(|(index, step)| {
                                    let spec = step.action().runfiles_support_spec()?;
                                    (spec.output().root_relative_path() == path)
                                        .then_some((index, spec))
                                });
                        let (index, spec) = manifests.next().expect("planned runfiles manifest");
                        assert!(manifests.next().is_none());
                        let PreparedRunfilesAction::Manifest { output, bytes } =
                            inputs.runfiles_action(index).unwrap().unwrap()
                        else {
                            panic!("planned {path} must have a manifest reference");
                        };
                        assert_eq!(&output, spec.output());

                        // Independently encode the recipe from the Core observation or rendered map.
                        let mut recipe;
                        if source {
                            assert!(matches!(
                                spec,
                                RunfilesSupportActionSpec::SourceSymlinkManifest { .. }
                            ));
                            recipe = b"SLUGSM\x01\0".to_vec();
                            recipe.extend_from_slice(&0u32.to_le_bytes());
                            let mut rows = 0u32;
                            let visited_output = inputs
                                .visit_source_symlink_manifest_rows(index, |logical, target| {
                                    append_field(&mut recipe, logical);
                                    append_field(&mut recipe, target.unwrap_or_default());
                                    rows += 1;
                                    Ok(())
                                })
                                .unwrap();
                            assert_eq!(visited_output, &output);
                            assert!(rows > 0);
                            recipe[8..12].copy_from_slice(&rows.to_le_bytes());
                        } else {
                            assert!(matches!(
                                spec,
                                RunfilesSupportActionSpec::RepoMappingManifest { .. }
                            ));
                            let csv = std::str::from_utf8(&bytes).unwrap();
                            assert!(csv.lines().any(|line| line == ",generated,+repo+generated"));
                            recipe = b"SLUGRM\x01\0".to_vec();
                            recipe.extend_from_slice(
                                &u32::try_from(csv.lines().count()).unwrap().to_le_bytes(),
                            );
                            for line in csv.lines() {
                                let fields: Vec<_> = line.split(',').collect();
                                assert_eq!(fields.len(), 3);
                                for field in fields {
                                    append_field(&mut recipe, field);
                                }
                            }
                        }

                        let receipt = results[index]
                            .remote()
                            .expect("runfiles manifest must cross REAPI");
                        let [file] = receipt.result.output_files() else {
                            panic!("{path} must return one regular CAS file");
                        };
                        assert_eq!(file.path(), output.path());
                        assert_eq!(file.digest(), &ReapiDigest::of_bytes(&bytes));
                        assert!(!file.is_executable());
                        assert!(receipt.result.output_directories().is_empty());
                        assert!(receipt.output_blobs.is_empty());
                        assert_eq!(
                            receipt.platform_properties["slug-native-support-abi"],
                            "linux-x86_64-v1"
                        );
                        assert_eq!(receipt.evidence.reapi_actions, 1);
                        assert_eq!(receipt.evidence.direct_local_actions, 0);
                        assert_eq!(receipt.evidence.ac_hits, u64::from(warm));
                        assert_eq!(receipt.evidence.ac_misses, u64::from(!warm));
                        let recipe_digest = ReapiDigest::of_bytes(&recipe);
                        assert_eq!(
                            receipt.evidence.uploaded_digests.contains(&recipe_digest),
                            !warm
                        );
                        if warm {
                            assert!(receipt.evidence.uploaded_digests.is_empty());
                        }

                        let published = accepted
                            .published_outputs()
                            .iter()
                            .find(|group| group.outputs().outputs().contains(&output))
                            .expect("verified runfiles manifest was published");
                        (
                            index,
                            receipt.action_digest.clone(),
                            (published.outputs().root().to_owned(), bytes),
                        )
                    });
                    assert_ne!(mapping_digest, source_digest);
                    let digests = [mapping_digest, source_digest];
                    if warm {
                        assert_eq!(cold_digests.as_ref(), Some(&digests));
                    } else {
                        cold_digests = Some(digests);
                    }

                    let mut tree_counts = [0; 2];
                    for (ordinal, (step, result)) in plan.actions().iter().zip(results).enumerate()
                    {
                        let input_index = match step.action().runfiles_support_spec() {
                            Some(RunfilesSupportActionSpec::SymlinkTree { .. }) => {
                                let ActionChainStepResult::NativeSymlinkTree { manifest, receipt } =
                                    result
                                else {
                                    panic!("the physical tree must cross REAPI");
                                };
                                assert_eq!(manifest.bytes(), source.1.as_ref());
                                assert_eq!(receipt.evidence.reapi_actions, 1);
                                assert_eq!(receipt.evidence.direct_local_actions, 0);
                                assert_eq!(receipt.evidence.ac_hits, u64::from(warm));
                                assert_eq!(receipt.evidence.ac_misses, u64::from(!warm));
                                assert!(receipt.result.output_files().is_empty());
                                assert!(receipt.result.output_directories().is_empty());
                                let verified = receipt.result.native_symlink_tree().unwrap();
                                let identity = (receipt.action_digest.clone(), verified.clone());
                                if warm {
                                    assert_eq!(cold_tree.as_ref(), Some(&identity));
                                    assert!(receipt.evidence.uploaded_digests.is_empty());
                                } else {
                                    cold_tree = Some(identity);
                                    assert!(!receipt.evidence.uploaded_digests.is_empty());
                                }
                                tree_counts[0] += 1;
                                source_index
                            }
                            Some(RunfilesSupportActionSpec::RunfilesTree { .. }) => {
                                let ActionChainStepResult::NativeRunfilesTree { output, receipt } =
                                    result
                                else {
                                    panic!("the virtual tree must cross REAPI");
                                };
                                assert_eq!(step.action().outputs(), [output.clone()]);
                                assert_eq!(receipt.evidence.reapi_actions, 1);
                                assert_eq!(receipt.evidence.direct_local_actions, 0);
                                assert_eq!(receipt.evidence.ac_hits, u64::from(warm));
                                assert_eq!(receipt.evidence.ac_misses, u64::from(!warm));
                                let [metadata] = receipt.result.output_files() else {
                                    panic!("virtual tree must return exact bound metadata");
                                };
                                assert_eq!(metadata.path(), runfiles_virtual_worker::RECEIPT_PATH);
                                assert!(!metadata.is_executable());
                                let identity =
                                    (receipt.action_digest.clone(), metadata.digest().clone());
                                if warm {
                                    assert_eq!(cold_metadata.as_ref(), Some(&identity));
                                    assert!(receipt.evidence.uploaded_digests.is_empty());
                                } else {
                                    cold_metadata = Some(identity);
                                    assert!(!receipt.evidence.uploaded_digests.is_empty());
                                }
                                tree_counts[1] += 1;
                                mapping_index
                            }
                            _ => continue,
                        };
                        let input_output = plan.actions()[input_index]
                            .action()
                            .runfiles_support_spec()
                            .unwrap()
                            .output();
                        assert!(input_index < ordinal);
                        assert!(step.inputs().iter().any(|input| {
                    input.producer() == Some(input_index)
                        && matches!(input.artifact(), AnalysisArtifact::Derived { output, .. }
                            if output == input_output)
                }));
                    }
                    assert_eq!(tree_counts, [1, 1]);
                    assert_eq!(mapping.0, source.0);
                    publication = Some((mapping.0, mapping.1, source.1));
                    TerminalOutput::new(0, String::new(), String::new())
                }),
        );

        let (root, mapping, source) = publication.as_ref().unwrap();
        assert_eq!(
            fs::read(root.join("binary.repo_mapping")).unwrap(),
            mapping.as_ref()
        );
        assert_eq!(
            fs::read(root.join("binary.runfiles/_repo_mapping")).unwrap(),
            mapping.as_ref()
        );
        assert_eq!(
            fs::read(root.join("binary.runfiles_manifest")).unwrap(),
            source.as_ref()
        );
        assert_eq!(
            fs::read(root.join("binary.runfiles/MANIFEST")).unwrap(),
            source.as_ref()
        );
        authored::check_tree(&fixture.root, root, b"aaa");
    }
    drop(fixture.runtime.take());
    let (root, mapping, source) = publication.unwrap();
    assert_eq!(
        fs::read(root.join("binary.runfiles/_repo_mapping")).unwrap(),
        mapping.as_ref()
    );
    assert_eq!(
        fs::read(root.join("binary.runfiles/MANIFEST")).unwrap(),
        source.as_ref()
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
