/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file.
 */

#[cfg(test)]
#[path = "../../../slug_analysis_v2/tests/fixtures/builtin_module_pins.rs"]
mod builtin_module_pins;

#[cfg(test)]
pub(super) mod tests {
    use std::fmt::Write as _;
    use std::sync::Arc;

    use dice::ActivationKind;
    use dice::ActivationTracker;
    use dice::Dice;
    use dice::UserComputationData;
    use dupe::Dupe;
    use slug_bzlmod_v2::BzlmodCommandPolicyKey;
    use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
    use slug_bzlmod_v2::LockfileMode;
    use slug_bzlmod_v2::RegistryRequestGeneration;
    use slug_bzlmod_v2::RegistryUrls;
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::RepositoryEnvironmentNameFrontier;
    use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
    use slug_bzlmod_v2::RepositoryHostInputTransaction;
    use slug_bzlmod_v2::RepositoryMaterializationEpochEntry;
    use slug_bzlmod_v2::RepositoryMaterializationKind;
    use slug_bzlmod_v2::RepositoryMaterializationRequest;
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::RepositoryMaterializationResult;
    use slug_bzlmod_v2::RepositoryMaterializationResultEpoch;
    use slug_bzlmod_v2::RepositoryMaterializationResultEpochKey;
    use slug_bzlmod_v2::RepositoryMaterializationSuccess;
    use slug_bzlmod_v2::RepositoryPlatform;
    use slug_bzlmod_v2::RootPackagePolicyInputs;
    use slug_bzlmod_v2::SelectedExtensionDownloadTransaction;
    use slug_bzlmod_v2::SourcePreparationOutcome;
    use slug_events_v2::CaptureEvaluationEvents;
    use slug_events_v2::EventBatch;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::CanonicalRepoName;
    use slug_loading_v2::HostValidatedGeneratedRepositorySpecsOutcome;
    use slug_loading_v2::HostValidatedModuleExtensionRepositoriesKey;
    use slug_workspace_v2::NormalizedAbsolutePath;
    use slug_workspace_v2::PathLstat;
    use slug_workspace_v2::PathNodeKind;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationEpoch;
    use slug_workspace_v2::PathObservationEpochKey;
    use slug_workspace_v2::PathObservationNamespace;
    use slug_workspace_v2::PathObservationOperation;
    use slug_workspace_v2::PathObservationResult;
    use slug_workspace_v2::PathOperationResult;
    use slug_workspace_v2::WorkspaceFileValue;
    use slug_workspace_v2::WorkspaceRawFileValue;
    use starlark_map::small_map::SmallMap;
    use starlark_map::sorted_map::SortedMap;

    use super::builtin_module_pins;

    pub(in crate::runtime) const WORKSPACE: &str = "/generated-repository-definition";
    const BUILTIN_ROOT: &str = ".fixture-builtin-modules";
    const SELECTED_VERSION_ONLY: &[&str] =
        &["bazel_features", "rules_apple", "rules_swift", "abseil-cpp"];
    pub(in crate::runtime) const MODULE: &str = "module(name='root')\ne=use_extension('//:ext.bzl','ext')\nuse_repo(e, first='first', second='second')\n";
    pub(in crate::runtime) const EXTENSION_A: &str = r#"
repo=repository_rule(implementation=lambda ctx: None, attrs={'value':attr.string(), 'target':attr.label()})
def impl(ctx):
    repo(name='first', value='one', target=':local')
    repo(name='second', value='two', target='@first//:item')
ext=module_extension(implementation=impl)
"#;

    pub(in crate::runtime) fn event_rows_by_owner(
        activations: &[(String, ActivationKind, Option<EventBatch>)],
    ) -> Vec<(String, EventBatch)> {
        let mut rows = activations
            .iter()
            .filter_map(|(owner, _, batch)| batch.dupe().map(|batch| (owner.clone(), batch)))
            .collect::<Vec<_>>();
        // Independent DICE workers can finish in either order. Compare every
        // owner's batch in order and leave the composition edges to their own checks.
        rows.sort_by(|(left, _), (right, _)| left.cmp(right));
        rows
    }

    pub(in crate::runtime) fn assert_repository_activation_scope(
        activations: &[(String, ActivationKind, Option<EventBatch>)],
        dependencies: &[(String, Vec<String>)],
        forbidden: &[&str],
    ) {
        let keys = activations.iter().map(|(key, _, _)| key).chain(
            dependencies
                .iter()
                .flat_map(|(key, children)| std::iter::once(key).chain(children)),
        );
        for key in keys {
            // The builtin mapping reaches the fixture's pinned MODULE files.
            let builtin_module = key
                .strip_prefix("observed-repository-source-file:")
                .and_then(|label| label.strip_suffix(":MODULE.bazel"))
                .is_some_and(|name| {
                    builtin_module_pins::BUILTIN_MODULES
                        .iter()
                        .any(|(module, _)| *module == name)
                });
            if !builtin_module {
                for unexpected in forbidden {
                    assert!(
                        !key.contains(unexpected),
                        "unexpected activation {key} matching {unexpected}"
                    );
                }
            }
        }
    }

    pub(in crate::runtime) fn fixture_computation_data(
        workspace: &NormalizedAbsolutePath,
        tracker: Option<Arc<dyn ActivationTracker>>,
    ) -> UserComputationData {
        let mut data = UserComputationData {
            cycle_detector: Some(slug_loading_v2::bzl_load_cycle_detector()),
            activation_tracker: tracker,
            ..Default::default()
        };
        data.data.set(RepositoryHostInputTransaction::default());
        data.data.set(SelectedExtensionDownloadTransaction::empty(
            workspace.dupe(),
        ));
        data
    }

    pub(in crate::runtime) async fn selected_owner()
    -> Arc<slug_bzlmod_v2::HostSelectedExtensionOwner> {
        let dice = Arc::new(Dice::builder().build(dice::DetectCycles::Enabled));
        let source_workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let mut transaction = transaction(&dice, MODULE, EXTENSION_A, true, None).await;
        let mapping = transaction
            .compute(&slug_bzlmod_v2::HostRootRepositoryMappingKey::new(
                source_workspace.clone(),
            ))
            .await
            .unwrap();
        let slug_bzlmod_v2::SourcePreparationOutcome::Complete(mapping) = mapping else {
            panic!("source fixture mapping unexpectedly needs preparation")
        };
        let requested = mapping
            .as_ref()
            .as_ref()
            .unwrap()
            .view()
            .unwrap()
            .mapping()
            .find(|(name, _)| name.as_str() == "first")
            .unwrap()
            .1
            .clone();
        let demand = transaction
            .compute(&slug_bzlmod_v2::HostSelectedExtensionDemandKey::new(
                source_workspace,
                requested,
            ))
            .await
            .unwrap();
        let slug_bzlmod_v2::SourcePreparationOutcome::Complete(demand) = demand else {
            panic!("source fixture owner unexpectedly needs preparation")
        };
        demand.as_ref().as_ref().unwrap().owner().clone()
    }

    pub(in crate::runtime) async fn transaction(
        dice: &Arc<Dice>,
        module: &str,
        extension: &str,
        extension_present: bool,
        tracker: Option<Arc<dyn ActivationTracker>>,
    ) -> dice::DiceTransaction {
        transaction_with_policy(
            dice,
            module,
            extension,
            extension_present,
            tracker,
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
        )
        .await
    }

    pub(in crate::runtime) async fn transaction_with_command_override(
        dice: &Arc<Dice>,
        module: &str,
        extension: &str,
        module_name: &str,
    ) -> dice::DiceTransaction {
        let override_value = format!("{module_name}={WORKSPACE}/local");
        transaction_with_policy(
            dice,
            module,
            extension,
            true,
            None,
            BzlmodCommandPolicyKey::from_flags_with_module_overrides(
                None,
                false,
                NormalizedAbsolutePath::new(WORKSPACE).unwrap().as_path(),
                [override_value.as_str()],
            )
            .unwrap(),
        )
        .await
    }

    fn generated_definition_observation_epoch(
        module: &mut String,
        extension: &str,
        extension_present: bool,
    ) -> PathObservationEpoch {
        let demand = |path: &str, operation| {
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(path).unwrap(),
                operation,
            )
        };
        let lstat = |kind, stamp, mode| {
            PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
                kind, stamp, 1, 1, 1, mode,
            )))
        };
        let path = |name: &str| format!("{WORKSPACE}/{name}");
        let mut observations = Vec::new();
        for (stamp, directory) in [(1, "/"), (2, WORKSPACE)] {
            observations.push((
                demand(directory, PathObservationOperation::Lstat),
                lstat(PathNodeKind::Directory, stamp, 0o755),
            ));
        }
        for name in ["REPO.bazel", ".bazelignore", "BUILD", "MODULE.bazel.lock"] {
            observations.push((
                demand(&path(name), PathObservationOperation::Lstat),
                PathObservationResult::Lstat(PathOperationResult::Missing),
            ));
        }
        for (name, kind, stamp, mode) in [
            ("MODULE.bazel", PathNodeKind::RegularFile, 9, 0o644),
            ("BUILD.bazel", PathNodeKind::RegularFile, 10, 0o644),
            ("local", PathNodeKind::Directory, 12, 0o755),
            ("local/MODULE.bazel", PathNodeKind::RegularFile, 13, 0o644),
        ] {
            observations.push((
                demand(&path(name), PathObservationOperation::Lstat),
                lstat(kind, stamp, mode),
            ));
        }
        observations.push((
            demand(&path(BUILTIN_ROOT), PathObservationOperation::Lstat),
            lstat(PathNodeKind::Directory, 20, 0o755),
        ));
        module.push('\n');
        for (name, version) in builtin_module_pins::BUILTIN_MODULES {
            let relative = format!("{BUILTIN_ROOT}/{name}");
            let directory = path(&relative);
            let definition = format!("{directory}/MODULE.bazel");
            observations.extend([
                (
                    demand(&directory, PathObservationOperation::Lstat),
                    lstat(PathNodeKind::Directory, 21, 0o755),
                ),
                (
                    demand(&definition, PathObservationOperation::Lstat),
                    lstat(PathNodeKind::RegularFile, 22, 0o644),
                ),
                (
                    demand(&definition, PathObservationOperation::FileBytes),
                    PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                        format!("module(name={name:?},version={version:?})\n").into_bytes(),
                    ))),
                ),
            ]);
            for leaf in ["REPO.bazel", ".bazelignore"] {
                observations.push((
                    demand(
                        &format!("{directory}/{leaf}"),
                        PathObservationOperation::Lstat,
                    ),
                    PathObservationResult::Lstat(PathOperationResult::Missing),
                ));
            }
            writeln!(
                module,
                "local_path_override(module_name={name:?},path={relative:?})"
            )
            .unwrap();
            // The builtin's version-only requirements need a selecting root edge.
            if SELECTED_VERSION_ONLY.contains(&name) {
                writeln!(module, "bazel_dep(name={name:?},version={version:?})").unwrap();
            }
        }
        observations.push((
            demand(&path("MODULE.bazel"), PathObservationOperation::FileBytes),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                module.as_bytes(),
            ))),
        ));
        observations.push((
            demand(
                &path("local/MODULE.bazel"),
                PathObservationOperation::FileBytes,
            ),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                &b"module(name='local')\n"[..],
            ))),
        ));
        let extension_lstat = if extension_present {
            PathOperationResult::Present(PathLstat::new(
                PathNodeKind::RegularFile,
                11,
                1,
                1,
                1,
                0o644,
            ))
        } else {
            PathOperationResult::Missing
        };
        observations.push((
            demand(&path("ext.bzl"), PathObservationOperation::Lstat),
            PathObservationResult::Lstat(extension_lstat),
        ));
        let extension_bytes = if extension_present {
            PathOperationResult::Present(Arc::from(extension.as_bytes()))
        } else {
            PathOperationResult::Missing
        };
        observations.push((
            demand(&path("ext.bzl"), PathObservationOperation::FileBytes),
            PathObservationResult::FileBytes(extension_bytes),
        ));
        PathObservationEpoch::new(observations).unwrap()
    }

    pub(in crate::runtime) fn fixture_materializations(
        workspace: &NormalizedAbsolutePath,
        entries: impl IntoIterator<Item = RepositoryMaterializationEpochEntry>,
    ) -> RepositoryMaterializationResultEpoch {
        let builtin = builtin_module_pins::BUILTIN_MODULES
            .into_iter()
            .map(|(name, _)| {
                let relative = format!("{BUILTIN_ROOT}/{name}");
                let mut attributes = SmallMap::new();
                attributes.insert(
                    "path".into(),
                    slug_bzlmod_v2::OverrideAttributeValue::String(relative.as_str().into()),
                );
                RepositoryMaterializationEpochEntry {
                    request: Arc::new(RepositoryMaterializationRequest {
                        id: RepositoryMaterializationRequestId {
                            workspace: workspace.dupe(),
                            canonical_repo: CanonicalRepoName::new(
                                slug_bzlmod_v2::bazel_canonical_module_repo_name(name),
                            )
                            .unwrap(),
                        },
                        repo_spec: RepoSpec {
                            rule_id: RepoRuleId {
                                bzl_file: CanonicalLabel::parse(
                                    "@@bazel_tools//tools/build_defs/repo:local.bzl",
                                )
                                .unwrap(),
                                rule_name: "local_repository".into(),
                            },
                            attributes: Arc::new(attributes),
                        },
                        kind: RepositoryMaterializationKind::Local {
                            logical_root: NormalizedAbsolutePath::new(
                                workspace.as_path().join(relative),
                            )
                            .unwrap(),
                        },
                    }),
                    result: RepositoryMaterializationResult::Success(
                        RepositoryMaterializationSuccess::Local,
                    ),
                }
            });
        RepositoryMaterializationResultEpoch::new(workspace.dupe(), builtin.chain(entries)).unwrap()
    }

    async fn transaction_with_policy(
        dice: &Arc<Dice>,
        module: &str,
        extension: &str,
        extension_present: bool,
        tracker: Option<Arc<dyn ActivationTracker>>,
        command_policy: BzlmodCommandPolicyKey,
    ) -> dice::DiceTransaction {
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let mut module = module.to_owned();
        let observations =
            generated_definition_observation_epoch(&mut module, extension, extension_present);
        let mut user_data = fixture_computation_data(&workspace, tracker);
        user_data.data.set(CaptureEvaluationEvents);
        let mut updater = dice.updater_with_data(user_data);
        super::super::repository_host_input::inject_repository_host_inputs(
            &mut updater,
            &workspace,
            RepositoryPlatform::new("linux", "x86_64"),
            &RepositoryEnvironmentSnapshot::empty(),
            &RepositoryEnvironmentNameFrontier::empty(),
            &RepositoryEnvironmentNameFrontier::empty(),
        )
        .unwrap();
        updater
            .changed_to(vec![(
                slug_workspace_v2::WorkspaceSnapshotKey {
                    workspace: workspace.as_path().to_owned(),
                },
                Arc::new(slug_workspace_v2::WorkspaceSnapshot {
                    files: Arc::new(SortedMap::from_iter([
                        (
                            workspace.as_path().join("MODULE.bazel"),
                            WorkspaceFileValue::Present(Arc::new(module)),
                        ),
                        (
                            workspace.as_path().join("ext.bzl"),
                            if extension_present {
                                WorkspaceFileValue::Present(Arc::new(extension.to_owned()))
                            } else {
                                WorkspaceFileValue::Absent
                            },
                        ),
                        (
                            workspace.as_path().join("BUILD.bazel"),
                            WorkspaceFileValue::Present(Arc::new(String::new())),
                        ),
                    ])),
                }),
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                slug_workspace_v2::WorkspaceRawSnapshotKey {
                    workspace: workspace.as_path().to_owned(),
                },
                Arc::new(slug_workspace_v2::WorkspaceRawSnapshot {
                    files: Arc::new(SortedMap::from_iter([(
                        workspace.as_path().join("MODULE.bazel.lock"),
                        WorkspaceRawFileValue::Absent,
                    )])),
                }),
            )])
            .unwrap();
        slug_bzlmod_v2::inject_root_module_request_inputs(
            &mut updater,
            workspace.as_path(),
            command_policy,
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
        )
        .unwrap();
        slug_bzlmod_v2::inject_registry_request_inputs(
            &mut updater,
            workspace.as_path(),
            RegistryUrls::new(["https://registry.invalid"]),
            RegistryRequestGeneration(1),
        )
        .unwrap();
        slug_bzlmod_v2::inject_root_package_policy_inputs(
            &mut updater,
            RootPackagePolicyInputs::new(
                workspace.dupe(),
                Arc::from([workspace.dupe()]),
                std::iter::empty::<&str>(),
                None,
                Some("warning"),
            )
            .unwrap(),
        )
        .unwrap();
        updater
            .changed_to(vec![(
                RepositoryMaterializationResultEpochKey {
                    workspace: workspace.dupe(),
                },
                fixture_materializations(&workspace, []),
            )])
            .unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, observations)])
            .unwrap();
        updater.commit().await
    }

    pub(in crate::runtime) async fn validated(
        transaction: &mut dice::DiceTransaction,
    ) -> HostValidatedGeneratedRepositorySpecsOutcome {
        transaction
            .compute(
                &HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap()
    }

    pub(in crate::runtime) fn names(
        value: &HostValidatedGeneratedRepositorySpecsOutcome,
    ) -> Vec<CanonicalRepoName> {
        let SourcePreparationOutcome::Complete(value) = value else {
            panic!("validation must complete")
        };
        value
            .as_ref()
            .as_ref()
            .unwrap()
            .iter()
            .map(|(name, _, _, _)| name.clone())
            .collect()
    }
}
