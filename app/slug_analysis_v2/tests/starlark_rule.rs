/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory.
 * You may select, at your option, one of the above-listed licenses.
 */

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::hash::Hash;
use std::hash::Hasher;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::sync::mpsc::SyncSender;
use std::time::SystemTime;

use allocative::Allocative;
use async_trait::async_trait;
use dice::ActivationData;
use dice::ActivationKind;
use dice::ActivationTracker;
use dice::CancellationContext;
use dice::DetectCycles;
use dice::Dice;
use dice::DiceComputations;
use dice::DiceNodeId;
use dice::DiceTransactionUpdater;
use dice::DynKey;
use dice::Key;
use dice::RichActivation;
use dice::UserComputationData;
use dupe::Dupe;
use num_bigint::BigInt;
use slug_analysis_v2::AnalysisError;
use slug_analysis_v2::AnalysisErrorKind;
use slug_analysis_v2::AnalysisPreparationOutcome;
use slug_analysis_v2::CommandConfigurationPreparationKey;
use slug_analysis_v2::CommandConfigurationPreparationObservationKey;
use slug_analysis_v2::ConfigurationKey;
use slug_analysis_v2::ConfiguredActionExecutionState as ActionExecutionState;
use slug_analysis_v2::ConfiguredActionToolchainContext;
use slug_analysis_v2::ConfiguredAttributeDependency;
use slug_analysis_v2::ConfiguredConditionKey;
use slug_analysis_v2::ConfiguredConditionMatch;
use slug_analysis_v2::ConfiguredEdgeKind;
use slug_analysis_v2::ConfiguredExecGroup;
use slug_analysis_v2::ConfiguredNodeAnalysisKey;
use slug_analysis_v2::ConfiguredNodeAnalysisObservationKey;
use slug_analysis_v2::ConfiguredNodeKey;
use slug_analysis_v2::ConfiguredNodeKind;
use slug_analysis_v2::ConfiguredNodeResult;
use slug_analysis_v2::ConfiguredPlatform;
use slug_analysis_v2::ConfiguredPlatformKey;
use slug_analysis_v2::ConfiguredPlatformOutcome;
use slug_analysis_v2::ConfiguredTargetKey;
use slug_analysis_v2::ConfiguredTargetPlatformKey;
use slug_analysis_v2::ConfiguredToolchainResolutionKey;
use slug_analysis_v2::ConfiguredToolchainResolutionObservationKey;
use slug_analysis_v2::ConfiguredToolchainSelection;
use slug_analysis_v2::analysis_cycle_detector;
use slug_analysis_v2::key::StarlarkOption;
use slug_analysis_v2::key::StarlarkOptionScope;
use slug_analysis_v2::key::StarlarkOptionValue;
use slug_analysis_v2::prepare_configured_node_analysis;
use slug_build_api_v2::ActionKind;
use slug_build_api_v2::ActionOutputKind;
use slug_build_api_v2::ActionSpec;
use slug_build_api_v2::AnalysisValueKind;
use slug_build_api_v2::ArtifactInputSource;
use slug_build_api_v2::DefaultInfo;
use slug_build_api_v2::ProviderId;
use slug_build_api_v2::ProviderIdentity;
use slug_build_api_v2::RetainedCommandLineSegment;
use slug_build_api_v2::RetainedRunfiles;
use slug_build_api_v2::RetainedSpawnInvocation;
use slug_build_api_v2::RunfilesPackageDepset;
use slug_build_api_v2::SpawnExecutable;
use slug_build_api_v2::SymlinkTarget;
use slug_bzlmod_v2::BzlmodCommandPolicyKey;
use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
use slug_bzlmod_v2::LockfileMode;
use slug_bzlmod_v2::OverrideAttributeValue;
use slug_bzlmod_v2::RepoRuleId;
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::RepositoryMaterializationEpochEntry;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::RepositoryMaterializationRequestId;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationResultEpoch;
use slug_bzlmod_v2::RepositoryMaterializationResultEpochKey;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RootModuleLoadingAnchorKey;
use slug_bzlmod_v2::RootPackagePolicyInputs;
use slug_bzlmod_v2::inject_root_module_request_inputs;
use slug_bzlmod_v2::inject_root_package_policy_inputs;
use slug_configuration_v2::CommandConfigurationOccurrence;
use slug_configuration_v2::CommandConfigurationOverlay;
use slug_configuration_v2::NativeCommandOption;
use slug_configuration_v2::SlugConfiguration;
use slug_configuration_v2::native::host::ActionEnvironmentHost;
use slug_configuration_v2::native::host::ActionEnvironmentHostOs;
use slug_configuration_v2::native::host::AutoCpuToken;
use slug_configuration_v2::native::host::HostConversionInputs;
use slug_configuration_v2::native::host::HostPathFlavor;
use slug_events_v2::CaptureEvaluationEvents;
use slug_events_v2::EvaluationEvent;
use slug_events_v2::EventBatch;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;
use slug_identity_v2::PackageIdentifier;
use slug_identity_v2::PackagePath;
use slug_loading_v2::CommandRegistrationExpansionKey;
use slug_loading_v2::CommandRegistrationExpansionObservationKey;
use slug_loading_v2::HostPackageInventoryKey;
use slug_loading_v2::HostPackageInventoryObservationError;
use slug_loading_v2::HostPackageInventoryObservationKey;
use slug_loading_v2::ModuleRegistrationExpansionKey;
use slug_loading_v2::ModuleRegistrationExpansionObservationError;
use slug_loading_v2::ModuleRegistrationExpansionObservationKey;
use slug_loading_v2::keys::WorkspaceDirectoryEntry;
use slug_loading_v2::keys::WorkspaceDirectoryEntryKind;
use slug_loading_v2::keys::WorkspaceDirectorySnapshot;
use slug_loading_v2::keys::WorkspaceDirectorySnapshotKey;
use slug_loading_v2::keys::WorkspaceDirectoryValue;
use slug_loading_v2::keys::WorkspaceFileValue;
use slug_loading_v2::keys::WorkspaceSnapshot;
use slug_loading_v2::keys::WorkspaceSnapshotKey;
use slug_loading_v2::package::ToolchainTypeRequirement;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::ObservedPathFrontierError;
use slug_workspace_v2::PathDirectoryEntries;
use slug_workspace_v2::PathDirectoryEntry;
use slug_workspace_v2::PathDirectoryEntryKind;
use slug_workspace_v2::PathDirectoryName;
use slug_workspace_v2::PathLstat;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationEpochError;
use slug_workspace_v2::PathObservationEpochKey;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;
use slug_workspace_v2::WorkspaceRawFileValue;
use slug_workspace_v2::WorkspaceRawSnapshot;
use slug_workspace_v2::WorkspaceRawSnapshotKey;
use slug_workspace_v2::path_observation_shards;
use starlark_map::small_map::SmallMap;

#[path = "starlark_rule/attribute_files.rs"]
mod attribute_files;
mod cc_configure_features;
mod cc_feature_expansion;
#[path = "starlark_rule/directory_args.rs"]
mod directory_args;
mod effective_output_groups;
mod file_output_providers;
mod native_filegroup;
mod native_label_flag;
mod output_group_info;
mod package_specification;
#[path = "starlark_rule/runtime_module_label_tests.rs"]
mod runtime_module_label_tests;
mod rustc_map_each;
#[path = "starlark_rule/starlark_platform_selector_tests.rs"]
mod starlark_platform_selector_tests;
#[path = "starlark_rule/template_variable.rs"]
mod template_variable;
#[path = "starlark_rule/toolchain_declaration_laziness_tests.rs"]
mod toolchain_declaration_laziness_tests;
#[path = "starlark_rule/toolchain_frontier_tests.rs"]
mod toolchain_frontier_tests;
#[path = "starlark_rule/workspace_name.rs"]
mod workspace_name;
#[path = "starlark_rule/workspace_status.rs"]
mod workspace_status;

#[derive(Debug, Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum EventKind {
    Evaluated,
    Reused,
}

#[derive(Default)]
struct AnalysisTracker {
    events: Mutex<Vec<AnalysisActivation>>,
}

#[derive(Debug)]
struct AnalysisActivation {
    label: String,
    kind: EventKind,
    node: DiceNodeId,
    dependencies: Vec<DiceNodeId>,
}

impl AnalysisTracker {
    fn take(&self) -> Vec<AnalysisActivation> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

impl ActivationTracker for AnalysisTracker {
    fn key_activated(
        &self,
        _key: &DynKey,
        _deps: &mut dyn Iterator<Item = &DynKey>,
        _activation_data: ActivationData,
    ) {
    }

    fn tracks_rich_activations(&self) -> bool {
        true
    }

    fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
        let Some(key) = key.downcast_ref::<ConfiguredNodeAnalysisKey>() else {
            return;
        };
        let kind = match activation.kind() {
            ActivationKind::Evaluated => EventKind::Evaluated,
            ActivationKind::Reused => EventKind::Reused,
        };
        self.events.lock().unwrap().push(AnalysisActivation {
            label: key.node().label().to_string(),
            kind,
            node: activation.node(),
            dependencies: activation.dependencies().to_vec(),
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AnalysisEventActivation {
    workspace: PathBuf,
    configured_target: ConfiguredTargetKey,
    kind: ActivationKind,
    batch: Option<EventBatch>,
}

#[derive(Default)]
struct AnalysisEventTracker {
    activations: Mutex<Vec<AnalysisEventActivation>>,
}

impl AnalysisEventTracker {
    fn take(&self) -> Vec<AnalysisEventActivation> {
        std::mem::take(&mut *self.activations.lock().unwrap())
    }
}

impl ActivationTracker for AnalysisEventTracker {
    fn key_activated(
        &self,
        _key: &DynKey,
        _deps: &mut dyn Iterator<Item = &DynKey>,
        _activation_data: ActivationData,
    ) {
    }

    fn tracks_rich_activations(&self) -> bool {
        true
    }

    fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
        let Some(key) = key.downcast_ref::<ConfiguredNodeAnalysisKey>() else {
            return;
        };
        let Some(configured_target) = key.configured_target() else {
            return;
        };
        self.activations
            .lock()
            .unwrap()
            .push(AnalysisEventActivation {
                workspace: key.workspace().as_path().to_path_buf(),
                configured_target: configured_target.clone(),
                kind: activation.kind(),
                batch: activation
                    .evaluation_data()
                    .and_then(|data| data.downcast_ref::<EventBatch>())
                    .map(Dupe::dupe),
            });
    }
}

fn event_texts(batch: &EventBatch) -> Vec<&str> {
    batch
        .events()
        .iter()
        .map(|event| match event {
            EvaluationEvent::StarlarkPrint { text, .. } => text.as_str(),
            EvaluationEvent::Diagnostic { .. } | EvaluationEvent::RepositoryExecuteOutput { .. } => {
                unreachable!("non-print events are not produced by this fixture")
            }
        })
        .collect()
}

fn analysis_event<'a>(
    activations: &'a [AnalysisEventActivation],
    workspace: &std::path::Path,
    configured_target: &ConfiguredTargetKey,
) -> &'a AnalysisEventActivation {
    let mut matching = activations.iter().filter(|activation| {
        activation.kind == ActivationKind::Evaluated
            && activation.workspace == workspace
            && &activation.configured_target == configured_target
    });
    let activation = matching
        .next()
        .unwrap_or_else(|| panic!("missing evaluated activation: {activations:#?}"));
    assert!(
        matching.next().is_none(),
        "duplicate evaluated activation: {activations:#?}"
    );
    activation
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
struct ArgsActionInputKey;

impl fmt::Display for ArgsActionInputKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("test-vector-args-action-input")
    }
}

#[async_trait]
impl Key for ArgsActionInputKey {
    type Value = Arc<ActionSpec>;

    async fn compute(
        &self,
        _ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        panic!("ArgsActionInputKey is injected")
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }
}

#[derive(Debug, Clone, Allocative)]
struct ArgsActionParentKey {
    #[allocative(skip)]
    evaluations: Arc<AtomicUsize>,
}

impl PartialEq for ArgsActionParentKey {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.evaluations, &other.evaluations)
    }
}

impl Eq for ArgsActionParentKey {}

impl Hash for ArgsActionParentKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.evaluations).hash(state);
    }
}

impl fmt::Display for ArgsActionParentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("test-vector-args-action-parent")
    }
}

#[async_trait]
impl Key for ArgsActionParentKey {
    type Value = Arc<ActionSpec>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        self.evaluations.fetch_add(1, Ordering::SeqCst);
        ctx.compute(&ArgsActionInputKey).await.unwrap()
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }
}

fn scratch() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("slug-analysis-rule-{nanos}"));
    fs::create_dir_all(&root).unwrap();
    root
}

fn default_file_paths(info: &DefaultInfo) -> Vec<String> {
    info.file_artifacts()
        .into_iter()
        .map(|artifact| artifact.path().into_owned())
        .collect()
}

fn runfiles_paths(runfiles: &RetainedRunfiles) -> Vec<String> {
    runfiles
        .files
        .to_list()
        .into_iter()
        .map(|value| match value.kind() {
            AnalysisValueKind::Artifact(artifact) => artifact.path().into_owned(),
            _ => unreachable!(),
        })
        .collect()
}

fn directory_snapshot(root: &std::path::Path) -> WorkspaceDirectorySnapshot {
    let mut pending = vec![root.to_path_buf()];
    let mut directories = Vec::new();
    while let Some(directory) = pending.pop() {
        let mut entries = Vec::new();
        for entry in fs::read_dir(&directory).unwrap() {
            let entry = entry.unwrap();
            let file_type = entry.file_type().unwrap();
            let kind = if file_type.is_file() {
                WorkspaceDirectoryEntryKind::RegularFile
            } else if file_type.is_dir() {
                pending.push(entry.path());
                WorkspaceDirectoryEntryKind::Directory
            } else if file_type.is_symlink() {
                WorkspaceDirectoryEntryKind::Symlink
            } else {
                WorkspaceDirectoryEntryKind::Other
            };
            entries.push(WorkspaceDirectoryEntry {
                name: entry.file_name().to_str().unwrap().into(),
                kind,
            });
        }
        directories.push((directory, WorkspaceDirectoryValue::present(entries)));
    }
    WorkspaceDirectorySnapshot {
        directories: Arc::new(directories.into_iter().collect()),
    }
}

fn workspace_snapshot(root: &std::path::Path) -> WorkspaceSnapshot {
    ensure_host_platform_fixture(root);
    let mut pending = vec![root.to_path_buf()];
    let mut files = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                pending.push(entry.path());
            } else if entry.file_type().unwrap().is_file() {
                files.push((
                    entry.path(),
                    WorkspaceFileValue::Present(Arc::new(
                        fs::read_to_string(entry.path()).unwrap(),
                    )),
                ));
            }
        }
    }
    WorkspaceSnapshot {
        files: Arc::new(files.into_iter().collect()),
    }
}

fn raw_snapshot_from_text(snapshot: &WorkspaceSnapshot) -> Arc<WorkspaceRawSnapshot> {
    let mut files = snapshot
        .files
        .iter()
        .map(|(path, value)| {
            let value = match value {
                WorkspaceFileValue::Present(source) => {
                    WorkspaceRawFileValue::Present(Arc::from(source.as_bytes()))
                }
                WorkspaceFileValue::Absent => WorkspaceRawFileValue::Absent,
                WorkspaceFileValue::ReadError(error) => {
                    WorkspaceRawFileValue::ReadError(error.clone())
                }
            };
            (path.clone(), value)
        })
        .collect::<Vec<_>>();
    if let Some(module) = snapshot
        .files
        .keys()
        .find(|path| path.file_name().is_some_and(|name| name == "MODULE.bazel"))
    {
        let lockfile = module.with_file_name("MODULE.bazel.lock");
        if !snapshot.files.contains_key(&lockfile) {
            files.push((lockfile, WorkspaceRawFileValue::Absent));
        }
    }
    Arc::new(WorkspaceRawSnapshot {
        files: Arc::new(files.into_iter().collect()),
    })
}

fn local_repository_materialization_entries(
    workspace: &NormalizedAbsolutePath,
    repositories: &[(&str, &str)],
) -> Vec<RepositoryMaterializationEpochEntry> {
    repositories
        .iter()
        .map(|(canonical_repo, path)| {
            let mut attributes = SmallMap::new();
            let materialization_path = if *canonical_repo == "bazel_tools+" {
                workspace.as_path().join(path).display().to_string().into()
            } else {
                (*path).into()
            };
            attributes.insert(
                "path".into(),
                OverrideAttributeValue::String(materialization_path),
            );
            RepositoryMaterializationEpochEntry {
                request: Arc::new(RepositoryMaterializationRequest {
                    id: RepositoryMaterializationRequestId {
                        workspace: workspace.dupe(),
                        canonical_repo: CanonicalRepoName::new(*canonical_repo).unwrap(),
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
                        logical_root: NormalizedAbsolutePath::new(workspace.as_path().join(path))
                            .unwrap(),
                    },
                }),
                result: RepositoryMaterializationResult::Success(
                    RepositoryMaterializationSuccess::Local,
                ),
            }
        })
        .collect()
}

fn local_repository_materializations(
    workspace: &NormalizedAbsolutePath,
    repositories: &[(&str, &str)],
) -> RepositoryMaterializationResultEpoch {
    RepositoryMaterializationResultEpoch::new(
        workspace.dupe(),
        local_repository_materialization_entries(workspace, repositories),
    )
    .unwrap()
}

fn fixture_materialization_entries(
    workspace: &NormalizedAbsolutePath,
    repositories: &[(&str, &str)],
) -> Vec<RepositoryMaterializationEpochEntry> {
    let mut complete = repositories.to_vec();
    for repository in HOST_PLATFORM_REPOSITORIES {
        if !complete.iter().any(|(name, _)| name == &repository.0) {
            complete.push(*repository);
        }
    }
    local_repository_materialization_entries(workspace, &complete)
}

const HOST_PLATFORM_REPOSITORIES: &[(&str, &str)] =
    &[("bazel_tools+", ".slug_builtin/bazel_tools")];

fn ensure_host_platform_fixture(root: &std::path::Path) {
    let bazel_tools = root.join(".slug_builtin/bazel_tools");
    fs::create_dir_all(&bazel_tools).unwrap();
    fs::write(
        bazel_tools.join("MODULE.bazel"),
        "module(name = 'bazel_tools')\n",
    )
    .unwrap();
    let host = root.join(".slug_test_host");
    fs::create_dir_all(&host).unwrap();
    fs::write(host.join("BUILD.bazel"), "platform(name = \"host\")\n").unwrap();
}

fn root_epoch(root: &std::path::Path) -> PathObservationEpoch {
    root_epoch_with_missing(root, std::iter::empty::<PathBuf>())
}

fn root_epoch_with_listings(
    root: &std::path::Path,
    directories: &[PathBuf],
) -> PathObservationEpoch {
    let base = root_epoch(root);
    let listings = directories.iter().map(|directory| {
        let entries = fs::read_dir(directory).unwrap().map(|entry| {
            let entry = entry.unwrap();
            let file_type = entry.file_type().unwrap();
            let kind = if file_type.is_file() {
                PathDirectoryEntryKind::File
            } else if file_type.is_dir() {
                PathDirectoryEntryKind::Directory
            } else if file_type.is_symlink() {
                PathDirectoryEntryKind::Symlink
            } else {
                PathDirectoryEntryKind::Unknown
            };
            PathDirectoryEntry::new(PathDirectoryName::new(entry.file_name()).unwrap(), kind)
        });
        (
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(directory.clone()).unwrap(),
                PathObservationOperation::DirectoryEntries,
            ),
            Arc::new(PathObservationResult::DirectoryEntries(
                PathOperationResult::Present(PathDirectoryEntries::new(entries)),
            )),
        )
    });
    PathObservationEpoch::from_shared(
        base.observations()
            .iter()
            .map(|(demand, result)| (demand.dupe(), result.dupe()))
            .chain(listings),
    )
    .unwrap()
}

fn root_epoch_with_missing(
    root: &std::path::Path,
    missing: impl IntoIterator<Item = PathBuf>,
) -> PathObservationEpoch {
    builtin_fixture::prepare_if_ordinary(root);
    observation_epoch_with_missing(root, missing)
}

// Explicit fixture owners prepare their complete MODULE/source inputs first.
// Observing those inputs must not change their registry/local selection policy.
fn observation_epoch(root: &std::path::Path) -> PathObservationEpoch {
    observation_epoch_with_missing(root, std::iter::empty::<PathBuf>())
}

fn observation_epoch_with_missing(
    root: &std::path::Path,
    missing: impl IntoIterator<Item = PathBuf>,
) -> PathObservationEpoch {
    ensure_host_platform_fixture(root);
    let snapshot = workspace_snapshot(root);
    observation_epoch_from_snapshot(root, &snapshot, missing)
}

fn observation_epoch_from_snapshot(
    root: &std::path::Path,
    snapshot: &WorkspaceSnapshot,
    missing: impl IntoIterator<Item = PathBuf>,
) -> PathObservationEpoch {
    observation_epoch_from_snapshot_inner(root, snapshot, missing, true)
}

// The false branch is used only by the bounded full-output differential test.
// It retains the original repeated-ancestor algorithm, not another policy.
fn observation_epoch_from_snapshot_inner(
    root: &std::path::Path,
    snapshot: &WorkspaceSnapshot,
    missing: impl IntoIterator<Item = PathBuf>,
    deduplicate_ancestors: bool,
) -> PathObservationEpoch {
    let mut entries = std::collections::BTreeMap::new();
    let mut directories = BTreeSet::from([root.to_path_buf()]);
    for (path, value) in snapshot.files.iter() {
        let demand = |operation| {
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(path.clone()).unwrap(),
                operation,
            )
        };
        entries.insert(
            demand(PathObservationOperation::Lstat),
            PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
                PathNodeKind::RegularFile,
                1,
                1,
                1,
                1,
                0o644,
            ))),
        );
        if let WorkspaceFileValue::Present(value) = value {
            entries.insert(
                demand(PathObservationOperation::FileBytes),
                PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                    value.as_bytes(),
                ))),
            );
        }
        let mut parent = path.parent();
        while let Some(directory) = parent.filter(|directory| directory.starts_with(root)) {
            // Every previously inserted parent already brought its complete
            // ancestor chain. Stop before copying/re-emitting shared parents.
            if deduplicate_ancestors && directories.contains(directory) {
                break;
            }
            directories.insert(directory.to_path_buf());
            entries.insert(
                PathObservationDemand::new(
                    PathObservationNamespace::Host,
                    NormalizedAbsolutePath::new(directory.to_path_buf()).unwrap(),
                    PathObservationOperation::Lstat,
                ),
                PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
                    PathNodeKind::Directory,
                    1,
                    1,
                    1,
                    1,
                    0o755,
                ))),
            );
            parent = directory.parent();
        }
    }
    let mut path = Some(root);
    while let Some(directory) = path {
        entries.insert(
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(directory.to_path_buf()).unwrap(),
                PathObservationOperation::Lstat,
            ),
            PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
                PathNodeKind::Directory,
                1,
                1,
                1,
                1,
                0o755,
            ))),
        );
        path = directory.parent();
    }
    for name in ["REPO.bazel", ".bazelignore", "BUILD"] {
        let path = root.join(name);
        if snapshot.files.get(&path).is_none() {
            entries.insert(
                PathObservationDemand::new(
                    PathObservationNamespace::Host,
                    NormalizedAbsolutePath::new(path).unwrap(),
                    PathObservationOperation::Lstat,
                ),
                PathObservationResult::Lstat(PathOperationResult::Missing),
            );
        }
    }
    let lockfile = NormalizedAbsolutePath::new(root.join("MODULE.bazel.lock")).unwrap();
    entries.insert(
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            lockfile.clone(),
            PathObservationOperation::Lstat,
        ),
        PathObservationResult::Lstat(PathOperationResult::Missing),
    );
    entries.insert(
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            lockfile,
            PathObservationOperation::FileBytes,
        ),
        PathObservationResult::FileBytes(PathOperationResult::Missing),
    );
    for directory in directories {
        for name in ["BUILD", "BUILD.bazel"] {
            let path = directory.join(name);
            if snapshot.files.get(&path).is_none() {
                entries.insert(
                    PathObservationDemand::new(
                        PathObservationNamespace::Host,
                        NormalizedAbsolutePath::new(path).unwrap(),
                        PathObservationOperation::Lstat,
                    ),
                    PathObservationResult::Lstat(PathOperationResult::Missing),
                );
            }
        }
    }
    for path in missing {
        entries.insert(
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(path).unwrap(),
                PathObservationOperation::Lstat,
            ),
            PathObservationResult::Lstat(PathOperationResult::Missing),
        );
    }
    for (demand, result) in builtin_fixture::platform_constraint_observations(root)
        .into_iter()
        .flatten()
    {
        entries.insert(demand, result);
    }
    PathObservationEpoch::new(entries).unwrap()
}

#[derive(Default)]
struct RootActivationTracker {
    activations: Mutex<Vec<(String, ActivationKind)>>,
    batches: Mutex<Vec<(String, EventBatch)>>,
    nodes: Mutex<Vec<(String, DiceNodeId, Vec<DiceNodeId>)>>,
    all_loading: bool,
    loading_gate: Option<LoadingActivationGate>,
}

struct LoadingActivationGate {
    needle: &'static str,
    reached: Mutex<Option<SyncSender<()>>>,
    release: Mutex<Receiver<()>>,
}

impl RootActivationTracker {
    fn with_loading() -> Self {
        Self {
            all_loading: true,
            ..Default::default()
        }
    }

    fn with_loading_gate(
        needle: &'static str,
        reached: SyncSender<()>,
        release: Receiver<()>,
    ) -> Self {
        Self {
            all_loading: true,
            loading_gate: Some(LoadingActivationGate {
                needle,
                reached: Mutex::new(Some(reached)),
                release: Mutex::new(release),
            }),
            ..Default::default()
        }
    }
    fn take(
        &self,
    ) -> (
        Vec<(String, ActivationKind)>,
        Vec<(String, EventBatch)>,
        Vec<(String, DiceNodeId, Vec<DiceNodeId>)>,
    ) {
        (
            std::mem::take(&mut *self.activations.lock().unwrap()),
            std::mem::take(&mut *self.batches.lock().unwrap()),
            std::mem::take(&mut *self.nodes.lock().unwrap()),
        )
    }
}

fn root_activation_identity(key: &ConfiguredTargetKey) -> String {
    let setting = CanonicalLabel::parse("@@//:setting").unwrap();
    format!(
        "resolved/{}={}",
        key.label(),
        key.configuration()
            .starlark_option(&setting)
            .and_then(|option| option.value().as_str())
            .unwrap_or("<default>")
    )
}

fn string_option(label: &str, value: impl Into<compact_str::CompactString>) -> StarlarkOption {
    StarlarkOption::string(
        CanonicalLabel::parse(label).unwrap(),
        value,
        StarlarkOptionScope::Default,
    )
}

fn root_string_option(value: impl Into<compact_str::CompactString>) -> StarlarkOption {
    string_option("@@//:setting", value)
}

fn default_test_configuration() -> SlugConfiguration {
    SlugConfiguration::default_target(
        &HostConversionInputs::new(
            Some(AutoCpuToken::K8),
            Some(HostPathFlavor::Unix),
            None,
            Arc::from([]),
            Arc::from([]),
        )
        .unwrap()
        .with_action_environment_host(ActionEnvironmentHost::without_environment(
            ActionEnvironmentHostOs::Linux,
        )),
    )
    .unwrap()
}

fn test_configuration() -> ConfigurationKey {
    ConfigurationKey::from_slug(
        default_test_configuration()
            .with_host_platform_label(&CanonicalLabel::parse("@@//.slug_test_host:host").unwrap()),
    )
}

fn typed_action_test_configuration() -> ConfigurationKey {
    typed_action_test_configuration_for(HostPathFlavor::Unix, ActionEnvironmentHostOs::Linux)
}

fn expected_output_path(configuration: &ConfigurationKey, relative: &str) -> String {
    let root = slug_build_api_v2::DerivedArtifactRoot::bin(
        configuration.slug_configuration().unwrap().clone(),
    )
    .unwrap();
    format!("{}/{relative}", root.path())
}

fn typed_action_test_configuration_for(
    path_flavor: HostPathFlavor,
    host_os: ActionEnvironmentHostOs,
) -> ConfigurationKey {
    let host = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(path_flavor),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap()
    .with_action_environment_host(ActionEnvironmentHost::without_environment(host_os));
    ConfigurationKey::from_slug(
        SlugConfiguration::default_target(&host)
            .unwrap()
            .with_host_platform_label(&CanonicalLabel::parse("@@//.slug_test_host:host").unwrap()),
    )
}

async fn prepared_analysis_key(
    transaction: &mut DiceComputations<'_>,
    workspace: NormalizedAbsolutePath,
    target: CanonicalLabel,
    base_configuration: ConfigurationKey,
    explicit: Option<StarlarkOption>,
) -> Result<ConfiguredNodeAnalysisKey, String> {
    let configuration = explicit.map_or(base_configuration.clone(), |explicit| {
        base_configuration.with_starlark_option(explicit)
    });
    match prepare_configured_node_analysis(transaction, workspace, target, configuration).await {
        AnalysisPreparationOutcome::Need(needs) => {
            Err(format!("root request returned Needs: {needs:#?}"))
        }
        AnalysisPreparationOutcome::Complete(Ok(key)) => Ok(key),
        AnalysisPreparationOutcome::Complete(Err(error)) => Err(error.to_string()),
    }
}

async fn configured_condition_request(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    configuration: ConfigurationKey,
) -> Result<ConfiguredConditionMatch, String> {
    configured_condition_request_with_inputs(
        dice,
        workspace,
        target,
        configuration,
        root_epoch(workspace),
        &[],
        Arc::new(RootActivationTracker::default()),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn configured_condition_request_with_inputs(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    configuration: ConfigurationKey,
    epoch: PathObservationEpoch,
    repositories: &[(&str, &str)],
    tracker: Arc<RootActivationTracker>,
) -> Result<ConfiguredConditionMatch, String> {
    let mut data = UserComputationData {
        activation_tracker: Some(tracker),
        cycle_detector: Some(analysis_cycle_detector()),
        ..Default::default()
    };
    let host_inputs = builtin_fixture::RepositoryHostInputs::prepare(workspace, &mut data);
    let mut updater = dice.updater_with_data(data);
    host_inputs.inject(&mut updater);
    inject_root_target_inputs(&mut updater, workspace, epoch, repositories);
    let key = ConfiguredConditionKey::new(
        NormalizedAbsolutePath::new(workspace.to_path_buf()).unwrap(),
        ConfiguredTargetKey::new(CanonicalLabel::parse(target).unwrap(), configuration),
    )
    .map_err(|error| error.to_string())?;
    let mut transaction = updater.commit().await;
    match transaction
        .compute(&key)
        .await
        .map_err(|error| error.to_string())?
    {
        AnalysisPreparationOutcome::Need(need) => {
            Err(format!("configured condition returned Needs: {need:?}"))
        }
        AnalysisPreparationOutcome::Complete(Err(error)) => Err(error.to_string()),
        AnalysisPreparationOutcome::Complete(Ok(result)) => {
            result.as_ref().clone().map_err(|error| error.to_string())
        }
    }
}

fn configured_platform_result(
    outcome: ConfiguredPlatformOutcome,
) -> Result<Arc<ConfiguredPlatform>, String> {
    match outcome {
        AnalysisPreparationOutcome::Need(need) => {
            Err(format!("configured platform returned Needs: {need:?}"))
        }
        AnalysisPreparationOutcome::Complete(Err(error)) => Err(error.to_string()),
        AnalysisPreparationOutcome::Complete(Ok(result)) => {
            result.as_ref().clone().map_err(|error| error.to_string())
        }
    }
}

fn activation_codes(activations: &[(String, ActivationKind)]) -> Vec<String> {
    let mut codes = activations
        .iter()
        .map(|(identity, kind)| {
            format!(
                "{identity}:{}",
                match kind {
                    ActivationKind::Evaluated => 'E',
                    ActivationKind::Reused => 'R',
                }
            )
        })
        .collect::<Vec<_>>();
    codes.sort();
    codes
}

impl ActivationTracker for RootActivationTracker {
    fn key_activated(
        &self,
        _key: &DynKey,
        _deps: &mut dyn Iterator<Item = &DynKey>,
        _activation: ActivationData,
    ) {
    }

    fn tracks_rich_activations(&self) -> bool {
        true
    }

    fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
        if let Some(key) = key.downcast_ref::<ConfiguredConditionKey>() {
            let identity = format!("condition/{}", key.target());
            self.activations
                .lock()
                .unwrap()
                .push((identity.clone(), activation.kind()));
            self.nodes.lock().unwrap().push((
                identity,
                activation.node(),
                activation.dependencies().to_vec(),
            ));
            return;
        }
        let analysis = key
            .downcast_ref::<ConfiguredNodeAnalysisKey>()
            .and_then(|key| key.configured_target().map(|target| (target, false)))
            .or_else(|| {
                key.downcast_ref::<ConfiguredNodeAnalysisObservationKey>()
                    .and_then(|key| key.configured_target().map(|target| (target, true)))
            });
        if let Some((target, observed)) = analysis {
            let mut identity = root_activation_identity(target);
            if observed {
                identity.insert_str(0, "observed/");
            }
            self.activations
                .lock()
                .unwrap()
                .push((identity.clone(), activation.kind()));
            self.nodes.lock().unwrap().push((
                identity.clone(),
                activation.node(),
                activation.dependencies().to_vec(),
            ));
            if let Some(batch) = activation
                .evaluation_data()
                .and_then(|data| data.downcast_ref::<EventBatch>())
            {
                self.batches.lock().unwrap().push((identity, batch.dupe()));
            }
        } else if self.all_loading {
            let identity = if let Some(key) = key.downcast_ref::<HostPackageInventoryKey>() {
                Some(format!("package/{key}"))
            } else if let Some(key) = key.downcast_ref::<HostPackageInventoryObservationKey>() {
                Some(format!("package/{key}"))
            } else if let Some(key) = key.downcast_ref::<ModuleRegistrationExpansionKey>() {
                Some(format!("registration/legacy/{}", key.family()))
            } else if let Some(key) =
                key.downcast_ref::<ModuleRegistrationExpansionObservationKey>()
            {
                Some(format!("registration/observed/{}", key.family()))
            } else if let Some(key) = key.downcast_ref::<CommandRegistrationExpansionKey>() {
                Some(format!("registration/command-legacy/{}", key.family()))
            } else if let Some(key) =
                key.downcast_ref::<CommandRegistrationExpansionObservationKey>()
            {
                Some(format!("registration/command-observed/{}", key.family()))
            } else if key
                .downcast_ref::<CommandConfigurationPreparationObservationKey>()
                .is_some()
            {
                Some("command-configuration/observed".to_owned())
            } else if key.downcast_ref::<RootModuleLoadingAnchorKey>().is_some() {
                Some("anchor".to_owned())
            } else {
                None
            };
            if let Some(identity) = identity {
                self.activations
                    .lock()
                    .unwrap()
                    .push((identity.clone(), activation.kind()));
                self.nodes.lock().unwrap().push((
                    identity.clone(),
                    activation.node(),
                    activation.dependencies().to_vec(),
                ));
                if let Some(gate) = &self.loading_gate
                    && identity.contains(gate.needle)
                    && let Some(reached) = gate.reached.lock().unwrap().take()
                {
                    reached.send(()).unwrap();
                    gate.release.lock().unwrap().recv().unwrap();
                }
            }
        }
    }
}

async fn root_string_request_result(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    explicit: Option<&str>,
    tracker: Arc<RootActivationTracker>,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    command_configuration_request_result(
        dice,
        workspace,
        target,
        explicit
            .map(|value| CommandConfigurationOccurrence::starlark("//:setting", Some(value), false))
            .into_iter()
            .collect::<Vec<_>>()
            .into(),
        tracker,
    )
    .await
}

async fn command_configuration_request_result(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    overlay: CommandConfigurationOverlay,
    tracker: Arc<RootActivationTracker>,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    command_configuration_request_result_with_inputs(dice, workspace, target, overlay, tracker, &[])
        .await
}

async fn command_configuration_request_result_with_inputs(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    overlay: CommandConfigurationOverlay,
    tracker: Arc<RootActivationTracker>,
    repositories: &[(&str, &str)],
) -> Result<Arc<ConfiguredNodeResult>, String> {
    command_configuration_request_result_with_generated_inputs(
        dice,
        workspace,
        target,
        overlay,
        tracker,
        repositories,
        true,
    )
    .await
}

async fn command_configuration_request_with_generated_sources(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    overlay: CommandConfigurationOverlay,
    tracker: Arc<RootActivationTracker>,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    command_configuration_request_result_with_generated_inputs(
        dice,
        workspace,
        target,
        overlay,
        tracker,
        &[],
        true,
    )
    .await
}

// Explicit false retains the raw owner: no prefix preparation or tracker phase change.
async fn command_configuration_request_result_with_generated_inputs(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    overlay: CommandConfigurationOverlay,
    tracker: Arc<RootActivationTracker>,
    repositories: &[(&str, &str)],
    prepare_generated: bool,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    let (data, host_inputs) = builtin_fixture::request_data(
        workspace,
        (!prepare_generated).then(|| tracker.clone() as Arc<dyn ActivationTracker>),
        false,
    );
    let mut updater = dice.updater_with_data(data);
    if prepare_generated {
        ensure_host_platform_fixture(workspace);
    }
    let mut saved = if prepare_generated {
        Some(builtin_fixture::capture_generated_inputs(&updater, workspace).await?)
    } else {
        None
    };
    host_inputs.inject(&mut updater);
    let entries = if let Some(saved) = saved.as_mut() {
        inject_ready_root_target_inputs(
            &mut updater,
            workspace,
            builtin_fixture::FixtureObservations::Automatic,
            repositories,
            saved,
        )
    } else {
        inject_root_target_inputs_with_entries(
            &mut updater,
            workspace,
            root_epoch(workspace),
            repositories,
        )
    };
    let mut transaction = updater.commit().await;
    if prepare_generated {
        transaction = builtin_fixture::ready_transaction(
            transaction,
            workspace,
            entries,
            Some(tracker),
            false,
            saved.expect("ready source inputs captured"),
        )
        .await?;
    }
    let preparation = CommandConfigurationPreparationKey::new(
        NormalizedAbsolutePath::new(workspace.to_path_buf()).unwrap(),
        test_configuration(),
        overlay,
    )
    .map_err(|error| error.to_string())?;
    let configuration = match transaction
        .compute(&CommandConfigurationPreparationObservationKey::new(
            preparation,
        ))
        .await
        .map_err(|error| error.to_string())?
    {
        AnalysisPreparationOutcome::Need(_) => {
            return Err("command configuration preparation returned Needs".to_owned());
        }
        AnalysisPreparationOutcome::Complete(Err(error)) => return Err(error.to_string()),
        AnalysisPreparationOutcome::Complete(Ok(observed)) => observed
            .result()
            .as_ref()
            .cloned()
            .map_err(|error| error.to_string())?,
    };
    let analysis_key = prepared_analysis_key(
        &mut transaction,
        NormalizedAbsolutePath::new(workspace.to_path_buf()).unwrap(),
        CanonicalLabel::parse(target).unwrap(),
        configuration,
        None,
    )
    .await?;
    let outcome = transaction
        .compute(&analysis_key)
        .await
        .map_err(|error| error.to_string())?;
    let AnalysisPreparationOutcome::Complete(value) = outcome else {
        return Err("root request returned Needs".to_owned());
    };
    value
        .as_ref()
        .as_ref()
        .cloned()
        .map_err(|error| error.to_string())
}

async fn root_string_request(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    explicit: Option<&str>,
    tracker: Arc<RootActivationTracker>,
) -> Arc<ConfiguredNodeResult> {
    root_string_request_result(dice, workspace, target, explicit, tracker)
        .await
        .unwrap()
}

async fn root_target_request(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    tracker: Arc<RootActivationTracker>,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    root_target_request_with_configuration(dice, workspace, target, test_configuration(), tracker)
        .await
}

async fn root_target_request_with_configuration(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    configuration: ConfigurationKey,
    tracker: Arc<RootActivationTracker>,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    root_target_request_with_explicit_inputs_and_prefix(
        dice,
        workspace,
        target,
        configuration,
        None,
        tracker,
        builtin_fixture::FixtureObservations::Automatic,
        &[],
        true,
    )
    .await
}

fn inject_root_target_inputs(
    updater: &mut DiceTransactionUpdater,
    workspace: &std::path::Path,
    epoch: PathObservationEpoch,
    repositories: &[(&str, &str)],
) {
    inject_root_target_inputs_with_entries(updater, workspace, epoch, repositories);
}

fn inject_root_target_inputs_with_entries(
    updater: &mut DiceTransactionUpdater,
    workspace: &std::path::Path,
    epoch: PathObservationEpoch,
    repositories: &[(&str, &str)],
) -> Vec<RepositoryMaterializationEpochEntry> {
    let prepared = builtin_fixture::prepare_if_ordinary(workspace);
    let mut complete = repositories.to_vec();
    for (name, path) in &prepared {
        if !complete.iter().any(|(existing, _)| existing == name) {
            complete.push((name.as_str(), path.as_str()));
        }
    }
    inject_root_target_inputs_with_policy(updater, workspace, epoch, &complete, false)
}

fn inject_root_target_inputs_with_policy(
    updater: &mut DiceTransactionUpdater,
    workspace: &std::path::Path,
    epoch: PathObservationEpoch,
    repositories: &[(&str, &str)],
    override_bazel_tools: bool,
) -> Vec<RepositoryMaterializationEpochEntry> {
    let text = Arc::new(workspace_snapshot(workspace));
    let raw = raw_snapshot_from_text(&text);
    updater
        .changed_to(vec![(
            WorkspaceSnapshotKey {
                workspace: workspace.to_path_buf(),
            },
            text,
        )])
        .unwrap();
    updater
        .changed_to(vec![(
            WorkspaceRawSnapshotKey {
                workspace: workspace.to_path_buf(),
            },
            raw,
        )])
        .unwrap();
    updater
        .changed_to(vec![(
            WorkspaceDirectorySnapshotKey {
                workspace: workspace.to_path_buf(),
            },
            Arc::new(directory_snapshot(workspace)),
        )])
        .unwrap();
    updater.changed_to(path_observation_shards(&epoch)).unwrap();
    updater
        .changed_to(vec![(PathObservationEpochKey, epoch)])
        .unwrap();
    inject_test_bzlmod_inputs(updater, workspace, repositories, override_bazel_tools)
}

fn inject_test_bzlmod_inputs(
    updater: &mut DiceTransactionUpdater,
    workspace: &std::path::Path,
    repositories: &[(&str, &str)],
    override_bazel_tools: bool,
) -> Vec<RepositoryMaterializationEpochEntry> {
    inject_test_bzlmod_declarations(updater, workspace, repositories, override_bazel_tools, true)
}

fn inject_test_bzlmod_declarations(
    updater: &mut DiceTransactionUpdater,
    workspace: &std::path::Path,
    repositories: &[(&str, &str)],
    override_bazel_tools: bool,
    inject_materializations: bool,
) -> Vec<RepositoryMaterializationEpochEntry> {
    let root = NormalizedAbsolutePath::new(workspace.to_path_buf()).unwrap();
    let entries = fixture_materialization_entries(&root, repositories);
    if inject_materializations {
        updater
            .changed_to(vec![(
                RepositoryMaterializationResultEpochKey {
                    workspace: root.dupe(),
                },
                RepositoryMaterializationResultEpoch::new(root.dupe(), entries.clone()).unwrap(),
            )])
            .unwrap();
    }
    inject_root_package_policy_inputs(
        updater,
        RootPackagePolicyInputs::new(
            root.clone(),
            [root],
            std::iter::empty::<&str>(),
            None,
            Some("warning"),
        )
        .unwrap(),
    )
    .unwrap();
    let command_policy = if override_bazel_tools {
        let value = format!(
            "bazel_tools={}",
            workspace.join(".slug_builtin/bazel_tools").display()
        );
        BzlmodCommandPolicyKey::from_flags_with_module_overrides(
            None,
            false,
            workspace,
            [value.as_str()],
        )
        .unwrap()
    } else {
        BzlmodCommandPolicyKey::from_flags(None, false).unwrap()
    };
    inject_root_module_request_inputs(
        updater,
        workspace,
        command_policy,
        BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
        LockfileMode::Update,
    )
    .unwrap();
    entries
}

fn inject_ready_root_target_inputs(
    updater: &mut DiceTransactionUpdater,
    workspace: &std::path::Path,
    source: impl Into<builtin_fixture::FixtureObservations>,
    repositories: &[(&str, &str)],
    saved: &mut builtin_fixture::SavedInputs,
) -> Vec<RepositoryMaterializationEpochEntry> {
    let prepared = builtin_fixture::prepare_if_ordinary(workspace);
    let mut complete = repositories.to_vec();
    for (name, path) in &prepared {
        if !complete.iter().any(|(old, _)| old == name) {
            complete.push((name.as_str(), path.as_str()));
        }
    }
    let entries = inject_test_bzlmod_declarations(updater, workspace, &complete, false, false);
    saved
        .inject_initial(updater, workspace, entries, source.into())
        .expect("bounded actual initial source inputs")
}

#[allow(clippy::too_many_arguments)]
async fn root_target_request_with_inputs(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    configuration: ConfigurationKey,
    tracker: Arc<RootActivationTracker>,
    epoch: PathObservationEpoch,
    repositories: &[(&str, &str)],
) -> Result<Arc<ConfiguredNodeResult>, String> {
    root_target_request_with_explicit_inputs(
        dice,
        workspace,
        target,
        configuration,
        None,
        tracker,
        epoch,
        repositories,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn root_target_request_with_explicit_inputs(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    configuration: ConfigurationKey,
    explicit: Option<StarlarkOption>,
    tracker: Arc<RootActivationTracker>,
    epoch: PathObservationEpoch,
    repositories: &[(&str, &str)],
) -> Result<Arc<ConfiguredNodeResult>, String> {
    root_target_request_with_explicit_inputs_and_prefix(
        dice,
        workspace,
        target,
        configuration,
        explicit,
        tracker,
        epoch,
        repositories,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
// Explicit false retains the raw owner: no prefix preparation or tracker phase change.
async fn root_target_request_with_explicit_inputs_and_prefix(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    configuration: ConfigurationKey,
    explicit: Option<StarlarkOption>,
    tracker: Arc<RootActivationTracker>,
    epoch: impl Into<builtin_fixture::FixtureObservations>,
    repositories: &[(&str, &str)],
    prepare_prefix: bool,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    let (user_data, host_inputs) = builtin_fixture::request_data(
        workspace,
        (!prepare_prefix).then(|| tracker.clone() as Arc<dyn ActivationTracker>),
        true,
    );
    let mut updater = dice.updater_with_data(user_data);
    if prepare_prefix {
        ensure_host_platform_fixture(workspace);
    }
    let mut saved = if prepare_prefix {
        Some(builtin_fixture::capture_generated_inputs(&updater, workspace).await?)
    } else {
        None
    };
    host_inputs.inject(&mut updater);
    let source = epoch.into();
    let entries = if let Some(saved) = saved.as_mut() {
        inject_ready_root_target_inputs(&mut updater, workspace, source, repositories, saved)
    } else {
        let epoch = match source {
            builtin_fixture::FixtureObservations::Automatic => root_epoch(workspace),
            builtin_fixture::FixtureObservations::Explicit(epoch) => epoch,
        };
        inject_root_target_inputs_with_entries(&mut updater, workspace, epoch, repositories)
    };
    let mut transaction = updater.commit().await;
    if prepare_prefix {
        transaction = builtin_fixture::ready_transaction(
            transaction,
            workspace,
            entries,
            Some(tracker),
            true,
            saved.expect("ready source inputs captured"),
        )
        .await?;
    }
    let analysis_key = prepared_analysis_key(
        &mut transaction,
        NormalizedAbsolutePath::new(workspace.to_path_buf()).unwrap(),
        CanonicalLabel::parse(target).unwrap(),
        configuration,
        explicit,
    )
    .await?;
    let value = transaction
        .compute(&analysis_key)
        .await
        .map_err(|error| error.to_string())?;
    let AnalysisPreparationOutcome::Complete(value) = value else {
        return Err(format!("root target returned Needs: {value:#?}"));
    };
    value
        .as_ref()
        .as_ref()
        .cloned()
        .map_err(|error| error.to_string())
}

#[allow(clippy::too_many_arguments)]
async fn observed_root_target_request_with_inputs(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    configuration: ConfigurationKey,
    tracker: Arc<RootActivationTracker>,
    epoch: PathObservationEpoch,
    repositories: &[(&str, &str)],
) -> Result<Arc<ConfiguredNodeResult>, String> {
    observed_root_target_request_with_inputs_and_prefix(
        dice,
        workspace,
        target,
        configuration,
        tracker,
        epoch,
        repositories,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
// Explicit false retains the raw owner: no prefix preparation or tracker phase change.
async fn observed_root_target_request_with_inputs_and_prefix(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    target: &str,
    configuration: ConfigurationKey,
    tracker: Arc<RootActivationTracker>,
    epoch: impl Into<builtin_fixture::FixtureObservations>,
    repositories: &[(&str, &str)],
    prepare_prefix: bool,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    let (data, host_inputs) = builtin_fixture::request_data(
        workspace,
        (!prepare_prefix).then(|| tracker.clone() as Arc<dyn ActivationTracker>),
        true,
    );
    let mut updater = dice.updater_with_data(data);
    if prepare_prefix {
        ensure_host_platform_fixture(workspace);
    }
    let mut saved = if prepare_prefix {
        Some(builtin_fixture::capture_generated_inputs(&updater, workspace).await?)
    } else {
        None
    };
    host_inputs.inject(&mut updater);
    let source = epoch.into();
    let entries = if let Some(saved) = saved.as_mut() {
        inject_ready_root_target_inputs(&mut updater, workspace, source, repositories, saved)
    } else {
        let epoch = match source {
            builtin_fixture::FixtureObservations::Automatic => root_epoch(workspace),
            builtin_fixture::FixtureObservations::Explicit(epoch) => epoch,
        };
        inject_root_target_inputs_with_entries(&mut updater, workspace, epoch, repositories)
    };
    let mut transaction = updater.commit().await;
    if prepare_prefix {
        transaction = builtin_fixture::ready_transaction(
            transaction,
            workspace,
            entries,
            Some(tracker),
            true,
            saved.expect("ready source inputs captured"),
        )
        .await?;
    }
    let key = ConfiguredNodeAnalysisObservationKey::new(
        NormalizedAbsolutePath::new(workspace.to_path_buf()).unwrap(),
        ConfiguredTargetKey::new(CanonicalLabel::parse(target).unwrap(), configuration),
    )
    .unwrap();
    let value = transaction
        .compute(&key)
        .await
        .map_err(|error| error.to_string())?;
    let AnalysisPreparationOutcome::Complete(Ok(value)) = value else {
        return Err(format!("observed root target did not complete: {value:#?}"));
    };
    value
        .as_ref()
        .as_ref()
        .cloned()
        .map_err(|error| error.to_string())
}

fn provider_value(result: &ConfiguredNodeResult, provider: &ProviderId) -> String {
    result
        .providers()
        .user(provider)
        .unwrap()
        .field("value")
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

fn runfiles_package_names(result: &ConfiguredNodeResult) -> BTreeSet<String> {
    result
        .runfiles_packages()
        .to_list()
        .into_iter()
        .map(|package| package.package().to_string())
        .collect()
}

fn candidate_labels(result: &ConfiguredNodeResult) -> Vec<String> {
    result
        .toolchain_topology()
        .expect("toolchain topology is retained")
        .candidate_execution_platforms()
        .iter()
        .map(|platform| platform.label().to_string())
        .collect()
}

fn selected_toolchain(result: &ConfiguredNodeResult) -> &ConfiguredToolchainSelection {
    result
        .toolchain_topology()
        .unwrap()
        .toolchain()
        .unwrap()
        .rows()
        .iter()
        .find_map(|row| row.selected())
        .unwrap()
}

fn retained_toolchain_marker(context: &ConfiguredActionToolchainContext) -> &str {
    let value = context
        .rows()
        .iter()
        .find_map(|row| row.selected())
        .unwrap()
        .info()
        .field("marker")
        .unwrap();
    let AnalysisValueKind::String(marker) = value.kind() else {
        panic!("test ToolchainInfo marker must be a string")
    };
    marker
}

fn root_setting_value(key: &ConfiguredTargetKey) -> Option<&str> {
    let setting = CanonicalLabel::parse("@@//:setting").unwrap();
    key.configuration()
        .starlark_option(&setting)
        .and_then(|option| option.value().as_str())
}

const TOOLCHAIN_MODULE: &str = "module(name = \"root\")\nregister_execution_platforms(\"//:platform\")\nregister_toolchains(\"//:second\", \"//:first\")\n";
const TOOLCHAIN_DEFS: &str = r#"ConsumerInfo = provider(fields = {"value": ""})
def _first(ctx):
    print("FIRST_LOCAL")
    return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]
def _second(ctx):
    print("SECOND_LOCAL")
    return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]
def _request(ctx):
    print("REQUEST_LOCAL")
    out = ctx.actions.declare_file("request.out")
    ctx.actions.write(out, "configured action")
    selected = ctx.toolchains["//:type"]
    direct = platform_common.ToolchainInfo(marker = selected.marker)
    if selected != direct or direct != selected:
        fail("ctx.toolchains must use the shared ToolchainInfo class")
    return [ConsumerInfo(value = selected.marker), DefaultInfo(files = depset([out]))]
first_impl = rule(implementation = _first, attrs = {"marker": attr.string(mandatory = True)})
second_impl = rule(implementation = _second, attrs = {"marker": attr.string(mandatory = True)})
request = rule(implementation = _request, toolchains = ["//:type"])
"#;
const TOOLCHAIN_BUILD: &str = "load(\":defs.bzl\", \"first_impl\", \"request\", \"second_impl\")\nconstraint_setting(name = \"setting\")\nconstraint_value(name = \"linux\", constraint_setting = \":setting\")\nconstraint_value(name = \"other\", constraint_setting = \":setting\")\nplatform(name = \"platform\", constraint_values = [\":linux\"])\ntoolchain_type(name = \"type\")\nfirst_impl(name = \"first_impl\", marker = \"first\")\nsecond_impl(name = \"second_impl\", marker = \"second\")\ntoolchain(name = \"first\", toolchain_type = \":type\", toolchain = \":first_impl\", exec_compatible_with = [\":linux\"])\ntoolchain(name = \"second\", toolchain_type = \":type\", toolchain = \":second_impl\", exec_compatible_with = [\":linux\"])\nrequest(name = \"request\")\n";
const TOPOLOGY_MODULE: &str = "module(name = \"root\")\nregister_execution_platforms(\"//:first_platform\", \"//:second_platform\")\nregister_toolchains(\"//:first_toolchain\", \"//:second_toolchain\")\n";
const TOPOLOGY_BUILD: &str = "load(\":defs.bzl\", \"first_impl\", \"request\", \"second_impl\")\nconstraint_setting(name = \"selection\")\nconstraint_value(name = \"first\", constraint_setting = \":selection\")\nconstraint_value(name = \"second\", constraint_setting = \":selection\")\nplatform(name = \"first_platform\", constraint_values = [\":first\"], exec_properties = {\"z\": \"last\", \"a\": \"first\"})\nplatform(name = \"second_platform\", constraint_values = [\":second\"])\ntoolchain_type(name = \"type\")\nfirst_impl(name = \"first_impl\", marker = \"first\")\nsecond_impl(name = \"second_impl\", marker = \"second\")\nfirst_impl(name = \"orphan\", marker = \"orphan\")\ntoolchain(name = \"first_toolchain\", toolchain_type = \":type\", toolchain = \":first_impl\", exec_compatible_with = [\":first\"])\ntoolchain(name = \"second_toolchain\", toolchain_type = \":type\", toolchain = \":second_impl\", exec_compatible_with = [\":second\"])\nrequest(name = \"request\")\n";

async fn toolchain_case(
    module: &str,
    defs: &str,
    build: &str,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    toolchain_case_with_prefix(module, defs, build, true).await
}

async fn toolchain_case_with_prefix(
    module: &str,
    defs: &str,
    build: &str,
    prepare_prefix: bool,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), module).unwrap();
    fs::write(workspace.join("defs.bzl"), defs).unwrap();
    fs::write(workspace.join("BUILD.bazel"), build).unwrap();
    root_target_request_with_explicit_inputs_and_prefix(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        "@@//:request",
        test_configuration(),
        None,
        Arc::new(RootActivationTracker::default()),
        root_epoch(&workspace),
        &[],
        prepare_prefix,
    )
    .await
}

async fn toolchain_case_error(workspace: &PathBuf, observed: bool, case: &str) -> String {
    let tracker = Arc::new(RootActivationTracker::default());
    if observed {
        observed_root_target_request_with_inputs(
            &Dice::builder().build(DetectCycles::Enabled),
            workspace,
            "@@//:request",
            test_configuration(),
            tracker,
            root_epoch(workspace),
            &[],
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("{case} unexpectedly succeeded in observed mode"))
    } else {
        root_target_request(
            &Dice::builder().build(DetectCycles::Enabled),
            workspace,
            "@@//:request",
            tracker,
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("{case} unexpectedly succeeded in legacy mode"))
    }
}

async fn topology_platform(
    dice: &Arc<Dice>,
    workspace: &PathBuf,
    configuration: &ConfigurationKey,
) -> Result<Arc<ConfiguredNodeResult>, String> {
    root_target_request_with_configuration(
        dice,
        workspace,
        "@@//:first_platform",
        configuration.clone(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
}

#[tokio::test]
async fn root_toolchain_selection_prepares_builtin_marker_context_in_registration_order() {
    let workspace = scratch();
    let module = workspace.join("MODULE.bazel");
    let defs = workspace.join("defs.bzl");
    let build = workspace.join("BUILD.bazel");
    fs::write(&module, TOOLCHAIN_MODULE).unwrap();
    fs::write(&defs, TOOLCHAIN_DEFS).unwrap();
    fs::write(&build, TOOLCHAIN_BUILD).unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(RootActivationTracker::with_loading());
    let consumer = ProviderId::new("//:defs.bzl", "ConsumerInfo").unwrap();
    let first = root_target_request(&dice, &workspace, "@@//:request", tracker.clone())
        .await
        .unwrap();
    assert_eq!(provider_value(&first, &consumer), "second");
    assert_eq!(first.actions().len(), 1);
    assert_eq!(
        first.declared_outputs(),
        &[expected_output_path(
            first.configured_target_key().unwrap().configuration(),
            "request.out"
        )]
    );
    assert!(first.diagnostics().is_empty());
    assert_eq!(
        candidate_labels(&first),
        vec!["@@//:platform", "@@//.slug_test_host:host"]
    );
    let toolchain = first.toolchain_topology().unwrap().toolchain().unwrap();
    let row = &toolchain.rows()[0];
    let selection = row.selected().unwrap();
    assert_eq!(
        toolchain.execution_platform().label().to_string(),
        "@@//:platform"
    );
    assert_eq!(selection.declaration().to_string(), "@@//:second");
    assert_eq!(row.requested().label().to_string(), "@@//:type");
    assert_eq!(
        selection.implementation().label().to_string(),
        "@@//:second_impl"
    );
    let context = first.actions()[0].context();
    assert_eq!(
        context.execution_state(),
        ActionExecutionState::SelectedToolchain
    );
    assert_eq!(context.owner(), first.configured_target_key().unwrap());
    assert_eq!(
        context.exec_group(),
        &slug_analysis_v2::ConfiguredExecGroup::Default
    );
    assert_eq!(
        retained_toolchain_marker(context.toolchain().unwrap()),
        "second"
    );
    assert_eq!(
        first
            .edges()
            .iter()
            .map(|edge| edge.kind())
            .collect::<Vec<_>>(),
        vec![
            &ConfiguredEdgeKind::ToolchainRequirement,
            &ConfiguredEdgeKind::SelectedToolchainImplementation,
            &ConfiguredEdgeKind::CandidateExecutionPlatform { index: 0 },
            &ConfiguredEdgeKind::CandidateExecutionPlatform { index: 1 },
        ]
    );
    assert!(
        first
            .edges()
            .iter()
            .all(|edge| edge.implicit() && !edge.tool())
    );
    let warm = root_target_request(&dice, &workspace, "@@//:request", tracker.clone())
        .await
        .unwrap();
    assert_eq!(warm, first);

    fs::write(
        &module,
        TOOLCHAIN_MODULE.replacen(
            "\"//:second\", \"//:first\"",
            "\"//:first\", \"//:second\"",
            1,
        ),
    )
    .unwrap();
    let reordered = root_target_request(&dice, &workspace, "@@//:request", tracker.clone())
        .await
        .unwrap();
    assert_eq!(provider_value(&reordered, &consumer), "first");
    assert_eq!(
        selected_toolchain(&reordered).declaration().to_string(),
        "@@//:first"
    );

    fs::write(&module, TOOLCHAIN_MODULE).unwrap();
    let restored = root_target_request(&dice, &workspace, "@@//:request", tracker.clone())
        .await
        .unwrap();
    assert_eq!(provider_value(&restored, &consumer), "second");
    assert_eq!(restored, first);
    let (activations, batches, nodes) = tracker.take();
    let identities = activations
        .iter()
        .map(|(identity, _)| identity.as_str())
        .collect::<Vec<_>>();
    assert!(
        identities
            .iter()
            .any(|identity| identity.contains("@@//:request")),
        "{identities:#?}"
    );
    let local = |label: &str| {
        batches
            .iter()
            .find(|(identity, _)| identity.contains(label))
            .map(|(_, batch)| event_texts(batch))
    };
    assert_eq!(local("@@//:request"), Some(vec!["REQUEST_LOCAL"]));
    assert_eq!(local("@@//:second_impl"), Some(vec!["SECOND_LOCAL"]));
    let request = nodes
        .iter()
        .find(|(identity, _, _)| identity.contains("@@//:request"))
        .unwrap();
    let selected = nodes
        .iter()
        .find(|(identity, _, _)| identity.contains("@@//:second_impl"))
        .unwrap();
    assert!(request.2.contains(&selected.1));
    assert!(
        identities
            .iter()
            .any(|identity| identity.contains("@@//:first_impl")),
        "{identities:#?}"
    );
    assert!(
        identities
            .iter()
            .any(|identity| identity.contains("@@//:second_impl")),
        "{identities:#?}"
    );
    assert!(identities.contains(&"anchor"), "{identities:#?}");
    assert!(
        identities
            .iter()
            .any(|identity| identity.starts_with("package/")),
        "{identities:#?}"
    );

    fs::write(
        &build,
        TOOLCHAIN_BUILD.replacen("marker = \"second\"", "marker = \"edited\"", 1),
    )
    .unwrap();
    let edited = root_target_request(
        &dice,
        &workspace,
        "@@//:request",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(provider_value(&edited, &consumer), "edited");
    fs::write(&build, TOOLCHAIN_BUILD).unwrap();
    let marker_restored = root_target_request(
        &dice,
        &workspace,
        "@@//:request",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(marker_restored, first);

    fs::remove_file(&build).unwrap();
    assert!(
        root_target_request(
            &dice,
            &workspace,
            "@@//:request",
            Arc::new(RootActivationTracker::default())
        )
        .await
        .is_err()
    );
    fs::write(&build, TOOLCHAIN_BUILD).unwrap();
    let recreated = root_target_request(
        &dice,
        &workspace,
        "@@//:request",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(recreated, first);
}

#[tokio::test]
async fn command_registrations_precede_module_and_empty_overlay_restores_module_only_result() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), TOOLCHAIN_MODULE).unwrap();
    fs::write(workspace.join("defs.bzl"), TOOLCHAIN_DEFS).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        TOOLCHAIN_BUILD.replacen(
            "platform(name = \"platform\", constraint_values = [\":linux\"])",
            "platform(name = \"platform\", constraint_values = [\":linux\"])\nplatform(name = \"command_platform\", constraint_values = [\":linux\"])",
            1,
        ),
    )
    .unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let consumer = ProviderId::new("//:defs.bzl", "ConsumerInfo").unwrap();
    let overlay: CommandConfigurationOverlay = vec![
        CommandConfigurationOccurrence::extra_toolchains("//:first,-//:first"),
        CommandConfigurationOccurrence::extra_execution_platforms(
            "//:command_platform,-//:command_platform,//:command_platform",
        ),
    ]
    .into();
    let first = command_configuration_request_with_generated_sources(
        &dice,
        &workspace,
        "@@//:request",
        overlay.clone(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(provider_value(&first, &consumer), "first");
    assert_eq!(
        candidate_labels(&first),
        [
            "@@//:command_platform",
            "@@//:platform",
            "@@//.slug_test_host:host",
        ]
    );
    assert_eq!(
        selected_toolchain(&first).declaration().to_string(),
        "@@//:first"
    );

    let module_only = command_configuration_request_with_generated_sources(
        &dice,
        &workspace,
        "@@//:request",
        CommandConfigurationOverlay::default(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(provider_value(&module_only, &consumer), "second");
    assert_eq!(
        candidate_labels(&module_only),
        ["@@//:platform", "@@//.slug_test_host:host"]
    );

    let restored = command_configuration_request_with_generated_sources(
        &dice,
        &workspace,
        "@@//:request",
        overlay,
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(restored, first);
}

#[tokio::test]
async fn root_toolchain_topology_retains_intrinsic_candidates_selection_and_constraint_chain() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), TOPOLOGY_MODULE).unwrap();
    fs::write(workspace.join("defs.bzl"), TOOLCHAIN_DEFS).unwrap();
    fs::write(workspace.join("BUILD.bazel"), TOPOLOGY_BUILD).unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = || Arc::new(RootActivationTracker::default());

    let direct_tracker = Arc::new(RootActivationTracker::with_loading());
    let direct_impl =
        root_target_request(&dice, &workspace, "@@//:first_impl", direct_tracker.clone())
            .await
            .unwrap();
    let direct_loading = direct_tracker.take().0;
    assert_eq!(
        direct_loading
            .iter()
            .filter(|(identity, _)| identity.starts_with("registration/legacy/"))
            .map(|(identity, _)| identity.as_str())
            .collect::<Vec<_>>(),
        [
            "registration/legacy/execution-platforms",
            "registration/legacy/execution-platforms",
            "registration/legacy/toolchains",
        ]
    );
    assert_eq!(
        candidate_labels(&direct_impl),
        vec![
            "@@//:first_platform",
            "@@//:second_platform",
            "@@//.slug_test_host:host",
        ]
    );
    assert!(
        direct_impl
            .toolchain_topology()
            .unwrap()
            .toolchain()
            .is_none()
    );
    assert_eq!(
        direct_impl
            .edges()
            .iter()
            .map(|edge| edge.kind())
            .collect::<Vec<_>>(),
        vec![
            &ConfiguredEdgeKind::CandidateExecutionPlatform { index: 0 },
            &ConfiguredEdgeKind::CandidateExecutionPlatform { index: 1 },
            &ConfiguredEdgeKind::CandidateExecutionPlatform { index: 2 },
        ]
    );
    assert!(direct_impl.edges().iter().all(|edge| {
        edge.configured_target().is_some_and(|target| {
            target.configuration().kind() == slug_analysis_v2::ConfigurationKind::Exec
        })
    }));

    let first = root_target_request(&dice, &workspace, "@@//:request", tracker())
        .await
        .unwrap();
    let first_context = first.actions()[0].context();
    let first_toolchain = first.toolchain_topology().unwrap().toolchain().unwrap();
    let first_selection = selected_toolchain(&first);
    let target_configuration = test_configuration();
    let exec_configuration = ConfigurationKey::from_slug(
        target_configuration
            .slug_configuration()
            .unwrap()
            .to_exec_for_platform(&CanonicalLabel::parse("@@//:first_platform").unwrap())
            .unwrap(),
    );
    assert_eq!(
        first_toolchain.execution_platform().configuration(),
        &exec_configuration
    );
    let platform = topology_platform(&dice, &workspace, &exec_configuration)
        .await
        .unwrap();
    assert_eq!(
        first_selection.declaration().to_string(),
        "@@//:first_toolchain"
    );
    assert_eq!(
        first_selection.implementation().label().to_string(),
        "@@//:first_impl"
    );
    assert_eq!(
        first_toolchain.execution_platform().label().to_string(),
        "@@//:first_platform"
    );
    assert_eq!(
        root_target_request(&dice, &workspace, "@@//:first_impl", tracker())
            .await
            .unwrap(),
        direct_impl
    );

    fs::write(
        workspace.join("MODULE.bazel"),
        TOPOLOGY_MODULE.replace(
            "\"//:first_platform\", \"//:second_platform\"",
            "\"//:second_platform\", \"//:first_platform\"",
        ),
    )
    .unwrap();
    let second = root_target_request(&dice, &workspace, "@@//:request", tracker())
        .await
        .unwrap();
    let second_selection = selected_toolchain(&second);
    assert_eq!(
        second_selection.declaration().to_string(),
        "@@//:second_toolchain"
    );
    assert_eq!(
        second
            .toolchain_topology()
            .unwrap()
            .toolchain()
            .unwrap()
            .execution_platform()
            .label()
            .to_string(),
        "@@//:second_platform"
    );
    fs::write(workspace.join("MODULE.bazel"), TOPOLOGY_MODULE).unwrap();
    assert_eq!(
        root_target_request(&dice, &workspace, "@@//:request", tracker())
            .await
            .unwrap(),
        first
    );

    assert_eq!(platform.kind(), &ConfiguredNodeKind::Platform);
    assert_eq!(
        platform
            .platform_semantic_fact()
            .unwrap()
            .exec_properties
            .as_ref(),
        &[("a".into(), "first".into()), ("z".into(), "last".into())]
    );
    assert_eq!(platform.edges().len(), 1);
    assert_eq!(
        first_context.platform_fact(),
        platform.platform_semantic_fact()
    );
    assert_eq!(
        retained_toolchain_marker(first_context.toolchain().unwrap()),
        "first"
    );
    assert_eq!(first_context.platform_constraints().len(), 1);
    assert_eq!(
        first_context.platform_constraints()[0]
            .constraint_value()
            .label()
            .to_string(),
        "@@//:first"
    );
    assert_eq!(
        first_context.platform_constraints()[0]
            .constraint_setting()
            .label()
            .to_string(),
        "@@//:selection"
    );
    assert_eq!(
        platform.edges()[0].kind(),
        &ConfiguredEdgeKind::PlatformConstraint { index: 0 }
    );
    let value = root_target_request_with_configuration(
        &dice,
        &workspace,
        "@@//:first",
        exec_configuration.clone(),
        tracker(),
    )
    .await
    .unwrap();
    assert_eq!(value.kind(), &ConfiguredNodeKind::ConstraintValue);
    assert_eq!(
        value.edges()[0].kind(),
        &ConfiguredEdgeKind::ConstraintSetting
    );
    let setting = root_target_request_with_configuration(
        &dice,
        &workspace,
        "@@//:selection",
        exec_configuration.clone(),
        tracker(),
    )
    .await
    .unwrap();
    assert_eq!(setting.kind(), &ConfiguredNodeKind::ConstraintSetting);
    assert!(setting.edges().is_empty());

    let reordered_source = TOPOLOGY_BUILD.replace(
        "{\"z\": \"last\", \"a\": \"first\"}",
        "{\"a\": \"first\", \"z\": \"last\"}",
    );
    fs::write(workspace.join("BUILD.bazel"), &reordered_source).unwrap();
    let reordered = topology_platform(&dice, &workspace, &exec_configuration)
        .await
        .unwrap();
    assert_eq!(reordered, platform);
    fs::write(
        workspace.join("BUILD.bazel"),
        reordered_source.replace("\"last\"", "\"edited\""),
    )
    .unwrap();
    assert_ne!(
        topology_platform(&dice, &workspace, &exec_configuration)
            .await
            .unwrap(),
        platform
    );
    assert_ne!(
        root_target_request(&dice, &workspace, "@@//:request", tracker())
            .await
            .unwrap(),
        first
    );
    fs::write(workspace.join("BUILD.bazel"), TOPOLOGY_BUILD).unwrap();
    assert_eq!(
        topology_platform(&dice, &workspace, &exec_configuration)
            .await
            .unwrap(),
        platform
    );
    assert_eq!(
        root_target_request(&dice, &workspace, "@@//:request", tracker())
            .await
            .unwrap(),
        first
    );
    let direct_platform = root_target_request(&dice, &workspace, "@@//:first_platform", tracker())
        .await
        .unwrap();
    assert_eq!(direct_platform.kind(), &ConfiguredNodeKind::Platform);
    let direct_toolchain =
        root_target_request(&dice, &workspace, "@@//:first_toolchain", tracker())
            .await
            .unwrap();
    assert_eq!(
        direct_toolchain.kind(),
        &ConfiguredNodeKind::ToolchainDeclaration
    );
    let orphan_tracker = Arc::new(RootActivationTracker::with_loading());
    let orphan = root_target_request(&dice, &workspace, "@@//:orphan", orphan_tracker.clone())
        .await
        .unwrap();
    assert_eq!(
        candidate_labels(&orphan),
        [
            "@@//:first_platform",
            "@@//:second_platform",
            "@@//.slug_test_host:host",
        ]
    );
    assert_eq!(orphan.edges().len(), 3);
    assert!(
        orphan_tracker
            .take()
            .0
            .iter()
            .all(|(identity, _)| identity != "anchor")
    );

    fs::write(
        workspace.join("MODULE.bazel"),
        TOPOLOGY_MODULE.replace(
            "register_execution_platforms(",
            "register_execution_platforms(\"@external//:platform\", ",
        ),
    )
    .unwrap();
    assert!(
        root_target_request(&dice, &workspace, "@@//:first_impl", tracker())
            .await
            .unwrap_err()
            .contains("target pattern repository '@external' is not visible")
    );
    fs::write(
        workspace.join("BUILD.bazel"),
        TOPOLOGY_BUILD.replace(
            "exec_properties = {\"z\": \"last\", \"a\": \"first\"}",
            "exec_properties = {\"z\": \"last\", \"a\": \"first\"}, remote_execution_properties = \"legacy\"",
        ),
    )
    .unwrap();
    assert!(
        topology_platform(&dice, &workspace, &exec_configuration)
            .await
            .unwrap_err()
            .contains("unsupported nondefault attribute remote_execution_properties")
    );
}

#[tokio::test]
async fn root_toolchain_resolution_rejects_every_native_reference_and_selection_mismatch() {
    let cases = vec![
        (
            "required kind",
            TOOLCHAIN_MODULE.to_owned(),
            TOOLCHAIN_DEFS.replace("[\"//:type\"]", "[\"//:setting\"]"),
            TOOLCHAIN_BUILD.to_owned(),
            "required toolchain type",
        ),
        (
            "platform kind",
            TOOLCHAIN_MODULE.replace("//:platform", "//:type"),
            TOOLCHAIN_DEFS.to_owned(),
            TOOLCHAIN_BUILD.to_owned(),
            "invalid semantic shape",
        ),
        (
            "toolchain kind",
            TOOLCHAIN_MODULE.replace("//:second", "//:type"),
            TOOLCHAIN_DEFS.to_owned(),
            TOOLCHAIN_BUILD.to_owned(),
            "not toolchain",
        ),
        (
            "setting reference",
            TOOLCHAIN_MODULE.to_owned(),
            TOOLCHAIN_DEFS.to_owned(),
            TOOLCHAIN_BUILD.replacen(
                "constraint_setting = \":setting\"",
                "constraint_setting = \":type\"",
                1,
            ),
            "non-constraint setting",
        ),
        (
            "type reference",
            TOOLCHAIN_MODULE.to_owned(),
            TOOLCHAIN_DEFS.to_owned(),
            TOOLCHAIN_BUILD.replacen(
                "toolchain_type = \":type\"",
                "toolchain_type = \":setting\"",
                1,
            ),
            "non-toolchain type",
        ),
        (
            "implementation reference",
            TOOLCHAIN_MODULE.to_owned(),
            TOOLCHAIN_DEFS.to_owned(),
            TOOLCHAIN_BUILD.replacen("toolchain = \":second_impl\"", "toolchain = \":type\"", 1),
            "selected toolchain implementation is not a Starlark rule",
        ),
        (
            "exec reference",
            TOOLCHAIN_MODULE.to_owned(),
            TOOLCHAIN_DEFS.to_owned(),
            TOOLCHAIN_BUILD.replacen(
                "exec_compatible_with = [\":linux\"]",
                "exec_compatible_with = [\":type\"]",
                1,
            ),
            "configured constraint value",
        ),
        (
            "platform duplicate",
            TOOLCHAIN_MODULE.to_owned(),
            TOOLCHAIN_DEFS.to_owned(),
            TOOLCHAIN_BUILD.replace(
                "constraint_values = [\":linux\"]",
                "constraint_values = [\":linux\", \":other\"]",
            ),
            "duplicate constraint setting",
        ),
        (
            "exec duplicate",
            TOOLCHAIN_MODULE.to_owned(),
            TOOLCHAIN_DEFS.to_owned(),
            TOOLCHAIN_BUILD.replacen(
                "exec_compatible_with = [\":linux\"]",
                "exec_compatible_with = [\":linux\", \":other\"]",
                1,
            ),
            "duplicate execution constraint setting",
        ),
        (
            "target-to-exec with explicit constraint",
            TOOLCHAIN_MODULE.to_owned(),
            TOOLCHAIN_DEFS.to_owned(),
            TOOLCHAIN_BUILD.replacen(
                "exec_compatible_with = [\":linux\"])",
                "exec_compatible_with = [\":linux\"], use_target_platform_constraints = True)",
                1,
            ),
            "cannot combine use_target_platform_constraints",
        ),
        (
            "no pair",
            TOOLCHAIN_MODULE.to_owned(),
            TOOLCHAIN_DEFS.to_owned(),
            TOOLCHAIN_BUILD.replace(
                "exec_compatible_with = [\":linux\"]",
                "exec_compatible_with = [\":other\"]",
            ),
            "no compatible toolchain",
        ),
    ];
    for (name, module, defs, build, expected) in cases {
        let error = match toolchain_case(&module, &defs, &build).await {
            Err(error) => error,
            Ok(_) => panic!("{name}: unexpectedly succeeded"),
        };
        assert!(error.contains(expected), "{name}: {error}");
    }
}

#[tokio::test]
async fn root_toolchain_resolution_filters_target_compatibility_and_target_to_exec_constraints() {
    let module =
        TOOLCHAIN_MODULE.replace("\"//:second\", \"//:first\"", "\"//:first\", \"//:second\"");
    let cases = [
        (
            "target compatibility",
            TOOLCHAIN_BUILD.replacen(
                "exec_compatible_with = [\":linux\"])",
                "exec_compatible_with = [\":linux\"], target_compatible_with = [\":linux\"])",
                1,
            ),
            "@@//:second",
            "@@//:platform",
        ),
        (
            "target-to-exec constraints",
            TOOLCHAIN_BUILD
                .replacen(
                    "exec_compatible_with = [\":linux\"])",
                    "use_target_platform_constraints = True)",
                    1,
                )
                .replacen(
                    "exec_compatible_with = [\":linux\"])",
                    "exec_compatible_with = [\":other\"])",
                    1,
                ),
            "@@//:first",
            "@@//:target_platform",
        ),
    ];
    for (name, mut build, expected_declaration, expected_platform) in cases {
        let workspace = scratch();
        build.push_str("platform(name = \"target_platform\", constraint_values = [\":other\"])\n");
        fs::write(workspace.join("MODULE.bazel"), &module).unwrap();
        fs::write(workspace.join("defs.bzl"), TOOLCHAIN_DEFS).unwrap();
        fs::write(workspace.join("BUILD.bazel"), build).unwrap();
        let configuration = ConfigurationKey::from_slug(
            default_test_configuration()
                .with_host_platform_label(&CanonicalLabel::parse("@@//:target_platform").unwrap()),
        );
        for observed in [false, true] {
            let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
            let result = if observed {
                observed_root_target_request_with_inputs(
                    &dice,
                    &workspace,
                    "@@//:request",
                    configuration.clone(),
                    Arc::new(RootActivationTracker::default()),
                    root_epoch(&workspace),
                    &[],
                )
                .await
            } else {
                root_target_request_with_configuration(
                    &dice,
                    &workspace,
                    "@@//:request",
                    configuration.clone(),
                    Arc::new(RootActivationTracker::default()),
                )
                .await
            }
            .unwrap_or_else(|error| panic!("{name} observed={observed}: {error}"));
            let selection = selected_toolchain(&result);
            assert_eq!(
                selection.declaration().to_string(),
                expected_declaration,
                "{name} observed={observed}"
            );
            assert_eq!(
                result
                    .toolchain_topology()
                    .unwrap()
                    .toolchain()
                    .unwrap()
                    .execution_platform()
                    .label()
                    .to_string(),
                expected_platform,
                "{name} observed={observed}"
            );
        }
    }
}

#[tokio::test]
async fn configurable_toolchain_target_settings_use_distinct_selector_and_selected_conditions() {
    let module =
        TOOLCHAIN_MODULE.replace("\"//:second\", \"//:first\"", "\"//:first\", \"//:second\"");
    for (selected_mode, expected) in [("fastbuild", "@@//:first"), ("opt", "@@//:second")] {
        let build = format!(
            "config_setting(name = \"choose_settings\", values = {{\"compilation_mode\": \"fastbuild\"}})\n\
             config_setting(name = \"selected_setting\", values = {{\"compilation_mode\": \"{selected_mode}\"}})\n{}",
            TOOLCHAIN_BUILD.replacen(
                "exec_compatible_with = [\":linux\"])",
                "exec_compatible_with = [\":linux\"], target_settings = select({\":choose_settings\": [\":selected_setting\"], \"//conditions:default\": [\":unselected_missing\"]}))",
                1,
            )
        );
        let result = toolchain_case(&module, TOOLCHAIN_DEFS, &build)
            .await
            .unwrap();
        assert_eq!(
            selected_toolchain(&result).declaration().to_string(),
            expected
        );
    }
}

#[tokio::test]
async fn configurable_alias_target_settings_match_selected_leaf_only() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), TOOLCHAIN_MODULE).unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        format!(
            "{TOOLCHAIN_DEFS}\ndef _mode(ctx): return []\nmode = rule(implementation = _mode, build_setting = config.string(flag = True))\n"
        ),
    )
    .unwrap();
    let build = TOOLCHAIN_BUILD.replace(
        "exec_compatible_with = [\":linux\"])",
        "exec_compatible_with = [\":linux\"], target_settings = [\":selected_mode\"])",
    );
    fs::write(
        workspace.join("BUILD.bazel"),
        format!(
            "load(':defs.bzl', 'mode')\n{build}\nmode(name='mode', build_setting_default='unused')\n\
             config_setting(name='alpha', flag_values={{':mode':'alpha'}})\n\
             config_setting(name='beta', flag_values={{':mode':'beta'}})\n\
             alias(name='selected_mode', actual=select({{':alpha':':alpha', '//conditions:default':':beta'}}))\n"
        ),
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    for (mode, expected) in [
        ("alpha", ConfiguredConditionMatch::Match),
        ("beta", ConfiguredConditionMatch::Match),
        ("gamma", ConfiguredConditionMatch::NoMatch),
    ] {
        let configuration =
            test_configuration().with_starlark_option(string_option("@@//:mode", mode));
        assert_eq!(
            configured_condition_request(
                &dice,
                &workspace,
                "@@//:selected_mode",
                configuration.clone()
            )
            .await
            .unwrap(),
            expected,
            "{mode} condition"
        );
        let result = root_target_request_with_configuration(
            &dice,
            &workspace,
            "@@//:request",
            configuration,
            Arc::new(RootActivationTracker::default()),
        )
        .await;
        if mode == "gamma" {
            let error = result.unwrap_err();
            assert!(error.contains("no compatible toolchain"), "{error}");
        } else {
            assert_eq!(
                selected_toolchain(&result.unwrap())
                    .declaration()
                    .to_string(),
                "@@//:second",
                "{mode} toolchain"
            );
        }
    }
}

#[tokio::test]
async fn configured_condition_alias_selects_target_and_exec_leaves_and_restores() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name='root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _mode(ctx): return []\nmode = rule(implementation=_mode, build_setting=config.string(flag=True))\n",
    )
    .unwrap();
    let build = workspace.join("BUILD.bazel");
    let original = r#"load(':defs.bzl', 'mode')
mode(name='mode', build_setting_default='unused')
platform(name='platform')
config_setting(name='choose_alpha', flag_values={':mode':'alpha'})
config_setting(name='leaf_alpha', flag_values={':mode':'alpha'})
config_setting(name='leaf_beta', flag_values={':mode':'beta'})
alias(name='selected', actual=select({':choose_alpha':':leaf_alpha', '//conditions:default':':leaf_beta'}))
"#;
    fs::write(&build, original).unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    for (mode, expected) in [
        ("alpha", ConfiguredConditionMatch::Match),
        ("beta", ConfiguredConditionMatch::Match),
        ("gamma", ConfiguredConditionMatch::NoMatch),
    ] {
        let target = test_configuration().with_starlark_option(string_option("@@//:mode", mode));
        let exec = ConfigurationKey::from_slug(
            target
                .slug_configuration()
                .unwrap()
                .to_exec_for_platform(&CanonicalLabel::parse("@@//:platform").unwrap())
                .unwrap(),
        );
        for (kind, configuration) in [("target", target), ("exec", exec)] {
            assert_eq!(
                configured_condition_request(&dice, &workspace, "@@//:selected", configuration)
                    .await
                    .unwrap(),
                expected,
                "{mode} {kind}"
            );
        }
    }

    let alpha = test_configuration().with_starlark_option(string_option("@@//:mode", "alpha"));
    fs::write(
        &build,
        original.replace(
            "name='leaf_alpha', flag_values={':mode':'alpha'}",
            "name='leaf_alpha', flag_values={':mode':'gamma'}",
        ),
    )
    .unwrap();
    assert_eq!(
        configured_condition_request(&dice, &workspace, "@@//:selected", alpha.clone())
            .await
            .unwrap(),
        ConfiguredConditionMatch::NoMatch
    );
    fs::write(&build, original).unwrap();
    assert_eq!(
        configured_condition_request(&dice, &workspace, "@@//:selected", alpha)
            .await
            .unwrap(),
        ConfiguredConditionMatch::Match
    );
}

#[tokio::test]
async fn configured_condition_alias_chains_and_rejects_bad_selected_leaves() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name='root')\n").unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"config_setting(name='leaf', values={'compilation_mode':'fastbuild'})
config_setting(name='false_leaf', values={'compilation_mode':'opt'})
alias(name='middle', actual=':leaf')
alias(name='chain', actual=':middle')
filegroup(name='ordinary', srcs=[])
alias(name='wrong_kind', actual=':ordinary')
alias(name='wrong_selected', actual=select({':leaf':':ordinary', '//conditions:default':':leaf'}))
alias(name='wrong_unselected', actual=select({':leaf':':leaf', '//conditions:default':':ordinary'}))
alias(name='selected_false', actual=select({':leaf':':false_leaf', '//conditions:default':':leaf'}))
alias(name='missing', actual=':absent')
alias(name='cycle_a', actual=':cycle_b')
alias(name='cycle_b', actual=':cycle_a')
alias(name='selector_cycle', actual=select({':selector_cycle':':leaf', '//conditions:default':':leaf'}))
"#,
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    assert_eq!(
        configured_condition_request(&dice, &workspace, "@@//:chain", test_configuration())
            .await
            .unwrap(),
        ConfiguredConditionMatch::Match
    );
    assert_eq!(
        configured_condition_request(
            &dice,
            &workspace,
            "@@//:wrong_unselected",
            test_configuration()
        )
        .await
        .unwrap(),
        ConfiguredConditionMatch::Match
    );
    assert_eq!(
        configured_condition_request(
            &dice,
            &workspace,
            "@@//:selected_false",
            test_configuration()
        )
        .await
        .unwrap(),
        ConfiguredConditionMatch::NoMatch
    );
    for (target, expected) in [
        ("wrong_kind", "not a config_setting"),
        ("wrong_selected", "not a config_setting"),
        ("missing", "was not found"),
        ("cycle_a", "cycle"),
        ("selector_cycle", "cycle"),
    ] {
        let error = configured_condition_request(
            &dice,
            &workspace,
            &format!("@@//:{target}"),
            test_configuration(),
        )
        .await
        .unwrap_err();
        assert!(error.contains(expected), "{target}: {error}");
    }
}

#[tokio::test]
async fn configured_condition_alias_equal_truth_leaf_switch_invalidates_specialization() {
    let workspace = scratch();
    fs::create_dir(workspace.join("conditions")).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name='root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"Selected = provider(fields={'value':''})
def _mode(ctx): return []
mode = rule(implementation=_mode, build_setting=config.string(flag=True))
def _probe(ctx): return [Selected(value=ctx.attr.text)]
probe = rule(implementation=_probe, attrs={'text':attr.string()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(':defs.bzl', 'mode', 'probe')
mode(name='mode', build_setting_default='unused')
config_setting(name='base', flag_values={':mode':'alpha'})
probe(name='probe', text=select({'//conditions:selected':'specific', ':base':'base'}))
"#,
    )
    .unwrap();
    let conditions = workspace.join("conditions/BUILD.bazel");
    let original = r#"config_setting(name='choose', flag_values={'//:mode':'alpha'})
config_setting(name='specific', values={'compilation_mode':'fastbuild'}, flag_values={'//:mode':'alpha'})
config_setting(name='equal', flag_values={'//:mode':'alpha'})
alias(name='selected', actual=select({':choose':':specific', '//conditions:default':':equal'}), visibility=['//visibility:public'])
"#;
    fs::write(&conditions, original).unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let configuration =
        test_configuration().with_starlark_option(string_option("@@//:mode", "alpha"));
    let condition = || {
        configured_condition_request(
            &dice,
            &workspace,
            "@@//conditions:selected",
            configuration.clone(),
        )
    };
    let probe = || {
        root_target_request_with_configuration(
            &dice,
            &workspace,
            "@@//:probe",
            configuration.clone(),
            Arc::new(RootActivationTracker::default()),
        )
    };
    let selected = ProviderId::new("//:defs.bzl", "Selected").unwrap();
    assert_eq!(condition().await.unwrap(), ConfiguredConditionMatch::Match);
    let first = probe().await.unwrap();
    assert_eq!(provider_value(&first, &selected), "specific");

    fs::write(
        &conditions,
        original.replace("':choose':':specific'", "':choose':':equal'"),
    )
    .unwrap();
    assert_eq!(condition().await.unwrap(), ConfiguredConditionMatch::Match);
    let error = probe().await.unwrap_err();
    assert!(error.contains("ambiguous matching conditions"), "{error}");

    fs::write(&conditions, original).unwrap();
    assert_eq!(condition().await.unwrap(), ConfiguredConditionMatch::Match);
    assert_eq!(probe().await.unwrap(), first);
}

#[tokio::test]
async fn selected_toolchain_authenticates_builtin_info_and_context_keys() {
    let first_module =
        TOOLCHAIN_MODULE.replace("\"//:second\", \"//:first\"", "\"//:first\", \"//:second\"");
    let cases = [
        (
            "missing builtin",
            TOOLCHAIN_DEFS.replace(
                "return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]",
                "return []",
            ),
            TOOLCHAIN_BUILD.to_owned(),
            "does not provide ToolchainInfo",
        ),
        (
            "user collision",
            format!(
                "ToolchainInfo = provider(fields = {{\"marker\": \"\"}})\n{}",
                TOOLCHAIN_DEFS.replace(
                    "return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]",
                    "return [ToolchainInfo(marker = ctx.attr.marker)]",
                )
            ),
            TOOLCHAIN_BUILD.to_owned(),
            "does not provide ToolchainInfo",
        ),
        (
            "unrequested index",
            TOOLCHAIN_DEFS.replace(
                "ctx.toolchains[\"//:type\"]",
                "ctx.toolchains[\"//:missing\"]",
            ),
            TOOLCHAIN_BUILD.to_owned(),
            "does not contain requested type",
        ),
        (
            "invalid index type",
            TOOLCHAIN_DEFS.replace("ctx.toolchains[\"//:type\"]", "ctx.toolchains[1]"),
            TOOLCHAIN_BUILD.to_owned(),
            "indices must be Labels or Strings",
        ),
    ];
    for (name, defs, build, expected) in cases {
        let error = toolchain_case(&first_module, &defs, &build)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{name}: {error}");
    }
}

#[tokio::test]
async fn selected_toolchain_round_trips_arbitrary_nested_payload_once() {
    let defs = r#"Nested = provider(fields = {"value": ""})
ConsumerInfo = provider(fields = {"value": ""})
PAYLOAD_LABEL = Label("//:payload")
TYPE = Label("//:type")
def _impl(ctx):
    out = ctx.actions.declare_file("payload.txt")
    ctx.actions.write(out, "payload")
    return [
        DefaultInfo(files = depset([out])),
        platform_common.ToolchainInfo(
            label = PAYLOAD_LABEL,
            artifact = out,
            items = ["one", "two"],
            mapping = {"key": "value"},
            record = struct(value = "record"),
            provider = Nested(value = "nested"),
            transitive = depset(["leaf"]),
        ),
    ]
impl = rule(implementation = _impl)
def _request(ctx):
    selected = ctx.toolchains["//:type"]
    again = ctx.toolchains[TYPE]
    if selected != again or again != selected:
        fail("repeated Label/String lookup must return the same value")
    direct = platform_common.ToolchainInfo(
        label = selected.label,
        artifact = selected.artifact,
        items = selected.items,
        mapping = selected.mapping,
        record = selected.record,
        provider = selected.provider,
        transitive = selected.transitive,
    )
    if selected != direct or direct != selected:
        fail("direct and rematerialized ToolchainInfo must compare equally")
    return [ConsumerInfo(value = selected.provider.value)]
request = rule(implementation = _request, toolchains = ["//:type"])
"#;
    let build = r#"load(":defs.bzl", "impl", "request")
platform(name = "platform")
toolchain_type(name = "type")
impl(name = "impl")
toolchain(name = "toolchain", toolchain_type = ":type", toolchain = ":impl")
request(name = "request")
"#;
    let result = toolchain_case(
        "module(name = 'root')\nregister_execution_platforms('//:platform')\nregister_toolchains('//:toolchain')\n",
        defs,
        build,
    )
    .await
    .unwrap();
    assert_eq!(
        provider_value(
            &result,
            &ProviderId::new("//:defs.bzl", "ConsumerInfo").unwrap()
        ),
        "nested"
    );
    let info = selected_toolchain(&result).info();
    assert!(matches!(
        info.field("label").unwrap().kind(),
        AnalysisValueKind::Label(_)
    ));
    assert!(matches!(
        info.field("artifact").unwrap().kind(),
        AnalysisValueKind::Artifact(_)
    ));
    assert!(matches!(
        info.field("items").unwrap().kind(),
        AnalysisValueKind::List(_)
    ));
    assert!(matches!(
        info.field("mapping").unwrap().kind(),
        AnalysisValueKind::Dictionary(_)
    ));
    assert!(matches!(
        info.field("record").unwrap().kind(),
        AnalysisValueKind::Struct(_)
    ));
    assert!(matches!(
        info.field("provider").unwrap().kind(),
        AnalysisValueKind::Provider(_)
    ));
    assert!(matches!(
        info.field("transitive").unwrap().kind(),
        AnalysisValueKind::Depset(_)
    ));
}

fn write_hidden_dependency_rules(workspace: &std::path::Path, repaired: bool) {
    let direct = if repaired { "//:leaf" } else { "//:direct" };
    let cross = if repaired { "//:leaf" } else { "//:cross_a" };
    let defs = format!(
        r#"def _leaf(ctx): return [DefaultInfo()]
leaf = rule(implementation = _leaf)
def _toolchain(ctx): return [platform_common.ToolchainInfo()]
toolchain_impl = rule(implementation = _toolchain)
def _subrule(ctx, **kwargs): fail("subrule implementation ran")
direct_dep = subrule(implementation = _subrule, attrs = {{"_dep": attr.label(default = "{direct}")}})
cross_a_dep = subrule(implementation = _subrule, attrs = {{"_dep": attr.label(default = "//:cross_b")}})
cross_b_dep = subrule(implementation = _subrule, attrs = {{"_dep": attr.label(default = "{cross}")}})
def _subject(ctx): return [DefaultInfo()]
direct_rule = rule(implementation = _subject, subrules = [direct_dep], toolchains = ["//:type"])
cross_a_rule = rule(implementation = _subject, subrules = [cross_a_dep], toolchains = ["//:type"])
cross_b_rule = rule(implementation = _subject, subrules = [cross_b_dep], toolchains = ["//:type"])
"#,
    );
    fs::write(workspace.join("defs.bzl"), defs).unwrap();
}

#[tokio::test]
async fn hidden_dependency_cycles_terminate_and_repair_in_both_key_families() {
    for observed in [false, true] {
        for target in ["@@//:direct", "@@//:cross_a"] {
            let workspace = scratch();
            fs::write(
                workspace.join("MODULE.bazel"),
                "module(name = 'root')\nregister_execution_platforms('//:platform')\nregister_toolchains('//:tc')\n",
            )
            .unwrap();
            fs::write(
                workspace.join("BUILD.bazel"),
                r#"load(":defs.bzl", "cross_a_rule", "cross_b_rule", "direct_rule", "leaf", "toolchain_impl")
platform(name = "platform")
toolchain_type(name = "type")
toolchain_impl(name = "impl")
toolchain(name = "tc", toolchain_type = ":type", toolchain = ":impl")
leaf(name = "leaf")
direct_rule(name = "direct")
cross_a_rule(name = "cross_a")
cross_b_rule(name = "cross_b")
"#,
            )
            .unwrap();
            let dice = Dice::builder().build(DetectCycles::Enabled);
            for repaired in [false, true, false] {
                write_hidden_dependency_rules(&workspace, repaired);
                let tracker = Arc::new(RootActivationTracker::default());
                let result = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    if observed {
                        observed_root_target_request_with_inputs(
                            &dice,
                            &workspace,
                            target,
                            test_configuration(),
                            tracker,
                            root_epoch(&workspace),
                            &[],
                        )
                        .await
                    } else {
                        root_target_request(&dice, &workspace, target, tracker).await
                    }
                })
                .await
                .expect("configured hidden-dependency analysis must terminate");
                if repaired {
                    let result = result.unwrap();
                    assert_eq!(
                        selected_toolchain(&result)
                            .implementation()
                            .label()
                            .to_string(),
                        "@@//:impl"
                    );
                } else {
                    let error = result.unwrap_err();
                    assert!(
                        error.contains("configured alias cycle"),
                        "{target}: {error}"
                    );
                }
            }
            fs::remove_dir_all(workspace).unwrap();
        }
    }
}

#[tokio::test]
async fn declared_dependency_preparation_preserves_error_order_across_shared_packages() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _impl(ctx): fail('rule ran before preparing dependencies')\n\
         subject = rule(implementation = _impl, attrs = {'deps': attr.label_list()})\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl', 'subject')\n\
         subject(name = 'root', deps = ['//a:present', '//b:first_missing', '//a:later_missing'])\n",
    )
    .unwrap();
    for package in ["a", "b"] {
        fs::create_dir(workspace.join(package)).unwrap();
    }
    fs::write(
        workspace.join("a/BUILD.bazel"),
        "filegroup(name = 'present')\n",
    )
    .unwrap();

    for observed in [false, true] {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        for (build, missing) in [
            ("filegroup(name = 'unrelated')\n", "@@//b:first_missing"),
            ("filegroup(name = 'first_missing')\n", "@@//a:later_missing"),
            ("filegroup(name = 'unrelated')\n", "@@//b:first_missing"),
        ] {
            fs::write(workspace.join("b/BUILD.bazel"), build).unwrap();
            let tracker = Arc::new(RootActivationTracker::default());
            let result = if observed {
                observed_root_target_request_with_inputs(
                    &dice,
                    &workspace,
                    "@@//:root",
                    test_configuration(),
                    tracker,
                    root_epoch(&workspace),
                    &[],
                )
                .await
            } else {
                root_target_request(&dice, &workspace, "@@//:root", tracker).await
            };
            let error = result.unwrap_err();
            assert!(
                error.contains(&format!("target `{missing}` was not found")),
                "{error}"
            );
        }
    }
    fs::remove_dir_all(workspace).unwrap();
}

#[tokio::test]
async fn nested_selected_toolchain_cycle_fails_deterministically_and_recovers() {
    let workspace = scratch();
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = 'root')\nregister_execution_platforms('//:platform')\nregister_toolchains('//:outer_tc', '//:inner_tc')\n",
    )
    .unwrap();
    let cyclic_defs = r#"def _impl(ctx):
    return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]
outer_impl = rule(
    implementation = _impl,
    attrs = {"marker": attr.string(mandatory = True)},
    toolchains = ["//:inner_type"],
)
inner_impl = rule(
    implementation = _impl,
    attrs = {"marker": attr.string(mandatory = True)},
    toolchains = ["//:outer_type"],
)
request = rule(implementation = _impl, attrs = {"marker": attr.string()}, toolchains = ["//:outer_type"])
"#;
    fs::write(workspace.join("defs.bzl"), cyclic_defs).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "inner_impl", "outer_impl", "request")
platform(name = "platform")
toolchain_type(name = "outer_type")
toolchain_type(name = "inner_type")
outer_impl(name = "outer_impl", marker = "outer")
inner_impl(name = "inner_impl", marker = "inner")
toolchain(name = "outer_tc", toolchain_type = ":outer_type", toolchain = ":outer_impl")
toolchain(name = "inner_tc", toolchain_type = ":inner_type", toolchain = ":inner_impl")
request(name = "request", marker = "request")
"#,
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let request = || {
        root_target_request(
            &dice,
            &workspace,
            "@@//:request",
            Arc::new(RootActivationTracker::default()),
        )
    };
    let first_error = request().await.unwrap_err();
    let second_error = request().await.unwrap_err();
    assert_eq!(second_error, first_error);
    assert!(
        first_error.contains("configured alias cycle"),
        "{first_error}"
    );

    fs::write(
        workspace.join("defs.bzl"),
        cyclic_defs.replace("    toolchains = [\"//:outer_type\"],\n)", ")"),
    )
    .unwrap();
    let result = request().await.unwrap();
    let outer = selected_toolchain(&result).implementation().clone();
    let outer_result = root_target_request_with_configuration(
        &dice,
        &workspace,
        &outer.label().to_string(),
        outer.configuration().clone(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(
        retained_toolchain_marker(
            outer_result
                .toolchain_topology()
                .unwrap()
                .toolchain()
                .unwrap()
        ),
        "inner"
    );
}

#[tokio::test]
async fn selected_toolchain_request_keeps_parent_options_and_nonfirst_platform() {
    // Bazel 9.2 DependencyProducer:161-176 and keepParentToolchainContext:
    // a direct toolchain edge preserves configuration and separately prefers B.
    let workspace = scratch();
    fs::write(
        workspace.join("MODULE.bazel"),
        TOPOLOGY_MODULE.replace("\"//:first_toolchain\", ", ""),
    )
    .unwrap();
    fs::write(workspace.join("BUILD.bazel"), TOPOLOGY_BUILD).unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        TOOLCHAIN_DEFS.replace(
            "    print(\"SECOND_LOCAL\")",
            "    out = ctx.actions.declare_file(\"implementation.out\")\n    ctx.actions.write(out, \"implementation\")",
        ),
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let option = CanonicalLabel::parse("@@//:target_only").unwrap();
    let configuration = test_configuration().with_starlark_option(StarlarkOption::string(
        option.clone(),
        "retained",
        StarlarkOptionScope::Target,
    ));
    let parent = root_target_request_with_configuration(
        &dice,
        &workspace,
        "@@//:request",
        configuration.clone(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    let selected = selected_toolchain(&parent).implementation();
    assert!(
        selected.configuration() == &configuration,
        "direct toolchain edge must preserve parent configuration"
    );
    assert_eq!(
        selected
            .configuration()
            .starlark_option(&option)
            .unwrap()
            .value()
            .as_str(),
        Some("retained")
    );
    let implementation = analyze_request_typed(&dice, &workspace, selected, None, false)
        .await
        .unwrap();
    assert_eq!(implementation.actions().len(), 1);
    assert_eq!(
        implementation.actions()[0]
            .context()
            .execution_platform()
            .unwrap()
            .label()
            .to_string(),
        "@@//:second_platform"
    );
    assert_eq!(implementation.actions()[0].context().owner(), selected);
}

fn selected_request_workspace() -> PathBuf {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), TOPOLOGY_MODULE).unwrap();
    fs::write(workspace.join("BUILD.bazel"), TOPOLOGY_BUILD).unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        TOOLCHAIN_DEFS.replace(
            "    print(\"FIRST_LOCAL\")",
            "    out = ctx.actions.declare_file(\"implementation.out\")\n    ctx.actions.write(out, \"implementation\")",
        ),
    ).unwrap();
    workspace
}

fn selected_request_key(target: &str, preference: Option<&str>) -> ConfiguredTargetKey {
    let key =
        ConfiguredTargetKey::new(CanonicalLabel::parse(target).unwrap(), test_configuration());
    match preference {
        Some(label) => {
            key.with_toolchain_execution_platform(Arc::new(CanonicalLabel::parse(label).unwrap()))
        }
        None => key,
    }
}

fn selected_request_platform(result: &ConfiguredNodeResult) -> String {
    result.actions()[0]
        .context()
        .execution_platform()
        .unwrap()
        .label()
        .to_string()
}

#[tokio::test]
async fn selected_toolchain_request_interleaves_full_keys_and_restores_source_properties() {
    let workspace = selected_request_workspace();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let keys = [
        None,
        Some("@@//:first_platform"),
        Some("@@//:second_platform"),
    ]
    .map(|preference| selected_request_key("@@//:first_impl", preference));
    let mut results = Vec::new();
    for (index, key) in keys.iter().enumerate() {
        let result = analyze_request_typed(&dice, &workspace, key, None, false)
            .await
            .unwrap();
        assert!(result.configured_target_key().unwrap() == key);
        assert_eq!(
            selected_request_platform(&result),
            if index == 2 {
                "@@//:second_platform"
            } else {
                "@@//:first_platform"
            }
        );
        results.push(result);
    }
    assert!(
        results[0] != results[1],
        "same platform does not erase owner preference"
    );
    let tracker = Arc::new(AnalysisTracker::default());
    let restored = analyze_request_typed(&dice, &workspace, &keys[1], Some(tracker.clone()), false)
        .await
        .unwrap();
    assert!(restored == results[1]);
    assert!(
        tracker
            .take()
            .iter()
            .all(|event| event.kind == EventKind::Reused)
    );
    let (a, b) = tokio::join!(
        analyze_request_typed(&dice, &workspace, &keys[1], None, false),
        analyze_request_typed(&dice, &workspace, &keys[2], None, false),
    );
    assert!(a.unwrap() == results[1]);
    assert!(b.unwrap() == results[2]);
    for (file, original, edited) in [
        (
            "BUILD.bazel",
            TOPOLOGY_BUILD.to_owned(),
            TOPOLOGY_BUILD.replace("\"a\": \"first\"", "\"a\": \"edited\""),
        ),
        (
            "defs.bzl",
            fs::read_to_string(workspace.join("defs.bzl")).unwrap(),
            fs::read_to_string(workspace.join("defs.bzl"))
                .unwrap()
                .replace("\"implementation\"", "\"edited\""),
        ),
    ] {
        fs::write(workspace.join(file), edited).unwrap();
        let changed = analyze_request_typed(&dice, &workspace, &keys[1], None, false)
            .await
            .unwrap();
        assert!(
            changed != results[1],
            "{file} must invalidate preferred owner"
        );
        fs::write(workspace.join(file), original).unwrap();
        let restored = analyze_request_typed(&dice, &workspace, &keys[1], None, false)
            .await
            .unwrap();
        assert!(
            restored == results[1],
            "{file} A/B/A restores structural result"
        );
    }
}

#[tokio::test]
async fn selected_toolchain_request_clears_ordinary_edges_and_alias_actual() {
    let workspace = selected_request_workspace();
    let defs = fs::read_to_string(workspace.join("defs.bzl")).unwrap().replacen(
        "attrs = {\"marker\": attr.string(mandatory = True)})",
        "attrs = {\"marker\": attr.string(mandatory = True), \"dep\": attr.label(default = \":second_impl\"), \"tool\": attr.label(default = \":second_impl\", cfg = \"exec\")})",
        1,
    );
    fs::write(workspace.join("defs.bzl"), defs).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        format!("{TOPOLOGY_BUILD}alias(name = \"impl_alias\", actual = \":first_impl\")\n"),
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = selected_request_key("@@//:first_impl", Some("@@//:second_platform"));
    let result = analyze_request_typed(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    for (name, kind) in [
        ("dep", slug_analysis_v2::ConfigurationKind::Target),
        ("tool", slug_analysis_v2::ConfigurationKind::Exec),
    ] {
        let child = result
            .edges()
            .iter()
            .find_map(|edge| match edge.kind() {
                ConfiguredEdgeKind::Attribute { attribute, .. } if attribute == name => {
                    edge.target().configured_target()
                }
                _ => None,
            })
            .unwrap();
        assert!(child.toolchain_execution_platform().is_none());
        assert_eq!(child.configuration().kind(), kind);
    }
    let alias = analyze_request_typed(
        &dice,
        &workspace,
        &selected_request_key("@@//:impl_alias", Some("@@//:second_platform")),
        None,
        false,
    )
    .await
    .unwrap();
    let actual = alias.actual_configured_target().unwrap();
    assert!(actual.toolchain_execution_platform().is_none());
    assert_eq!(actual.label().to_string(), "@@//:first_impl");
    let direct = analyze_request_typed(&dice, &workspace, actual, None, false)
        .await
        .unwrap();
    assert_eq!(selected_request_platform(&direct), "@@//:first_platform");
}

#[tokio::test]
async fn selected_toolchain_request_preserves_preference_through_incoming_transition() {
    let workspace = selected_request_workspace();
    let defs = fs::read_to_string(workspace.join("defs.bzl")).unwrap();
    fs::write(workspace.join("defs.bzl"), format!(
        "{defs}\ndef _change(settings, attr): return {{\"//command_line_option:platforms\": [\"//:first_platform\"]}}\nchanged = rule(implementation = _first, attrs = {{\"marker\": attr.string()}}, cfg = transition(implementation = _change, inputs = [], outputs = [\"//command_line_option:platforms\"]))\n"
    )).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        format!(
            "{TOPOLOGY_BUILD}\nload(\":defs.bzl\", \"changed\")\nchanged(name = \"changed\")\n"
        ),
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = selected_request_key("@@//:changed", Some("@@//:second_platform"));
    let result = analyze_request_typed(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    let actual = result.actual_configured_target().unwrap();
    assert!(actual.configuration() != key.configuration());
    assert_eq!(
        actual.toolchain_execution_platform(),
        key.toolchain_execution_platform()
    );
    let actual_result = analyze_request_typed(&dice, &workspace, actual, None, false)
        .await
        .unwrap();
    assert_eq!(
        selected_request_platform(&actual_result),
        "@@//:second_platform"
    );
}

#[tokio::test]
async fn selected_toolchain_request_selection_priority_fallback_and_alias_lookup() {
    let workspace = selected_request_workspace();
    let defs = fs::read_to_string(workspace.join("defs.bzl")).unwrap();
    fs::write(workspace.join("defs.bzl"), format!("{defs}\noptional = rule(implementation = _first, attrs = {{\"marker\": attr.string()}}, toolchains = [config_common.toolchain_type(\"//:type\", mandatory = False)])\n")).unwrap();
    fs::write(workspace.join("BUILD.bazel"), format!("{TOPOLOGY_BUILD}\nload(\":defs.bzl\", \"optional\")\noptional(name = \"optional\")\nalias(name = \"platform_alias\", actual = \":second_platform\")\n")).unwrap();
    // Only A has a registered matching implementation. B is still suitable
    // for optional requirements, so a preference outranks greater coverage.
    fs::write(
        workspace.join("MODULE.bazel"),
        TOPOLOGY_MODULE.replace(", \"//:second_toolchain\"", ""),
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    for (target, preference, expected) in [
        ("optional", "@@//:second_platform", "@@//:second_platform"),
        ("request", "@@//:second_platform", "@@//:first_platform"),
        ("optional", "@@//:does_not_exist", "@@//:first_platform"),
    ] {
        let key = selected_request_key(&format!("@@//:{target}"), Some(preference));
        let result = analyze_request_typed(&dice, &workspace, &key, None, false)
            .await
            .unwrap();
        assert_eq!(selected_request_platform(&result), expected);
        if target == "optional" && preference == "@@//:second_platform" {
            assert!(
                result
                    .toolchain_topology()
                    .unwrap()
                    .toolchain()
                    .unwrap()
                    .rows()[0]
                    .selected()
                    .is_none()
            );
        }
    }
    fs::write(
        workspace.join("MODULE.bazel"),
        TOPOLOGY_MODULE.replace("//:second_platform", "//:platform_alias"),
    )
    .unwrap();
    for (preference, expected) in [
        ("@@//:platform_alias", "@@//:second_platform"),
        ("@@//:second_platform", "@@//:first_platform"),
    ] {
        let result = analyze_request_typed(
            &dice,
            &workspace,
            &selected_request_key("@@//:first_impl", Some(preference)),
            None,
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            selected_request_platform(&result),
            expected,
            "registered alias lookup: {preference}"
        );
    }
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = 'root')\nregister_execution_platforms('//:second_platform')\n",
    )
    .unwrap();
    let error = analyze_request_typed(
        &dice,
        &workspace,
        &selected_request_key("@@//:request", Some("@@//:second_platform")),
        None,
        false,
    )
    .await
    .unwrap_err();
    assert!(
        error.to_string().contains("no compatible toolchain"),
        "{error}"
    );
    fs::write(workspace.join("MODULE.bazel"), TOPOLOGY_MODULE).unwrap();
    assert!(
        analyze_request_typed(
            &dice,
            &workspace,
            &selected_request_key("@@//:request", Some("@@//:second_platform")),
            None,
            false
        )
        .await
        .is_ok()
    );
}

#[tokio::test]
async fn selected_toolchain_request_known_target_outside_registration_empty_and_optional() {
    let workspace = selected_request_workspace();
    let defs = fs::read_to_string(workspace.join("defs.bzl")).unwrap();
    fs::write(workspace.join("defs.bzl"), format!(r#"{defs}
def _target(settings, attr): return {{"//command_line_option:platforms": ["//:unregistered"]}}
target_cfg = transition(implementation = _target, inputs = [], outputs = ["//command_line_option:platforms"])
empty_target = rule(implementation = _first, attrs = {{"marker": attr.string()}}, cfg = target_cfg)
optional_target = rule(implementation = _first, attrs = {{"marker": attr.string()}}, cfg = target_cfg, toolchains = [config_common.toolchain_type("//:type", mandatory = False)])
"#)).unwrap();
    fs::write(workspace.join("BUILD.bazel"), format!("{TOPOLOGY_BUILD}\nload(\":defs.bzl\", \"empty_target\", \"optional_target\")\nplatform(name = \"unregistered\")\nempty_target(name = \"empty_target\")\noptional_target(name = \"optional_target\")\n")).unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    for target in ["empty_target", "optional_target"] {
        let key = selected_request_key(&format!("@@//:{target}"), Some("@@//:unregistered"));
        let result = analyze_request_typed(&dice, &workspace, &key, None, false)
            .await
            .unwrap();
        let actual = result.actual_configured_target().unwrap();
        let result = analyze_request_typed(&dice, &workspace, actual, None, false)
            .await
            .unwrap();
        assert_eq!(selected_request_platform(&result), "@@//:unregistered");
        let topology = result.toolchain_topology().unwrap();
        assert!(
            !topology
                .candidate_execution_platforms()
                .iter()
                .any(|key| key.label().to_string() == "@@//:unregistered")
        );
        if target == "optional_target" {
            assert!(topology.toolchain().unwrap().rows()[0].selected().is_none());
        }
    }
}

#[derive(Default)]
struct ToolchainRegistrationTracker {
    dependencies: Mutex<Vec<(ConfiguredNodeAnalysisObservationKey, Vec<String>)>>,
    observed_nodes: Mutex<HashMap<DiceNodeId, String>>,
    families: Mutex<Vec<&'static str>>,
}

impl ToolchainRegistrationTracker {
    fn dependencies(&self, key: &ConfiguredNodeAnalysisObservationKey) -> Vec<String> {
        self.dependencies
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find_map(|(candidate, dependencies)| (candidate == key).then(|| dependencies.clone()))
            .unwrap()
    }
}

impl ActivationTracker for ToolchainRegistrationTracker {
    fn key_activated(
        &self,
        key: &DynKey,
        deps: &mut dyn Iterator<Item = &DynKey>,
        _activation: ActivationData,
    ) {
        if let Some(key) = key.downcast_ref::<ConfiguredNodeAnalysisObservationKey>() {
            self.dependencies
                .lock()
                .unwrap()
                .push((key.clone(), deps.map(ToString::to_string).collect()));
        }
    }

    fn tracks_rich_activations(&self) -> bool {
        true
    }

    fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
        let family = if key
            .downcast_ref::<ConfiguredNodeAnalysisObservationKey>()
            .is_some()
        {
            "analysis/observed"
        } else if key
            .downcast_ref::<HostPackageInventoryObservationKey>()
            .is_some()
        {
            "package/observed"
        } else if key
            .downcast_ref::<slug_bzlmod_v2::RootModuleLoadingAnchorObservationKey>()
            .is_some()
        {
            "anchor/observed"
        } else if key
            .downcast_ref::<ModuleRegistrationExpansionObservationKey>()
            .is_some()
        {
            "registration/observed"
        } else if key
            .downcast_ref::<CommandRegistrationExpansionObservationKey>()
            .is_some()
        {
            "registration/command-observed"
        } else if key.downcast_ref::<ConfiguredNodeAnalysisKey>().is_some()
            || key.downcast_ref::<HostPackageInventoryKey>().is_some()
            || key.downcast_ref::<RootModuleLoadingAnchorKey>().is_some()
            || key
                .downcast_ref::<slug_workspace_v2::ResolvedPathKey>()
                .is_some()
            || key
                .downcast_ref::<ModuleRegistrationExpansionKey>()
                .is_some()
            || key
                .downcast_ref::<CommandRegistrationExpansionKey>()
                .is_some()
        {
            "analysis-closure/legacy"
        } else {
            return;
        };
        self.observed_nodes
            .lock()
            .unwrap()
            .insert(activation.node(), key.to_string());
        self.families.lock().unwrap().push(family);
    }
}

const OBSERVED_TOOLCHAIN_MODULE: &str = r#"module(name = "root")
register_execution_platforms("//:platform")
register_toolchains("//:toolchain")
"#;
const OBSERVED_TOOLCHAIN_DEFS: &str = r#"ConsumerInfo = provider(fields = {"value": ""})
def _implementation(ctx):
    return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]
def _request(ctx):
    return [ConsumerInfo(value = ctx.toolchains["//:type"].marker)]
implementation = rule(implementation = _implementation, attrs = {"marker": attr.string(mandatory = True)})
request = rule(implementation = _request, toolchains = ["//:type"])
"#;
const OBSERVED_TOOLCHAIN_BUILD: &str = r#"load(":defs.bzl", "implementation", "request")
constraint_setting(name = "setting")
constraint_value(name = "linux", constraint_setting = ":setting")
platform(name = "platform", constraint_values = [":linux"])
toolchain_type(name = "type")
implementation(name = "implementation", marker = "selected")
toolchain(name = "toolchain", toolchain_type = ":type", toolchain = ":implementation", exec_compatible_with = [":linux"])
request(name = "request")
"#;

#[tokio::test]
async fn observed_toolchain_closure_depends_on_both_sources_and_families_once() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), OBSERVED_TOOLCHAIN_MODULE).unwrap();
    fs::write(workspace.join("defs.bzl"), OBSERVED_TOOLCHAIN_DEFS).unwrap();
    fs::write(workspace.join("BUILD.bazel"), OBSERVED_TOOLCHAIN_BUILD).unwrap();
    ensure_host_platform_fixture(&workspace);

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let tracker = Arc::new(ToolchainRegistrationTracker::default());
    let (data, host) = builtin_fixture::request_data(&workspace, None, true);
    let mut updater = dice.updater_with_data(data);
    let mut saved = builtin_fixture::capture_generated_inputs(&updater, &workspace)
        .await
        .unwrap();
    host.inject(&mut updater);
    let entries = inject_ready_root_target_inputs(
        &mut updater,
        &workspace,
        root_epoch(&workspace),
        &[],
        &mut saved,
    );
    let mut transaction = builtin_fixture::ready_transaction(
        updater.commit().await,
        &workspace,
        entries,
        Some(tracker.clone()),
        true,
        saved,
    )
    .await
    .unwrap();
    let prepared = slug_analysis_v2::prepare_configured_node_analysis_observed(
        &mut transaction,
        NormalizedAbsolutePath::new(workspace.clone()).unwrap(),
        CanonicalLabel::parse("@@//:request").unwrap(),
        test_configuration(),
    )
    .await;
    let AnalysisPreparationOutcome::Complete(Ok(Ok(key))) = prepared else {
        panic!("observed root target preparation did not complete: {prepared:#?}");
    };
    let outcome = transaction.compute(&key).await.unwrap();
    let AnalysisPreparationOutcome::Complete(Ok(value)) = outcome else {
        panic!("observed root target did not complete: {outcome:#?}");
    };
    let result = value.as_ref().as_ref().unwrap();
    let consumer = ProviderId::new("//:defs.bzl", "ConsumerInfo").unwrap();
    assert_eq!(
        result
            .providers()
            .user(&consumer)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some("selected")
    );
    let dependencies = tracker.dependencies(&key);
    assert_eq!(
        dependencies
            .iter()
            .map(String::as_str)
            .filter(|dependency| matches!(
                *dependency,
                "command-registration-result" | "module-registration-result"
            ))
            .collect::<Vec<_>>(),
        [
            "command-registration-result",
            "module-registration-result",
            "command-registration-result",
            "module-registration-result",
        ],
    );
    let observed_nodes = tracker.observed_nodes.lock().unwrap().clone();
    let root_name = key.to_string();
    let root = observed_nodes
        .iter()
        .find_map(|(node, name)| (name == &root_name).then_some(*node))
        .unwrap();
    let closure = transaction.activation_closure([root]).await.unwrap();
    let node = |id| {
        closure
            .nodes()
            .iter()
            .find(|node| node.node() == id)
            .unwrap()
    };
    let registrations = node(root)
        .dependencies()
        .iter()
        .filter_map(|dependency| {
            let [producer] = node(*dependency).dependencies() else {
                return None;
            };
            observed_nodes
                .get(producer)
                .filter(|name| name.contains("registration-expansion:"))
        })
        .collect::<Vec<_>>();
    assert_eq!(registrations.len(), 4, "{registrations:#?}");
    assert!(registrations[0].starts_with("observed-command-registration-expansion:"));
    assert!(registrations[0].ends_with(":execution-platforms"));
    assert!(registrations[1].starts_with("observed-module-registration-expansion:"));
    assert!(registrations[1].ends_with(":execution-platforms"));
    assert!(registrations[2].starts_with("observed-command-registration-expansion:"));
    assert!(registrations[2].ends_with(":toolchains"));
    assert!(registrations[3].starts_with("observed-module-registration-expansion:"));
    assert!(registrations[3].ends_with(":toolchains"));
    assert!(
        dependencies
            .iter()
            .all(|dependency| !dependency.starts_with("observed-root-module-loading-anchor:"))
    );
    let families = tracker.families.lock().unwrap();
    assert!(families.iter().any(|family| *family == "anchor/observed"));
    assert!(
        families
            .iter()
            .filter(|family| **family == "registration/observed")
            .count()
            >= 2
    );
    assert!(
        families
            .iter()
            .filter(|family| **family == "registration/command-observed")
            .count()
            >= 2
    );
    assert!(families.iter().any(|family| *family == "package/observed"));
    assert!(
        families
            .iter()
            .filter(|family| **family == "analysis/observed")
            .count()
            >= 2
    );
    assert!(
        families.iter().all(|family| !family.ends_with("/legacy")),
        "{families:#?}"
    );
    fs::remove_dir_all(workspace).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selected_toolchain_request_observed_need_cancellation_and_error_recover() {
    let workspace = selected_request_workspace();
    let defs = fs::read_to_string(workspace.join("defs.bzl")).unwrap().replacen(
        "attrs = {\"marker\": attr.string(mandatory = True)})",
        "attrs = {\"marker\": attr.string(mandatory = True), \"dep\": attr.label(default = \"//late:dep\")})", 1,
    );
    fs::write(workspace.join("defs.bzl"), &defs).unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = selected_request_key("@@//:first_impl", Some("@@//:second_platform"));
    let observed = ConfiguredNodeAnalysisObservationKey::new(
        NormalizedAbsolutePath::new(workspace.clone()).unwrap(),
        key.clone(),
    )
    .unwrap();
    let (data, host) = builtin_fixture::request_data(&workspace, None, false);
    let mut updater = dice.updater_with_data(data);
    ensure_host_platform_fixture(&workspace);
    let mut saved = builtin_fixture::capture_generated_inputs(&updater, &workspace)
        .await
        .unwrap();
    host.inject(&mut updater);
    let entries = inject_ready_root_target_inputs(
        &mut updater,
        &workspace,
        root_epoch(&workspace),
        &[],
        &mut saved,
    );
    let mut transaction = builtin_fixture::ready_transaction(
        updater.commit().await,
        &workspace,
        entries,
        None,
        false,
        saved,
    )
    .await
    .unwrap();
    assert!(
        matches!(
            transaction.compute(&observed).await.unwrap(),
            AnalysisPreparationOutcome::Need(_)
        ),
        "missing child observations cannot publish a partial preferred owner"
    );
    drop(transaction);
    fs::create_dir(workspace.join("late")).unwrap();
    fs::write(workspace.join("late/BUILD.bazel"), "load(\"//:defs.bzl\", \"second_impl\")\nsecond_impl(name = \"dep\", marker = \"dep\", visibility = [\"//visibility:public\"])\n").unwrap();
    let (reached, reached_rx) = std::sync::mpsc::sync_channel(1);
    let (release, release_rx) = std::sync::mpsc::sync_channel(1);
    let tracker = Arc::new(RootActivationTracker::with_loading_gate(
        "//late", reached, release_rx,
    ));
    let (data, host) = builtin_fixture::request_data(&workspace, None, false);
    let mut updater = dice.updater_with_data(data);
    ensure_host_platform_fixture(&workspace);
    let mut saved = builtin_fixture::capture_generated_inputs(&updater, &workspace)
        .await
        .unwrap();
    host.inject(&mut updater);
    let entries = inject_ready_root_target_inputs(
        &mut updater,
        &workspace,
        root_epoch(&workspace),
        &[],
        &mut saved,
    );
    let mut transaction = builtin_fixture::ready_transaction(
        updater.commit().await,
        &workspace,
        entries,
        Some(tracker.clone()),
        false,
        saved,
    )
    .await
    .unwrap();
    let observed_task = observed.clone();
    let task = tokio::spawn(async move { transaction.compute(&observed_task).await });
    tokio::task::spawn_blocking(move || {
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap()
    })
    .await
    .unwrap();
    let (events, batches, _) = tracker.take();
    assert!(
        events
            .iter()
            .all(|(identity, _)| !identity.starts_with("resolved/@@//:first_impl"))
    );
    assert!(
        batches
            .iter()
            .all(|(identity, _)| !identity.contains("first_impl"))
    );
    task.abort();
    release.send(()).unwrap();
    assert!(task.await.unwrap_err().is_cancelled());
    for broken in [false, true, false] {
        fs::write(
            workspace.join("defs.bzl"),
            if broken {
                defs.replace(
                    "    out = ctx.actions.declare_file",
                    "    fail(\"preferred-owner-error\")\n    out = ctx.actions.declare_file",
                )
            } else {
                defs.clone()
            },
        )
        .unwrap();
        let (data, host) = builtin_fixture::request_data(&workspace, None, false);
        let mut updater = dice.updater_with_data(data);
        ensure_host_platform_fixture(&workspace);
        let mut saved = builtin_fixture::capture_generated_inputs(&updater, &workspace)
            .await
            .unwrap();
        host.inject(&mut updater);
        let entries = inject_ready_root_target_inputs(
            &mut updater,
            &workspace,
            root_epoch(&workspace),
            &[],
            &mut saved,
        );
        let mut transaction = builtin_fixture::ready_transaction(
            updater.commit().await,
            &workspace,
            entries,
            None,
            false,
            saved,
        )
        .await
        .unwrap();
        let AnalysisPreparationOutcome::Complete(Ok(value)) =
            transaction.compute(&observed).await.unwrap()
        else {
            panic!("expected terminal observed analysis after supplying inputs")
        };
        let result = value.as_ref().as_ref();
        if broken {
            assert!(
                result
                    .unwrap_err()
                    .to_string()
                    .contains("preferred-owner-error")
            );
        } else {
            let result = result.unwrap();
            assert!(result.configured_target_key().unwrap() == &key);
            assert_eq!(selected_request_platform(result), "@@//:second_platform");
        }
    }
}

#[tokio::test]
async fn selected_toolchain_accepts_declared_actions_and_default_outputs() {
    let workspace = scratch();
    let defs = format!(
        "Extra = provider(fields = {{\"value\": \"\"}})\ndef _dep(ctx): return [Extra(value = \"dep\")]\ndep = rule(implementation = _dep)\n{}",
        TOOLCHAIN_DEFS.replacen(
        "    print(\"FIRST_LOCAL\")\n    return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]",
        "    out = ctx.actions.declare_file(\"toolchain.txt\")\n    ctx.actions.write(out, ctx.attr.dep.label.name)\n    return [DefaultInfo(files = depset([out])), platform_common.ToolchainInfo(marker = ctx.attr.marker), Extra(value = \"extra\")]",
        1,
    )
    .replacen(
        "attrs = {\"marker\": attr.string(mandatory = True)})",
        "attrs = {\"marker\": attr.string(mandatory = True), \"dep\": attr.label()})",
        1,
    ));
    let build = TOOLCHAIN_BUILD
        .replacen(
            "load(\":defs.bzl\", \"first_impl\"",
            "load(\":defs.bzl\", \"dep\", \"first_impl\"",
            1,
        )
        .replacen(
            "first_impl(name = \"first_impl\", marker = \"first\")",
            "dep(name = \"dep\")\nfirst_impl(name = \"first_impl\", marker = \"first\", dep = \":dep\")",
            1,
        );
    let module =
        TOOLCHAIN_MODULE.replace("\"//:second\", \"//:first\"", "\"//:first\", \"//:second\"");
    fs::write(workspace.join("MODULE.bazel"), module).unwrap();
    fs::write(workspace.join("defs.bzl"), &defs).unwrap();
    fs::write(workspace.join("BUILD.bazel"), &build).unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = || Arc::new(RootActivationTracker::default());
    let target_only = CanonicalLabel::parse("@@//:target_only").unwrap();
    let exec_propagated = CanonicalLabel::parse("@@//:exec_propagated").unwrap();
    let request_configuration = test_configuration()
        .with_starlark_option(StarlarkOption::string(
            target_only.clone(),
            "target",
            StarlarkOptionScope::Target,
        ))
        .with_starlark_option(StarlarkOption::string(
            exec_propagated.clone(),
            "exec",
            StarlarkOptionScope::Universal,
        ));
    let result = root_target_request_with_configuration(
        &dice,
        &workspace,
        "@@//:request",
        request_configuration,
        tracker(),
    )
    .await
    .unwrap();
    assert!(result.edges().iter().any(|edge| {
        edge.kind() == &slug_analysis_v2::ConfiguredEdgeKind::SelectedToolchainImplementation
    }));
    assert_eq!(result.actions().len(), 1, "child actions stay child-owned");
    let selected = selected_toolchain(&result).implementation().clone();
    assert_eq!(
        selected.configuration().kind(),
        slug_analysis_v2::ConfigurationKind::Target
    );
    assert!(selected.configuration() == result.configured_target_key().unwrap().configuration());
    assert!(
        selected
            .configuration()
            .starlark_option(&target_only)
            .is_some()
    );
    assert_eq!(
        selected
            .configuration()
            .starlark_option(&exec_propagated)
            .unwrap()
            .value()
            .as_str(),
        Some("exec")
    );
    let selected_result =
        analyze_request_typed(&dice, &workspace, &selected, Some(tracker()), false)
            .await
            .unwrap();
    assert_eq!(selected_result.actions().len(), 1);
    assert_eq!(
        provider_value(
            &selected_result,
            &ProviderId::new("//:defs.bzl", "Extra").unwrap()
        ),
        "extra"
    );
    assert!(selected_result.edges().iter().any(|edge| {
        edge.target().label().to_string() == "@@//:dep"
            && matches!(
                edge.kind(),
                ConfiguredEdgeKind::Attribute {
                    attribute,
                    index,
                    hidden: false,
                    dependency: ConfiguredAttributeDependency::Target,
                } if attribute == "dep" && *index == 0
            )
    }));
    let direct = root_target_request(&dice, &workspace, "@@//:first_impl", tracker())
        .await
        .unwrap();
    assert_eq!(direct.actions().len(), 1);
    assert_eq!(
        direct.actions()[0].context().execution_state(),
        ActionExecutionState::SelectedPlatformOnly
    );
    assert!(direct.actions()[0].context().toolchain().is_none());
    assert_eq!(direct.configured_file_write_actions().unwrap().len(), 1);
    fs::write(
        workspace.join("BUILD.bazel"),
        build.replace(
            "platform(name = \"platform\", constraint_values = [\":linux\"])",
            "platform(name = \"platform\", constraint_values = [\":linux\"], exec_properties = {\"mode\": \"edited\"})",
        ),
    )
    .unwrap();
    assert_ne!(
        root_target_request(&dice, &workspace, "@@//:first_impl", tracker())
            .await
            .unwrap(),
        direct
    );
    fs::write(workspace.join("BUILD.bazel"), &build).unwrap();
    assert_eq!(
        root_target_request(&dice, &workspace, "@@//:first_impl", tracker())
            .await
            .unwrap(),
        direct
    );
}

#[tokio::test]
async fn selected_platform_terminals_suppress_implementation_and_rule_evaluation() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), TOOLCHAIN_MODULE).unwrap();
    fs::write(workspace.join("defs.bzl"), TOOLCHAIN_DEFS).unwrap();
    fs::write(workspace.join("BUILD.bazel"), TOOLCHAIN_BUILD).unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let seed = root_target_request(
        &dice,
        &workspace,
        "@@//:request",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    let root = NormalizedAbsolutePath::new(workspace.clone()).unwrap();
    let platform = seed
        .toolchain_topology()
        .unwrap()
        .toolchain()
        .unwrap()
        .execution_platform()
        .clone();
    let invalid_platform = Arc::new(ConfiguredNodeResult::new_rule(
        platform.clone(),
        seed.providers().clone(),
        None,
        RunfilesPackageDepset::empty(),
    ));
    let platform_key =
        ConfiguredNodeAnalysisObservationKey::new(root.clone(), platform.clone()).unwrap();
    let root_key = ConfiguredNodeAnalysisObservationKey::new(
        root,
        seed.configured_target_key().unwrap().clone(),
    )
    .unwrap();
    let demand = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(workspace.join("platform-terminal")).unwrap(),
        PathObservationOperation::Lstat,
    );
    let outer =
        ObservedPathFrontierError::from(PathObservationEpochError::DuplicateDemand(demand.dupe()));
    let cases: [(&str, <ConfiguredNodeAnalysisObservationKey as Key>::Value); 2] = [
        (
            "outer",
            AnalysisPreparationOutcome::Complete(Err(outer.clone())),
        ),
        (
            "semantic",
            AnalysisPreparationOutcome::Complete(Ok(Arc::new(Ok(invalid_platform)))),
        ),
    ];
    for (name, value) in cases {
        let case_dice = Dice::builder().build(DetectCycles::Enabled);
        let tracker = Arc::new(RootActivationTracker::with_loading());
        let (data, host) = builtin_fixture::request_data(&workspace, None, true);
        let mut updater = case_dice.updater_with_data(data);
        ensure_host_platform_fixture(&workspace);
        let mut saved = builtin_fixture::capture_generated_inputs(&updater, &workspace)
            .await
            .unwrap();
        host.inject(&mut updater);
        let entries = inject_ready_root_target_inputs(
            &mut updater,
            &workspace,
            root_epoch(&workspace),
            &[],
            &mut saved,
        );
        updater
            .changed_to(vec![(platform_key.clone(), value)])
            .unwrap();
        let mut transaction = builtin_fixture::ready_transaction(
            updater.commit().await,
            &workspace,
            entries,
            Some(tracker.clone()),
            true,
            saved,
        )
        .await
        .unwrap();
        let outcome = transaction.compute(&root_key).await.unwrap();
        match name {
            "outer" => assert!(
                matches!(&outcome, AnalysisPreparationOutcome::Complete(Err(error)) if error == &outer),
                "{outcome:#?}"
            ),
            "semantic" => assert!(matches!(
                &outcome,
                AnalysisPreparationOutcome::Complete(Ok(result)) if result.as_ref().is_err()
            )),
            _ => unreachable!(),
        }
        assert_eq!(
            ConfiguredNodeAnalysisObservationKey::validity(&outcome),
            name == "outer"
        );
        assert_eq!(
            ConfiguredNodeAnalysisObservationKey::equality(&outcome, &outcome),
            name == "outer"
        );
        let (activations, batches, _) = tracker.take();
        let identities = activations
            .iter()
            .map(|(identity, _)| identity)
            .collect::<Vec<_>>();
        assert!(
            identities
                .iter()
                .any(|identity| identity.contains("@@//:platform"))
        );
        assert!(identities.iter().all(|identity| {
            !identity.contains("@@//:first_impl") && !identity.contains("@@//:second_impl")
        }));
        assert!(
            identities
                .iter()
                .filter(|identity| identity.contains("resolved/"))
                .all(|identity| identity.starts_with("observed/")),
            "{name}: {identities:#?}"
        );
        assert!(
            batches
                .iter()
                .all(|(_, batch)| { !event_texts(batch).contains(&"REQUEST_LOCAL") })
        );
    }
}

#[tokio::test]
async fn zero_toolchain_requirement_selects_host_without_toolchain_registration() {
    let workspace = scratch();
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = \"root\")\nregister_toolchains(\"@external//:invalid\")\n",
    )
    .unwrap();
    let defs = "ConsumerInfo = provider(fields = {\"value\": \"\"})\ndef _request(ctx):\n    out = ctx.actions.declare_file(\"zero.txt\")\n    ctx.actions.write(out, \"zero\")\n    return [ConsumerInfo(value = \"zero\"), DefaultInfo(files = depset([out]))]\nrequest = rule(implementation = _request)\n";
    fs::write(workspace.join("defs.bzl"), defs).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"request\")\nrequest(name = \"request\")\n",
    )
    .unwrap();
    let tracker = Arc::new(RootActivationTracker::with_loading());
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let quiet_tracker = || Arc::new(RootActivationTracker::default());
    let result = root_target_request(&dice, &workspace, "@@//:request", tracker.clone())
        .await
        .unwrap();
    assert_eq!(
        provider_value(
            &result,
            &ProviderId::new("//:defs.bzl", "ConsumerInfo").unwrap()
        ),
        "zero"
    );
    assert_eq!(
        result
            .configured_dependencies()
            .map(|key| key.label().to_string())
            .collect::<Vec<_>>(),
        ["@@//.slug_test_host:host"]
    );
    assert_eq!(result.actions().len(), 1);
    assert_eq!(
        result.actions()[0].context().execution_state(),
        ActionExecutionState::SelectedPlatformOnly
    );
    assert_eq!(result.configured_file_write_actions().unwrap().len(), 1);
    assert_eq!(candidate_labels(&result), ["@@//.slug_test_host:host"]);
    fs::write(
        workspace.join("defs.bzl"),
        defs.replace("\"zero\")", "\"edited\")"),
    )
    .unwrap();
    assert_ne!(
        root_target_request(&dice, &workspace, "@@//:request", quiet_tracker())
            .await
            .unwrap(),
        result
    );
    fs::write(workspace.join("defs.bzl"), defs).unwrap();
    assert_eq!(
        root_target_request(&dice, &workspace, "@@//:request", quiet_tracker())
            .await
            .unwrap(),
        result
    );
    let (activations, _, nodes) = tracker.take();
    assert!(
        activations
            .iter()
            .any(|(identity, _)| identity.starts_with("package/"))
    );
    assert_eq!(
        activations
            .iter()
            .filter(|(identity, _)| identity.starts_with("registration/legacy/"))
            .map(|(identity, _)| identity.as_str())
            .collect::<Vec<_>>(),
        [
            "registration/legacy/execution-platforms",
            "registration/legacy/execution-platforms",
        ]
    );
    let request = nodes
        .iter()
        .find(|(identity, _, _)| identity.contains("@@//:request"))
        .unwrap();
    let anchor = nodes
        .iter()
        .find(|(identity, _, _)| identity == "anchor")
        .unwrap();
    assert!(!request.2.contains(&anchor.1));
}

#[tokio::test]
async fn multi_optional_alias_resolution_maximizes_coverage_without_provider_analysis() {
    let workspace = scratch();
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = 'root')\nregister_execution_platforms('//:p_a', '//:p_b', '//:p_both')\nregister_toolchains('//:a_first', '//:a_second', '//:b_first')\n",
    )
    .unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _impl(ctx):
    return [platform_common.ToolchainInfo(marker = "unused")]
impl = rule(implementation = _impl)
A_TYPE = Label("//:a")
def _request(ctx):
    if "//:a_alias" not in ctx.toolchains or "//:a_alias_two" not in ctx.toolchains or A_TYPE not in ctx.toolchains or "//:b" not in ctx.toolchains:
        fail("selected alias keys must be present")
    if ctx.toolchains["//:a_alias"] != ctx.toolchains["//:a_alias_two"] or ctx.toolchains["//:a_alias"] != ctx.toolchains[A_TYPE]:
        fail("requested aliases and post-alias key must share one value")
    if "//:missing" not in ctx.toolchains or ctx.toolchains["//:missing"] != None:
        fail("unresolved optional type must be present as None")
    if "//:unrequested" in ctx.toolchains:
        fail("unrequested type must not be present")
    out = ctx.actions.declare_file("multi.txt")
    ctx.actions.write(out, "multi")
    return [DefaultInfo(files = depset([out]))]
request = rule(
    implementation = _request,
    toolchains = [
        config_common.toolchain_type("//:a_alias", mandatory = False),
        "//:a_alias_two",
        "//:b",
        config_common.toolchain_type("//:missing", mandatory = False),
    ],
)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "impl", "request")
constraint_setting(name = "a_setting")
constraint_value(name = "a_value", constraint_setting = ":a_setting")
constraint_setting(name = "b_setting")
constraint_value(name = "b_value", constraint_setting = ":b_setting")
platform(name = "p_a", constraint_values = [":a_value"])
platform(name = "p_b", constraint_values = [":b_value"])
platform(name = "p_both", constraint_values = [":a_value", ":b_value"])
toolchain_type(name = "a")
alias(name = "a_alias", actual = ":a")
alias(name = "a_alias_two", actual = ":a")
toolchain_type(name = "b")
toolchain_type(name = "missing")
impl(name = "impl")
toolchain(name = "a_first", toolchain_type = ":a", toolchain = ":impl", exec_compatible_with = [":a_value"])
toolchain(name = "a_second", toolchain_type = ":a_alias", toolchain = ":impl", exec_compatible_with = [":a_value", ":b_value"])
toolchain(name = "b_first", toolchain_type = ":b", toolchain = ":impl", exec_compatible_with = [":b_value"])
request(name = "request")
"#,
    )
    .unwrap();

    let configuration = test_configuration();
    let workspace_key = NormalizedAbsolutePath::new(workspace.clone()).unwrap();
    let requirements: Arc<[ToolchainTypeRequirement]> = Arc::from([
        ToolchainTypeRequirement::new(CanonicalLabel::parse("@@//:a_alias").unwrap(), false),
        ToolchainTypeRequirement::new(CanonicalLabel::parse("@@//:a_alias_two").unwrap(), true),
        ToolchainTypeRequirement::new(CanonicalLabel::parse("@@//:b").unwrap(), true),
        ToolchainTypeRequirement::new(CanonicalLabel::parse("@@//:missing").unwrap(), false),
    ]);
    let key = ConfiguredToolchainResolutionKey::new(
        workspace_key.dupe(),
        configuration.clone(),
        requirements.dupe(),
    )
    .unwrap();
    let observed_key = ConfiguredToolchainResolutionObservationKey::new(
        workspace_key,
        configuration,
        requirements,
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let (data, host) = builtin_fixture::request_data(&workspace, None, false);
    let mut updater = dice.updater_with_data(data);
    ensure_host_platform_fixture(&workspace);
    let mut saved = builtin_fixture::capture_generated_inputs(&updater, &workspace)
        .await
        .unwrap();
    host.inject(&mut updater);
    let entries = inject_ready_root_target_inputs(
        &mut updater,
        &workspace,
        root_epoch(&workspace),
        &[],
        &mut saved,
    );
    let mut transaction = builtin_fixture::ready_transaction(
        updater.commit().await,
        &workspace,
        entries,
        None,
        false,
        saved,
    )
    .await
    .unwrap();
    let AnalysisPreparationOutcome::Complete(first) = transaction.compute(&key).await.unwrap()
    else {
        panic!("legacy resolution returned Needs")
    };
    let resolution = first.as_ref().as_ref().unwrap();
    assert_eq!(
        resolution.execution_platform().actual().label().to_string(),
        "@@//:p_both"
    );
    assert_eq!(
        resolution.target_platform().actual().label().to_string(),
        "@@//.slug_test_host:host"
    );
    assert_eq!(resolution.rows().len(), 4);
    assert_eq!(resolution.rows()[0].actual(), resolution.rows()[1].actual());
    assert!(!resolution.rows()[0].mandatory());
    assert!(resolution.rows()[1].mandatory());
    assert_eq!(
        resolution.rows()[0].declaration().unwrap().to_string(),
        "@@//:a_first"
    );
    assert_eq!(
        resolution.rows()[1].declaration(),
        resolution.rows()[0].declaration()
    );
    assert_eq!(
        resolution.rows()[2].declaration().unwrap().to_string(),
        "@@//:b_first"
    );
    assert!(resolution.rows()[3].declaration().is_none());
    let AnalysisPreparationOutcome::Complete(Ok(observed)) =
        transaction.compute(&observed_key).await.unwrap()
    else {
        panic!("observed resolution did not complete")
    };
    assert_eq!(observed.as_ref().as_ref().unwrap(), resolution);
    let AnalysisPreparationOutcome::Complete(warm) = transaction.compute(&key).await.unwrap()
    else {
        unreachable!()
    };
    assert!(Arc::ptr_eq(warm.as_ref().as_ref().unwrap(), resolution));

    let result = root_target_request(
        &dice,
        &workspace,
        "@@//:request",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(result.actions().len(), 1);
    assert_eq!(
        result.actions()[0].context().execution_state(),
        ActionExecutionState::SelectedToolchain
    );
    assert_eq!(
        result.actions()[0]
            .context()
            .execution_platform()
            .unwrap()
            .label()
            .to_string(),
        "@@//:p_both"
    );
    let context = result.toolchain_topology().unwrap().toolchain().unwrap();
    assert_eq!(context.rows().len(), 4);
    assert!(context.rows()[0].selected().is_some());
    assert!(context.rows()[1].selected().is_some());
    assert!(context.rows()[2].selected().is_some());
    assert!(context.rows()[3].selected().is_none());
}

#[tokio::test]
async fn computed_default_label_uses_retained_exec_dependency_configuration() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"ProbeInfo = provider(fields = {"value": ""})
def _leaf(ctx):
    return [ProbeInfo(value = ctx.attr.marker)]
leaf = rule(implementation = _leaf, attrs = {"marker": attr.string()})
def _computed(name, marker):
    if name != "probe" or marker != "callback-input":
        fail("computed-default parameters changed")
    return Label("//:leaf")
def _probe(ctx):
    return [ProbeInfo(value = ctx.attr.exec_dep[ProbeInfo].value + ":" + ctx.attr.target_dep[ProbeInfo].value)]
probe = rule(
    implementation = _probe,
    attrs = {
        "marker": attr.string(),
        "exec_dep": attr.label(default = _computed, cfg = "exec"),
        "target_dep": attr.label(default = "//:leaf"),
    },
)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "leaf", "probe")
leaf(name = "leaf", marker = "leaf")
probe(name = "probe", marker = "callback-input")
"#,
    )
    .unwrap();

    let request_configuration = typed_action_test_configuration();
    let result = root_target_request_with_configuration(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        "@@//:probe",
        request_configuration.clone(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(
        provider_value(
            &result,
            &ProviderId::new("//:defs.bzl", "ProbeInfo").unwrap()
        ),
        "leaf:leaf"
    );
    let edge = |name: &str| {
        result
            .edges()
            .iter()
            .find(|edge| {
                matches!(
                    edge.kind(),
                    ConfiguredEdgeKind::Attribute {
                        attribute,
                        hidden: false,
                        ..
                    } if attribute == name
                )
            })
            .unwrap()
    };
    let exec = edge("exec_dep");
    let target = edge("target_dep");
    assert_eq!(exec.target().label(), target.target().label());
    assert!(matches!(
        exec.kind(),
        ConfiguredEdgeKind::Attribute {
            dependency: ConfiguredAttributeDependency::Exec(ConfiguredExecGroup::Default),
            ..
        }
    ));
    assert!(matches!(
        target.kind(),
        ConfiguredEdgeKind::Attribute {
            dependency: ConfiguredAttributeDependency::Target,
            ..
        }
    ));
    let exec_child = exec.configured_target().unwrap();
    let target_child = target.configured_target().unwrap();
    assert_eq!(
        exec_child.configuration().kind(),
        slug_analysis_v2::ConfigurationKind::Exec
    );
    assert_eq!(target_child.configuration(), &request_configuration);
    assert_ne!(exec_child.configuration(), target_child.configuration());
}

fn execution_group_configuration(auto: bool) -> ConfigurationKey {
    let configuration = typed_action_test_configuration();
    let base = configuration.slug_configuration().unwrap();
    ConfigurationKey::from_slug(base.with_incompatible_auto_exec_groups(auto))
}

fn write_execution_group_fixture(workspace: &PathBuf, rule: &str, implementation: &str) {
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = 'root')\nregister_execution_platforms('//:compile_platform', '//:link_platform')\nregister_toolchains('//:compile_tc', '//:link_tc')\n",
    )
    .unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        format!(
            r#"ProbeInfo = provider(fields = {{"value": ""}})
def _tc(ctx): return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]
tc = rule(implementation = _tc, attrs = {{"marker": attr.string()}})
def _action_tool(ctx):
    out = ctx.actions.declare_file('action_tool')
    ctx.actions.write(out, 'tool', is_executable = True)
    return [DefaultInfo(executable = out)]
action_tool = rule(implementation = _action_tool, executable = True)
def _probe(ctx):
{implementation}
probe = {rule}
"#
        ),
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(':defs.bzl', 'action_tool', 'probe', 'tc')
constraint_setting(name = 'kind')
constraint_value(name = 'compile', constraint_setting = ':kind')
constraint_value(name = 'link', constraint_setting = ':kind')
platform(name = 'compile_platform', constraint_values = [':compile'])
platform(name = 'link_platform', constraint_values = [':link'])
toolchain_type(name = 'compile_type')
toolchain_type(name = 'link_type')
alias(name = 'compile_alias', actual = ':compile_type')
tc(name = 'compile_impl', marker = 'compile')
tc(name = 'link_impl', marker = 'link')
toolchain(name = 'compile_tc', toolchain_type = ':compile_type', toolchain = ':compile_impl', exec_compatible_with = [':compile'])
toolchain(name = 'link_tc', toolchain_type = ':link_type', toolchain = ':link_impl', exec_compatible_with = [':link'])
action_tool(name = 'action_tool')
action_tool(name = 'plain_tool')
probe(name = 'request')
"#,
    )
    .unwrap();
}

#[tokio::test]
async fn named_exec_group_resolves_independent_toolchains_constraints_and_provider_view() {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    toolchains = ['//:compile_type'],
    exec_groups = {
        'link_group': exec_group(toolchains = ['//:link_type'], exec_compatible_with = ['//:link']),
        'constraint_only': exec_group(exec_compatible_with = ['//:compile']),
    },
)"#,
        r#"    if ctx.toolchains['//:compile_type'].marker != 'compile': fail('default provider')
    if ctx.exec_groups['link_group'].toolchains['//:link_type'].marker != 'link': fail('named provider')
    if '//:link_type' in ctx.exec_groups['constraint_only'].toolchains: fail('constraint-only map')
    out = ctx.actions.declare_file('named.out')
    ctx.actions.run(outputs = [out], executable = 'tool', exec_group = 'link_group')
    return [ProbeInfo(value = 'ok'), DefaultInfo(files = depset([out]))]"#,
    );
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let result = analyze_request(
        &dice,
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:request").unwrap(),
            execution_group_configuration(false),
        ),
        None,
        false,
    )
    .await
    .unwrap();
    let groups = result.exec_groups().unwrap();
    assert_eq!(groups.rows().len(), 3);
    assert_eq!(
        groups
            .named("link_group")
            .unwrap()
            .action_context()
            .execution_platform()
            .unwrap()
            .label()
            .to_string(),
        "@@//:link_platform"
    );
    assert_eq!(
        result.actions()[0].context().exec_group(),
        &ConfiguredExecGroup::Named("link_group".into())
    );
}

#[tokio::test]
async fn automatic_exec_group_projects_default_labels_from_automatic_rows_and_indexes_all_nondefault_rows()
 {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    attrs = {'_use_auto_exec_groups': attr.bool(default = True)},
    toolchains = ['//:compile_alias'],
    exec_groups = {'link_group': exec_group(toolchains = ['//:link_type'])},
)"#,
        r#"    declared = ctx.toolchains['//:compile_alias']
    actual = ctx.toolchains['//:compile_type']
    if declared.marker != 'compile' or declared != actual: fail('automatic alias projection')
    if ctx.exec_groups['//:compile_alias'].toolchains['//:compile_type'].marker != 'compile': fail('automatic view')
    if ctx.exec_groups['link_group'].toolchains['//:link_type'].marker != 'link': fail('named view')
    return [ProbeInfo(value = declared.marker)]"#,
    );
    let result = analyze_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:request").unwrap(),
            execution_group_configuration(false),
        ),
        None,
        false,
    )
    .await
    .unwrap();
    let groups = result.exec_groups().unwrap();
    assert!(groups.use_auto_exec_groups());
    assert!(
        groups
            .row(&ConfiguredExecGroup::Default)
            .unwrap()
            .requirements()
            .is_empty()
    );
    assert!(
        groups
            .row(&ConfiguredExecGroup::automatic(
                CanonicalLabel::parse("@@//:compile_alias").unwrap()
            ))
            .is_some()
    );
}

#[tokio::test]
async fn automatic_exec_group_routes_run_and_run_shell_across_the_complete_parameter_matrix() {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    attrs = {'mode': attr.string(), 'dep': attr.label(default = '//:action_tool', executable = True, cfg = 'exec'), 'plain': attr.label(default = '//:plain_tool', cfg = 'exec')},
    toolchains = ['//:compile_alias'],
    exec_groups = {'compile_named': exec_group(toolchains = ['//:compile_alias'])},
)"#,
        r#"    out = ctx.actions.declare_file('result.out')
    tool = ctx.actions.declare_file(ctx.attr.mode + '.tool')
    mode = ctx.attr.mode
    if mode == 'run_auto':
        ctx.actions.run(outputs = [out], executable = 'tool', toolchain = '//:compile_alias')
    elif mode == 'shell_auto':
        ctx.actions.run_shell(outputs = [out], command = 'echo', toolchain = '//:compile_alias')
    elif mode == 'none_file':
        ctx.actions.run(outputs = [out], executable = tool, toolchain = None)
    elif mode == 'omitted_file':
        ctx.actions.run(outputs = [out], executable = tool)
    elif mode == 'omitted_shell_tool':
        ctx.actions.run_shell(outputs = [out], command = 'echo', tools = [tool])
    elif mode == 'omitted_nested_tool':
        ctx.actions.run_shell(outputs = [out], command = 'echo', tools = depset([tool]))
    elif mode == 'none_shell_tool':
        ctx.actions.run_shell(outputs = [out], command = 'echo', tools = [tool], toolchain = None)
    elif mode == 'recognized_exec':
        ctx.actions.run(outputs = [out], executable = ctx.executable.dep)
    elif mode == 'recognized_tool':
        ctx.actions.run_shell(outputs = [out], command = 'echo', tools = [ctx.executable.dep])
    elif mode == 'recognized_nested_tool':
        ctx.actions.run_shell(outputs = [out], command = 'echo', tools = depset([ctx.executable.dep]))
    elif mode == 'recognized_opaque_tool':
        ctx.actions.run_shell(outputs = [out], command = 'echo', tools = [depset([ctx.executable.dep])])
    elif mode == 'provider_exec':
        ctx.actions.run(outputs = [out], executable = ctx.attr.dep[DefaultInfo].files_to_run)
    elif mode == 'unassociated_file':
        ctx.actions.run(outputs = [out], executable = ctx.attr.plain[DefaultInfo].files_to_run.executable)
    elif mode == 'unassociated_provider':
        ctx.actions.run(outputs = [out], executable = ctx.attr.plain[DefaultInfo].files_to_run)
    elif mode == 'actual_type':
        ctx.actions.run(outputs = [out], executable = 'tool', toolchain = '//:compile_type')
    elif mode == 'named_match':
        ctx.actions.run(outputs = [out], executable = 'tool', exec_group = 'compile_named', toolchain = '//:compile_alias')
    elif mode == 'named_mismatch':
        ctx.actions.run(outputs = [out], executable = 'tool', exec_group = 'compile_named', toolchain = '//:link_type')
    elif mode == 'unknown_group':
        ctx.actions.run(outputs = [out], executable = 'tool', exec_group = 'missing')
    elif mode == 'invalid_group':
        ctx.actions.run(outputs = [out], executable = 'tool', exec_group = '//:compile_alias')
    elif mode == 'absent_invalid_group':
        ctx.actions.run(outputs = [out], executable = 'tool', exec_group = '@@//:compile_alias')
    elif mode == 'off_toolchain':
        ctx.actions.run(outputs = [out], executable = 'tool', toolchain = '//:missing')
    elif mode == 'off_named_mismatch':
        ctx.actions.run(outputs = [out], executable = 'tool', exec_group = 'compile_named', toolchain = '//:link_type')
    elif mode == 'off_malformed_toolchain':
        ctx.actions.run(outputs = [out], executable = 'tool', toolchain = 'bad:label')
    elif mode == 'invalid_tools_malformed_toolchain':
        ctx.actions.run(outputs = [out], executable = 'tool', tools = [1], toolchain = 'bad:label')
    return [DefaultInfo(files = depset([out]))]"#,
    );
    let build = workspace.join("BUILD.bazel");
    let mut source = fs::read_to_string(&build).unwrap();
    source = source.replace(
        "probe(name = 'request')",
        &[
            "run_auto",
            "shell_auto",
            "none_file",
            "omitted_file",
            "omitted_shell_tool",
            "omitted_nested_tool",
            "none_shell_tool",
            "recognized_exec",
            "recognized_tool",
            "recognized_nested_tool",
            "recognized_opaque_tool",
            "provider_exec",
            "unassociated_file",
            "unassociated_provider",
            "actual_type",
            "named_match",
            "named_mismatch",
            "unknown_group",
            "invalid_group",
            "absent_invalid_group",
            "off_toolchain",
            "off_named_mismatch",
            "off_malformed_toolchain",
            "invalid_tools_malformed_toolchain",
        ]
        .into_iter()
        .map(|mode| format!("probe(name = '{mode}', mode = '{mode}')"))
        .collect::<Vec<_>>()
        .join("\n"),
    );
    fs::write(build, source).unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let request = |name: &str, auto: bool| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
            execution_group_configuration(auto),
        )
    };
    for name in ["run_auto", "shell_auto"] {
        let result = analyze_request(&dice, &workspace, &request(name, true), None, false)
            .await
            .unwrap();
        assert_eq!(
            result.actions()[0].context().exec_group(),
            &ConfiguredExecGroup::automatic(CanonicalLabel::parse("@@//:compile_alias").unwrap())
        );
    }
    for name in [
        "none_file",
        "none_shell_tool",
        "recognized_exec",
        "recognized_tool",
        "recognized_nested_tool",
        "provider_exec",
    ] {
        let result = analyze_request(&dice, &workspace, &request(name, true), None, false)
            .await
            .unwrap();
        assert_eq!(
            result.actions().last().unwrap().context().exec_group(),
            &ConfiguredExecGroup::Default,
            "{name}"
        );
    }
    for (name, expected) in [
        ("omitted_file", "requires an explicit toolchain or None"),
        (
            "omitted_shell_tool",
            "requires an explicit toolchain or None",
        ),
        (
            "omitted_nested_tool",
            "requires an explicit toolchain or None",
        ),
        (
            "recognized_opaque_tool",
            "requires an explicit toolchain or None",
        ),
        (
            "unassociated_file",
            "requires an explicit toolchain or None",
        ),
        (
            "unassociated_provider",
            "requires an explicit toolchain or None",
        ),
        ("actual_type", "unknown automatic toolchain"),
        ("named_mismatch", "is not a member of execution group"),
        ("unknown_group", "unknown execution group 'missing'"),
        ("invalid_group", "invalid exec_group '//:compile_alias'"),
        (
            "absent_invalid_group",
            "unknown execution group '@@//:compile_alias'",
        ),
        ("off_malformed_toolchain", "invalid toolchain"),
        (
            "invalid_tools_malformed_toolchain",
            "tools entries must be Files",
        ),
    ] {
        let error = analyze_request(&dice, &workspace, &request(name, true), None, false)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{name}: {error}");
    }
    let named = analyze_request(
        &dice,
        &workspace,
        &request("named_match", true),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        named.actions()[0].context().exec_group(),
        &ConfiguredExecGroup::Named("compile_named".into())
    );
    let off = analyze_request(
        &dice,
        &workspace,
        &request("off_toolchain", false),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        off.actions()[0].context().exec_group(),
        &ConfiguredExecGroup::Default
    );
    let off_named = analyze_request(
        &dice,
        &workspace,
        &request("off_named_mismatch", false),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        off_named.actions()[0].context().exec_group(),
        &ConfiguredExecGroup::Named("compile_named".into())
    );
}

#[tokio::test]
async fn automatic_action_group_validation_preserves_existence_and_name_precedence() {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    attrs = {'mode': attr.string(), '_use_auto_exec_groups': attr.bool(default = True)},
    toolchains = ['//:compile_alias'],
    exec_groups = {'named': exec_group()},
)"#,
        r#"    out = ctx.actions.declare_file('result.out')
    ctx.actions.run(outputs = [out], executable = 'tool', exec_group = ctx.attr.mode)
    return [DefaultInfo(files = depset([out]))]"#,
    );
    let build = workspace.join("BUILD.bazel");
    fs::write(
        &build,
        fs::read_to_string(&build).unwrap().replace(
            "probe(name = 'request')",
            "probe(name = 'named', mode = 'named')\nprobe(name = 'automatic', mode = '//:compile_alias')\nprobe(name = 'absent', mode = '@@//:compile_alias')",
        ),
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = |name: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
            execution_group_configuration(false),
        )
    };
    analyze_request(&dice, &workspace, &key("named"), None, false)
        .await
        .unwrap();
    let automatic = analyze_request(&dice, &workspace, &key("automatic"), None, false)
        .await
        .unwrap_err();
    assert!(
        automatic.contains("invalid exec_group '//:compile_alias'"),
        "{automatic}"
    );
    let absent = analyze_request(&dice, &workspace, &key("absent"), None, false)
        .await
        .unwrap_err();
    assert!(
        absent.contains("unknown execution group '@@//:compile_alias'"),
        "{absent}"
    );
}

#[tokio::test]
async fn automatic_action_toolchain_strings_use_target_package_and_repository_mapping() {
    let workspace = scratch();
    for package in ["rules", "target"] {
        fs::create_dir_all(workspace.join(package)).unwrap();
    }
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = 'root')\nregister_execution_platforms('//:platform')\nregister_toolchains('//rules:def_tc', '//target:target_tc')\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "platform(name = 'platform')\n",
    )
    .unwrap();
    fs::write(
        workspace.join("rules/defs.bzl"),
        r#"def _tc(ctx): return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]
tc = rule(implementation = _tc, attrs = {'marker': attr.string()})
def _probe(ctx):
    if ctx.toolchains[':def_type'].marker != 'definition': fail('definition context')
    out = ctx.actions.declare_file(ctx.attr.mode + '.out')
    requested = ':target_type' if ctx.attr.mode == 'relative' else '@root//target:target_type'
    ctx.actions.run(outputs = [out], executable = 'runner', toolchain = requested)
    return [DefaultInfo(files = depset([out]))]
probe = rule(
    implementation = _probe,
    attrs = {'mode': attr.string(), '_use_auto_exec_groups': attr.bool(default = True)},
    toolchains = [':def_type', '//target:target_type'],
)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("rules/BUILD.bazel"),
        r#"load(':defs.bzl', 'tc')
toolchain_type(name = 'def_type')
tc(name = 'def_impl', marker = 'definition')
toolchain(name = 'def_tc', toolchain_type = ':def_type', toolchain = ':def_impl')
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("target/BUILD.bazel"),
        r#"load('//rules:defs.bzl', 'probe', 'tc')
toolchain_type(name = 'target_type')
tc(name = 'target_impl', marker = 'target')
toolchain(name = 'target_tc', toolchain_type = ':target_type', toolchain = ':target_impl')
probe(name = 'relative', mode = 'relative')
probe(name = 'apparent', mode = 'apparent')
"#,
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    for (name, expected) in [
        ("relative", "@@//target:target_type"),
        ("apparent", "@@//target:target_type"),
    ] {
        let result = root_target_request_with_configuration(
            &dice,
            &workspace,
            &format!("@@//target:{name}"),
            execution_group_configuration(false),
            Arc::new(RootActivationTracker::default()),
        )
        .await
        .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            result.actions().last().unwrap().context().exec_group(),
            &ConfiguredExecGroup::automatic(CanonicalLabel::parse(expected).unwrap())
        );
    }
}

#[tokio::test]
async fn subrule_action_group_and_toolchain_parameters_preserve_bazel_override_boundary() {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    attrs = {'mode': attr.string(), '_use_auto_exec_groups': attr.bool(default = True)},
    toolchains = ['//:compile_alias'],
    exec_groups = {'named': exec_group()},
    subrules = [_sub],
)"#,
        r#"    out = _sub(ctx.attr.mode)
    return [DefaultInfo(files = depset([out]))]"#,
    );
    let definitions = workspace.join("defs.bzl");
    let source = fs::read_to_string(&definitions).unwrap();
    fs::write(
        &definitions,
        source.replace(
            "def _probe(ctx):",
            r#"def _sub_impl(ctx, mode, **kwargs):
    out = ctx.actions.declare_file(mode + '.out')
    if mode == 'none_group':
        ctx.actions.run(outputs = [out], executable = 'runner', exec_group = None)
    elif mode == 'group':
        ctx.actions.run(outputs = [out], executable = 'runner', exec_group = 'named')
    elif mode == 'toolchain_none':
        ctx.actions.run(outputs = [out], executable = 'runner', toolchain = None)
    elif mode == 'both':
        ctx.actions.run(outputs = [out], executable = 'runner', exec_group = 'named', toolchain = None)
    elif mode == 'file':
        ctx.actions.run(outputs = [out], executable = kwargs['_exec'].executable)
    elif mode == 'provider':
        ctx.actions.run(outputs = [out], executable = kwargs['_exec'])
    else:
        ctx.actions.run(outputs = [out], executable = 'runner')
    return out

_sub = subrule(
    implementation = _sub_impl,
    attrs = {'_exec': attr.label(default = '//:action_tool', cfg = 'exec', executable = True)},
)

def _probe(ctx):"#,
        ),
    )
    .unwrap();
    let build = workspace.join("BUILD.bazel");
    fs::write(
        &build,
        fs::read_to_string(&build).unwrap().replace(
            "probe(name = 'request')",
            &[
                "omitted",
                "none_group",
                "group",
                "toolchain_none",
                "both",
                "file",
                "provider",
            ]
            .into_iter()
            .map(|mode| format!("probe(name = '{mode}', mode = '{mode}')"))
            .collect::<Vec<_>>()
            .join("\n"),
        ),
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = |name: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
            execution_group_configuration(false),
        )
    };
    for name in ["omitted", "none_group", "provider"] {
        let result = analyze_request(&dice, &workspace, &key(name), None, false)
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            result.actions().last().unwrap().context().exec_group(),
            &ConfiguredExecGroup::Default
        );
    }
    for (name, expected) in [
        ("group", "exec_group must be None in a subrule"),
        (
            "toolchain_none",
            "toolchain may not be supplied in a subrule",
        ),
        ("both", "exec_group must be None in a subrule"),
        ("file", "expected FilesToRunProvider, got File"),
    ] {
        let error = analyze_request(&dice, &workspace, &key(name), None, false)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{name}: {error}");
    }
}

#[tokio::test]
async fn named_exec_transition_preserves_ordinary_and_configured_rows_uses_selected_platform_and_rejects_unknown()
 {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    attrs = {'dep': attr.label(cfg = config.exec(exec_group = 'link_group'))},
    exec_groups = {'link_group': exec_group(exec_compatible_with = ['//:link'])},
)"#,
        "    return [DefaultInfo()]",
    );
    let build = workspace.join("BUILD.bazel");
    let source = fs::read_to_string(&build).unwrap().replace(
        "probe(name = 'request')",
        "probe(name = 'request', dep = ':link_impl')",
    );
    fs::write(&build, source).unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:request").unwrap(),
        execution_group_configuration(false),
    );
    let result = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    let edge = result
        .edges()
        .iter()
        .find(|edge| matches!(edge.kind(), ConfiguredEdgeKind::Attribute { attribute, .. } if attribute == "dep"))
        .unwrap();
    let ConfiguredEdgeKind::Attribute { dependency, .. } = edge.kind() else {
        unreachable!()
    };
    assert_eq!(
        dependency.exec_group(),
        Some(&ConfiguredExecGroup::Named("link_group".into()))
    );
    assert_eq!(
        edge.configured_target()
            .unwrap()
            .configuration()
            .slug_configuration()
            .unwrap()
            .target_platform_label()
            .unwrap()
            .to_string(),
        "@@//:link_platform"
    );

    let definitions = workspace.join("defs.bzl");
    let original = fs::read_to_string(&definitions).unwrap();
    fs::write(
        &definitions,
        original.replace("exec_group = 'link_group'", "exec_group = 'missing'"),
    )
    .unwrap();
    let error = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap_err();
    assert!(
        error.contains("unknown execution group 'missing'"),
        "{error}"
    );
}

#[tokio::test]
async fn automatic_exec_group_policy_obeys_attribute_over_flag_aba() {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    attrs = {'mode': attr.string(), '_use_auto_exec_groups': attr.bool(default = False)},
    toolchains = ['//:compile_type'],
)"#,
        "    return [DefaultInfo()]",
    );
    let build = workspace.join("BUILD.bazel");
    let source = fs::read_to_string(&build).unwrap().replace(
        "probe(name = 'request')",
        "probe(name = 'request', mode = 'x')",
    );
    fs::write(build, source).unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = |name: &str, native: bool| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
            execution_group_configuration(native),
        )
    };
    let attribute_false =
        analyze_registered_request(&dice, &workspace, &key("request", true), None, false)
            .await
            .unwrap();
    assert!(
        !attribute_false
            .exec_groups()
            .unwrap()
            .use_auto_exec_groups()
    );
    let definitions = workspace.join("defs.bzl");
    let original = fs::read_to_string(&definitions).unwrap();
    fs::write(
        &definitions,
        original.replace("attr.bool(default = False)", "attr.bool(default = True)"),
    )
    .unwrap();
    let attribute_true =
        analyze_registered_request(&dice, &workspace, &key("request", false), None, false)
            .await
            .unwrap();
    assert!(attribute_true.exec_groups().unwrap().use_auto_exec_groups());

    fs::write(
        &definitions,
        original.replace(
            "attrs = {'mode': attr.string(), '_use_auto_exec_groups': attr.bool(default = False)},",
            "attrs = {'mode': attr.string()},",
        ),
    )
    .unwrap();
    let first = analyze_registered_request(&dice, &workspace, &key("request", false), None, false)
        .await
        .unwrap();
    let enabled = analyze_registered_request(&dice, &workspace, &key("request", true), None, false)
        .await
        .unwrap();
    let restored =
        analyze_registered_request(&dice, &workspace, &key("request", false), None, false)
            .await
            .unwrap();
    assert!(!first.exec_groups().unwrap().use_auto_exec_groups());
    assert!(enabled.exec_groups().unwrap().use_auto_exec_groups());
    assert_eq!(first, restored);
}

#[tokio::test]
async fn automatic_exec_group_target_constraints_select_platform_and_reject_unsatisfied_values() {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    attrs = {'_use_auto_exec_groups': attr.bool(default = True)},
    toolchains = ['//:compile_type'],
)"#,
        "    return [DefaultInfo()]",
    );
    let build = workspace.join("BUILD.bazel");
    let original = fs::read_to_string(&build)
        .unwrap()
        .replace(
            "toolchain(name = 'compile_tc', toolchain_type = ':compile_type', toolchain = ':compile_impl', exec_compatible_with = [':compile'])",
            "toolchain(name = 'compile_tc', toolchain_type = ':compile_type', toolchain = ':compile_impl')",
        )
        .replace(
            "constraint_value(name = 'link', constraint_setting = ':kind')",
            "constraint_value(name = 'link', constraint_setting = ':kind')\nconstraint_value(name = 'missing', constraint_setting = ':kind')",
        )
        .replace(
            "probe(name = 'request')",
            "probe(name = 'request', exec_group_compatible_with = {'//:compile_type': [':link']})",
        );
    fs::write(&build, &original).unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:request").unwrap(),
        execution_group_configuration(false),
    );
    let selected = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    let automatic = selected
        .exec_groups()
        .unwrap()
        .row(&ConfiguredExecGroup::automatic(
            CanonicalLabel::parse("@@//:compile_type").unwrap(),
        ))
        .unwrap();
    assert_eq!(
        automatic
            .action_context()
            .execution_platform()
            .unwrap()
            .label()
            .to_string(),
        "@@//:link_platform"
    );

    fs::write(
        &build,
        original.replace(
            "exec_group_compatible_with = {'//:compile_type':",
            "exec_group_compatible_with = {'@//:compile_type':",
        ),
    )
    .unwrap();
    let explicit_main = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(
        explicit_main
            .exec_groups()
            .unwrap()
            .row(&ConfiguredExecGroup::automatic(
                CanonicalLabel::parse("@@//:compile_type").unwrap(),
            ))
            .unwrap()
            .action_context()
            .execution_platform()
            .unwrap()
            .label()
            .to_string(),
        "@@//:link_platform"
    );

    fs::write(
        &build,
        original.replace(
            "exec_group_compatible_with = {'//:compile_type': [':link']}",
            "exec_group_compatible_with = {'//:compile_type': [':missing']}",
        ),
    )
    .unwrap();
    let error = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap_err();
    assert!(
        error.contains("no execution platform satisfies execution-group constraints"),
        "{error}"
    );
}

#[tokio::test]
async fn default_and_automatic_exec_properties_obey_all_four_precedence_layers() {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    attrs = {'_use_auto_exec_groups': attr.bool(default = True)},
    toolchains = ['//:compile_type'],
)"#,
        r#"    default = ctx.actions.declare_file('default.out')
    automatic = ctx.actions.declare_file('automatic.out')
    ctx.actions.run(outputs = [default], executable = 'tool', toolchain = None)
    ctx.actions.run(outputs = [automatic], executable = 'tool', toolchain = '//:compile_type')
    return [DefaultInfo(files = depset([default, automatic]))]"#,
    );
    let build = workspace.join("BUILD.bazel");
    let source = fs::read_to_string(&build)
        .unwrap()
        .replace(
            "platform(name = 'compile_platform', constraint_values = [':compile'])",
            r#"platform(name = 'compile_platform', constraint_values = [':compile'], exec_properties = {
    'only_default': 'platform-default',
    'platform_group': 'platform-default',
    'target_default': 'platform-default',
    'target_group': 'platform-default',
    'default-exec-group.platform_group': 'platform-default-group',
    'default-exec-group.target_default': 'platform-default-group',
    'default-exec-group.target_group': 'platform-default-group',
    '//:compile_type.platform_group': 'platform-automatic',
    '//:compile_type.target_default': 'platform-automatic',
    '//:compile_type.target_group': 'platform-automatic',
})"#,
        )
        .replace(
            "probe(name = 'request')",
            r#"probe(name = 'request', exec_properties = {
    'target_default': 'target-default',
    'target_group': 'target-default',
    'default-exec-group.target_group': 'target-default-group',
    '//:compile_type.target_group': 'target-automatic',
})"#,
        );
    fs::write(build, source).unwrap();
    let result = analyze_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:request").unwrap(),
            execution_group_configuration(false),
        ),
        None,
        false,
    )
    .await
    .unwrap();
    for (action, expected_group, expected_values) in [
        (
            &result.actions()[0],
            ConfiguredExecGroup::Default,
            [
                "platform-default",
                "platform-default-group",
                "target-default",
                "target-default-group",
            ],
        ),
        (
            &result.actions()[1],
            ConfiguredExecGroup::automatic(CanonicalLabel::parse("@@//:compile_type").unwrap()),
            [
                "platform-default",
                "platform-automatic",
                "target-default",
                "target-automatic",
            ],
        ),
    ] {
        assert_eq!(action.context().exec_group(), &expected_group);
        let properties = &action.context().platform_fact().unwrap().exec_properties;
        assert_eq!(
            properties
                .iter()
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>(),
            expected_values
        );
    }
}

#[tokio::test]
async fn configured_action_context_distinguishes_default_named_and_automatic_groups() {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    toolchains = ['//:compile_alias'],
    exec_groups = {'named': exec_group(toolchains = ['//:link_type'])},
)"#,
        r#"    default = ctx.actions.declare_file('default.out')
    named = ctx.actions.declare_file('named.out')
    automatic = ctx.actions.declare_file('automatic.out')
    ctx.actions.run(outputs = [default], executable = 'tool')
    ctx.actions.run(outputs = [named], executable = 'tool', exec_group = 'named')
    ctx.actions.run(outputs = [automatic], executable = 'tool', toolchain = '//:compile_alias')
    return [DefaultInfo(files = depset([default, named, automatic]))]"#,
    );
    let result = analyze_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:request").unwrap(),
            execution_group_configuration(true),
        ),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        result
            .actions()
            .iter()
            .map(|action| action.context().exec_group().clone())
            .collect::<Vec<_>>(),
        [
            ConfiguredExecGroup::Default,
            ConfiguredExecGroup::Named("named".into()),
            ConfiguredExecGroup::automatic(CanonicalLabel::parse("@@//:compile_alias").unwrap()),
        ]
    );
}

#[tokio::test]
async fn default_exec_group_behavior_is_unchanged() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _impl(ctx):\n    out = ctx.actions.declare_file('out')\n    ctx.actions.run(outputs = [out], executable = 'tool')\n    return [DefaultInfo(files = depset([out]))]\nprobe = rule(implementation = _impl)\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl', 'probe')\nprobe(name = 'request')\n",
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:request").unwrap(),
        execution_group_configuration(false),
    );
    let first = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(first.exec_groups().unwrap().rows().len(), 1);
    assert_eq!(
        first.actions()[0].context().exec_group(),
        &ConfiguredExecGroup::Default
    );
    assert_eq!(
        first.actions()[0].context().execution_state(),
        ActionExecutionState::SelectedPlatformOnly
    );
    let second = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(first, second);
}

#[tokio::test]
async fn exec_group_collection_publishes_only_after_complete_resolution() {
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    exec_groups = {'named': exec_group(toolchains = ['//:link_type'])},
)"#,
        "    return [DefaultInfo()]",
    );
    let module = workspace.join("MODULE.bazel");
    let complete = fs::read_to_string(&module).unwrap();
    fs::write(
        &module,
        complete.replace(
            "register_toolchains('//:compile_tc', '//:link_tc')",
            "register_toolchains('//:compile_tc')",
        ),
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:request").unwrap(),
        execution_group_configuration(false),
    );
    let error = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap_err();
    assert!(error.contains("no compatible toolchain"), "{error}");
    fs::write(module, complete).unwrap();
    let result = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert!(result.exec_groups().unwrap().named("named").is_some());
}

#[tokio::test]
async fn exec_group_collection_invalidates_sources_requirements_constraints_payload_and_properties()
{
    let workspace = scratch();
    write_execution_group_fixture(
        &workspace,
        r#"rule(
    implementation = _probe,
    exec_groups = {'named': exec_group(toolchains = ['//:link_type'])},
)"#,
        r#"    selected = ctx.exec_groups['named'].toolchains['//:link_type']
    return [ProbeInfo(value = 'source-a-' + selected.marker)]"#,
    );
    let build = workspace.join("BUILD.bazel");
    let initial_build = fs::read_to_string(&build).unwrap().replace(
        "probe(name = 'request')",
        "probe(name = 'request', exec_properties = {'named.mode': 'a'})",
    );
    fs::write(&build, &initial_build).unwrap();
    let definitions = workspace.join("defs.bzl");
    let initial_definitions = fs::read_to_string(&definitions).unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:request").unwrap(),
        execution_group_configuration(false),
    );
    let baseline = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    for changed in [
        initial_definitions.replace("source-a-", "source-b-"),
        initial_definitions.replace("['//:link_type']", "['//:compile_type']"),
        initial_definitions.replace(
            "exec_group(toolchains = ['//:link_type'])",
            "exec_group(toolchains = ['//:link_type'], exec_compatible_with = ['//:link'])",
        ),
    ] {
        fs::write(&definitions, changed).unwrap();
        let result = analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap();
        assert_ne!(baseline, result);
        fs::write(&definitions, &initial_definitions).unwrap();
        assert_eq!(
            baseline,
            analyze_request(&dice, &workspace, &key, None, false)
                .await
                .unwrap()
        );
    }
    let changed_payload = initial_build.replace("marker = 'link'", "marker = 'link-edited'");
    fs::write(&build, changed_payload).unwrap();
    assert_ne!(
        baseline,
        analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap()
    );
    fs::write(
        &build,
        initial_build.replace("'named.mode': 'a'", "'named.mode': 'b'"),
    )
    .unwrap();
    assert_ne!(
        baseline,
        analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap()
    );
    fs::write(build, initial_build).unwrap();
    assert_eq!(
        baseline,
        analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn exec_group_collection_unions_and_invalidates_named_and_automatic_toolchain_runfiles() {
    let workspace = scratch();
    fs::create_dir_all(workspace.join("compile")).unwrap();
    fs::create_dir_all(workspace.join("link")).unwrap();
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = 'root')\nregister_execution_platforms('//:platform')\nregister_toolchains('//:compile_tc', '//:link_tc')\n",
    )
    .unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _tc(ctx): return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]
tc = rule(implementation = _tc, attrs = {'marker': attr.string()})
def _probe(ctx): return [DefaultInfo()]
probe = rule(
    implementation = _probe,
    toolchains = ['//:compile_type'],
    exec_groups = {'named': exec_group(toolchains = ['//:link_type'])},
)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(':defs.bzl', 'probe')
platform(name = 'platform')
toolchain_type(name = 'compile_type')
toolchain_type(name = 'link_type')
toolchain(name = 'compile_tc', toolchain_type = ':compile_type', toolchain = '//compile:impl')
toolchain(name = 'link_tc', toolchain_type = ':link_type', toolchain = '//link:impl')
probe(name = 'request')
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("compile/BUILD.bazel"),
        "load('//:defs.bzl', 'tc')\ntc(name = 'impl', marker = 'compile')\n",
    )
    .unwrap();
    fs::write(
        workspace.join("link/BUILD.bazel"),
        "load('//:defs.bzl', 'tc')\ntc(name = 'impl', marker = 'link')\n",
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:request").unwrap(),
        execution_group_configuration(true),
    );
    let baseline = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    let packages = runfiles_package_names(&baseline);
    assert!(packages.contains("@@//compile"), "{packages:?}");
    assert!(packages.contains("@@//link"), "{packages:?}");
    let definitions = workspace.join("defs.bzl");
    let original = fs::read_to_string(&definitions).unwrap();
    fs::write(
        &definitions,
        original.replace(
            "exec_group(toolchains = ['//:link_type'])",
            "exec_group(toolchains = ['//:compile_type'])",
        ),
    )
    .unwrap();
    let changed = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    let changed_packages = runfiles_package_names(&changed);
    assert!(changed_packages.contains("@@//compile"));
    assert!(
        !changed_packages.contains("@@//link"),
        "{changed_packages:?}"
    );
    fs::write(definitions, original).unwrap();
    assert_eq!(
        baseline,
        analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn toolchain_resolution_distinguishes_terminal_failures_and_platform_alias_convergence() {
    const DEFS: &str = r#"def _empty(ctx): return []
impl = rule(implementation = _empty)
request = rule(implementation = _empty, toolchains = ["//:a", "//:b"])
"#;
    const ABSENT: &str = r#"load(":defs.bzl", "impl", "request")
constraint_setting(name = "s")
constraint_value(name = "ca", constraint_setting = ":s")
platform(name = "p", constraint_values = [":ca"])
toolchain_type(name = "a")
toolchain_type(name = "b")
impl(name = "impl")
toolchain(name = "a_tc", toolchain_type = ":a", toolchain = ":impl", exec_compatible_with = [":ca"])
request(name = "request")
"#;
    const NO_COMMON: &str = r#"load(":defs.bzl", "impl", "request")
constraint_setting(name = "s")
constraint_value(name = "ca", constraint_setting = ":s")
constraint_value(name = "cb", constraint_setting = ":s")
platform(name = "pa", constraint_values = [":ca"])
platform(name = "pb", constraint_values = [":cb"])
toolchain_type(name = "a")
toolchain_type(name = "b")
impl(name = "impl")
toolchain(name = "a_tc", toolchain_type = ":a", toolchain = ":impl", exec_compatible_with = [":ca"])
toolchain(name = "b_tc", toolchain_type = ":b", toolchain = ":impl", exec_compatible_with = [":cb"])
request(name = "request")
"#;
    for (case, module, build, expected) in [
        (
            "mandatory absent",
            "module(name = 'root')\nregister_execution_platforms('//:p')\nregister_toolchains('//:a_tc')\n",
            ABSENT,
            "no compatible toolchain was registered for",
        ),
        (
            "no common platform",
            "module(name = 'root')\nregister_execution_platforms('//:pa', '//:pb')\nregister_toolchains('//:a_tc', '//:b_tc')\n",
            NO_COMMON,
            "no common execution platform satisfies mandatory toolchain types",
        ),
    ] {
        let workspace = scratch();
        fs::write(workspace.join("MODULE.bazel"), module).unwrap();
        fs::write(workspace.join("defs.bzl"), DEFS).unwrap();
        fs::write(workspace.join("BUILD.bazel"), build).unwrap();
        for observed in [false, true] {
            let error = toolchain_case_error(&workspace, observed, case).await;
            assert!(error.contains(expected), "observed={observed}: {error}");
        }
    }

    let workspace = scratch();
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = \"root\")\nregister_execution_platforms(\"//:outer\", \"//:p\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _empty(ctx): return []\nrequest = rule(implementation = _empty)\n",
    )
    .unwrap();
    fs::write(workspace.join("BUILD.bazel"), "load(':defs.bzl', 'request')\nplatform(name = 'p')\nalias(name = 'inner', actual = ':p')\nalias(name = 'outer', actual = ':inner')\nrequest(name = 'request')\n").unwrap();
    for observed in [false, true] {
        let error = toolchain_case_error(&workspace, observed, "platform convergence").await;
        assert!(
            error.contains("resolve to the same actual platform"),
            "observed={observed}: {error}"
        );
    }
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = \"root\")\nregister_execution_platforms(\"//:host_alias\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl', 'request')\nalias(name = 'host_alias', actual = '//.slug_test_host:host')\nrequest(name = 'request')\n",
    )
    .unwrap();
    let legacy = root_target_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        "@@//:request",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(candidate_labels(&legacy), ["@@//.slug_test_host:host"]);
}

#[tokio::test]
async fn root_toolchain_resolution_loads_reachable_cross_package_references() {
    let workspace = scratch();
    for package in ["platforms", "tools", "constraints", "impl", "rules"] {
        fs::create_dir_all(workspace.join(package)).unwrap();
    }
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\nregister_execution_platforms(\"//platforms:p\")\nregister_toolchains(\"//tools:tc\")\n").unwrap();
    fs::write(workspace.join("defs.bzl"), "ConsumerInfo = provider(fields = {\"value\": \"\"})\ndef _request(ctx): return [ConsumerInfo(value = ctx.toolchains[\"//tools:type\"].marker)]\nrequest = rule(implementation = _request, toolchains = [\"//tools:type\"])\n").unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"request\")\nrequest(name = \"request\")\n",
    )
    .unwrap();
    fs::write(workspace.join("constraints/BUILD.bazel"), "constraint_setting(name = \"setting\")\nconstraint_value(name = \"linux\", constraint_setting = \":setting\")\n").unwrap();
    fs::write(
        workspace.join("platforms/BUILD.bazel"),
        "platform(name = \"p\", constraint_values = [\"//constraints:linux\"])\n",
    )
    .unwrap();
    fs::write(workspace.join("rules/defs.bzl"), "def _impl(ctx): return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]\nimpl = rule(implementation = _impl, attrs = {\"marker\": attr.string(mandatory = True)})\n").unwrap();
    fs::write(workspace.join("rules/BUILD.bazel"), "").unwrap();
    fs::write(
        workspace.join("impl/BUILD.bazel"),
        "load(\"//rules:defs.bzl\", \"impl\")\nimpl(name = \"chosen\", marker = \"cross\")\n",
    )
    .unwrap();
    fs::write(workspace.join("tools/BUILD.bazel"), "toolchain_type(name = \"type\")\ntoolchain(name = \"tc\", toolchain_type = \":type\", toolchain = \"//impl:chosen\", exec_compatible_with = [\"//constraints:linux\"])\n").unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let result = root_target_request(
        &dice,
        &workspace,
        "@@//:request",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(
        provider_value(
            &result,
            &ProviderId::new("//:defs.bzl", "ConsumerInfo").unwrap()
        ),
        "cross"
    );
    assert_eq!(
        runfiles_package_names(&result),
        BTreeSet::from(["@@//", "@@//impl"].map(str::to_owned))
    );
    let configuration = test_configuration();
    let configured = |label: &str| {
        ConfiguredTargetKey::new(CanonicalLabel::parse(label).unwrap(), configuration.clone())
    };
    let declaration = analyze_request(&dice, &workspace, &configured("@@//tools:tc"), None, false)
        .await
        .unwrap();
    assert_eq!(
        runfiles_package_names(&declaration),
        BTreeSet::from(["@@//constraints", "@@//tools"].map(str::to_owned))
    );
    let platform = analyze_request(
        &dice,
        &workspace,
        &configured("@@//platforms:p"),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        runfiles_package_names(&platform),
        BTreeSet::from(["@@//constraints", "@@//platforms"].map(str::to_owned))
    );
}

#[tokio::test]
async fn selected_nonroot_registrations_preserve_canonical_repository_identity() {
    let workspace = scratch();
    for repository in ["dep_a", "dep_b"] {
        fs::create_dir_all(workspace.join(repository).join("shared")).unwrap();
        fs::write(workspace.join(repository).join("REPO.bazel"), "").unwrap();
        fs::write(workspace.join(repository).join(".bazelignore"), "").unwrap();
        fs::write(
            workspace.join(repository).join("shared/defs.bzl"),
            "def _impl(ctx): return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]\nimpl = rule(implementation = _impl, attrs = {\"marker\": attr.string(mandatory = True)})\n",
        )
        .unwrap();
    }
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = \"root\")\nbazel_dep(name = \"dep_a\", version = \"1.0.0\")\nlocal_path_override(module_name = \"dep_a\", path = \"dep_a\")\nbazel_dep(name = \"dep_b\", version = \"1.0.0\")\nlocal_path_override(module_name = \"dep_b\", path = \"dep_b\")\nregister_toolchains(\"@dep_b//shared:selected\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "ConsumerInfo = provider(fields = {\"value\": \"\"})\ndef _request(ctx): return [ConsumerInfo(value = ctx.toolchains[\"//:type\"].marker)]\nrequest = rule(implementation = _request, toolchains = [\"//:type\"])\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"request\")\ntoolchain_type(name = \"type\")\nrequest(name = \"request\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("dep_a/MODULE.bazel"),
        "module(name = \"dep_a\", version = \"1.0.0\")\nregister_execution_platforms(\"//shared:platform\")\nregister_toolchains(\"//shared:all\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("dep_a/shared/BUILD.bazel"),
        "load(\":defs.bzl\", \"impl\")\nconstraint_setting(name = \"setting\")\nconstraint_value(name = \"value\", constraint_setting = \":setting\")\nplatform(name = \"platform\", constraint_values = [\":value\"])\ntoolchain_type(name = \"type\")\nimpl(name = \"impl\", marker = \"a\")\ntoolchain(name = \"toolchain\", toolchain_type = \":type\", toolchain = \":impl\", exec_compatible_with = [\":value\"])\n",
    )
    .unwrap();
    fs::write(
        workspace.join("dep_b/MODULE.bazel"),
        "module(name = \"dep_b\", version = \"1.0.0\")\nregister_execution_platforms(\"//shared/...\")\nregister_toolchains(\"//shared/...\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("dep_b/shared/BUILD.bazel"),
        "load(\":defs.bzl\", \"impl\")\nconstraint_setting(name = \"setting\")\nconstraint_value(name = \"value\", constraint_setting = \":setting\")\nplatform(name = \"platform\", constraint_values = [\":value\"])\ntoolchain_type(name = \"type\")\nimpl(name = \"impl\", marker = \"b\")\nimpl(name = \"unused_impl\", marker = \"unused\")\ntoolchain(name = \"toolchain\", toolchain_type = \":type\", toolchain = \":unused_impl\", exec_compatible_with = [\":value\"])\ntoolchain(name = \"selected\", toolchain_type = \"@@//:type\", toolchain = \":impl\", exec_compatible_with = [\":value\"])\n",
    )
    .unwrap();
    let repositories = [("dep_a+", "dep_a"), ("dep_b+", "dep_b")];
    let epoch = root_epoch_with_listings(&workspace, &[workspace.join("dep_b").join("shared")]);
    let tracker = Arc::new(RootActivationTracker::with_loading());
    let legacy = root_target_request_with_inputs(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        "@@//:request",
        test_configuration(),
        tracker.clone(),
        epoch.dupe(),
        &repositories,
    )
    .await
    .unwrap();
    let observed = observed_root_target_request_with_inputs(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        "@@//:request",
        test_configuration(),
        Arc::new(RootActivationTracker::default()),
        epoch,
        &repositories,
    )
    .await
    .unwrap();
    assert_eq!(observed, legacy);
    let consumer = ProviderId::new("//:defs.bzl", "ConsumerInfo").unwrap();
    assert_eq!(provider_value(&legacy, &consumer), "b");
    assert_eq!(
        candidate_labels(&legacy),
        [
            "@@dep_a+//shared:platform",
            "@@dep_b+//shared:platform",
            "@@//.slug_test_host:host",
        ]
    );
    let selection = selected_toolchain(&legacy);
    assert_eq!(
        selection.declaration().to_string(),
        "@@dep_b+//shared:selected"
    );
    assert_eq!(
        selection.implementation().label().to_string(),
        "@@dep_b+//shared:impl"
    );
    let packages = tracker
        .take()
        .0
        .into_iter()
        .filter(|(identity, _)| identity.starts_with("package/"))
        .map(|(identity, _)| identity)
        .collect::<Vec<_>>();
    assert!(
        packages
            .iter()
            .any(|identity| identity.contains("@@dep_a+//shared"))
    );
    assert!(
        packages
            .iter()
            .any(|identity| identity.contains("@@dep_b+//shared"))
    );
}

#[tokio::test]
async fn registration_family_need_precedes_earlier_semantic_error() {
    let module = "module(name = \"root\")\nregister_execution_platforms(\"@external//:p\")\nregister_toolchains(\"//missing:tc\")\n";
    let need = toolchain_case_with_prefix(module, TOOLCHAIN_DEFS, TOOLCHAIN_BUILD, true)
        .await
        .unwrap_err();
    assert!(need.starts_with("root target returned Needs:"), "{need}");

    let semantic = toolchain_case_with_prefix(
        &TOOLCHAIN_MODULE.replacen(
            "register_execution_platforms(",
            "register_execution_platforms(\"@external//:p\", ",
            1,
        ),
        TOOLCHAIN_DEFS,
        TOOLCHAIN_BUILD,
        true,
    )
    .await
    .unwrap_err();
    assert!(
        semantic.contains("target pattern repository '@external' is not visible"),
        "{semantic}"
    );
}

#[tokio::test]
async fn registration_family_outer_precedes_earlier_semantic_error() {
    let workspace = scratch();
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = \"root\")\nregister_execution_platforms(\"@external//:p\")\nregister_toolchains(\"//:second\")\n",
    )
    .unwrap();
    fs::write(workspace.join("defs.bzl"), TOOLCHAIN_DEFS).unwrap();
    fs::write(workspace.join("BUILD.bazel"), TOOLCHAIN_BUILD).unwrap();
    let root = NormalizedAbsolutePath::new(workspace.clone()).unwrap();
    let demand = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(workspace.join("registration-terminal")).unwrap(),
        PathObservationOperation::Lstat,
    );
    let outer = ObservedPathFrontierError::from(PathObservationEpochError::DuplicateDemand(demand));
    let tracker = Arc::new(RootActivationTracker::with_loading());
    let mut data = UserComputationData {
        activation_tracker: Some(tracker.clone()),
        ..Default::default()
    };
    data.data.set(CaptureEvaluationEvents);
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let mut updater = dice.updater_with_data(data);
    inject_root_target_inputs(&mut updater, &workspace, root_epoch(&workspace), &[]);
    updater
        .changed_to(vec![(
            ModuleRegistrationExpansionObservationKey::toolchains(root.dupe()),
            AnalysisPreparationOutcome::Complete(Err(
                ModuleRegistrationExpansionObservationError::Frontier(outer.clone()),
            )),
        )])
        .unwrap();
    let mut transaction = updater.commit().await;
    let key = ConfiguredNodeAnalysisObservationKey::new(
        root,
        ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:request").unwrap(),
            test_configuration(),
        ),
    )
    .unwrap();
    let outcome = transaction.compute(&key).await.unwrap();
    assert!(
        matches!(&outcome, AnalysisPreparationOutcome::Complete(Err(error)) if error == &outer),
        "{outcome:#?}"
    );
    let registrations = tracker
        .take()
        .0
        .into_iter()
        .filter(|(identity, _)| identity.starts_with("registration/"))
        .map(|(identity, _)| identity)
        .collect::<Vec<_>>();
    assert_eq!(
        registrations,
        [
            "registration/command-observed/execution-platforms",
            "registration/observed/execution-platforms",
            "registration/command-observed/toolchains",
            "registration/observed/toolchains",
        ]
    );
}

#[tokio::test]
async fn later_reference_round_need_yields_to_resolution_semantic_error() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), TOOLCHAIN_MODULE).unwrap();
    fs::write(workspace.join("defs.bzl"), TOOLCHAIN_DEFS).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        TOOLCHAIN_BUILD.replace(
            "constraint_values = [\":linux\"]",
            "constraint_values = [\"//missing:value\", \":type\"]",
        ),
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let request = || {
        root_target_request(
            &dice,
            &workspace,
            "@@//:request",
            Arc::new(RootActivationTracker::default()),
        )
    };
    let need = request().await.unwrap_err();
    assert!(need.contains("Needs"), "{need}");

    fs::create_dir(workspace.join("missing")).unwrap();
    fs::write(workspace.join("missing/BUILD.bazel"), "constraint_setting(name = \"setting\")\nconstraint_value(name = \"value\", constraint_setting = \":setting\")\n").unwrap();
    let semantic = request().await.unwrap_err();
    assert!(
        semantic.contains("platform @@//:platform references a non-constraint value @@//:type"),
        "{semantic}"
    );
}

#[tokio::test]
async fn command_configuration_preparation_preserves_lifecycle_transition_and_identity() {
    let workspace = scratch();
    let defs = workspace.join("defs.bzl");
    let build = workspace.join("BUILD.bazel");
    let defs_source = r#"ConsumerInfo = provider(fields = {"value": "value"})
ParentInfo = provider(fields = {"value": "value"})
SettingInfo = provider(fields = {"value": "value"})
def _setting(ctx): return [SettingInfo(value = ctx.build_setting_value)]
string_setting = rule(implementation = _setting, build_setting = config.string(flag = True))
def _consumer(ctx): return [ConsumerInfo(value = ctx.attr._setting[SettingInfo].value)]
consumer = rule(implementation = _consumer, attrs = {"_setting": attr.label(default = "//:setting")})
def _unrelated(ctx): return []
unrelated = rule(implementation = _unrelated)
def _left_transition(settings, attr): return {"//:setting": "left"}
def _right_transition(settings, attr): return {"//:setting": "right"}
left_transition = transition(implementation = _left_transition, inputs = [], outputs = ["//:setting"])
right_transition = transition(implementation = _right_transition, inputs = [], outputs = ["//:setting"])
def _parent(ctx): return [ParentInfo(value = ctx.attr.left[0][ConsumerInfo].value + "," + ctx.attr.right[0][ConsumerInfo].value)]
parent = rule(implementation = _parent, attrs = {"left": attr.label(cfg = left_transition), "right": attr.label(cfg = right_transition)})
"#;
    let build_source = "load(\":defs.bzl\", \"consumer\", \"parent\", \"string_setting\", \"unrelated\")\nstring_setting(name = \"setting\", build_setting_default = \"default\")\nconsumer(name = \"consumer\")\nunrelated(name = \"unrelated\")\nparent(name = \"parent\", left = \":consumer\", right = \":consumer\")\n";
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(&defs, defs_source).unwrap();
    fs::write(&build, build_source).unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(RootActivationTracker::default());
    let consumer = ProviderId::new("//:defs.bzl", "ConsumerInfo").unwrap();
    let parent = ProviderId::new("//:defs.bzl", "ParentInfo").unwrap();
    let need_before_missing = command_configuration_request_result(
        &dice,
        &workspace,
        "@@//:missing",
        vec![CommandConfigurationOccurrence::starlark(
            "//missing_settings:setting",
            Some("command"),
            false,
        )]
        .into(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap_err();
    assert!(
        need_before_missing.contains("Needs"),
        "explicit setting Need must precede missing-target error: {need_before_missing}"
    );
    let legacy_base = test_configuration();
    let legacy_setting = analyze_request(
        &dice,
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:setting").unwrap(),
            legacy_base.clone(),
        ),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        root_setting_value(legacy_setting.configured_target_key().unwrap()),
        None
    );
    let legacy_parent = analyze_request(
        &dice,
        &workspace,
        &ConfiguredTargetKey::new(CanonicalLabel::parse("@@//:parent").unwrap(), legacy_base),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(provider_value(&legacy_parent, &parent), "left,right");
    assert_eq!(
        root_setting_value(legacy_parent.configured_target_key().unwrap()),
        None
    );
    let default =
        root_string_request(&dice, &workspace, "@@//:consumer", None, tracker.clone()).await;
    assert_eq!(provider_value(&default, &consumer), "default");
    let default_key = default.key().clone();
    let warm_default =
        root_string_request(&dice, &workspace, "@@//:consumer", None, tracker.clone()).await;
    assert_eq!(provider_value(&warm_default, &consumer), "default");
    assert_eq!(default_key, *warm_default.key());
    let command = root_string_request(
        &dice,
        &workspace,
        "@@//:consumer",
        Some("command"),
        tracker.clone(),
    )
    .await;
    assert_eq!(provider_value(&command, &consumer), "command");
    assert_ne!(default_key, *command.key());
    let restored_command = root_string_request(
        &dice,
        &workspace,
        "@@//:consumer",
        Some("default"),
        tracker.clone(),
    )
    .await;
    assert_eq!(provider_value(&restored_command, &consumer), "default");
    assert_eq!(default_key, *restored_command.key());
    let original_parent =
        root_string_request(&dice, &workspace, "@@//:parent", None, tracker.clone()).await;
    assert_eq!(provider_value(&original_parent, &parent), "left,right");
    let original_parent_key = original_parent.key().clone();
    let parent_deps = original_parent
        .configured_dependencies()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(parent_deps.len(), 3);
    assert_eq!(parent_deps[0].label(), parent_deps[1].label());
    assert_ne!(
        parent_deps[0].configuration(),
        parent_deps[1].configuration()
    );
    assert_eq!(
        parent_deps
            .iter()
            .take(2)
            .map(root_setting_value)
            .collect::<Vec<_>>(),
        [Some("left"), Some("right")]
    );
    assert_eq!(
        parent_deps[2].label().to_string(),
        "@@//.slug_test_host:host"
    );
    fs::write(&defs, defs_source.replacen("\"left\"", "\"changed\"", 1)).unwrap();
    let edited_parent =
        root_string_request(&dice, &workspace, "@@//:parent", None, tracker.clone()).await;
    assert_eq!(provider_value(&edited_parent, &parent), "changed,right");
    let edited_deps = edited_parent
        .configured_dependencies()
        .cloned()
        .collect::<Vec<_>>();
    assert_ne!(edited_deps[0], parent_deps[0]);
    assert_eq!(edited_deps[1], parent_deps[1]);

    fs::write(&defs, defs_source).unwrap();
    let restored_parent =
        root_string_request(&dice, &workspace, "@@//:parent", None, tracker.clone()).await;
    assert_eq!(provider_value(&restored_parent, &parent), "left,right");
    assert_eq!(original_parent_key, *restored_parent.key());
    assert_eq!(
        parent_deps,
        restored_parent
            .configured_dependencies()
            .cloned()
            .collect::<Vec<_>>()
    );

    fs::write(
        &build,
        build_source.replacen("\"default\"", "\"edited-default\"", 1),
    )
    .unwrap();
    let edited_default =
        root_string_request(&dice, &workspace, "@@//:consumer", None, tracker.clone()).await;
    assert_eq!(provider_value(&edited_default, &consumer), "edited-default");

    fs::write(&build, build_source).unwrap();
    let restored_default =
        root_string_request(&dice, &workspace, "@@//:consumer", None, tracker.clone()).await;
    assert_eq!(provider_value(&restored_default, &consumer), "default");
    assert_eq!(default_key, *restored_default.key());

    let unrelated = root_string_request(
        &dice,
        &workspace,
        "@@//:unrelated",
        Some("command"),
        Arc::new(RootActivationTracker::default()),
    )
    .await;
    assert_eq!(
        root_setting_value(unrelated.configured_target_key().unwrap()),
        Some("command")
    );

    let (activations, _, _) = tracker.take();
    let lifecycle_activations = activations
        .into_iter()
        .filter(|(identity, _)| !identity.contains("//.slug_test_host:host"))
        .collect::<Vec<_>>();
    assert_eq!(
        activation_codes(&lifecycle_activations),
        r#"resolved/@@//:consumer=<default>:E resolved/@@//:consumer=<default>:E resolved/@@//:consumer=<default>:E
resolved/@@//:consumer=<default>:R resolved/@@//:consumer=<default>:R resolved/@@//:consumer=changed:E
resolved/@@//:consumer=command:E resolved/@@//:consumer=left:E resolved/@@//:consumer=right:E resolved/@@//:consumer=right:E
resolved/@@//:parent=<default>:E resolved/@@//:parent=<default>:E resolved/@@//:parent=<default>:R
resolved/@@//:setting=<default>:E resolved/@@//:setting=<default>:E resolved/@@//:setting=<default>:R
resolved/@@//:setting=changed:E resolved/@@//:setting=command:E resolved/@@//:setting=left:E resolved/@@//:setting=right:E
resolved/@@//:setting=right:E"#
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    );

    fs::write(
        &build,
        build_source.replacen(
            "string_setting(name = \"setting\", build_setting_default = \"default\")",
            "consumer(name = \"setting\")",
            1,
        ),
    )
    .unwrap();
    assert!(
        root_string_request_result(
            &dice,
            &workspace,
            "@@//:consumer",
            Some("command"),
            Arc::new(RootActivationTracker::default()),
        )
        .await
        .is_err()
    );
    let unrelated_error = root_string_request_result(
        &dice,
        &workspace,
        "@@//:unrelated",
        Some("command"),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap_err();
    assert!(
        unrelated_error.contains("target @@//:setting is not a Starlark build setting"),
        "{unrelated_error}"
    );
}

#[tokio::test]
async fn command_configuration_prepares_every_admitted_build_setting_shape() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _impl(ctx): return []
integer = rule(implementation = _impl, build_setting = config.int(flag = True))
boolean = rule(implementation = _impl, build_setting = config.bool(flag = True))
string = rule(implementation = _impl, build_setting = config.string(flag = True))
multi = rule(implementation = _impl, build_setting = config.string(flag = True, allow_multiple = True))
string_list = rule(implementation = _impl, build_setting = config.string_list(flag = True, repeatable = True))
string_set = rule(implementation = _impl, build_setting = config.string_set(flag = True, repeatable = True))
not_flag = rule(implementation = _impl, build_setting = config.string())
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "boolean", "integer", "multi", "not_flag", "string", "string_list", "string_set")
integer(name = "integer", build_setting_default = 7)
boolean(name = "boolean", build_setting_default = False)
string(name = "string", build_setting_default = "default")
multi(name = "multi", build_setting_default = "one")
string_list(name = "list", build_setting_default = [])
string_set(name = "set", build_setting_default = set())
not_flag(name = "not_flag", build_setting_default = "hidden")
"#,
    )
    .unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let row = |label: &'static str, value: Option<&'static str>, negated| {
        CommandConfigurationOccurrence::starlark(label, value, negated)
    };
    let result = command_configuration_request_result(
        &dice,
        &workspace,
        "@@//:integer",
        vec![
            row("//:integer", Some("8"), false),
            row("//:integer", Some("9"), false),
            row("//:boolean", None, false),
            row("//:boolean", None, true),
            row("//:string", Some("changed"), false),
            row("//:string", Some("default"), false),
            row("//:multi", Some("x"), false),
            row("//:multi", Some("x"), false),
            row("//:list", Some("a,b"), false),
            row("//:list", Some("c"), false),
            row("//:set", Some("z"), false),
            row("//:set", Some("a"), false),
            row("//:set", Some("z"), false),
        ]
        .into(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    let configuration = result.configured_target_key().unwrap().configuration();
    let option = |name: &str| {
        configuration
            .starlark_option(&CanonicalLabel::parse(&format!("@@//:{name}")).unwrap())
            .map(|option| option.value().clone())
    };
    assert_eq!(
        option("integer"),
        Some(StarlarkOptionValue::Integer(9.into()))
    );
    assert_eq!(option("boolean"), None);
    assert_eq!(option("string"), None);
    assert_eq!(
        option("multi"),
        Some(StarlarkOptionValue::string_list(["x", "x"]))
    );
    assert_eq!(
        option("list"),
        Some(StarlarkOptionValue::string_list(["a,b", "c"]))
    );
    assert_eq!(
        option("set"),
        Some(StarlarkOptionValue::string_set(["a", "z"]))
    );

    let malformed = command_configuration_request_result(
        &dice,
        &workspace,
        "@@//:integer",
        vec![
            row("//:integer", Some("bad"), false),
            row("//:integer", Some("10"), false),
        ]
        .into(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap_err();
    assert!(malformed.contains("not an integer"), "{malformed}");

    let non_flag = command_configuration_request_result(
        &dice,
        &workspace,
        "@@//:integer",
        vec![row("//:not_flag", Some("visible"), false)].into(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap_err();
    assert!(non_flag.contains("not a command-line flag"), "{non_flag}");
}

#[tokio::test]
async fn typed_build_settings_resolve_all_value_shapes_scopes_and_defaults() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"Info = provider(fields = {"value": "value"})
def _integer(ctx): return [Info(value = "int:" + str(ctx.build_setting_value))]
def _boolean(ctx): return [Info(value = "bool:" + str(ctx.build_setting_value))]
def _string(ctx): return [Info(value = "string:" + ctx.build_setting_value)]
def _list(ctx): return [Info(value = "list:" + ",".join(ctx.build_setting_value))]
def _set(ctx): return [Info(value = "set:" + str(len(ctx.build_setting_value)) + ":" + str("a" in ctx.build_setting_value) + ":" + str("z" in ctx.build_setting_value))]
integer = rule(implementation = _integer, attrs = {"scope": attr.string()}, build_setting = config.int(flag = True))
boolean = rule(implementation = _boolean, attrs = {"scope": attr.string()}, build_setting = config.bool(flag = True))
string = rule(implementation = _string, attrs = {"scope": attr.string()}, build_setting = config.string(flag = True))
multi = rule(implementation = _list, attrs = {"scope": attr.string()}, build_setting = config.string(flag = True, allow_multiple = True))
string_list = rule(implementation = _list, attrs = {"scope": attr.string()}, build_setting = config.string_list(flag = True))
string_set = rule(implementation = _set, attrs = {"scope": attr.string()}, build_setting = config.string_set(flag = True))
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "boolean", "integer", "multi", "string", "string_list", "string_set")
integer(name = "integer", build_setting_default = 7, scope = "target")
boolean(name = "boolean", build_setting_default = False, scope = "universal")
string(name = "string", build_setting_default = "", scope = "project")
multi(name = "multi", build_setting_default = "one")
string_list(name = "list", build_setting_default = ["b", "a", "b"])
string_set(name = "set", build_setting_default = set(["b", "a"]))
"#,
    )
    .unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let info = ProviderId::new("//:defs.bzl", "Info").unwrap();
    let request = |target: &'static str, configuration, explicit| {
        root_target_request_with_explicit_inputs(
            &dice,
            &workspace,
            target,
            configuration,
            explicit,
            Arc::new(RootActivationTracker::default()),
            root_epoch(&workspace),
            &[],
        )
    };
    for (target, expected) in [
        ("@@//:integer", "int:7"),
        ("@@//:boolean", "bool:False"),
        ("@@//:string", "string:"),
        ("@@//:multi", "list:one"),
        ("@@//:list", "list:b,a,b"),
        ("@@//:set", "set:2:True:False"),
    ] {
        let result = request(target, test_configuration(), None)
            .await
            .unwrap_or_else(|error| panic!("{target}: {error}"));
        assert_eq!(provider_value(&result, &info), expected);
        assert!(
            result
                .configured_target_key()
                .unwrap()
                .configuration()
                .starlark_options()
                .iter()
                .next()
                .is_none(),
            "absent {target} must use its declaration default without a row"
        );
    }

    let cases = [
        (
            "@@//:integer",
            StarlarkOptionValue::Integer(
                BigInt::parse_bytes(b"9223372036854775808123", 10).unwrap(),
            ),
            StarlarkOptionScope::Target,
            "int:9223372036854775808123",
        ),
        (
            "@@//:boolean",
            StarlarkOptionValue::Boolean(true),
            StarlarkOptionScope::Universal,
            "bool:True",
        ),
        (
            "@@//:string",
            StarlarkOptionValue::string("changed"),
            StarlarkOptionScope::Project,
            "string:changed",
        ),
        (
            "@@//:multi",
            StarlarkOptionValue::string_list(["x", "x"]),
            StarlarkOptionScope::Default,
            "list:x,x",
        ),
        (
            "@@//:list",
            StarlarkOptionValue::string_list(["a", "b", "a"]),
            StarlarkOptionScope::Default,
            "list:a,b,a",
        ),
        (
            "@@//:set",
            StarlarkOptionValue::StringSet(Arc::from([
                compact_str::CompactString::from("z"),
                compact_str::CompactString::from("a"),
                compact_str::CompactString::from("z"),
            ])),
            StarlarkOptionScope::Default,
            "set:2:True:True",
        ),
    ];
    for (target, value, expected_scope, expected_provider) in cases {
        let label = CanonicalLabel::parse(target).unwrap();
        let explicit = StarlarkOption::new(label.clone(), value, expected_scope);
        let result = request(target, test_configuration(), Some(explicit))
            .await
            .unwrap();
        assert_eq!(provider_value(&result, &info), expected_provider);
        let retained = result
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&label)
            .unwrap();
        assert_eq!(retained.scope(), expected_scope);
    }

    let integer = CanonicalLabel::parse("@@//:integer").unwrap();
    let unrelated = CanonicalLabel::parse("@@//:unrelated").unwrap();
    let base = test_configuration().with_starlark_option(StarlarkOption::string(
        unrelated.clone(),
        "kept",
        StarlarkOptionScope::Universal,
    ));
    let first = request("@@//:integer", base.clone(), None).await.unwrap();
    let changed = request(
        "@@//:integer",
        base.clone(),
        Some(StarlarkOption::new(
            integer.clone(),
            StarlarkOptionValue::Integer(BigInt::from(8)),
            StarlarkOptionScope::Target,
        )),
    )
    .await
    .unwrap();
    let restored = request("@@//:integer", base, None).await.unwrap();
    assert_ne!(first.key(), changed.key());
    assert_eq!(first.key(), restored.key());
    assert!(
        restored
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&integer)
            .is_none()
    );
    assert_eq!(
        restored
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&unrelated)
            .unwrap()
            .value()
            .as_str(),
        Some("kept")
    );

    let error = request(
        "@@//:boolean",
        test_configuration(),
        Some(StarlarkOption::string(
            CanonicalLabel::parse("@@//:boolean").unwrap(),
            "true",
            StarlarkOptionScope::Default,
        )),
    )
    .await
    .unwrap_err();
    assert!(error.contains("expects Boolean, not string"), "{error}");
}

#[tokio::test]
async fn direct_config_settings_match_native_define_and_every_typed_flag_shape() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _empty(ctx): return []
integer = rule(implementation = _empty, build_setting = config.int(flag = True))
boolean = rule(implementation = _empty, build_setting = config.bool(flag = True))
string = rule(implementation = _empty, build_setting = config.string(flag = True))
multi = rule(implementation = _empty, build_setting = config.string(flag = True, allow_multiple = True))
string_list = rule(implementation = _empty, build_setting = config.string_list(flag = True))
string_set = rule(implementation = _empty, build_setting = config.string_set(flag = True))
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "boolean", "integer", "multi", "string", "string_list", "string_set")
integer(name = "integer", build_setting_default = 16)
boolean(name = "boolean", build_setting_default = False)
string(name = "string", build_setting_default = "text")
multi(name = "multi", build_setting_default = "one")
string_list(name = "list", build_setting_default = ["a", "b", "a"])
string_set(name = "set", build_setting_default = set(["a", "b"]))
filegroup(name = "ordinary")

config_setting(name = "native_match", values = {"compilation_mode": "fastbuild", "stamp": "false"})
config_setting(name = "native_no_match", values = {"compilation_mode": "opt"})
config_setting(name = "define_no_match", define_values = {"name": "value"})
config_setting(name = "combined", values = {"compilation_mode": "fastbuild"}, flag_values = {":integer": "0x10", ":boolean": "no"})
config_setting(name = "int_big", flag_values = {":integer": "0x10000000000000000"})
config_setting(name = "int_invalid", flag_values = {":integer": "010"})
config_setting(name = "bool_invalid", flag_values = {":boolean": "maybe"})
config_setting(name = "string_match", flag_values = {":string": "text"})
config_setting(name = "multi_match", flag_values = {":multi": "one"})
config_setting(name = "list_match", flag_values = {":list": "b"})
config_setting(name = "list_invalid", flag_values = {":list": "a,b"})
config_setting(name = "set_match", flag_values = {":set": "a,a"})
config_setting(name = "set_invalid", flag_values = {":set": ""})
config_setting(name = "wrong_flag", flag_values = {":ordinary": "x"})
config_setting(name = "empty")
constraint_setting(name = "constraint")
constraint_value(name = "value", constraint_setting = ":constraint")
platform(name = "condition_platform", constraint_values = [":value"])
config_setting(name = "constraint_match", constraint_values = [":value"])

config_setting(name = "bf_false", flag_values = {":boolean": "false"})
config_setting(name = "bf_zero", flag_values = {":boolean": "0"})
config_setting(name = "bf_no", flag_values = {":boolean": "no"})
config_setting(name = "bf_f", flag_values = {":boolean": "f"})
config_setting(name = "bf_n", flag_values = {":boolean": "n"})
config_setting(name = "bf_null", flag_values = {":boolean": "null"})
config_setting(name = "bt_true", flag_values = {":boolean": "true"})
config_setting(name = "bt_one", flag_values = {":boolean": "1"})
config_setting(name = "bt_yes", flag_values = {":boolean": "yes"})
config_setting(name = "bt_t", flag_values = {":boolean": "t"})
config_setting(name = "bt_y", flag_values = {":boolean": "y"})
"#,
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    for target in [
        "native_match",
        "combined",
        "string_match",
        "multi_match",
        "list_match",
        "set_match",
        "bf_false",
        "bf_zero",
        "bf_no",
        "bf_f",
        "bf_n",
    ] {
        assert_eq!(
            configured_condition_request(
                &dice,
                &workspace,
                &format!("@@//:{target}"),
                test_configuration(),
            )
            .await
            .unwrap_or_else(|error| panic!("{target}: {error}")),
            ConfiguredConditionMatch::Match,
            "{target}"
        );
    }
    for target in ["native_no_match", "define_no_match"] {
        assert_eq!(
            configured_condition_request(
                &dice,
                &workspace,
                &format!("@@//:{target}"),
                test_configuration(),
            )
            .await
            .unwrap(),
            ConfiguredConditionMatch::NoMatch,
            "{target}"
        );
    }

    let integer = CanonicalLabel::parse("@@//:integer").unwrap();
    let big = test_configuration().with_starlark_option(StarlarkOption::new(
        integer,
        StarlarkOptionValue::Integer(BigInt::parse_bytes(b"18446744073709551616", 10).unwrap()),
        StarlarkOptionScope::Default,
    ));
    assert_eq!(
        configured_condition_request(&dice, &workspace, "@@//:int_big", big)
            .await
            .unwrap(),
        ConfiguredConditionMatch::Match
    );
    let boolean = CanonicalLabel::parse("@@//:boolean").unwrap();
    let true_configuration = test_configuration().with_starlark_option(StarlarkOption::new(
        boolean,
        StarlarkOptionValue::Boolean(true),
        StarlarkOptionScope::Default,
    ));
    for target in ["bt_true", "bt_one", "bt_yes", "bt_t", "bt_y"] {
        assert_eq!(
            configured_condition_request(
                &dice,
                &workspace,
                &format!("@@//:{target}"),
                true_configuration.clone(),
            )
            .await
            .unwrap(),
            ConfiguredConditionMatch::Match,
            "{target}"
        );
    }

    for (target, expected) in [
        ("int_invalid", "cannot be converted to integer"),
        ("bool_invalid", "cannot be converted to Boolean"),
        ("bf_null", "cannot be converted to Boolean"),
        ("list_invalid", "single exact value"),
        ("set_invalid", "single exact value"),
        ("wrong_flag", "not a Starlark build setting"),
        ("empty", "at least one non-empty predicate"),
    ] {
        let error = configured_condition_request(
            &dice,
            &workspace,
            &format!("@@//:{target}"),
            test_configuration(),
        )
        .await
        .unwrap_err();
        assert!(error.contains(expected), "{target}: {error}");
    }
    let constraint_configuration = ConfigurationKey::from_slug(
        test_configuration()
            .slug_configuration()
            .unwrap()
            .to_exec_for_platform(&CanonicalLabel::parse("@@//:condition_platform").unwrap())
            .unwrap(),
    );
    assert_eq!(
        configured_condition_request(
            &dice,
            &workspace,
            "@@//:constraint_match",
            constraint_configuration,
        )
        .await
        .unwrap(),
        ConfiguredConditionMatch::Match
    );

    let integer = CanonicalLabel::parse("@@//:integer").unwrap();
    let wrong_kind = test_configuration().with_starlark_option(StarlarkOption::string(
        integer.clone(),
        "16",
        StarlarkOptionScope::Default,
    ));
    let error = configured_condition_request(&dice, &workspace, "@@//:combined", wrong_kind)
        .await
        .unwrap_err();
    assert!(error.contains("expects integer, not string"), "{error}");
    let wrong_scope = test_configuration().with_starlark_option(StarlarkOption::new(
        integer,
        StarlarkOptionValue::Integer(BigInt::from(16)),
        StarlarkOptionScope::Target,
    ));
    let error = configured_condition_request(&dice, &workspace, "@@//:combined", wrong_scope)
        .await
        .unwrap_err();
    assert!(
        error.contains("scope instead of declaration scope"),
        "{error}"
    );
}

#[tokio::test]
async fn configured_platform_normalizes_aliases_reuses_arc_and_matches_constraints() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"
constraint_setting(name = "setting")
alias(name = "setting_alias", actual = ":setting")
alias(name = "setting_alias_2", actual = ":setting_alias")
constraint_value(name = "value", constraint_setting = ":setting_alias_2")
constraint_value(name = "other_value", constraint_setting = ":setting")
alias(name = "value_alias", actual = ":value")
alias(name = "value_alias_2", actual = ":value_alias")
constraint_setting(name = "extra_setting")
constraint_value(name = "extra_value", constraint_setting = ":extra_setting")
platform(name = "platform", constraint_values = [":value_alias_2", ":extra_value"], exec_properties = {"worker": "local"})
alias(name = "platform_alias", actual = ":platform")
alias(name = "platform_alias_2", actual = ":platform_alias")
config_setting(name = "matches", constraint_values = [":value_alias_2"])
config_setting(name = "does_not_match", constraint_values = [":other_value"])
platform(name = "duplicate", constraint_values = [":value", ":value_alias_2"])
constraint_setting(name = "defaulted", default_constraint_value = ":default_value")
constraint_value(name = "default_value", constraint_setting = ":defaulted")
platform(name = "default_platform", constraint_values = [":default_value"])
platform(name = "wrong_platform", constraint_values = [":setting_alias"])
alias(name = "cycle_a", actual = ":cycle_b")
alias(name = "cycle_b", actual = ":cycle_a")
"#,
    )
    .unwrap();
    let selected = CanonicalLabel::parse("@@//:platform_alias_2").unwrap();
    let configuration = ConfigurationKey::from_slug(
        test_configuration()
            .slug_configuration()
            .unwrap()
            .to_exec_for_platform(&selected)
            .unwrap(),
    );
    let workspace_key = NormalizedAbsolutePath::new(workspace.clone()).unwrap();
    let platform_key = ConfiguredPlatformKey::new(
        workspace_key.dupe(),
        ConfiguredTargetKey::new(selected.clone(), configuration.clone()),
    )
    .unwrap();
    let target_platform_key =
        ConfiguredTargetPlatformKey::new(workspace_key.dupe(), configuration.clone()).unwrap();
    let condition_key = ConfiguredConditionKey::new(
        workspace_key.dupe(),
        ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:matches").unwrap(),
            configuration.clone(),
        ),
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let mut updater = dice.updater_with_data(UserComputationData {
        cycle_detector: Some(analysis_cycle_detector()),
        ..Default::default()
    });
    inject_root_target_inputs(&mut updater, &workspace, root_epoch(&workspace), &[]);
    let mut transaction = updater.commit().await;
    let first =
        configured_platform_result(transaction.compute(&platform_key).await.unwrap()).unwrap();
    let second =
        configured_platform_result(transaction.compute(&platform_key).await.unwrap()).unwrap();
    let target =
        configured_platform_result(transaction.compute(&target_platform_key).await.unwrap())
            .unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert!(Arc::ptr_eq(&first, &target));
    assert_eq!(
        first.requested().label().to_string(),
        "@@//:platform_alias_2"
    );
    assert_eq!(first.actual().label().to_string(), "@@//:platform");
    assert_eq!(
        first.fact().exec_properties.as_ref(),
        &[("worker".into(), "local".into())]
    );
    assert_eq!(first.constraints().len(), 2);
    assert_eq!(
        first.constraints()[0]
            .constraint_value()
            .label()
            .to_string(),
        "@@//:value"
    );
    assert_eq!(
        first.constraints()[0]
            .constraint_setting()
            .label()
            .to_string(),
        "@@//:setting"
    );
    let condition = transaction.compute(&condition_key).await.unwrap();
    assert!(
        matches!(condition, AnalysisPreparationOutcome::Complete(Ok(result)) if result.as_ref() == &Ok(ConfiguredConditionMatch::Match))
    );
    let no_match_key = ConfiguredConditionKey::new(
        workspace_key.dupe(),
        ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:does_not_match").unwrap(),
            configuration.clone(),
        ),
    )
    .unwrap();
    let no_match = transaction.compute(&no_match_key).await.unwrap();
    assert!(
        matches!(no_match, AnalysisPreparationOutcome::Complete(Ok(result)) if result.as_ref() == &Ok(ConfiguredConditionMatch::NoMatch))
    );
    let target_key = ConfiguredPlatformKey::new(
        workspace_key.dupe(),
        ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:platform").unwrap(),
            test_configuration(),
        ),
    )
    .unwrap();
    let target_platform =
        configured_platform_result(transaction.compute(&target_key).await.unwrap()).unwrap();
    assert_eq!(
        target_platform.actual().configuration().kind(),
        slug_analysis_v2::ConfigurationKind::Target
    );

    let default_key = ConfiguredPlatformKey::new(
        workspace_key.dupe(),
        ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:default_platform").unwrap(),
            configuration.clone(),
        ),
    )
    .unwrap();
    let default_platform =
        configured_platform_result(transaction.compute(&default_key).await.unwrap()).unwrap();
    assert_eq!(default_platform.constraints().len(), 1);
    assert_eq!(
        default_platform.constraints()[0]
            .constraint_value()
            .label()
            .to_string(),
        "@@//:default_value"
    );

    for (target, expected) in [
        ("duplicate", "duplicate constraint setting"),
        ("wrong_platform", "non-constraint value"),
        ("cycle_a", "configured alias cycle"),
    ] {
        let key = ConfiguredPlatformKey::new(
            workspace_key.dupe(),
            ConfiguredTargetKey::new(
                CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
                configuration.clone(),
            ),
        )
        .unwrap();
        let error =
            configured_platform_result(transaction.compute(&key).await.unwrap()).unwrap_err();
        assert!(error.contains(expected), "{target}: {error}");
    }
}

#[tokio::test]
async fn configured_constraint_setting_default_validates_without_a_default_dependency_edge() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::create_dir_all(workspace.join("foreign")).unwrap();
    fs::write(
        workspace.join("foreign/BUILD.bazel"),
        "filegroup(name = 'value')\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"constraint_setting(name = "good", default_constraint_value = ":value")
constraint_value(name = "value", constraint_setting = ":good")
constraint_setting(name = "other")
constraint_value(name = "other_value", constraint_setting = ":other")
filegroup(name = "not_constraint_value")
constraint_setting(name = "wrong_owner", default_constraint_value = ":other_value")
constraint_setting(name = "wrong_kind", default_constraint_value = ":not_constraint_value")
constraint_setting(name = "missing", default_constraint_value = ":not_here")
constraint_setting(name = "cross_package", default_constraint_value = "//foreign:value")
constraint_setting(name = "refined", default_constraint_value = ":not_here", refines_constraint_value = ":other_value")
"#,
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    for target in ["good", "wrong_owner", "wrong_kind"] {
        let result = root_target_request(
            &dice,
            &workspace,
            &format!("@@//:{target}"),
            Arc::new(RootActivationTracker::default()),
        )
        .await
        .unwrap_or_else(|error| panic!("{target}: {error}"));
        assert_eq!(result.kind(), &ConfiguredNodeKind::ConstraintSetting);
        assert!(result.edges().is_empty(), "{target} has a NODEP default");
    }
    for (target, expected) in [
        ("missing", "does not exist"),
        ("cross_package", "same package"),
        ("refined", "refines_constraint_value"),
    ] {
        let error = root_target_request(
            &dice,
            &workspace,
            &format!("@@//:{target}"),
            Arc::new(RootActivationTracker::default()),
        )
        .await
        .err()
        .unwrap_or_else(|| panic!("{target} unexpectedly configured"));
        assert!(error.contains(expected), "{target}: {error}");
    }
    assert_eq!(
        std::mem::size_of::<Option<Arc<CanonicalLabel>>>(),
        std::mem::size_of::<usize>(),
        "the optional retained default fact must be pointer-sized"
    );
    eprintln!(
        "ConfiguredNodeResult inline bytes: {}",
        std::mem::size_of::<slug_analysis_v2::ConfiguredNodeResult>()
    );
}

#[tokio::test]
async fn configured_constraint_default_matches_omission_but_explicit_value_overrides_and_restores()
{
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    let build = workspace.join("BUILD.bazel");
    let source = |default| {
        format!(
            r#"constraint_setting(name = "wasi_version", default_constraint_value = ":{default}")
constraint_value(name = "preview_1", constraint_setting = ":wasi_version")
constraint_value(name = "preview_2", constraint_setting = ":wasi_version")
platform(name = "platform_omitted", constraint_values = [])
platform(name = "platform_explicit_2", constraint_values = [":preview_2"])
config_setting(name = "requires_preview_1", constraint_values = [":preview_1"])
config_setting(name = "requires_preview_2", constraint_values = [":preview_2"])
"#
        )
    };
    fs::write(&build, source("preview_1")).unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let matches = |condition: &str, platform: &str| {
        let dice = dice.clone();
        let workspace = workspace.clone();
        let condition = format!("@@//:{condition}");
        let configuration =
            ConfigurationKey::from_slug(default_test_configuration().with_host_platform_label(
                &CanonicalLabel::parse(&format!("@@//:{platform}")).unwrap(),
            ));
        async move { configured_condition_request(&dice, &workspace, &condition, configuration).await }
    };
    assert_eq!(
        matches("requires_preview_1", "platform_omitted")
            .await
            .unwrap(),
        ConfiguredConditionMatch::Match
    );
    assert_eq!(
        matches("requires_preview_1", "platform_explicit_2")
            .await
            .unwrap(),
        ConfiguredConditionMatch::NoMatch
    );
    assert_eq!(
        matches("requires_preview_2", "platform_explicit_2")
            .await
            .unwrap(),
        ConfiguredConditionMatch::Match
    );
    fs::write(&build, source("preview_2")).unwrap();
    assert_eq!(
        matches("requires_preview_1", "platform_omitted")
            .await
            .unwrap(),
        ConfiguredConditionMatch::NoMatch
    );
    fs::write(&build, source("preview_1")).unwrap();
    assert_eq!(
        matches("requires_preview_1", "platform_omitted")
            .await
            .unwrap(),
        ConfiguredConditionMatch::Match
    );
}

#[tokio::test]
async fn starlark_target_platform_constraint_reads_the_typed_value_and_restores_defaults() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"Proof = provider(fields = ['value'])
Constraint = platform_common.ConstraintValueInfo

def _relay(ctx):
    return [ctx.attr.value[Constraint]]
relay = rule(implementation = _relay, attrs = {'value': attr.label(providers = [Constraint])})

def _probe(ctx):
    return [Proof(value = str([ctx.target_platform_has_constraint(dep[Constraint]) for dep in ctx.attr.values]))]
probe = rule(implementation = _probe, attrs = {'values': attr.label_list(providers = [Constraint])})

def _fake(ctx):
    return [Proof(value = str(ctx.target_platform_has_constraint(struct(label = Label(':mint')))))]
fake = rule(implementation = _fake)
"#,
    )
    .unwrap();
    let build = workspace.join("BUILD.bazel");
    let source = |default| {
        format!(
            r#"load(':defs.bzl', 'fake', 'probe', 'relay')
constraint_setting(name = 'flavor', default_constraint_value = ':{default}')
constraint_value(name = 'vanilla', constraint_setting = ':flavor')
constraint_value(name = 'mint', constraint_setting = ':flavor')
constraint_setting(name = 'other')
constraint_value(name = 'unmatched', constraint_setting = ':other')
platform(name = 'missing', constraint_values = [])
platform(name = 'with_mint', constraint_values = [':mint'])
alias(name = 'mint_alias', actual = ':mint')
relay(name = 'mint_relay', value = ':mint_alias')
probe(name = 'probe', values = [':vanilla', ':mint_relay', ':unmatched'])
fake(name = 'fake')
"#
        )
    };
    fs::write(&build, source("vanilla")).unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let provider = ProviderId::new("//:defs.bzl", "Proof").unwrap();
    let key = |target, platform, exec| {
        let label = CanonicalLabel::parse(&format!("@@//:{platform}")).unwrap();
        let target_config = default_test_configuration().with_host_platform_label(&label);
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
            ConfigurationKey::from_slug(if exec {
                target_config.to_exec_for_platform(&label).unwrap()
            } else {
                target_config
            }),
        )
    };
    let missing = key("probe", "missing", false);
    let first = analyze_request(&dice, &workspace, &missing, None, false)
        .await
        .unwrap();
    assert_eq!(provider_value(&first, &provider), "[True, False, False]");
    for exec in [false, true] {
        let explicit = key("probe", "with_mint", exec);
        let result = analyze_request(&dice, &workspace, &explicit, None, false)
            .await
            .unwrap();
        assert_eq!(provider_value(&result, &provider), "[False, True, False]");
    }
    fs::write(&build, source("mint")).unwrap();
    let edited = analyze_request(&dice, &workspace, &missing, None, false)
        .await
        .unwrap();
    assert_eq!(provider_value(&edited, &provider), "[False, True, False]");
    fs::write(&build, source("vanilla")).unwrap();
    let restored = analyze_request(&dice, &workspace, &missing, None, false)
        .await
        .unwrap();
    assert_eq!(restored, first);
    let error = analyze_request(
        &dice,
        &workspace,
        &key("fake", "missing", false),
        None,
        false,
    )
    .await
    .expect_err("only a native constraint provider is accepted");
    assert!(
        error.contains("expects ConstraintValueInfo, got struct"),
        "{error}"
    );
}

#[tokio::test]
async fn configured_constraint_defaults_filter_requested_toolchain_constraints_only() {
    let workspace = scratch();
    fs::write(workspace.join("defs.bzl"), TOOLCHAIN_DEFS).unwrap();
    let module = workspace.join("MODULE.bazel");
    let build = workspace.join("BUILD.bazel");
    let build_source = |toolchain_attrs| {
        format!(
            r#"load(":defs.bzl", "first_impl", "request")
constraint_setting(name = "wasi_version", default_constraint_value = ":preview_1")
constraint_value(name = "preview_1", constraint_setting = ":wasi_version")
constraint_value(name = "preview_2", constraint_setting = ":wasi_version")
constraint_setting(name = "unrelated", default_constraint_value = ":unrelated_1")
constraint_value(name = "unrelated_1", constraint_setting = ":unrelated")
constraint_value(name = "unrelated_2", constraint_setting = ":unrelated")
platform(name = "exec_default", constraint_values = [":unrelated_2"])
platform(name = "exec_second", constraint_values = [":preview_2"])
platform(name = "target_omitted", constraint_values = [])
platform(name = "target_explicit_1", constraint_values = [":preview_1"])
toolchain_type(name = "type")
first_impl(name = "impl", marker = "selected")
toolchain(name = "selected_tc", toolchain_type = ":type", toolchain = ":impl", {toolchain_attrs})
request(name = "request")
"#
        )
    };
    let configuration =
        |platform: &str| {
            ConfigurationKey::from_slug(default_test_configuration().with_host_platform_label(
                &CanonicalLabel::parse(&format!("@@//:{platform}")).unwrap(),
            ))
        };
    let selected_execution_platform = |configuration: ConfigurationKey| {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let workspace = workspace.clone();
        async move {
            let result = root_target_request_with_configuration(
                &dice,
                &workspace,
                "@@//:request",
                configuration,
                Arc::new(RootActivationTracker::default()),
            )
            .await?;
            assert_eq!(
                selected_toolchain(&result).declaration().to_string(),
                "@@//:selected_tc"
            );
            Ok::<_, String>(
                result
                    .toolchain_topology()
                    .unwrap()
                    .toolchain()
                    .unwrap()
                    .execution_platform()
                    .label()
                    .to_string(),
            )
        }
    };

    fs::write(
        &module,
        "module(name = 'root')\nregister_execution_platforms('//:exec_default', '//:exec_second')\nregister_toolchains('//:selected_tc')\n",
    )
    .unwrap();
    fs::write(
        &build,
        build_source(
            "exec_compatible_with = [':preview_1'], target_compatible_with = [':preview_1']",
        ),
    )
    .unwrap();
    assert_eq!(
        selected_execution_platform(configuration("target_omitted"))
            .await
            .unwrap(),
        "@@//:exec_default",
        "an unrelated default and explicit different value cannot constrain this toolchain"
    );

    fs::write(
        &module,
        "module(name = 'root')\nregister_execution_platforms('//:exec_second', '//:exec_default')\nregister_toolchains('//:selected_tc')\n",
    )
    .unwrap();
    fs::write(
        &build,
        build_source("use_target_platform_constraints = True"),
    )
    .unwrap();
    assert_eq!(
        selected_execution_platform(configuration("target_omitted"))
            .await
            .unwrap(),
        "@@//:exec_second",
        "an omitted target setting must not become an implicit request"
    );
    assert_eq!(
        selected_execution_platform(configuration("target_explicit_1"))
            .await
            .unwrap(),
        "@@//:exec_default",
        "an explicit target value must match the execution platform's default"
    );
}

#[tokio::test]
async fn same_dice_constraint_default_edit_reselects_and_restores_toolchain() {
    let workspace = scratch();
    fs::write(workspace.join("defs.bzl"), TOOLCHAIN_DEFS).unwrap();
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = 'root')\nregister_execution_platforms('//:exec_platform')\nregister_toolchains('//:first_tc', '//:second_tc')\n",
    )
    .unwrap();
    let build = workspace.join("BUILD.bazel");
    let source = |default| {
        format!(
            r#"load(":defs.bzl", "first_impl", "request", "second_impl")
constraint_setting(name = "wasi_version", default_constraint_value = ":{default}")
constraint_value(name = "preview_1", constraint_setting = ":wasi_version")
constraint_value(name = "preview_2", constraint_setting = ":wasi_version")
platform(name = "exec_platform", constraint_values = [])
platform(name = "target_platform", constraint_values = [])
toolchain_type(name = "type")
first_impl(name = "first_impl", marker = "first")
second_impl(name = "second_impl", marker = "second")
toolchain(name = "first_tc", toolchain_type = ":type", toolchain = ":first_impl", exec_compatible_with = [":preview_1"])
toolchain(name = "second_tc", toolchain_type = ":type", toolchain = ":second_impl", exec_compatible_with = [":preview_2"])
request(name = "request")
"#
        )
    };
    fs::write(&build, source("preview_1")).unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let configuration = ConfigurationKey::from_slug(
        default_test_configuration()
            .with_host_platform_label(&CanonicalLabel::parse("@@//:target_platform").unwrap()),
    );
    let selected = || {
        let dice = dice.clone();
        let workspace = workspace.clone();
        let configuration = configuration.clone();
        async move {
            let result = root_target_request_with_configuration(
                &dice,
                &workspace,
                "@@//:request",
                configuration,
                Arc::new(RootActivationTracker::default()),
            )
            .await?;
            Ok::<_, String>(selected_toolchain(&result).declaration().to_string())
        }
    };
    assert_eq!(selected().await.unwrap(), "@@//:first_tc");
    fs::write(&build, source("preview_2")).unwrap();
    assert_eq!(selected().await.unwrap(), "@@//:second_tc");
    fs::write(&build, source("preview_1")).unwrap();
    assert_eq!(selected().await.unwrap(), "@@//:first_tc");
}

#[tokio::test]
async fn default_host_platform_reaches_bcr_platform_through_exact_builtin_alias() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    let prepared_repositories = builtin_fixture::prepare(&workspace);
    let repositories = prepared_repositories
        .iter()
        .map(|(name, path)| (name.as_str(), path.as_str()))
        .collect::<Vec<_>>();
    let workspace_key = NormalizedAbsolutePath::new(workspace.clone()).unwrap();
    let configuration = ConfigurationKey::from_slug(default_test_configuration());
    let key = ConfiguredTargetPlatformKey::new(workspace_key, configuration).unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let mut updater = dice.updater_with_data(UserComputationData {
        cycle_detector: Some(analysis_cycle_detector()),
        ..Default::default()
    });
    inject_root_target_inputs_with_policy(
        &mut updater,
        &workspace,
        root_epoch(&workspace),
        &repositories,
        false,
    );
    let platform =
        configured_platform_result(updater.commit().await.compute(&key).await.unwrap()).unwrap();
    assert_eq!(
        platform.requested().label().to_string(),
        "@@bazel_tools//tools:host_platform"
    );
    assert_eq!(
        platform.actual().label().to_string(),
        "@@platforms//host:host"
    );
    assert_eq!(platform.constraints().len(), 1);
    assert_eq!(
        platform.constraints()[0]
            .constraint_value()
            .label()
            .to_string(),
        "@@platforms//cpu:x86_64"
    );
}

#[tokio::test]
async fn canonical_external_condition_and_flag_packages_invalidate_and_restore() {
    let workspace = scratch();
    fs::create_dir_all(workspace.join("dep/flags")).unwrap();
    fs::create_dir_all(workspace.join("dep/conditions")).unwrap();
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = \"root\")\nbazel_dep(name = \"dep\", version = \"1.0.0\")\nlocal_path_override(module_name = \"dep\", path = \"dep\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":root_defs.bzl\", \"root_rule\")\nroot_rule(name = \"root\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("root_defs.bzl"),
        "def _root(ctx): return []\nroot_rule = rule(implementation = _root)\n",
    )
    .unwrap();
    fs::write(
        workspace.join("dep/MODULE.bazel"),
        "module(name = \"dep\", version = \"1.0.0\")\n",
    )
    .unwrap();
    fs::write(workspace.join("dep/REPO.bazel"), "").unwrap();
    fs::write(workspace.join("dep/.bazelignore"), "").unwrap();
    fs::write(
        workspace.join("dep/flags/defs.bzl"),
        "def _empty(ctx): return []\nsetting = rule(implementation = _empty, build_setting = config.string(flag = True))\n",
    )
    .unwrap();
    let flag_source = "load(\":defs.bzl\", \"setting\")\nsetting(name = \"mode\", build_setting_default = \"external-default\")\n";
    fs::write(workspace.join("dep/flags/BUILD.bazel"), flag_source).unwrap();
    let condition_source = "config_setting(name = \"match\", flag_values = {\"//flags:mode\": \"external-default\"})\n";
    fs::write(
        workspace.join("dep/conditions/BUILD.bazel"),
        condition_source,
    )
    .unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let repositories = [("dep+", "dep")];
    let prepared_external = command_configuration_request_result_with_inputs(
        &dice,
        &workspace,
        "@@//:root",
        vec![CommandConfigurationOccurrence::starlark(
            "@dep//flags:mode",
            Some("command"),
            false,
        )]
        .into(),
        Arc::new(RootActivationTracker::default()),
        &repositories,
    )
    .await
    .unwrap();
    assert_eq!(
        prepared_external
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&CanonicalLabel::parse("@@dep+//flags:mode").unwrap())
            .unwrap()
            .value()
            .as_str(),
        Some("command")
    );
    let tracker = Arc::new(RootActivationTracker::with_loading());
    let request = |configuration, tracker| {
        configured_condition_request_with_inputs(
            &dice,
            &workspace,
            "@@dep+//conditions:match",
            configuration,
            root_epoch(&workspace),
            &repositories,
            tracker,
        )
    };
    assert_eq!(
        request(test_configuration(), tracker.clone())
            .await
            .unwrap(),
        ConfiguredConditionMatch::Match
    );
    let flag = CanonicalLabel::parse("@@dep+//flags:mode").unwrap();
    let changed = test_configuration().with_starlark_option(StarlarkOption::string(
        flag,
        "changed",
        StarlarkOptionScope::Default,
    ));
    assert_eq!(
        request(changed, Arc::new(RootActivationTracker::default()))
            .await
            .unwrap(),
        ConfiguredConditionMatch::NoMatch
    );
    assert_eq!(
        request(
            test_configuration(),
            Arc::new(RootActivationTracker::default())
        )
        .await
        .unwrap(),
        ConfiguredConditionMatch::Match
    );

    fs::write(
        workspace.join("dep/conditions/BUILD.bazel"),
        condition_source.replace("external-default", "other"),
    )
    .unwrap();
    assert_eq!(
        request(
            test_configuration(),
            Arc::new(RootActivationTracker::default())
        )
        .await
        .unwrap(),
        ConfiguredConditionMatch::NoMatch
    );
    fs::write(
        workspace.join("dep/conditions/BUILD.bazel"),
        condition_source,
    )
    .unwrap();
    assert_eq!(
        request(
            test_configuration(),
            Arc::new(RootActivationTracker::default())
        )
        .await
        .unwrap(),
        ConfiguredConditionMatch::Match
    );

    fs::write(
        workspace.join("dep/flags/BUILD.bazel"),
        flag_source.replace("external-default", "other"),
    )
    .unwrap();
    assert_eq!(
        request(
            test_configuration(),
            Arc::new(RootActivationTracker::default())
        )
        .await
        .unwrap(),
        ConfiguredConditionMatch::NoMatch
    );
    fs::write(workspace.join("dep/flags/BUILD.bazel"), flag_source).unwrap();
    let restored_tracker = Arc::new(RootActivationTracker::default());
    assert_eq!(
        request(test_configuration(), restored_tracker.clone())
            .await
            .unwrap(),
        ConfiguredConditionMatch::Match
    );

    let (activations, _, nodes) = tracker.take();
    for package in ["@@dep+//conditions", "@@dep+//flags"] {
        assert!(
            activations.iter().any(|(identity, _)| {
                identity.starts_with("package/") && identity.contains(package)
            }),
            "canonical package must be observed: {package}: {activations:#?}"
        );
    }
    assert!(
        activations
            .iter()
            .all(|(identity, _)| !identity.contains("@dep//")),
        "apparent repository identity leaked into activations: {activations:#?}"
    );
    assert_eq!(
        activations
            .iter()
            .filter(|(identity, _)| identity.starts_with("condition/"))
            .count(),
        1
    );
    let condition_nodes = nodes
        .iter()
        .filter(|(identity, _, _)| identity.starts_with("condition/"))
        .collect::<Vec<_>>();
    assert_eq!(condition_nodes.len(), 1);
    assert!(
        !condition_nodes[0].2.is_empty(),
        "configured-condition node must retain its observed package frontier"
    );
    let restored_condition_nodes = restored_tracker
        .take()
        .2
        .into_iter()
        .filter(|(identity, _, _)| identity.starts_with("condition/"))
        .collect::<Vec<_>>();
    assert_eq!(restored_condition_nodes.len(), 1);
    assert_eq!(
        condition_nodes[0].1, restored_condition_nodes[0].1,
        "A/B/A restoration must return to the same configured-condition DICE identity"
    );
}

#[tokio::test]
async fn canonical_external_selector_declaration_and_selected_branch_restore_parent_identity() {
    let workspace = scratch();
    for package in ["dep/flags", "dep/conditions", "dep/leaf"] {
        fs::create_dir_all(workspace.join(package)).unwrap();
    }
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = \"root\")\nbazel_dep(name = \"dep\", version = \"1.0.0\")\nlocal_path_override(module_name = \"dep\", path = \"dep\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"ParentInfo = provider(fields = {"value": ""})
def _local(ctx): return []
def _parent(ctx): return [ParentInfo(value = str(ctx.attr.dep.label))]
local = rule(implementation = _local)
parent = rule(implementation = _parent, attrs = {"dep": attr.label(mandatory = True)})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "local", "parent")
local(name = "local")
parent(name = "parent", dep = select({
    "@@dep+//conditions:match": "@@dep+//leaf:selected",
    "@@dep+//leaf:preload": "@@dep+//leaf:selected",
    "//conditions:default": ":local",
}))
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("dep/MODULE.bazel"),
        "module(name = \"dep\", version = \"1.0.0\")\n",
    )
    .unwrap();
    fs::write(workspace.join("dep/REPO.bazel"), "").unwrap();
    fs::write(workspace.join("dep/.bazelignore"), "").unwrap();
    fs::write(
        workspace.join("dep/marker.bzl"),
        r#"MarkerInfo = provider(fields = {"value": ""})
def _marker(ctx): return [MarkerInfo(value = ctx.attr.marker)]
marker = rule(implementation = _marker, attrs = {"marker": attr.string(mandatory = True)})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("dep/flags/defs.bzl"),
        "def _empty(ctx): return []\nsetting = rule(implementation = _empty, build_setting = config.string(flag = True))\n",
    )
    .unwrap();
    let flag_source = "load(\":defs.bzl\", \"setting\")\nsetting(name = \"mode\", build_setting_default = \"selected\")\n";
    fs::write(workspace.join("dep/flags/BUILD.bazel"), flag_source).unwrap();
    let condition_source =
        "config_setting(name = \"match\", flag_values = {\"//flags:mode\": \"selected\"})\n";
    fs::write(
        workspace.join("dep/conditions/BUILD.bazel"),
        condition_source,
    )
    .unwrap();
    let leaf_source = "load(\"//:marker.bzl\", \"marker\")\nconfig_setting(name = \"preload\", values = {\"compilation_mode\": \"opt\"})\nmarker(name = \"selected\", marker = \"branch-a\")\n";
    fs::write(workspace.join("dep/leaf/BUILD.bazel"), leaf_source).unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let repositories = [("dep+", "dep")];
    let parent = ProviderId::new("//:defs.bzl", "ParentInfo").unwrap();
    let request = |tracker| {
        root_target_request_with_inputs(
            &dice,
            &workspace,
            "@@//:parent",
            test_configuration(),
            tracker,
            root_epoch(&workspace),
            &repositories,
        )
    };

    let initial_tracker = Arc::new(RootActivationTracker::with_loading());
    let initial = request(initial_tracker.clone()).await.unwrap();
    assert_eq!(provider_value(&initial, &parent), "@@dep+//leaf:selected");
    assert_eq!(
        initial
            .configured_dependencies()
            .map(|key| key.label().to_string())
            .collect::<Vec<_>>(),
        ["@@dep+//leaf:selected", "@@//.slug_test_host:host"]
    );

    fs::write(
        workspace.join("dep/leaf/BUILD.bazel"),
        leaf_source.replace("branch-a", "branch-b"),
    )
    .unwrap();
    let changed_leaf_tracker = Arc::new(RootActivationTracker::with_loading());
    let changed_leaf = request(changed_leaf_tracker.clone()).await.unwrap();
    assert_eq!(
        provider_value(&changed_leaf, &parent),
        "@@dep+//leaf:selected"
    );
    let changed_leaf_activations = changed_leaf_tracker.take().0;
    assert!(changed_leaf_activations.iter().any(|(identity, kind)| {
        identity == "resolved/@@dep+//leaf:selected=<default>" && *kind == ActivationKind::Evaluated
    }));
    assert!(changed_leaf_activations.iter().any(|(identity, kind)| {
        identity == "resolved/@@//:parent=<default>" && *kind == ActivationKind::Evaluated
    }));
    fs::write(workspace.join("dep/leaf/BUILD.bazel"), leaf_source).unwrap();
    assert_eq!(
        provider_value(
            &request(Arc::new(RootActivationTracker::default()))
                .await
                .unwrap(),
            &parent,
        ),
        "@@dep+//leaf:selected"
    );

    fs::write(
        workspace.join("dep/conditions/BUILD.bazel"),
        condition_source.replace("selected", "other"),
    )
    .unwrap();
    assert_eq!(
        provider_value(
            &request(Arc::new(RootActivationTracker::default()))
                .await
                .unwrap(),
            &parent,
        ),
        "@@//:local"
    );
    fs::write(
        workspace.join("dep/conditions/BUILD.bazel"),
        condition_source,
    )
    .unwrap();

    fs::write(
        workspace.join("dep/flags/BUILD.bazel"),
        flag_source.replace("selected", "other"),
    )
    .unwrap();
    assert_eq!(
        provider_value(
            &request(Arc::new(RootActivationTracker::default()))
                .await
                .unwrap(),
            &parent,
        ),
        "@@//:local"
    );
    fs::write(workspace.join("dep/flags/BUILD.bazel"), flag_source).unwrap();
    let restored_tracker = Arc::new(RootActivationTracker::with_loading());
    let restored = request(restored_tracker.clone()).await.unwrap();
    assert_eq!(provider_value(&restored, &parent), "@@dep+//leaf:selected");

    let parent_identity = "resolved/@@//:parent=<default>";
    let node = |tracker: &Arc<RootActivationTracker>| {
        tracker
            .nodes
            .lock()
            .unwrap()
            .iter()
            .find(|(identity, _, _)| identity == parent_identity)
            .map(|(_, node, _)| *node)
            .unwrap()
    };
    assert_eq!(node(&initial_tracker), node(&restored_tracker));
    for package in ["@@dep+//conditions", "@@dep+//flags", "@@dep+//leaf"] {
        assert!(
            initial_tracker
                .activations
                .lock()
                .unwrap()
                .iter()
                .any(|(identity, _)| identity.starts_with("package/") && identity.contains(package)),
            "missing canonical package activation for {package}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configured_condition_need_error_and_cancellation_recover_without_partial_result() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _empty(ctx): return []\nsetting = rule(implementation = _empty, build_setting = config.string(flag = True))\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"config_setting(name = "match", flag_values = {"//settings:mode": "ready"})
config_setting(name = "precedence", values = {"not_a_native_option": "x"}, flag_values = {"//settings:mode": "ready"})
"#,
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let missing =
        configured_condition_request(&dice, &workspace, "@@//:precedence", test_configuration())
            .await
            .unwrap_err();
    assert!(missing.contains("Needs"), "{missing}");

    fs::create_dir(workspace.join("settings")).unwrap();
    fs::write(
        workspace.join("settings/BUILD.bazel"),
        "load(\"//:defs.bzl\", \"setting\")\nsetting(name = \"mode\", build_setting_default = \"ready\")\n",
    )
    .unwrap();
    let semantic =
        configured_condition_request(&dice, &workspace, "@@//:precedence", test_configuration())
            .await
            .unwrap_err();
    assert!(semantic.contains("not_a_native_option"), "{semantic}");
    assert_eq!(
        configured_condition_request(&dice, &workspace, "@@//:match", test_configuration())
            .await
            .unwrap(),
        ConfiguredConditionMatch::Match
    );

    let cancel_dice = Dice::builder().build(DetectCycles::Enabled);
    let (reached_sender, reached_receiver) = std::sync::mpsc::sync_channel(0);
    let (release_sender, release_receiver) = std::sync::mpsc::sync_channel(0);
    let cancel_tracker = Arc::new(RootActivationTracker::with_loading_gate(
        "settings",
        reached_sender,
        release_receiver,
    ));
    let mut updater = cancel_dice.updater_with_data(UserComputationData {
        activation_tracker: Some(cancel_tracker.clone()),
        ..Default::default()
    });
    inject_root_target_inputs(&mut updater, &workspace, root_epoch(&workspace), &[]);
    let key = ConfiguredConditionKey::new(
        NormalizedAbsolutePath::new(workspace.clone()).unwrap(),
        ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:match").unwrap(),
            test_configuration(),
        ),
    )
    .unwrap();
    let mut cancelled = updater.commit().await;
    cancel_tracker.take();
    let computation = tokio::spawn(async move { cancelled.compute(&key).await });
    tokio::task::spawn_blocking(move || reached_receiver.recv().unwrap())
        .await
        .unwrap();
    let (cancelled_activations, _, _) = cancel_tracker.take();
    assert!(
        cancelled_activations.iter().any(|(identity, _)| {
            identity.starts_with("package/") && identity.contains("//settings")
        }),
        "build-setting package dependency was not reached: {cancelled_activations:#?}"
    );
    assert!(
        cancelled_activations
            .iter()
            .all(|(identity, _)| !identity.starts_with("condition/")),
        "configured-condition result published before cancellation: {cancelled_activations:#?}"
    );
    computation.abort();
    release_sender.send(()).unwrap();
    assert!(computation.await.unwrap_err().is_cancelled());

    let recovery_tracker = Arc::new(RootActivationTracker::default());
    assert_eq!(
        configured_condition_request_with_inputs(
            &cancel_dice,
            &workspace,
            "@@//:match",
            test_configuration(),
            root_epoch(&workspace),
            &[],
            recovery_tracker.clone(),
        )
        .await
        .unwrap(),
        ConfiguredConditionMatch::Match
    );
    assert_eq!(
        recovery_tracker
            .take()
            .0
            .iter()
            .filter(|(identity, _)| identity.starts_with("condition/"))
            .count(),
        1,
        "recovery must publish exactly one configured-condition result"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn selector_batch_terminal_precedence_and_parent_cancellation_recover_selected_closure() {
    let workspace = scratch();
    for package in ["outer", "semantic_a", "semantic_b", "leaf"] {
        fs::create_dir_all(workspace.join(package)).unwrap();
    }
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"LeafInfo = provider(fields = {"value": ""})
ParentInfo = provider(fields = {"value": ""})
def _leaf(ctx): return [LeafInfo(value = ctx.label.name)]
def _parent(ctx):
    ctx.actions.write(ctx.outputs.out, ctx.attr.dep[LeafInfo].value)
    return [ParentInfo(value = ctx.attr.dep[LeafInfo].value)]
leaf = rule(implementation = _leaf)
parent = rule(implementation = _parent, attrs = {"dep": attr.label(), "out": attr.output()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("outer/BUILD.bazel"),
        "config_setting(name = \"match\", values = {\"compilation_mode\": \"fastbuild\"})\n",
    )
    .unwrap();
    for package in ["semantic_a", "semantic_b"] {
        fs::write(
            workspace.join(package).join("BUILD.bazel"),
            format!(
                "config_setting(name = \"match\", values = {{\"not_a_native_option_{package}\": \"x\"}})\n"
            ),
        )
        .unwrap();
    }
    fs::write(
        workspace.join("leaf/BUILD.bazel"),
        "load(\"//:defs.bzl\", \"leaf\")\nleaf(name = \"selected\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "parent")
parent(
    name = "parent",
    dep = select({
        "//outer:match": "//leaf:selected",
        "//need:match": "//leaf:selected",
        "//semantic_a:match": "//leaf:selected",
        "//semantic_b:match": "//leaf:selected",
    }),
    out = "parent.txt",
)
"#,
    )
    .unwrap();

    let root = NormalizedAbsolutePath::new(workspace.clone()).unwrap();
    let demand = PathObservationDemand::new(
        PathObservationNamespace::Host,
        NormalizedAbsolutePath::new(workspace.join("selector-terminal")).unwrap(),
        PathObservationOperation::Lstat,
    );
    let outer =
        ObservedPathFrontierError::from(PathObservationEpochError::DuplicateDemand(demand.dupe()));
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let first_tracker = Arc::new(RootActivationTracker::with_loading());
    let mut data = UserComputationData {
        activation_tracker: Some(first_tracker.clone()),
        ..Default::default()
    };
    data.data.set(CaptureEvaluationEvents);
    let mut updater = dice.updater_with_data(data);
    inject_root_target_inputs(&mut updater, &workspace, root_epoch(&workspace), &[]);
    let outer_value: <HostPackageInventoryObservationKey as Key>::Value =
        AnalysisPreparationOutcome::Complete(Err(HostPackageInventoryObservationError::Frontier(
            outer.clone(),
        )));
    updater
        .changed_to(vec![(
            HostPackageInventoryObservationKey::new(
                root.clone(),
                PackageIdentifier::new(
                    CanonicalRepoName::root(),
                    PackagePath::parse("outer").unwrap(),
                ),
            ),
            outer_value,
        )])
        .unwrap();
    let key = ConfiguredNodeAnalysisObservationKey::new(
        root.clone(),
        ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:parent").unwrap(),
            test_configuration(),
        ),
    )
    .unwrap();
    let outcome = updater.commit().await.compute(&key).await.unwrap();
    assert!(
        matches!(&outcome, AnalysisPreparationOutcome::Complete(Err(error)) if error == &outer),
        "{outcome:#?}"
    );
    assert!(first_tracker.take().1.is_empty());

    let need = observed_root_target_request_with_inputs(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        "@@//:parent",
        test_configuration(),
        Arc::new(RootActivationTracker::with_loading()),
        root_epoch(&workspace),
        &[],
    )
    .await
    .unwrap_err();
    assert!(need.contains("Needs"), "{need}");

    fs::create_dir(workspace.join("need")).unwrap();
    fs::write(
        workspace.join("need/BUILD.bazel"),
        "config_setting(name = \"match\", values = {\"compilation_mode\": \"fastbuild\"})\n",
    )
    .unwrap();
    let semantic_dice = Dice::builder().build(DetectCycles::Enabled);
    let semantic_tracker = Arc::new(RootActivationTracker::with_loading());
    let semantic = observed_root_target_request_with_inputs(
        &semantic_dice,
        &workspace,
        "@@//:parent",
        test_configuration(),
        semantic_tracker.clone(),
        root_epoch(&workspace),
        &[],
    )
    .await
    .unwrap_err();
    assert!(
        semantic.contains("not_a_native_option_semantic_a"),
        "{semantic}"
    );
    let (activations, batches, _) = semantic_tracker.take();
    assert!(batches.iter().all(|(_, batch)| batch.events().is_empty()));
    for package in ["//semantic_a", "//semantic_b"] {
        assert!(activations.iter().any(|(identity, _)| {
            identity.starts_with("package/") && identity.contains(package)
        }));
    }
    assert!(
        activations
            .iter()
            .all(|(identity, _)| !identity.contains("//leaf:selected")),
        "unresolved selector published its branch child: {activations:#?}"
    );

    for package in ["semantic_a", "semantic_b"] {
        fs::write(
            workspace.join(package).join("BUILD.bazel"),
            "config_setting(name = \"match\", values = {\"compilation_mode\": \"fastbuild\"})\n",
        )
        .unwrap();
    }
    let recovery_tracker = Arc::new(RootActivationTracker::with_loading());
    let result = observed_root_target_request_with_inputs(
        &semantic_dice,
        &workspace,
        "@@//:parent",
        test_configuration(),
        recovery_tracker.clone(),
        root_epoch(&workspace),
        &[],
    )
    .await
    .unwrap();
    assert_eq!(
        result
            .configured_dependencies()
            .map(|key| key.label().to_string())
            .collect::<Vec<_>>(),
        ["@@//leaf:selected", "@@//.slug_test_host:host"]
    );
    assert_eq!(result.actions().len(), 1);
    assert_eq!(
        provider_value(
            &result,
            &ProviderId::new("//:defs.bzl", "ParentInfo").unwrap()
        ),
        "selected"
    );
    assert_eq!(
        recovery_tracker
            .take()
            .0
            .iter()
            .filter(|(identity, kind)| {
                identity == "observed/resolved/@@//:parent=<default>"
                    && *kind == ActivationKind::Evaluated
            })
            .count(),
        1
    );

    let cancel_dice = Dice::builder().build(DetectCycles::Enabled);
    let (reached_sender, reached_receiver) = std::sync::mpsc::sync_channel(0);
    let (release_sender, release_receiver) = std::sync::mpsc::sync_channel(0);
    let cancel_tracker = Arc::new(RootActivationTracker::with_loading_gate(
        "semantic_a",
        reached_sender,
        release_receiver,
    ));
    let mut data = UserComputationData {
        activation_tracker: Some(cancel_tracker.clone()),
        ..Default::default()
    };
    data.data.set(CaptureEvaluationEvents);
    let mut updater = cancel_dice.updater_with_data(data);
    inject_root_target_inputs(&mut updater, &workspace, root_epoch(&workspace), &[]);
    let key = ConfiguredNodeAnalysisObservationKey::new(
        root,
        ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:parent").unwrap(),
            test_configuration(),
        ),
    )
    .unwrap();
    let mut cancelled = updater.commit().await;
    cancel_tracker.take();
    let computation = tokio::spawn(async move { cancelled.compute(&key).await });
    tokio::task::spawn_blocking(move || reached_receiver.recv().unwrap())
        .await
        .unwrap();
    let (activations, batches, _) = cancel_tracker.take();
    assert!(batches.is_empty());
    assert!(
        activations.iter().all(|(identity, _)| {
            !identity.starts_with("resolved/") && !identity.starts_with("observed/resolved/")
        }),
        "cancelled selector batch published analysis: {activations:#?}"
    );
    computation.abort();
    release_sender.send(()).unwrap();
    assert!(computation.await.unwrap_err().is_cancelled());

    let recovered_tracker = Arc::new(RootActivationTracker::with_loading());
    let recovered = observed_root_target_request_with_inputs(
        &cancel_dice,
        &workspace,
        "@@//:parent",
        test_configuration(),
        recovered_tracker.clone(),
        root_epoch(&workspace),
        &[],
    )
    .await
    .unwrap();
    assert_eq!(recovered.actions().len(), 1);
    assert_eq!(recovered.configured_dependencies().count(), 2);
    let activations = recovered_tracker.take().0;
    assert_eq!(
        activations
            .iter()
            .filter(|(identity, kind)| {
                identity == "observed/resolved/@@//:parent=<default>"
                    && *kind == ActivationKind::Evaluated
            })
            .count(),
        1
    );
    assert_eq!(
        activations
            .iter()
            .filter(|(identity, kind)| {
                identity == "observed/resolved/@@//leaf:selected=<default>"
                    && *kind == ActivationKind::Evaluated
            })
            .count(),
        1
    );
}

#[tokio::test]
async fn typed_transitions_replace_one_row_elide_defaults_and_normalize_sets() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _empty(ctx): return []
empty = rule(implementation = _empty)
integer = rule(implementation = _empty, attrs = {"scope": attr.string()}, build_setting = config.int(flag = True))
boolean = rule(implementation = _empty, attrs = {"scope": attr.string()}, build_setting = config.bool(flag = True))
string = rule(implementation = _empty, build_setting = config.string(flag = True))
multi = rule(implementation = _empty, build_setting = config.string(flag = True, allow_multiple = True))
string_list = rule(implementation = _empty, build_setting = config.string_list(flag = True))
string_set = rule(implementation = _empty, build_setting = config.string_set(flag = True))
def _int(settings, attr): return {"//:integer": 7}
def _bool(settings, attr): return {"//:boolean": True}
def _string(settings, attr): return {"//:string": "changed"}
def _multi(settings, attr): return {"//:multi": ["x", "x"]}
def _list_a(settings, attr): return {"//:list": ["a", "b", "a"]}
def _list_b(settings, attr): return {"//:list": ["b", "a", "a"]}
def _set_list(settings, attr): return {"//:set": ["b", "a", "b"]}
def _set_set(settings, attr): return {"//:set": set(["a", "b"])}
t_int = transition(implementation = _int, inputs = [], outputs = ["//:integer"])
t_bool = transition(implementation = _bool, inputs = [], outputs = ["//:boolean"])
t_string = transition(implementation = _string, inputs = [], outputs = ["//:string"])
t_multi = transition(implementation = _multi, inputs = [], outputs = ["//:multi"])
t_list_a = transition(implementation = _list_a, inputs = [], outputs = ["//:list"])
t_list_b = transition(implementation = _list_b, inputs = [], outputs = ["//:list"])
t_set_list = transition(implementation = _set_list, inputs = [], outputs = ["//:set"])
t_set_set = transition(implementation = _set_set, inputs = [], outputs = ["//:set"])
parent = rule(implementation = _empty, attrs = {
    "int_dep": attr.label(cfg = t_int),
    "bool_dep": attr.label(cfg = t_bool),
    "string_dep": attr.label(cfg = t_string),
    "multi_dep": attr.label(cfg = t_multi),
    "list_a_dep": attr.label(cfg = t_list_a),
    "list_b_dep": attr.label(cfg = t_list_b),
    "set_list_dep": attr.label(cfg = t_set_list),
    "set_set_dep": attr.label(cfg = t_set_set),
})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "boolean", "empty", "integer", "multi", "parent", "string", "string_list", "string_set")
integer(name = "integer", build_setting_default = 7, scope = "target")
boolean(name = "boolean", build_setting_default = False, scope = "universal")
string(name = "string", build_setting_default = "default")
multi(name = "multi", build_setting_default = "one")
string_list(name = "list", build_setting_default = ["default"])
string_set(name = "set", build_setting_default = set(["default"]))
empty(name = "c_int")
empty(name = "c_bool")
empty(name = "c_string")
empty(name = "c_multi")
empty(name = "c_list_a")
empty(name = "c_list_b")
empty(name = "c_set_list")
empty(name = "c_set_set")
parent(
    name = "parent",
    int_dep = ":c_int",
    bool_dep = ":c_bool",
    string_dep = ":c_string",
    multi_dep = ":c_multi",
    list_a_dep = ":c_list_a",
    list_b_dep = ":c_list_b",
    set_list_dep = ":c_set_list",
    set_set_dep = ":c_set_set",
)
"#,
    )
    .unwrap();

    let integer = CanonicalLabel::parse("@@//:integer").unwrap();
    let unrelated = CanonicalLabel::parse("@@//:unrelated").unwrap();
    let base = test_configuration()
        .with_starlark_option(StarlarkOption::new(
            integer.clone(),
            StarlarkOptionValue::Integer(BigInt::from(8)),
            StarlarkOptionScope::Target,
        ))
        .with_starlark_option(StarlarkOption::string(
            unrelated.clone(),
            "kept",
            StarlarkOptionScope::Universal,
        ));
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let result = analyze_request(
        &dice,
        &workspace,
        &ConfiguredTargetKey::new(CanonicalLabel::parse("@@//:parent").unwrap(), base),
        None,
        false,
    )
    .await
    .unwrap();
    let child = |name: &str| {
        result
            .configured_dependencies()
            .find(|key| key.label().target().as_str() == name)
            .unwrap()
            .configuration()
    };
    assert!(child("c_int").starlark_option(&integer).is_none());
    for name in [
        "c_int",
        "c_bool",
        "c_string",
        "c_multi",
        "c_list_a",
        "c_list_b",
        "c_set_list",
        "c_set_set",
    ] {
        assert_eq!(
            child(name)
                .starlark_option(&unrelated)
                .unwrap()
                .value()
                .as_str(),
            Some("kept")
        );
    }
    let value = |child_name: &str, setting: &str| {
        child(child_name)
            .starlark_option(&CanonicalLabel::parse(setting).unwrap())
            .unwrap()
            .value()
            .clone()
    };
    assert_eq!(
        value("c_bool", "@@//:boolean"),
        StarlarkOptionValue::Boolean(true)
    );
    assert_eq!(
        child("c_bool")
            .starlark_option(&CanonicalLabel::parse("@@//:boolean").unwrap())
            .unwrap()
            .scope(),
        StarlarkOptionScope::Universal
    );
    assert_eq!(
        value("c_string", "@@//:string"),
        StarlarkOptionValue::string("changed")
    );
    assert_eq!(
        value("c_multi", "@@//:multi"),
        StarlarkOptionValue::string_list(["x", "x"])
    );
    assert_eq!(
        value("c_list_a", "@@//:list"),
        StarlarkOptionValue::string_list(["a", "b", "a"])
    );
    assert_ne!(child("c_list_a"), child("c_list_b"));
    assert_eq!(child("c_set_list"), child("c_set_set"));
    assert_eq!(
        value("c_set_list", "@@//:set"),
        StarlarkOptionValue::string_set(["a", "b"])
    );
}

#[tokio::test]
async fn compilation_mode_transition_keeps_configured_file_and_flag_identity() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _empty(ctx): return []
flags = rule(implementation = _empty, build_setting = config.string_list(flag = True))
def _image(ctx):
    output = ctx.actions.declare_file("image.bin")
    ctx.actions.write(output, "image")
    return [DefaultInfo(files = depset([output]))]
image = rule(implementation = _image)
MODE = "//command_line_option:compilation_mode"
FLAGS = "//:flags"
def _transition(settings, attr):
    if settings[MODE] != attr.expected_mode:
        fail("unexpected input compilation mode")
    return {FLAGS: settings[FLAGS] + ["-Cpanic=abort"], MODE: attr.mode}
_release = transition(implementation = _transition, inputs = [MODE, FLAGS], outputs = [FLAGS, MODE])
def _forward(ctx):
    return [DefaultInfo(files = depset([ctx.file.image]))]
release = rule(implementation = _forward, attrs = {
    "image": attr.label(cfg = _release, allow_single_file = True),
    "expected_mode": attr.string(default = "fastbuild"),
    "mode": attr.string(default = "opt"),
})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "flags", "image", "release")
flags(name = "flags", build_setting_default = ["-Cbase"])
image(name = "image")
release(name = "target", image = ":image")
release(name = "exec", image = ":image", expected_mode = "opt", mode = "dbg")
release(name = "bad", image = ":image", mode = "invalid")
"#,
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let base = test_configuration();
    let target = base.slug_configuration().unwrap();
    let exec = ConfigurationKey::from_slug(
        target
            .to_exec_for_platform(&target.host_platform_label().unwrap())
            .unwrap(),
    );
    for (name, input, before, after) in [
        ("target", &base, "fastbuild", "opt"),
        ("exec", &exec, "opt", "dbg"),
    ] {
        let result = analyze_request(
            &dice,
            &workspace,
            &ConfiguredTargetKey::new(
                CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
                input.clone(),
            ),
            None,
            false,
        )
        .await
        .unwrap();
        let child = result
            .configured_dependencies()
            .find(|child| child.label().target().as_str() == "image")
            .unwrap();
        let child_config = child.configuration().slug_configuration().unwrap();
        assert_eq!(
            input
                .slug_configuration()
                .unwrap()
                .compilation_mode()
                .unwrap(),
            before
        );
        assert_eq!(child_config.compilation_mode().unwrap(), after);
        assert_eq!(
            child_config.kind(),
            input.slug_configuration().unwrap().kind()
        );
        let flags = CanonicalLabel::parse("@@//:flags").unwrap();
        assert_eq!(
            child
                .configuration()
                .starlark_option(&flags)
                .unwrap()
                .value(),
            &StarlarkOptionValue::string_list(["-Cbase", "-Cpanic=abort"]),
        );
        let files = result.providers().default_info().unwrap().file_artifacts();
        let [slug_build_api_v2::AnalysisArtifact::Derived { owner, output }] = files.as_slice()
        else {
            panic!("expected the forwarded transitioned File");
        };
        assert_eq!(owner, &child.artifact_owner());
        assert_eq!(output.root().configuration(), child_config);
        assert_eq!(
            output.path(),
            expected_output_path(child.configuration(), "image.bin")
        );
        assert_ne!(output.path(), expected_output_path(input, "image.bin"));
    }
    let refused = analyze_request(
        &dice,
        &workspace,
        &ConfiguredTargetKey::new(CanonicalLabel::parse("@@//:bad").unwrap(), base),
        None,
        false,
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("invalid command value for native option compilation_mode"),
        "{refused}"
    );
}

#[tokio::test]
async fn transition_declarations_fail_before_invocation_when_unpreparable() {
    let cases = [
        (
            "missing-input",
            "[\"//:missing_input\"]",
            "[]",
            "build setting @@//:missing_input is missing",
        ),
        (
            "missing-output",
            "[]",
            "[\"//:missing_output\"]",
            "build setting @@//:missing_output is missing",
        ),
        (
            "unsupported-native-output",
            "[]",
            "[\"//command_line_option:cpu\"]",
            "unsupported native transition setting //command_line_option:cpu",
        ),
    ];
    for (name, inputs, outputs, expected) in cases {
        let workspace = scratch();
        fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
        fs::write(
            workspace.join("defs.bzl"),
            format!(
                r#"def _empty(ctx): return []
empty = rule(implementation = _empty)
def _transition(settings, attr): fail("TRANSITION_IMPLEMENTATION_WAS_INVOKED")
t = transition(implementation = _transition, inputs = {inputs}, outputs = {outputs})
parent = rule(implementation = _empty, attrs = {{"dep": attr.label(cfg = t)}})
"#
            ),
        )
        .unwrap();
        fs::write(
            workspace.join("BUILD.bazel"),
            "load(':defs.bzl', 'empty', 'parent')\nempty(name = 'child')\nparent(name = 'parent', dep = ':child')\n",
        )
        .unwrap();
        let key = ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:parent").unwrap(),
            test_configuration(),
        );
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let error = analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{name}: {error}");
        assert!(!error.contains("TRANSITION_IMPLEMENTATION_WAS_INVOKED"));
    }
}

#[tokio::test]
async fn rule_level_transition_runs_before_final_selector_and_is_idempotent() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"TransitionInfo = provider(fields = {"value": "value"})
def _setting(ctx): return []
setting = rule(implementation = _setting, build_setting = config.string(flag = True))
def _transition(settings, attr):
    if hasattr(attr, "selected"):
        fail("output-reading selector leaked into transition attr")
    if type(attr.dep) != "Label":
        fail("transition label attr was not a Label")
    return {"//:mode": attr.desired}
T = transition(implementation = _transition, inputs = ["//:mode"], outputs = ["//:mode"])
def _incoming(ctx): return [TransitionInfo(value = ctx.attr.selected)]
incoming = rule(
    implementation = _incoming,
    cfg = T,
    attrs = {"desired": attr.string(), "selected": attr.string(), "dep": attr.label()},
)
def _plain(ctx): return []
plain = rule(implementation = _plain, cfg = None)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "incoming", "plain", "setting")
setting(name = "mode", build_setting_default = "default")
config_setting(name = "changed", flag_values = {":mode": "changed"})
incoming(
    name = "incoming",
    desired = "changed",
    dep = ":plain",
    selected = select({
        ":changed": "after",
        "//conditions:default": "before",
    }),
)
plain(name = "plain")
"#,
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let incoming = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:incoming").unwrap(),
        test_configuration(),
    );
    let result = analyze_request(&dice, &workspace, &incoming, None, false)
        .await
        .unwrap();
    assert_eq!(
        provider_value(
            &result,
            &ProviderId::new("//:defs.bzl", "TransitionInfo").unwrap()
        ),
        "after"
    );
    assert_eq!(
        result
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&CanonicalLabel::parse("@@//:mode").unwrap())
            .unwrap()
            .value()
            .as_str(),
        Some("changed")
    );

    let plain = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:plain").unwrap(),
        test_configuration(),
    );
    analyze_request(&dice, &workspace, &plain, None, false)
        .await
        .unwrap();
}

#[tokio::test]
async fn rule_transition_omits_ambiguous_attr_before_final_analysis_error() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _empty(ctx): return []
setting = rule(implementation = _empty, build_setting = config.string(flag = True))
def _transition(settings, attr):
    if hasattr(attr, "selected"):
        fail("AMBIGUOUS_ATTR_LEAKED_TO_TRANSITION")
    return {"//:setting": "changed"}
t = transition(implementation = _transition, inputs = [], outputs = ["//:setting"])
probe = rule(implementation = _empty, cfg = t, attrs = {"selected": attr.string()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "probe", "setting")
setting(name = "setting", build_setting_default = "default")
config_setting(name = "mode", values = {"compilation_mode": "fastbuild"})
config_setting(name = "stamp", values = {"stamp": "false"})
probe(name = "probe", selected = select({":mode": "one", ":stamp": "two"}))
"#,
    )
    .unwrap();
    let error = analyze_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:probe").unwrap(),
            test_configuration(),
        ),
        None,
        false,
    )
    .await
    .unwrap_err();
    assert!(error.contains("ambiguous matching conditions"), "{error}");
    assert!(!error.contains("AMBIGUOUS_ATTR_LEAKED_TO_TRANSITION"));
}

#[tokio::test]
async fn non_idempotent_rule_transition_applies_once_and_terminates() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"TransitionInfo = provider(fields = {"value": "value"})
def _setting(ctx): return []
setting = rule(implementation = _setting, build_setting = config.string(flag = True))
def _toggle(settings, attr):
    return {"//:mode": "changed" if settings["//:mode"] == "default" else "default"}
toggle = transition(implementation = _toggle, inputs = ["//:mode"], outputs = ["//:mode"])
def _impl(ctx): return [TransitionInfo(value = ctx.attr.selected)]
transitioned = rule(implementation = _impl, cfg = toggle, attrs = {"selected": attr.string()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "setting", "transitioned")
setting(name = "mode", build_setting_default = "default")
config_setting(name = "changed", flag_values = {":mode": "changed"})
transitioned(name = "probe", selected = select({":changed": "once", "//conditions:default": "wrong"}))
"#,
    )
    .unwrap();
    let result = analyze_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:probe").unwrap(),
            test_configuration(),
        ),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        provider_value(
            &result,
            &ProviderId::new("//:defs.bzl", "TransitionInfo").unwrap()
        ),
        "once"
    );
    assert_eq!(
        result
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&CanonicalLabel::parse("@@//:mode").unwrap())
            .unwrap()
            .value()
            .as_str(),
        Some("changed")
    );
}

#[tokio::test]
async fn rule_transition_return_shapes_validate_complete_typed_outputs() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _empty(ctx): return []
string_setting = rule(implementation = _empty, build_setting = config.string(flag = True))
int_setting = rule(implementation = _empty, build_setting = config.int(flag = True))
def _patch(settings, attr): return {"//:text": "patch", "//:count": 2}
def _dict(settings, attr): return {"only": {"//:text": "dict", "//:count": 3}}
def _sequence(settings, attr): return [{"//:text": "sequence", "//:count": 4}]
def _none(settings, attr): return None
def _empty_dict(settings, attr): return {}
def _empty_sequence(settings, attr): return []
def _missing(settings, attr): return {"//:text": "missing"}
def _extra(settings, attr): return {"//:text": "extra", "//:count": 5, "//:other": "bad"}
def _wrong(settings, attr): return {"//:text": 7, "//:count": 6}
def _split(settings, attr): return [{"//:text": "a", "//:count": 1}, {"//:text": "b", "//:count": 2}]
OUT = ["//:text", "//:count"]
patch_t = transition(implementation = _patch, inputs = [], outputs = OUT)
dict_t = transition(implementation = _dict, inputs = [], outputs = OUT)
sequence_t = transition(implementation = _sequence, inputs = [], outputs = OUT)
none_t = transition(implementation = _none, inputs = [], outputs = OUT)
empty_dict_t = transition(implementation = _empty_dict, inputs = [], outputs = [])
empty_sequence_t = transition(implementation = _empty_sequence, inputs = [], outputs = [])
missing_t = transition(implementation = _missing, inputs = [], outputs = OUT)
extra_t = transition(implementation = _extra, inputs = [], outputs = OUT)
wrong_t = transition(implementation = _wrong, inputs = [], outputs = OUT)
split_t = transition(implementation = _split, inputs = [], outputs = OUT)
patch_rule = rule(implementation = _empty, cfg = patch_t)
dict_rule = rule(implementation = _empty, cfg = dict_t)
sequence_rule = rule(implementation = _empty, cfg = sequence_t)
none_rule = rule(implementation = _empty, cfg = none_t)
empty_dict_rule = rule(implementation = _empty, cfg = empty_dict_t)
empty_sequence_rule = rule(implementation = _empty, cfg = empty_sequence_t)
missing_rule = rule(implementation = _empty, cfg = missing_t)
extra_rule = rule(implementation = _empty, cfg = extra_t)
wrong_rule = rule(implementation = _empty, cfg = wrong_t)
split_rule = rule(implementation = _empty, cfg = split_t)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "string_setting", "int_setting", "patch_rule", "dict_rule", "sequence_rule", "none_rule", "empty_dict_rule", "empty_sequence_rule", "missing_rule", "extra_rule", "wrong_rule", "split_rule")
string_setting(name = "text", build_setting_default = "default")
int_setting(name = "count", build_setting_default = 0)
[r(name = n) for n, r in [("patch", patch_rule), ("dict", dict_rule), ("sequence", sequence_rule), ("none", none_rule), ("empty_dict", empty_dict_rule), ("empty_sequence", empty_sequence_rule), ("missing", missing_rule), ("extra", extra_rule), ("wrong", wrong_rule), ("split", split_rule)]]
"#,
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let text = CanonicalLabel::parse("@@//:text").unwrap();
    let count = CanonicalLabel::parse("@@//:count").unwrap();
    for (target, expected_text, expected_count) in [
        ("patch", "patch", 2),
        ("dict", "dict", 3),
        ("sequence", "sequence", 4),
    ] {
        let result = analyze_request(
            &dice,
            &workspace,
            &ConfiguredTargetKey::new(
                CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
                test_configuration(),
            ),
            None,
            false,
        )
        .await
        .unwrap();
        let configuration = result.configured_target_key().unwrap().configuration();
        assert_eq!(
            configuration
                .starlark_option(&text)
                .unwrap()
                .value()
                .as_str(),
            Some(expected_text)
        );
        assert_eq!(
            configuration.starlark_option(&count).unwrap().value(),
            &StarlarkOptionValue::Integer(BigInt::from(expected_count))
        );
    }
    for target in ["none", "empty_dict", "empty_sequence"] {
        let result = analyze_request(
            &dice,
            &workspace,
            &ConfiguredTargetKey::new(
                CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
                test_configuration(),
            ),
            None,
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            result
                .configured_target_key()
                .unwrap()
                .configuration()
                .starlark_options()
                .iter()
                .len(),
            0
        );
    }
    for (target, expected) in [
        ("missing", "did not return declared outputs"),
        ("extra", "undeclared output //:other"),
        ("wrong", "transition output for @@//:text must be string"),
        (
            "split",
            "rule transition must return exactly one configuration",
        ),
    ] {
        let error = analyze_request(
            &dice,
            &workspace,
            &ConfiguredTargetKey::new(
                CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
                test_configuration(),
            ),
            None,
            false,
        )
        .await
        .unwrap_err();
        assert!(error.contains(expected), "{target}: {error}");
    }
}

#[tokio::test]
async fn rule_transition_platforms_accepts_string_and_label_sequences_but_not_scalar_label() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _empty(ctx): return []
def _string(settings, attr): return {"//command_line_option:platforms": str(Label("//:alt"))}
def _sequence(settings, attr): return {"//command_line_option:platforms": [Label("//:alt"), "//:other"]}
def _comma_scalar(settings, attr): return {"//command_line_option:platforms": "//:other,//:alt"}
def _comma_sequence(settings, attr): return {"//command_line_option:platforms": ["//:other,//:alt", Label("//:alt")]}
def _scalar_label(settings, attr): return {"//command_line_option:platforms": Label("//:alt")}
def _fallback(settings, attr): return {"//command_line_option:platforms": []}
P = ["//command_line_option:platforms"]
string_rule = rule(implementation = _empty, cfg = transition(implementation = _string, inputs = P, outputs = P))
sequence_rule = rule(implementation = _empty, cfg = transition(implementation = _sequence, inputs = P, outputs = P))
comma_scalar_rule = rule(implementation = _empty, cfg = transition(implementation = _comma_scalar, inputs = P, outputs = P))
comma_sequence_rule = rule(implementation = _empty, cfg = transition(implementation = _comma_sequence, inputs = P, outputs = P))
scalar_label_rule = rule(implementation = _empty, cfg = transition(implementation = _scalar_label, inputs = P, outputs = P))
fallback_rule = rule(implementation = _empty, cfg = transition(implementation = _fallback, inputs = P, outputs = P))
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "string_rule", "sequence_rule", "comma_scalar_rule", "comma_sequence_rule", "scalar_label_rule", "fallback_rule")
platform(name = "alt")
platform(name = "other")
string_rule(name = "string")
sequence_rule(name = "sequence")
comma_scalar_rule(name = "comma_scalar")
comma_sequence_rule(name = "comma_sequence")
scalar_label_rule(name = "scalar_label")
fallback_rule(name = "fallback")
"#,
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    for (target, platform) in [
        ("string", "alt"),
        ("sequence", "alt"),
        ("comma_scalar", "other"),
        ("comma_sequence", "other"),
    ] {
        let result = analyze_request(
            &dice,
            &workspace,
            &ConfiguredTargetKey::new(
                CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
                test_configuration(),
            ),
            None,
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            result
                .configured_target_key()
                .unwrap()
                .configuration()
                .slug_configuration()
                .unwrap()
                .target_platform_label()
                .unwrap(),
            CanonicalLabel::parse(&format!("@@//:{platform}")).unwrap()
        );
    }
    let fallback = analyze_request(
        &dice,
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:fallback").unwrap(),
            test_configuration(),
        ),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        fallback
            .configured_target_key()
            .unwrap()
            .configuration()
            .slug_configuration()
            .unwrap()
            .target_platform_label()
            .unwrap(),
        test_configuration()
            .slug_configuration()
            .unwrap()
            .host_platform_label()
            .unwrap()
    );
    let error = analyze_request(
        &dice,
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:scalar_label").unwrap(),
            test_configuration(),
        ),
        None,
        false,
    )
    .await
    .unwrap_err();
    assert!(error.contains("cannot be a scalar Label"), "{error}");
}

#[tokio::test]
async fn rule_transition_implementation_and_attrs_invalidate_and_restore_a_b_a() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    let defs = |override_value: Option<&str>| {
        format!(
            r#"def _empty(ctx): return []
setting = rule(implementation = _empty, build_setting = config.string(flag = True))
def _transition(settings, attr): return {{"//:mode": {}}}
t = transition(implementation = _transition, inputs = ["//:mode"], outputs = ["//:mode"])
probe = rule(implementation = _empty, cfg = t, attrs = {{"desired": attr.string()}})
"#,
            override_value
                .map(|value| format!("\"{value}\""))
                .unwrap_or_else(|| "attr.desired".to_owned())
        )
    };
    let build = |desired: &str| {
        format!(
            "load(':defs.bzl', 'setting', 'probe')\nsetting(name = 'mode', build_setting_default = 'default')\nprobe(name = 'probe', desired = '{desired}')\n"
        )
    };
    fs::write(workspace.join("defs.bzl"), defs(None)).unwrap();
    fs::write(workspace.join("BUILD.bazel"), build("a")).unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:probe").unwrap(),
        test_configuration(),
    );
    let initial = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    let mode = CanonicalLabel::parse("@@//:mode").unwrap();
    assert_eq!(
        initial
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&mode)
            .unwrap()
            .value()
            .as_str(),
        Some("a")
    );

    fs::write(workspace.join("BUILD.bazel"), build("b")).unwrap();
    let attr_changed = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(
        attr_changed
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&mode)
            .unwrap()
            .value()
            .as_str(),
        Some("b")
    );

    fs::write(workspace.join("defs.bzl"), defs(Some("implementation"))).unwrap();
    let implementation_changed = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(
        implementation_changed
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&mode)
            .unwrap()
            .value()
            .as_str(),
        Some("implementation")
    );

    fs::write(workspace.join("defs.bzl"), defs(None)).unwrap();
    fs::write(workspace.join("BUILD.bazel"), build("a")).unwrap();
    let restored = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(restored, initial);
}

#[tokio::test]
async fn mixed_root_and_external_overlay_demands_root_package_before_mapping_need() {
    let workspace = scratch();
    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = \"root\")\nbazel_dep(name = \"dep\", version = \"1.0.0\")\nlocal_path_override(module_name = \"dep\", path = \"dep\")\n",
    )
    .unwrap();
    fs::create_dir(workspace.join("dep")).unwrap();
    fs::write(
        workspace.join("dep/MODULE.bazel"),
        "module(name = \"dep\", version = \"1.0.0\")\n",
    )
    .unwrap();
    fs::create_dir(workspace.join("unrelated")).unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _setting(ctx): return []\nsetting = rule(implementation = _setting, build_setting = config.string(flag = True))\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"setting\")\nsetting(name = \"root_mode\", build_setting_default = \"default\")\n",
    )
    .unwrap();

    let tracker = Arc::new(RootActivationTracker::with_loading());
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let error = command_configuration_request_result_with_inputs(
        &dice,
        &workspace,
        "@@//:root_mode",
        vec![
            CommandConfigurationOccurrence::starlark("//:root_mode", Some("root"), false),
            CommandConfigurationOccurrence::extra_toolchains("//toolchain:root"),
            CommandConfigurationOccurrence::starlark("@dep//flags:mode", Some("external"), false),
        ]
        .into(),
        tracker.clone(),
        &[("unrelated+", "unrelated")],
    )
    .await
    .unwrap_err();
    assert!(error.contains("Needs"), "{error}");
    let (activations, _, _) = tracker.take();
    assert!(
        activations
            .iter()
            .any(|(identity, _)| identity.starts_with("package/") && identity.contains("@@//")),
        "root declaration package was not demanded before mapping Need: {activations:#?}"
    );
    assert!(
        activations
            .iter()
            .any(|(identity, _)| identity == "command-configuration/observed"),
        "the invalid Need result must still record its completed driver activation: {activations:#?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn command_configuration_cancellation_publishes_no_partial_result_and_recovers() {
    let workspace = scratch();
    fs::create_dir(workspace.join("settings")).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _setting(ctx): return []\nsetting = rule(implementation = _setting, build_setting = config.string(flag = True))\n",
    )
    .unwrap();
    fs::write(workspace.join("BUILD.bazel"), "").unwrap();
    fs::write(
        workspace.join("settings/BUILD.bazel"),
        "load(\"//:defs.bzl\", \"setting\")\nsetting(name = \"mode\", build_setting_default = \"default\")\n",
    )
    .unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let (reached_sender, reached_receiver) = std::sync::mpsc::sync_channel(0);
    let (release_sender, release_receiver) = std::sync::mpsc::sync_channel(0);
    let tracker = Arc::new(RootActivationTracker::with_loading_gate(
        "settings",
        reached_sender,
        release_receiver,
    ));
    let mut updater = dice.updater_with_data(UserComputationData {
        activation_tracker: Some(tracker.clone()),
        ..Default::default()
    });
    inject_root_target_inputs(&mut updater, &workspace, root_epoch(&workspace), &[]);
    let preparation = CommandConfigurationPreparationKey::new(
        NormalizedAbsolutePath::new(workspace.clone()).unwrap(),
        test_configuration(),
        vec![CommandConfigurationOccurrence::starlark(
            "//settings:mode",
            Some("command"),
            false,
        )]
        .into(),
    )
    .unwrap();
    let key = CommandConfigurationPreparationObservationKey::new(preparation);
    let mut transaction = updater.commit().await;
    tracker.take();
    let computation = tokio::spawn(async move { transaction.compute(&key).await });
    tokio::task::spawn_blocking(move || reached_receiver.recv().unwrap())
        .await
        .unwrap();
    let (activations, _, _) = tracker.take();
    assert!(
        activations
            .iter()
            .any(|(identity, _)| identity.starts_with("package/") && identity.contains("settings")),
        "declaration package was not reached before cancellation: {activations:#?}"
    );
    assert!(
        activations
            .iter()
            .all(|(identity, _)| identity != "command-configuration/observed"),
        "command configuration published before cancellation: {activations:#?}"
    );
    computation.abort();
    release_sender.send(()).unwrap();
    assert!(computation.await.unwrap_err().is_cancelled());

    let recovery_tracker = Arc::new(RootActivationTracker::with_loading());
    let recovered = command_configuration_request_result(
        &dice,
        &workspace,
        "@@//settings:mode",
        vec![CommandConfigurationOccurrence::starlark(
            "//settings:mode",
            Some("command"),
            false,
        )]
        .into(),
        recovery_tracker.clone(),
    )
    .await
    .unwrap();
    assert_eq!(
        recovered
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&CanonicalLabel::parse("@@//settings:mode").unwrap())
            .unwrap()
            .value()
            .as_str(),
        Some("command")
    );
    assert_eq!(
        recovery_tracker
            .take()
            .0
            .iter()
            .filter(|(identity, _)| *identity == "command-configuration/observed")
            .count(),
        1
    );
}

#[tokio::test]
async fn explicit_external_setting_uses_its_canonical_package_declaration() {
    let workspace = scratch();
    fs::create_dir_all(workspace.join("dep/flags")).unwrap();
    fs::create_dir_all(workspace.join("other/flags")).unwrap();
    let module_a = "module(name = \"root\")\nbazel_dep(name = \"dep\", version = \"1.0.0\")\nlocal_path_override(module_name = \"dep\", path = \"dep\")\n";
    let module_b = "module(name = \"root\")\nbazel_dep(name = \"other\", version = \"1.0.0\", repo_name = \"dep\")\nlocal_path_override(module_name = \"other\", path = \"other\")\n";
    fs::write(workspace.join("MODULE.bazel"), module_a).unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _empty(ctx): return []\nempty = rule(implementation = _empty)\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"empty\")\nempty(name = \"request\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("dep/MODULE.bazel"),
        "module(name = \"dep\", version = \"1.0.0\")\n",
    )
    .unwrap();
    fs::write(workspace.join("dep/REPO.bazel"), "").unwrap();
    fs::write(workspace.join("dep/.bazelignore"), "").unwrap();
    fs::write(
        workspace.join("dep/flags/defs.bzl"),
        "def _setting(ctx): return []\nsetting = rule(implementation = _setting, attrs = {\"scope\": attr.string()}, build_setting = config.string(flag = True))\n",
    )
    .unwrap();
    fs::write(
        workspace.join("dep/flags/BUILD.bazel"),
        "load(\":defs.bzl\", \"setting\")\nsetting(name = \"mode\", build_setting_default = \"external-default\", scope = \"target\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("other/MODULE.bazel"),
        "module(name = \"other\", version = \"1.0.0\")\n",
    )
    .unwrap();
    fs::write(workspace.join("other/REPO.bazel"), "").unwrap();
    fs::write(workspace.join("other/.bazelignore"), "").unwrap();
    fs::write(
        workspace.join("other/flags/defs.bzl"),
        "def _setting(ctx): return []\nsetting = rule(implementation = _setting, attrs = {\"scope\": attr.string()}, build_setting = config.string(flag = True))\n",
    )
    .unwrap();
    fs::write(
        workspace.join("other/flags/BUILD.bazel"),
        "load(\":defs.bzl\", \"setting\")\nsetting(name = \"mode\", build_setting_default = \"other-default\", scope = \"target\")\n",
    )
    .unwrap();

    let repositories = [("dep+", "dep"), ("other+", "other")];
    let label = CanonicalLabel::parse("@@dep+//flags:mode").unwrap();
    let tracker = Arc::new(RootActivationTracker::with_loading());
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let request = |value: &'static str, tracker| {
        command_configuration_request_result_with_inputs(
            &dice,
            &workspace,
            "@@//:request",
            vec![CommandConfigurationOccurrence::starlark(
                "@dep//flags:mode",
                Some(value),
                false,
            )]
            .into(),
            tracker,
            &repositories,
        )
    };
    let default = request("external-default", tracker.clone()).await.unwrap();
    assert!(
        default
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&label)
            .is_none()
    );
    let changed = request(
        "external-changed",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    let retained = changed
        .configured_target_key()
        .unwrap()
        .configuration()
        .starlark_option(&label)
        .unwrap();
    assert_eq!(retained.label(), &label);
    assert_eq!(retained.value().as_str(), Some("external-changed"));
    assert_eq!(retained.scope(), StarlarkOptionScope::Target);
    let configuration_a = changed
        .configured_target_key()
        .unwrap()
        .configuration()
        .clone();

    fs::write(workspace.join("MODULE.bazel"), module_b).unwrap();
    let mapped_b = request(
        "external-changed",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    let configuration_b = mapped_b.configured_target_key().unwrap().configuration();
    assert!(
        configuration_b
            .starlark_option(&CanonicalLabel::parse("@@dep+//flags:mode").unwrap())
            .is_none()
    );
    assert_eq!(
        configuration_b
            .starlark_option(&CanonicalLabel::parse("@@other+//flags:mode").unwrap())
            .unwrap()
            .value()
            .as_str(),
        Some("external-changed")
    );
    assert_ne!(&configuration_a, configuration_b);

    fs::write(workspace.join("MODULE.bazel"), module_a).unwrap();
    let restored = request(
        "external-changed",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(
        &configuration_a,
        restored.configured_target_key().unwrap().configuration()
    );

    let (activations, _, _) = tracker.take();
    assert!(
        activations.iter().any(|(identity, _)| {
            identity.starts_with("package/") && identity.contains("@@dep+//flags")
        }),
        "canonical external declaration package must be an observable preparation dependency: {activations:#?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transition_declaration_need_errors_and_cancellation_publish_no_child_and_recover() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    let definitions = r#"def _empty(ctx): return []
empty = rule(implementation = _empty)
string_list = rule(implementation = _empty, build_setting = config.string_list(flag = True))
def _transition(settings, attr): return {"//settings:mode": ["a", 1]}
t = transition(implementation = _transition, inputs = [], outputs = ["//settings:mode"])
parent = rule(implementation = _empty, attrs = {"dep": attr.label(cfg = t)})
"#;
    fs::write(workspace.join("defs.bzl"), definitions).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"empty\", \"parent\")\nempty(name = \"child\")\nparent(name = \"parent\", dep = \":child\")\n",
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let request = |tracker| root_target_request(&dice, &workspace, "@@//:parent", tracker);

    let need_tracker = Arc::new(RootActivationTracker::default());
    let need = request(need_tracker.clone()).await.unwrap_err();
    assert!(need.contains("Needs"), "{need}");
    assert!(
        need_tracker
            .take()
            .0
            .iter()
            .all(|(identity, _)| !identity.contains("@@//:child"))
    );

    fs::create_dir(workspace.join("settings")).unwrap();
    fs::write(
        workspace.join("settings/BUILD.bazel"),
        "load(\"//:defs.bzl\", \"empty\")\nempty(name = \"mode\")\n",
    )
    .unwrap();
    let target_tracker = Arc::new(RootActivationTracker::default());
    let target_error = request(target_tracker.clone()).await.unwrap_err();
    assert!(
        target_error.contains("target @@//settings:mode is not a Starlark build setting"),
        "{target_error}"
    );
    assert!(
        target_tracker
            .take()
            .0
            .iter()
            .all(|(identity, _)| !identity.contains("@@//:child"))
    );

    fs::write(
        workspace.join("settings/BUILD.bazel"),
        "load(\"//:defs.bzl\", \"string_list\")\nstring_list(name = \"mode\", build_setting_default = [\"default\"])\n",
    )
    .unwrap();
    let value_tracker = Arc::new(RootActivationTracker::default());
    let value_error = request(value_tracker.clone()).await.unwrap_err();
    assert!(
        value_error.contains("collection members must be strings"),
        "{value_error}"
    );
    assert!(
        value_tracker
            .take()
            .0
            .iter()
            .all(|(identity, _)| !identity.contains("@@//:child"))
    );

    fs::write(
        workspace.join("defs.bzl"),
        definitions.replace("[\"a\", 1]", "[\"a\", \"b\"]"),
    )
    .unwrap();
    let cancel_dice = Dice::builder().build(DetectCycles::Enabled);
    let (reached_sender, reached_receiver) = std::sync::mpsc::sync_channel(0);
    let (release_sender, release_receiver) = std::sync::mpsc::sync_channel(0);
    let cancel_tracker = Arc::new(RootActivationTracker::with_loading_gate(
        "settings",
        reached_sender,
        release_receiver,
    ));
    let mut updater = cancel_dice.updater_with_data(UserComputationData {
        activation_tracker: Some(cancel_tracker.clone()),
        ..Default::default()
    });
    inject_root_target_inputs(&mut updater, &workspace, root_epoch(&workspace), &[]);
    let mut cancelled = updater.commit().await;
    let key = prepared_analysis_key(
        &mut cancelled,
        NormalizedAbsolutePath::new(workspace.clone()).unwrap(),
        CanonicalLabel::parse("@@//:parent").unwrap(),
        test_configuration(),
        None,
    )
    .await
    .unwrap();
    cancel_tracker.take();
    let computation = tokio::spawn(async move { cancelled.compute(&key).await });
    tokio::task::spawn_blocking(move || reached_receiver.recv().unwrap())
        .await
        .unwrap();
    let (cancelled_activations, _, _) = cancel_tracker.take();
    assert!(
        cancelled_activations.iter().any(|(identity, _)| {
            identity.starts_with("package/") && identity.contains("settings")
        }),
        "declaration package dependency was not observed: {cancelled_activations:#?}"
    );
    assert!(
        cancelled_activations
            .iter()
            .all(|(identity, _)| !identity.contains("@@//:child")),
        "transitioned child published before cancellation: {cancelled_activations:#?}"
    );
    computation.abort();
    release_sender.send(()).unwrap();
    assert!(computation.await.unwrap_err().is_cancelled());
    let recovery_tracker = Arc::new(RootActivationTracker::default());
    let recovered = root_target_request(
        &cancel_dice,
        &workspace,
        "@@//:parent",
        recovery_tracker.clone(),
    )
    .await
    .unwrap();
    let dependencies = recovered.configured_dependencies().collect::<Vec<_>>();
    assert_eq!(dependencies.len(), 2);
    assert_eq!(dependencies[0].label().to_string(), "@@//:child");
    assert_eq!(
        dependencies[0]
            .configuration()
            .starlark_option(&CanonicalLabel::parse("@@//settings:mode").unwrap())
            .unwrap()
            .value(),
        &StarlarkOptionValue::string_list(["a", "b"])
    );
    assert_eq!(
        dependencies[1].label().to_string(),
        "@@//.slug_test_host:host"
    );
    assert_eq!(
        recovery_tracker
            .take()
            .0
            .iter()
            .filter(|(identity, _)| identity.contains("@@//:child"))
            .count(),
        1,
        "recovery must publish exactly one resolved child"
    );
}

#[tokio::test]
async fn transitioned_edges_converge_on_resolved_child_node_but_retain_origins() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _setting(ctx): return []
string_setting = rule(implementation = _setting, build_setting = config.string(flag = True))
def _child(ctx): return []
child = rule(implementation = _child, attrs = {"_setting": attr.label(default = "//:setting")})
def _first(settings, attr): return {"//:setting": "same"}
def _second(settings, attr): return {"//:setting": "same"}
first = transition(implementation = _first, inputs = [], outputs = ["//:setting"])
second = transition(implementation = _second, inputs = [], outputs = ["//:setting"])
def _parent(ctx): return []
parent = rule(implementation = _parent, attrs = {"left": attr.label(cfg = first), "right": attr.label(cfg = second)})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"child\", \"parent\", \"string_setting\")\nstring_setting(name = \"setting\", build_setting_default = \"default\")\nchild(name = \"child\")\nparent(name = \"parent\", left = \":child\", right = \":child\")\n",
    )
    .unwrap();

    let result = root_target_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        "@@//:parent",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(result.edges().len(), 3);
    assert_eq!(result.edges()[0].target(), result.edges()[1].target());
    assert_ne!(result.edges()[0].kind(), result.edges()[1].kind());
    assert!(matches!(
        result.edges()[0].kind(),
        slug_analysis_v2::ConfiguredEdgeKind::Attribute {
            attribute,
            index: 0,
            hidden: false,
            dependency: ConfiguredAttributeDependency::Starlark { .. },
        } if attribute == "left"
    ));
    assert!(matches!(
        result.edges()[1].kind(),
        slug_analysis_v2::ConfiguredEdgeKind::Attribute {
            attribute,
            index: 0,
            hidden: false,
            dependency: ConfiguredAttributeDependency::Starlark { .. },
        } if attribute == "right"
    ));
    assert!(matches!(
        result.edges()[2].kind(),
        slug_analysis_v2::ConfiguredEdgeKind::CandidateExecutionPlatform { index: 0 }
    ));
}

#[tokio::test]
async fn fixture_proven_delegating_nodes_retain_identity_edges_and_source_attribute() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"SeenInfo = provider(fields = {"value": "observed source label"})
ORDINARY = Label("//:ordinary")
def _ordinary(ctx):
    if ctx.label.name == "root" and (ctx.attr.aliased.label != ORDINARY or ctx.attr.aliased != ctx.attr.normal):
        fail("alias dependency did not materialize its actual configured target")
    value = ctx.attr.src.label if ctx.label.name == "root" else ctx.label.name
    return [DefaultInfo(), SeenInfo(value = value)]
ordinary_rule = rule(
    implementation = _ordinary,
    attrs = {
        "normal": attr.label(),
        "aliased": attr.label(),
        "src": attr.label(allow_single_file = True),
        "generated": attr.label(allow_single_file = True),
        "out": attr.output(),
    },
)
"#,
    )
    .unwrap();
    let build = r#"load(":defs.bzl", "ordinary_rule")
ordinary_rule(name = "ordinary")
ordinary_rule(name = "producer", out = "producer.out")
alias(name = "alias_inner", actual = ":ordinary")
alias(name = "alias_outer", actual = ":alias_inner")
package_group(name = "vis_leaf", packages = ["//..."])
package_group(name = "vis_top", includes = [":vis_leaf"])
ordinary_rule(
    name = "root",
    normal = ":ordinary",
    aliased = ":alias_outer",
    src = "source.txt",
    generated = ":producer.out",
    visibility = [":vis_top"],
)
"#;
    fs::write(workspace.join("BUILD.bazel"), build).unwrap();
    fs::write(workspace.join("source.txt"), "source\n").unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let configuration = test_configuration();
    let configured = |label: &str| {
        ConfiguredTargetKey::new(CanonicalLabel::parse(label).unwrap(), configuration.clone())
    };
    let root = analyze_request(&dice, &workspace, &configured("@@//:root"), None, false)
        .await
        .unwrap();

    assert_eq!(root.kind(), &ConfiguredNodeKind::Rule);
    let seen = ProviderId::new("//:defs.bzl", "SeenInfo").unwrap();
    assert!(matches!(
        root.providers().user(&seen).unwrap().field("value").unwrap().kind(),
        slug_build_api_v2::AnalysisValueKind::Label(label) if label.to_string() == "@@//:source.txt"
    ));
    assert_eq!(root.edges().len(), 6);
    assert!(matches!(
        root.edges()[0].kind(),
        ConfiguredEdgeKind::Attribute {
            attribute,
            index: 0,
            hidden: false,
            dependency: ConfiguredAttributeDependency::Target,
        } if attribute == "normal"
    ));
    assert_eq!(
        root.edges()[0].target(),
        &configured("@@//:ordinary").into()
    );
    assert!(matches!(
        root.edges()[1].kind(),
        ConfiguredEdgeKind::Attribute {
            attribute,
            index: 0,
            hidden: false,
            dependency: ConfiguredAttributeDependency::Target,
        } if attribute == "aliased"
    ));
    assert_eq!(
        root.edges()[1].target(),
        &configured("@@//:alias_outer").into()
    );
    assert!(matches!(
        root.edges()[2].kind(),
        ConfiguredEdgeKind::Attribute {
            attribute,
            index: 0,
            hidden: false,
            dependency: ConfiguredAttributeDependency::Target,
        } if attribute == "src"
    ));
    assert_eq!(
        root.edges()[2].target(),
        &ConfiguredNodeKey::null(CanonicalLabel::parse("@@//:source.txt").unwrap())
    );
    assert!(matches!(
        root.edges()[3].kind(),
        ConfiguredEdgeKind::Attribute {
            attribute,
            index: 0,
            hidden: false,
            dependency: ConfiguredAttributeDependency::Target,
        } if attribute == "generated"
    ));
    assert_eq!(
        root.edges()[3].target(),
        &configured("@@//:producer.out").into()
    );
    assert_eq!(
        root.edges()[4].kind(),
        &ConfiguredEdgeKind::DeclaringVisibility
    );
    assert_eq!(
        root.edges()[4].target(),
        &ConfiguredNodeKey::null(CanonicalLabel::parse("@@//:vis_top").unwrap())
    );
    assert!(matches!(
        root.edges()[5].kind(),
        ConfiguredEdgeKind::CandidateExecutionPlatform { index: 0 }
    ));
    assert_eq!(
        root.edges()[5].target().label().to_string(),
        "@@//.slug_test_host:host"
    );

    let outer = analyze_request(
        &dice,
        &workspace,
        &configured("@@//:alias_outer"),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(outer.kind(), &ConfiguredNodeKind::Alias);
    assert!(outer.providers().default_info().is_some());
    assert_eq!(provider_value(&outer, &seen), "ordinary");
    assert_eq!(outer.edges().len(), 1);
    assert_eq!(
        outer.edges()[0].kind(),
        &ConfiguredEdgeKind::AliasActual {
            rule_class: Some("ordinary_rule".into()),
        }
    );
    assert_eq!(
        outer.edges()[0].target(),
        &configured("@@//:alias_inner").into()
    );

    let inner = analyze_request(
        &dice,
        &workspace,
        &configured("@@//:alias_inner"),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(inner.kind(), &ConfiguredNodeKind::Alias);
    assert_eq!(provider_value(&inner, &seen), "ordinary");
    assert_eq!(
        inner.edges()[0].target(),
        &configured("@@//:ordinary").into()
    );

    fs::write(
        workspace.join("BUILD.bazel"),
        build.replace(
            "alias(name = \"alias_outer\", actual = \":alias_inner\")",
            "alias(name = \"alias_outer\", actual = \":producer\")",
        ),
    )
    .unwrap();
    let edited_outer = analyze_request(
        &dice,
        &workspace,
        &configured("@@//:alias_outer"),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(provider_value(&edited_outer, &seen), "producer");
    assert_eq!(
        edited_outer.edges()[0].target(),
        &configured("@@//:producer").into()
    );
    fs::write(workspace.join("BUILD.bazel"), build).unwrap();
    let restored_outer = analyze_request(
        &dice,
        &workspace,
        &configured("@@//:alias_outer"),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(restored_outer, outer);

    let generated = analyze_request(
        &dice,
        &workspace,
        &configured("@@//:producer.out"),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(generated.kind(), &ConfiguredNodeKind::GeneratedFile);
    assert_eq!(generated.edges().len(), 1);
    assert_eq!(
        generated.edges()[0].kind(),
        &ConfiguredEdgeKind::GeneratedBy
    );
    assert_eq!(
        generated.edges()[0].target(),
        &configured("@@//:producer").into()
    );

    let source = analyze_node_request_typed(
        &dice,
        &workspace,
        ConfiguredNodeKey::null(CanonicalLabel::parse("@@//:source.txt").unwrap()),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(source.kind(), &ConfiguredNodeKind::SourceFile);
    let files = source.providers().default_info().unwrap().files().to_list();
    assert_eq!(files.len(), 1);
    assert!(matches!(
        files[0].kind(),
        AnalysisValueKind::Artifact(slug_build_api_v2::AnalysisArtifact::Source(label))
            if label.to_string() == "@@//:source.txt"
    ));
    assert!(source.edges().is_empty());

    let source_path = workspace.join("source.txt");
    fs::remove_file(&source_path).unwrap();
    let missing_source = analyze_node_request_typed_with_epoch(
        &dice,
        &workspace,
        ConfiguredNodeKey::null(CanonicalLabel::parse("@@//:source.txt").unwrap()),
        None,
        false,
        root_epoch_with_missing(&workspace, [source_path.clone()]),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        missing_source.kind(),
        AnalysisErrorKind::TargetNotFound { label, .. }
        if label.to_string() == "@@//:source.txt"
    ));
    fs::write(&source_path, "source\n").unwrap();
    let restored_source = analyze_node_request_typed(
        &dice,
        &workspace,
        ConfiguredNodeKey::null(CanonicalLabel::parse("@@//:source.txt").unwrap()),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(restored_source, source);

    let undeclared_source = analyze_node_request_typed(
        &dice,
        &workspace,
        ConfiguredNodeKey::null(CanonicalLabel::parse("@@//:not_declared.txt").unwrap()),
        None,
        false,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        undeclared_source.kind(),
        AnalysisErrorKind::TargetNotFound { label, .. }
        if label.to_string() == "@@//:not_declared.txt"
    ));

    let vis_top = analyze_node_request_typed(
        &dice,
        &workspace,
        ConfiguredNodeKey::null(CanonicalLabel::parse("@@//:vis_top").unwrap()),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(vis_top.kind(), &ConfiguredNodeKind::PackageGroup);
    assert_eq!(vis_top.edges().len(), 1);
    assert_eq!(
        vis_top.edges()[0].kind(),
        &ConfiguredEdgeKind::PackageGroupInclude { index: 0 }
    );
    assert!(vis_top.edges()[0].implicit());
    assert!(!vis_top.edges()[0].tool());
    assert_eq!(
        vis_top.edges()[0].target(),
        &ConfiguredNodeKey::null(CanonicalLabel::parse("@@//:vis_leaf").unwrap())
    );
}

#[tokio::test]
async fn configured_runfiles_packages_cover_semantic_children_without_topology_inputs() {
    let workspace = scratch();
    for package in [
        "cond", "dep", "gen", "hidden", "leaf", "src", "vis", "vis_leaf",
    ] {
        fs::create_dir(workspace.join(package)).unwrap();
    }
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _rule(ctx):
    return [DefaultInfo()]
closure_rule = rule(
    implementation = _rule,
    attrs = {
        "deps": attr.label_list(allow_files = True),
        "out": attr.output(),
        "_hidden": attr.label(default = "//hidden:child"),
    },
)
leaf_rule = rule(implementation = _rule)
producer_rule = rule(implementation = _rule, attrs = {"out": attr.output()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "closure_rule")
closure_rule(
    name = "root",
    deps = select({
        "//cond:on": ["//dep:alias", "//gen:producer.out", "//src:file.txt"],
        "//conditions:default": [],
    }),
    visibility = ["//vis:top"],
)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("cond/BUILD.bazel"),
        "config_setting(name = \"on\", values = {\"compilation_mode\": \"fastbuild\"})\n",
    )
    .unwrap();
    fs::write(
        workspace.join("dep/BUILD.bazel"),
        "alias(name = \"alias\", actual = \"//leaf:child\")\n",
    )
    .unwrap();
    for package in ["leaf", "hidden"] {
        fs::write(
            workspace.join(format!("{package}/BUILD.bazel")),
            "load(\"//:defs.bzl\", \"leaf_rule\")\nleaf_rule(name = \"child\")\n",
        )
        .unwrap();
    }
    fs::write(
        workspace.join("gen/BUILD.bazel"),
        "load(\"//:defs.bzl\", \"producer_rule\")\nproducer_rule(name = \"producer\", out = \"producer.out\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("src/BUILD.bazel"),
        "exports_files([\"file.txt\"])\n",
    )
    .unwrap();
    fs::write(workspace.join("src/file.txt"), "source\n").unwrap();
    fs::write(
        workspace.join("vis/BUILD.bazel"),
        "package_group(name = \"top\", includes = [\"//vis_leaf:leaf\"])\n",
    )
    .unwrap();
    fs::write(
        workspace.join("vis_leaf/BUILD.bazel"),
        "package_group(name = \"leaf\", packages = [\"//...\"])\n",
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let result = root_target_request(
        &dice,
        &workspace,
        "@@//:root",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(
        runfiles_package_names(&result),
        [
            "@@//",
            "@@//cond",
            "@@//dep",
            "@@//gen",
            "@@//hidden",
            "@@//leaf",
            "@@//src",
            "@@//vis",
            "@@//vis_leaf",
        ]
        .map(str::to_owned)
        .into()
    );
    assert!(!runfiles_package_names(&result).contains("@@//.slug_test_host"));
    assert!(result.actions().is_empty());
    let stats = result.runfiles_packages().storage_stats();
    assert!(stats.external_depsets > 0);
    assert!(stats.leaves <= 9);
}

#[tokio::test]
async fn transition_output_label_selects_the_carried_string_setting() {
    let workspace = scratch();
    fs::create_dir(workspace.join("settings")).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"SettingInfo = provider(fields = {"value": "value"})
ParentInfo = provider(fields = {"value": "value"})
def _setting(ctx): return [SettingInfo(value = ctx.build_setting_value)]
string_setting = rule(implementation = _setting, build_setting = config.string(flag = True))
def _consumer(ctx): return [SettingInfo(value = ctx.attr._setting[SettingInfo].value)]
consumer = rule(implementation = _consumer, attrs = {"_setting": attr.label(default = "//settings")})
def _transition(settings, attr): return {"//settings": "transitioned"}
setting_transition = transition(implementation = _transition, inputs = [], outputs = ["//settings"])
def _parent(ctx): return [ParentInfo(value = ctx.attr.dep[0][SettingInfo].value)]
parent = rule(implementation = _parent, attrs = {"dep": attr.label(cfg = setting_transition)})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"consumer\", \"parent\")\nconsumer(name = \"consumer\")\nparent(name = \"parent\", dep = \":consumer\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("settings/BUILD.bazel"),
        "load(\"//:defs.bzl\", \"string_setting\")\nstring_setting(name = \"settings\", build_setting_default = \"default\")\n",
    )
    .unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let with_unrelated = analyze_request(
        &dice,
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:parent").unwrap(),
            test_configuration().with_starlark_option(root_string_option("unrelated")),
        ),
        None,
        false,
    )
    .await
    .unwrap();
    let parent = ProviderId::new("//:defs.bzl", "ParentInfo").unwrap();
    assert_eq!(provider_value(&with_unrelated, &parent), "transitioned");
    assert_eq!(
        root_setting_value(with_unrelated.configured_target_key().unwrap()),
        Some("unrelated")
    );
    let result = analyze_request(
        &dice,
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:parent").unwrap(),
            test_configuration(),
        ),
        None,
        false,
    )
    .await
    .unwrap();
    assert_eq!(provider_value(&result, &parent), "transitioned");
    let transitioned = result
        .configured_dependencies()
        .next()
        .expect("parent retains its transitioned child");
    assert_eq!(
        transitioned
            .configuration()
            .starlark_option(&CanonicalLabel::parse("@@//settings:settings").unwrap())
            .unwrap()
            .label(),
        &CanonicalLabel::parse("@@//settings:settings").unwrap()
    );
}

async fn analyze_revision(
    dice: &Arc<Dice>,
    tracker: &Arc<AnalysisTracker>,
    workspace: &std::path::Path,
    key: &ConfiguredTargetKey,
) -> (
    Result<ConfiguredNodeResult, String>,
    Vec<AnalysisActivation>,
) {
    let result = analyze_request(dice, workspace, key, Some(tracker.clone()), false).await;
    (result, tracker.take())
}

async fn analyze_request(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    key: &ConfiguredTargetKey,
    tracker: Option<Arc<dyn ActivationTracker>>,
    capture_events: bool,
) -> Result<ConfiguredNodeResult, String> {
    analyze_request_typed(dice, workspace, key, tracker, capture_events)
        .await
        .map_err(|error| error.to_string())
}

async fn analyze_registered_request(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    key: &ConfiguredTargetKey,
    tracker: Option<Arc<dyn ActivationTracker>>,
    capture_events: bool,
) -> Result<ConfiguredNodeResult, String> {
    let epoch = builtin_fixture::FixtureObservations::Automatic;
    let prepared = builtin_fixture::prepare_if_ordinary(workspace);
    let repositories = prepared
        .iter()
        .map(|(name, path)| (name.as_str(), path.as_str()))
        .collect::<Vec<_>>();
    analyze_node_request_typed_with_epoch_and_inputs_and_generated(
        dice,
        workspace,
        ConfiguredNodeKey::configured(key.clone()),
        tracker,
        capture_events,
        epoch,
        &repositories,
        false,
        true,
    )
    .await
    .map_err(|error| error.to_string())
}

async fn analyze_request_typed(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    key: &ConfiguredTargetKey,
    tracker: Option<Arc<dyn ActivationTracker>>,
    capture_events: bool,
) -> Result<ConfiguredNodeResult, AnalysisError> {
    analyze_node_request_typed(
        dice,
        workspace,
        ConfiguredNodeKey::configured(key.clone()),
        tracker,
        capture_events,
    )
    .await
}

async fn analyze_node_request_typed(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    node: ConfiguredNodeKey,
    tracker: Option<Arc<dyn ActivationTracker>>,
    capture_events: bool,
) -> Result<ConfiguredNodeResult, AnalysisError> {
    analyze_node_request_typed_with_epoch(
        dice,
        workspace,
        node,
        tracker,
        capture_events,
        builtin_fixture::FixtureObservations::Automatic,
    )
    .await
}

async fn analyze_node_request_typed_with_epoch(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    node: ConfiguredNodeKey,
    tracker: Option<Arc<dyn ActivationTracker>>,
    capture_events: bool,
    epoch: impl Into<builtin_fixture::FixtureObservations>,
) -> Result<ConfiguredNodeResult, AnalysisError> {
    let prepared = builtin_fixture::prepare_if_ordinary(workspace);
    let repositories = prepared
        .iter()
        .map(|(name, path)| (name.as_str(), path.as_str()))
        .collect::<Vec<_>>();
    analyze_node_request_typed_with_epoch_and_inputs_and_generated(
        dice,
        workspace,
        node,
        tracker,
        capture_events,
        epoch,
        &repositories,
        false,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn analyze_request_with_repositories(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    key: &ConfiguredTargetKey,
    tracker: Option<Arc<dyn ActivationTracker>>,
    capture_events: bool,
    repositories: &[(&str, &str)],
    override_bazel_tools: bool,
) -> Result<ConfiguredNodeResult, String> {
    analyze_node_request_typed_with_epoch_and_inputs(
        dice,
        workspace,
        ConfiguredNodeKey::configured(key.clone()),
        tracker,
        capture_events,
        root_epoch(workspace),
        repositories,
        override_bazel_tools,
    )
    .await
    .map_err(|error| error.to_string())
}

#[allow(clippy::too_many_arguments)]
async fn analyze_node_request_typed_with_epoch_and_inputs(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    node: ConfiguredNodeKey,
    tracker: Option<Arc<dyn ActivationTracker>>,
    capture_events: bool,
    epoch: PathObservationEpoch,
    repositories: &[(&str, &str)],
    override_bazel_tools: bool,
) -> Result<ConfiguredNodeResult, AnalysisError> {
    analyze_node_request_typed_with_epoch_and_inputs_and_generated(
        dice,
        workspace,
        node,
        tracker,
        capture_events,
        epoch,
        repositories,
        override_bazel_tools,
        true,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
// Explicit false retains the raw owner: no prefix preparation or tracker phase change.
async fn analyze_node_request_typed_with_epoch_and_inputs_and_generated(
    dice: &Arc<Dice>,
    workspace: &std::path::Path,
    node: ConfiguredNodeKey,
    tracker: Option<Arc<dyn ActivationTracker>>,
    capture_events: bool,
    epoch: impl Into<builtin_fixture::FixtureObservations>,
    repositories: &[(&str, &str)],
    override_bazel_tools: bool,
    prepare_generated: bool,
) -> Result<ConfiguredNodeResult, AnalysisError> {
    let (user_data, host_inputs) = builtin_fixture::request_data(
        workspace,
        if prepare_generated {
            None
        } else {
            tracker.clone()
        },
        capture_events,
    );
    let mut updater = dice.updater_with_data(user_data);
    if prepare_generated {
        ensure_host_platform_fixture(workspace);
    }
    let mut saved = if prepare_generated {
        Some(
            builtin_fixture::capture_generated_inputs(&updater, workspace)
                .await
                .map_err(AnalysisError::message)?,
        )
    } else {
        None
    };
    host_inputs.inject(&mut updater);
    let source = epoch.into();
    let entries = if let Some(saved) = saved.as_mut() {
        let entries = inject_test_bzlmod_declarations(
            &mut updater,
            workspace,
            repositories,
            override_bazel_tools,
            false,
        );
        saved
            .inject_initial(&mut updater, workspace, entries, source)
            .map_err(AnalysisError::message)?
    } else {
        let epoch = match source {
            builtin_fixture::FixtureObservations::Automatic => root_epoch(workspace),
            builtin_fixture::FixtureObservations::Explicit(epoch) => epoch,
        };
        let text = Arc::new(workspace_snapshot(workspace));
        let raw = raw_snapshot_from_text(&text);
        updater
            .changed_to(vec![(
                WorkspaceSnapshotKey {
                    workspace: workspace.to_path_buf(),
                },
                text,
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceRawSnapshotKey {
                    workspace: workspace.to_path_buf(),
                },
                raw,
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceDirectorySnapshotKey {
                    workspace: workspace.to_path_buf(),
                },
                Arc::new(directory_snapshot(workspace)),
            )])
            .unwrap();
        updater.changed_to(path_observation_shards(&epoch)).unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, epoch)])
            .unwrap();
        inject_test_bzlmod_inputs(&mut updater, workspace, repositories, override_bazel_tools)
    };
    let mut transaction = updater.commit().await;
    if prepare_generated {
        transaction = builtin_fixture::ready_transaction(
            transaction,
            workspace,
            entries,
            tracker,
            capture_events,
            saved.expect("ready source inputs captured"),
        )
        .await
        .map_err(AnalysisError::message)?;
    }
    let workspace_identity = NormalizedAbsolutePath::new(workspace.to_path_buf()).unwrap();
    let analysis_key = match &node {
        ConfiguredNodeKey::Configured(key) => match prepare_configured_node_analysis(
            &mut transaction,
            workspace_identity.clone(),
            key.label().clone(),
            key.configuration().clone(),
        )
        .await
        {
            AnalysisPreparationOutcome::Need(_) => {
                return Err(AnalysisError::message(
                    "configured target analysis retained Needs during preparation",
                ));
            }
            AnalysisPreparationOutcome::Complete(Ok(prepared)) => {
                if matches!(prepared.node(), ConfiguredNodeKey::Configured(_)) {
                    ConfiguredNodeAnalysisKey::new(workspace_identity, node.clone())?
                } else {
                    prepared
                }
            }
            AnalysisPreparationOutcome::Complete(Err(error)) => return Err(error),
        },
        ConfiguredNodeKey::Null(_) => ConfiguredNodeAnalysisKey::new(workspace_identity, node)?,
    };
    let outcome = transaction
        .compute(&analysis_key)
        .await
        .expect("configured target analysis DICE compute succeeds");
    let AnalysisPreparationOutcome::Complete(result) = outcome else {
        panic!("configured target analysis retained Needs: {outcome:?}");
    };
    result
        .as_ref()
        .as_ref()
        .map(|value| value.as_ref().clone())
        .map_err(Clone::clone)
}

fn assert_analysis_events(events: &[AnalysisActivation], expected: &[(&str, EventKind)]) {
    let mut actual = events
        .iter()
        .map(|event| (event.label.clone(), event.kind))
        .collect::<Vec<_>>();
    actual.sort();
    let mut expected = expected
        .iter()
        .map(|(label, kind)| ((*label).to_owned(), *kind))
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(actual, expected);

    let parent = events
        .iter()
        .find(|event| event.label == "@@//parent:parent")
        .expect("parent analysis activation is present");
    for child in events
        .iter()
        .filter(|event| event.label.starts_with("@@//leaf:"))
    {
        assert!(
            parent.dependencies.contains(&child.node),
            "parent activation did not retain child {} dependency: {events:#?}",
            child.label
        );
    }
}

#[test]
fn frozen_loaded_rule_evaluates_into_default_info_and_write_action() {
    let workspace = scratch();
    let package = workspace.join("pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        package.join("defs.bzl"),
        "def _impl(ctx):\n    out = ctx.actions.declare_file(ctx.label.name + \".txt\")\n    ctx.actions.write(out, \"hello from an action\\n\", is_executable = True)\n    return [DefaultInfo(files = depset([out]))]\n\nwrite_file = rule(implementation = _impl)\n",
    )
    .unwrap();
    fs::write(
        package.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"write_file\")\nwrite_file(name = \"write_file\")\n",
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//pkg:write_file").unwrap(),
        test_configuration(),
    );
    let result = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(async move {
            let mut updater = dice.updater_with_data(UserComputationData {
                cycle_detector: Some(analysis_cycle_detector()),
                ..Default::default()
            });
            inject_root_target_inputs(&mut updater, &workspace, root_epoch(&workspace), &[]);
            let mut transaction = updater.commit().await;
            let outcome = transaction
                .compute(
                    &ConfiguredNodeAnalysisKey::new(
                        NormalizedAbsolutePath::new(workspace.clone()).unwrap(),
                        key,
                    )
                    .unwrap(),
                )
                .await
                .unwrap();
            let AnalysisPreparationOutcome::Complete(value) = outcome else {
                panic!("configured target analysis retained Needs");
            };
            value.as_ref().as_ref().unwrap().clone()
        });

    let expected = expected_output_path(
        result.configured_target_key().unwrap().configuration(),
        "pkg/write_file.txt",
    );
    assert_eq!(result.declared_outputs(), &[expected.clone()]);
    assert_eq!(
        default_file_paths(result.providers().default_info().unwrap()),
        [expected.clone()]
    );
    assert_eq!(result.actions().len(), 1);
    assert_eq!(result.actions()[0].outputs()[0].path(), expected);
    assert_eq!(
        result.actions()[0].kind(),
        &ActionKind::Write {
            content: "hello from an action\n".to_owned(),
            is_executable: true,
        }
    );
}

#[tokio::test]
async fn custom_only_starlark_rule_gets_implicit_empty_default_info() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "CustomInfo = provider(fields = {\"value\": \"custom value\"})\n\ndef _impl(ctx):\n    return [CustomInfo(value = \"custom\")]\n\ncustom_rule = rule(implementation = _impl)\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"custom_rule\")\ncustom_rule(name = \"custom\")\n",
    )
    .unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:custom").unwrap(),
        test_configuration(),
    );
    let result = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();

    let custom_id = ProviderId::new("//:defs.bzl", "CustomInfo").unwrap();
    assert_eq!(
        result
            .providers()
            .user(&custom_id)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some("custom")
    );
    assert_eq!(
        result.providers().default_info(),
        Some(&slug_build_api_v2::DefaultInfo::empty())
    );
    assert!(result.declared_outputs().is_empty());
    assert!(result.actions().is_empty());
}

#[tokio::test]
async fn non_executable_rule_none_return_synthesizes_default_info_without_admitting_none_elements()
{
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"DemoInfo = provider(fields = ["marker"])

def _implicit(ctx):
    ctx.actions.write(ctx.outputs.out, "implicit")
    pass

def _dispatch(ctx):
    mode = ctx.attr.mode
    if mode == "none":
        ctx.actions.write(ctx.outputs.out, "explicit")
        return None
    if mode == "empty": return []
    if mode == "direct": return DemoInfo(marker = "direct")
    if mode == "listed": return [DemoInfo(marker = "listed")]
    if mode == "list_none": return [None]
    if mode == "mixed": return [DemoInfo(marker = "mixed"), None]
    if mode == "string": return "not a provider"
    if mode == "dict": return {"value": "not a provider"}
    fail("unexpected return mode")

implicit = rule(implementation = _implicit, attrs = {"out": attr.output()})
probe = rule(implementation = _dispatch, attrs = {"mode": attr.string(mandatory = True), "out": attr.output()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "implicit", "probe")
implicit(name = "implicit", out = "implicit.txt")
probe(name = "explicit_none", mode = "none", out = "explicit.txt")
probe(name = "empty", mode = "empty")
probe(name = "direct", mode = "direct")
probe(name = "listed", mode = "listed")
probe(name = "list_none", mode = "list_none")
probe(name = "mixed", mode = "mixed")
probe(name = "string", mode = "string")
probe(name = "dict", mode = "dict")
"#,
    )
    .unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = |name: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
            test_configuration(),
        )
    };
    for (name, output) in [
        ("implicit", "implicit.txt"),
        ("explicit_none", "explicit.txt"),
    ] {
        let target = key(name);
        let result = analyze_request(&dice, &workspace, &target, None, false)
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            default_file_paths(result.providers().default_info().unwrap()),
            [expected_output_path(target.configuration(), output)],
            "{name} must synthesize DefaultInfo over its predeclared output"
        );
        assert_eq!(
            result.actions().len(),
            1,
            "{name} must retain its write action"
        );
    }
    let empty = analyze_request(&dice, &workspace, &key("empty"), None, false)
        .await
        .unwrap();
    assert_eq!(
        empty.providers().default_info(),
        Some(&DefaultInfo::empty())
    );
    let demo = ProviderId::new("//:defs.bzl", "DemoInfo").unwrap();
    for (name, marker) in [("direct", "direct"), ("listed", "listed")] {
        let result = analyze_request(&dice, &workspace, &key(name), None, false)
            .await
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            result
                .providers()
                .user(&demo)
                .unwrap()
                .field("marker")
                .and_then(slug_build_api_v2::AnalysisValue::as_str),
            Some(marker),
            "{name} must retain its explicitly returned provider"
        );
        assert_eq!(
            result.providers().default_info(),
            Some(&DefaultInfo::empty())
        );
    }
    for name in ["list_none", "mixed", "string", "dict"] {
        let error = analyze_request(&dice, &workspace, &key(name), None, false)
            .await
            .err()
            .unwrap_or_else(|| panic!("{name} unexpectedly accepted a non-provider"));
        assert!(error.contains("non-provider value"), "{name}: {error}");
    }
}

#[tokio::test]
async fn recursive_provider_values_round_trip_dependencies_and_preserve_publication_order() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    let definitions = |reverse: bool| {
        let entries = if reverse {
            "\"a\": 1, \"b\": 2"
        } else {
            "\"b\": 2, \"a\": 1"
        };
        format!(
            r#"PayloadInfo = provider()
ResultInfo = provider()
NestedInfo = provider()
BarrierInfo = provider()
ToolchainInfo = provider()
def _initialize(value): return {{"value": value}}
InitializedInfo, _RawInitializedInfo = provider("Initialized", fields = ["value"], init = _initialize)
CONSTANT = Label("//:constant")
FROZEN_STRUCTURE = struct(value = "struct")
FROZEN_NESTED = NestedInfo(value = "nested")

def _require_equal_and_hash(left, right, description):
    if left != right or right != left:
        fail("asymmetric %s equality" % description)
    if {{left: "left"}}[right] != "left" or {{right: "right"}}[left] != "right":
        fail("inconsistent %s hash" % description)

def _topology_sets():
    a = depset([1, 2], order = "topological")
    b = depset([3, 4], order = "topological")
    a_star = depset([1, 2], order = "topological")
    rightmost = depset(transitive = [a, b, a_star], order = "topological")
    shared = depset([0, 1], order = "topological")
    left = depset([2], transitive = [shared], order = "topological")
    right = depset([3], transitive = [shared], order = "topological")
    diamond = depset([4], transitive = [left, right], order = "topological")
    return rightmost, diamond

def _leaf(ctx): return [NestedInfo(value = "leaf")]

def _dep(ctx):
    out = ctx.actions.declare_file("payload.txt")
    ctx.actions.write(out, "payload")
    child = depset(["child"], order = "postorder")
    shared = depset(direct = ["root"], transitive = [child], order = "postorder")
    topological_child = depset([2, 4, 6])
    cross_order_child = depset(["a", "b"], order = "postorder")
    cross_order = depset(transitive = [cross_order_child])
    cross_order_direct = depset(["a", "b"])
    topological = depset(
        direct = [3, 4, 5],
        transitive = [topological_child],
        order = "topological",
    )
    rightmost, diamond = _topology_sets()
    toolchain = platform_common.ToolchainInfo(alpha = "a", beta = ["b"])
    return [PayloadInfo(
        none = None, boolean = True, integer = 123456789012345678901234567890,
        floating = 1.5, string = "text", label = CONSTANT, artifact = out,
        list_value = ["list"], tuple_value = ("tuple",), mapping = {{{entries}}},
        structure = struct(value = "struct"), nested = NestedInfo(value = "nested"),
        barrier_structure = struct(list_value = [toolchain], dict_value = {{"x": toolchain}}),
        barrier_provider = BarrierInfo(list_value = [toolchain], dict_value = {{"x": toolchain}}),
        toolchain = toolchain, left = shared, right = shared, topological = topological,
        cross_order_child = cross_order_child, cross_order = cross_order,
        cross_order_direct = cross_order_direct,
        provider_set = depset([NestedInfo(value = "dependency")]),
        target_set = depset([ctx.attr.leaf]), rightmost = rightmost, diamond = diamond,
        equal_shape_left = depset(["shape"]), equal_shape_right = depset(["shape"]),
    ), toolchain, ToolchainInfo(value = "user"), InitializedInfo(value = "initialized")]

def _parent(ctx):
    target = ctx.attr.dep
    if PayloadInfo not in target or DefaultInfo not in target:
        fail("configured target omitted an admitted provider")
    if platform_common.ToolchainInfo not in target or ToolchainInfo not in target:
        fail("configured target omitted a ToolchainInfo identity")
    if InitializedInfo not in target or _RawInitializedInfo in target:
        fail("initialized provider callable identity was not authenticated")
    payload = target[PayloadInfo]
    if target[platform_common.ToolchainInfo].alpha != "a":
        fail("builtin ToolchainInfo lookup used the wrong identity")
    if target[ToolchainInfo].value != "user":
        fail("printable-name collision changed provider lookup")
    if target[InitializedInfo].value != "initialized":
        fail("initialized provider lookup returned the wrong value")
    default = target[DefaultInfo]
    if type(target) != "Target" or type(payload.nested) != "struct":
        fail("configured target or provider used the wrong canonical type")
    if dir(payload.nested) != ["value"] or dir(payload.toolchain) != ["alpha", "beta"]:
        fail("shared provider field discovery is incomplete")
    if "files" not in dir(default) or default.files.to_list() != []:
        fail("DefaultInfo projection is incomplete")
    if payload.left != payload.right or payload.equal_shape_left == payload.equal_shape_right:
        fail("depset occurrence identity was not preserved")
    sole = depset(transitive = [payload.left], order = "postorder")
    recomposed = depset(direct = ["parent"], transitive = [payload.left], order = "postorder")
    if sole != payload.left or recomposed.to_list() != ["child", "root", "parent"]:
        fail("dependency depset did not recompose lazily")
    fresh_topological = depset(
        direct = [3, 4, 5],
        transitive = [depset([2, 4, 6])],
        order = "topological",
    )
    if fresh_topological.to_list() != [3, 5, 6, 4, 2]:
        fail("fresh topological depset order is wrong")
    if payload.topological.to_list() != [3, 5, 6, 4, 2]:
        fail("rematerialized topological depset order is wrong")
    fresh_cross_order_child = depset(["a", "b"], order = "postorder")
    fresh_cross_order = depset(transitive = [fresh_cross_order_child])
    fresh_cross_order_direct = depset(["a", "b"])
    if fresh_cross_order.to_list() != ["a", "b"] or payload.cross_order.to_list() != ["a", "b"]:
        fail("sole different-order successor was not canonicalized")
    provider_recomposed = depset(
        direct = [NestedInfo(value = "fresh")], transitive = [payload.provider_set])
    target_recomposed = depset(direct = [target], transitive = [payload.target_set])
    if len(provider_recomposed.to_list()) != 2 or len(target_recomposed.to_list()) != 2:
        fail("canonical provider or Target type did not survive depset recomposition")
    fresh_rightmost, fresh_diamond = _topology_sets()
    if fresh_rightmost.to_list() != [3, 4, 1, 2] or payload.rightmost.to_list() != [3, 4, 1, 2]:
        fail("topological rightmost conflict is wrong")
    expected_diamond = [4, 2, 3, 0, 1]
    if fresh_diamond.to_list() != expected_diamond or payload.diamond.to_list() != expected_diamond:
        fail("topological deep diamond is wrong")
    fresh_structure = struct(value = "struct")
    fresh_structure_two = struct(value = "struct")
    _require_equal_and_hash(fresh_structure, fresh_structure_two, "fresh struct")
    _require_equal_and_hash(fresh_structure, FROZEN_STRUCTURE, "frozen struct")
    _require_equal_and_hash(FROZEN_STRUCTURE, payload.structure, "rematerialized struct")
    _require_equal_and_hash(fresh_structure, payload.structure, "fresh rematerialized struct")
    fresh_nested = NestedInfo(value = "nested")
    fresh_nested_two = NestedInfo(value = "nested")
    _require_equal_and_hash(fresh_nested, fresh_nested_two, "fresh provider")
    _require_equal_and_hash(fresh_nested, FROZEN_NESTED, "frozen provider")
    _require_equal_and_hash(FROZEN_NESTED, payload.nested, "rematerialized provider")
    _require_equal_and_hash(fresh_nested, payload.nested, "fresh rematerialized provider")
    fresh_toolchain = platform_common.ToolchainInfo(alpha = "a", beta = ["b"])
    fresh_toolchain_two = platform_common.ToolchainInfo(alpha = "a", beta = ["b"])
    if fresh_toolchain != fresh_toolchain_two or fresh_toolchain_two != fresh_toolchain:
        fail("fresh ToolchainInfo equality is asymmetric")
    if fresh_toolchain != payload.toolchain or payload.toolchain != fresh_toolchain:
        fail("rematerialized ToolchainInfo equality is asymmetric")
    keyed = {{payload.barrier_structure: "struct", payload.barrier_provider: "provider"}}
    if keyed[payload.barrier_structure] != "struct" or keyed[payload.barrier_provider] != "provider":
        fail("frozen container hash barrier was not preserved")
    visible = "%s|%s|%s|%s|%s" % (
        payload.artifact.path, payload.nested.value, payload.toolchain.alpha,
        payload.structure.value, ",".join(payload.mapping.keys()),
    )
    return [ResultInfo(target = ctx.attr.dep, artifact = payload.artifact,
        left = payload.left, right = payload.right, nested = payload,
        mapping = payload.mapping, structure = payload.structure, visible = visible,
        fresh_cross_order_child = fresh_cross_order_child,
        fresh_cross_order = fresh_cross_order, fresh_cross_order_direct = fresh_cross_order_direct,
        remat_cross_order_child = payload.cross_order_child,
        remat_cross_order = payload.cross_order,
        remat_cross_order_direct = payload.cross_order_direct)]

leaf_rule = rule(implementation = _leaf)
dep_rule = rule(implementation = _dep, attrs = {{"leaf": attr.label(mandatory = True)}})
parent_rule = rule(implementation = _parent, attrs = {{"dep": attr.label(mandatory = True)}})
"#
        )
    };
    let defs = workspace.join("defs.bzl");
    fs::write(&defs, definitions(false)).unwrap();
    fs::write(workspace.join("BUILD.bazel"), "load(\":defs.bzl\", \"dep_rule\", \"leaf_rule\", \"parent_rule\")\nleaf_rule(name = \"leaf\")\ndep_rule(name = \"dep\", leaf = \":leaf\")\nparent_rule(name = \"parent\", dep = \":dep\")\n").unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:parent").unwrap(),
        test_configuration(),
    );
    let initial = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    let result_id = ProviderId::new("//:defs.bzl", "ResultInfo").unwrap();
    let result = initial.providers().user(&result_id).unwrap();
    assert_eq!(
        result
            .field("visible")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some(
            format!(
                "{}|nested|a|struct|b,a",
                expected_output_path(key.configuration(), "payload.txt")
            )
            .as_str()
        )
    );
    match result.field("target").unwrap().kind() {
        slug_build_api_v2::AnalysisValueKind::ConfiguredTarget(target) => {
            assert_eq!(target.identity().label().to_string(), "@@//:dep")
        }
        other => panic!("expected target, got {other:?}"),
    }
    match result.field("artifact").unwrap().kind() {
        slug_build_api_v2::AnalysisValueKind::Artifact(
            slug_build_api_v2::AnalysisArtifact::Derived { output, .. },
        ) => assert_eq!(
            output.path(),
            expected_output_path(key.configuration(), "payload.txt")
        ),
        other => panic!("expected artifact, got {other:?}"),
    }
    let depset = |name| match result.field(name).unwrap().kind() {
        slug_build_api_v2::AnalysisValueKind::Depset(value) => value,
        other => panic!("expected depset, got {other:?}"),
    };
    assert!(depset("left").shares_occurrence_with(depset("right")));
    for (child_name, parent_name, direct_name) in [
        (
            "fresh_cross_order_child",
            "fresh_cross_order",
            "fresh_cross_order_direct",
        ),
        (
            "remat_cross_order_child",
            "remat_cross_order",
            "remat_cross_order_direct",
        ),
    ] {
        let child = depset(child_name);
        let parent = depset(parent_name);
        let direct = depset(direct_name);
        assert_eq!(child.order(), slug_build_api_v2::DepsetOrder::Postorder);
        assert_eq!(parent.order(), slug_build_api_v2::DepsetOrder::Default);
        assert!(parent.shares_successors_with(child));
        assert!(
            slug_build_api_v2::AnalysisValue::depset(parent.clone())
                .publication_eq(&slug_build_api_v2::AnalysisValue::depset(direct.clone()))
        );
    }
    assert!(matches!(
        result.field("nested").unwrap().kind(),
        slug_build_api_v2::AnalysisValueKind::Provider(_)
    ));
    assert!(matches!(
        result.field("structure").unwrap().kind(),
        slug_build_api_v2::AnalysisValueKind::Struct(_)
    ));

    fs::write(&defs, definitions(true)).unwrap();
    let reordered = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    fs::write(&defs, definitions(false)).unwrap();
    let restored = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_ne!(initial, reordered);
    assert_eq!(initial, restored);
}

#[tokio::test]
async fn depset_and_structural_key_failures_happen_at_construction() {
    let cases = [
        (
            "toolchain struct key",
            "toolchain = platform_common.ToolchainInfo(value = 'x')\n    value = {struct(value = toolchain): 'bad'}",
            "unhashable type: struct",
        ),
        (
            "toolchain provider key",
            "toolchain = platform_common.ToolchainInfo(value = 'x')\n    value = {KeyInfo(value = toolchain): 'bad'}",
            "unhashable type: provider",
        ),
        (
            "tuple toolchain struct key",
            "toolchain = platform_common.ToolchainInfo(value = 'x')\n    value = {struct(value = (toolchain,)): 'bad'}",
            "unhashable type: struct",
        ),
        (
            "list key",
            "key = ['x']\n    value = {key: 'bad'}",
            "not hashable",
        ),
        (
            "dict key",
            "key = {'x': 1}\n    value = {key: 'bad'}",
            "not hashable",
        ),
        (
            "tuple-list key",
            "key = (['x'],)\n    value = {key: 'bad'}",
            "not hashable",
        ),
        (
            "mutable depset element",
            "value = depset(direct = [['x']])",
            "depset elements must be immutable",
        ),
        (
            "mixed direct type",
            "value = depset(direct = [1, 'x'])",
            "depset elements have incompatible types",
        ),
        (
            "transitive type",
            "value = depset(direct = [1], transitive = [depset(['x'])])",
            "depset elements have incompatible types",
        ),
        (
            "transitive order",
            "value = depset(transitive = [depset(['x'], order = 'postorder')], order = 'preorder')",
            "is incompatible with order",
        ),
        (
            "maximum depth",
            "value = depset([0])\n    for i in range(1, 3501):\n        value = depset(direct = [i], transitive = [value])",
            "depset depth 3501 exceeds limit (3500)",
        ),
    ];
    for (name, body, expected) in cases {
        let workspace = scratch();
        fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
        fs::write(
            workspace.join("defs.bzl"),
            format!("Info = provider()\nKeyInfo = provider()\ndef _impl(ctx):\n    {body}\n    return [Info(value = 'ok')]\nprobe = rule(implementation = _impl)\n"),
        )
        .unwrap();
        fs::write(
            workspace.join("BUILD.bazel"),
            "load(':defs.bzl', 'probe')\nprobe(name = 'probe')\n",
        )
        .unwrap();
        let key = ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:probe").unwrap(),
            test_configuration(),
        );
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let error = analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{name}: {error}");
    }
}

#[tokio::test]
async fn recursive_provider_lowering_rejects_cycles_and_unsupported_values() {
    for (body, expected) in [
        (
            "value = []; value.append(value)",
            "cyclic native projection",
        ),
        ("value = set([1])", "outward set projection is unsupported"),
    ] {
        let workspace = scratch();
        fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
        fs::write(workspace.join("defs.bzl"), format!("Info = provider()\ndef _impl(ctx):\n    {body}\n    return [Info(value = value)]\nprobe = rule(implementation = _impl)\n")).unwrap();
        fs::write(
            workspace.join("BUILD.bazel"),
            "load(\":defs.bzl\", \"probe\")\nprobe(name = \"probe\")\n",
        )
        .unwrap();
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let key = ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:probe").unwrap(),
            test_configuration(),
        );
        let error = analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{error}");
    }

    // Function fields now retain and invoke the original callable in a consumer.
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"Info = provider()
def _impl(ctx):
    return [Info(value = _impl)]
def _consumer(ctx):
    original = ctx.attr.dep[Info].value
    if original(None)[0].value != original:
        fail("provider function did not invoke its original body")
    return []
probe = rule(implementation = _impl)
consumer = rule(implementation = _consumer, attrs = {"dep": attr.label()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl', 'probe', 'consumer')\nprobe(name = 'dep')\nconsumer(name = 'probe', dep = ':dep')\n",
    )
    .unwrap();
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:probe").unwrap(),
        test_configuration(),
    );
    analyze_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        &key,
        None,
        false,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn dependency_artifact_cannot_be_reused_as_the_current_actions_output() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"ArtifactInfo = provider(fields = ["file"])
def _dep(ctx):
    out = ctx.actions.declare_file("dep.txt")
    ctx.actions.write(out, "dep")
    return [ArtifactInfo(file = out)]
def _parent(ctx):
    ctx.actions.write(ctx.attr.dep[ArtifactInfo].file, "overwrite")
    return []
dep = rule(implementation = _dep)
parent = rule(implementation = _parent, attrs = {"dep": attr.label()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl', 'dep', 'parent')\ndep(name = 'dep')\nparent(name = 'parent', dep = ':dep')\n",
    )
    .unwrap();
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:parent").unwrap(),
        test_configuration(),
    );
    let error = analyze_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        &key,
        None,
        false,
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("ctx.actions.write requires a declared file"),
        "{error}"
    );
}

#[tokio::test]
async fn rematerialized_multi_child_depset_preserves_depth_limit() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"DeepInfo = provider(fields = ["value"])
def _dep(ctx):
    value = depset(transitive = [depset([0]), depset([1])])
    for i in range(2, 3500):
        value = depset(direct = [i], transitive = [value])
    return [DeepInfo(value = value)]
def _parent(ctx):
    depset(direct = [3500], transitive = [ctx.attr.dep[DeepInfo].value])
    return []
dep = rule(implementation = _dep)
parent = rule(implementation = _parent, attrs = {"dep": attr.label()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl', 'dep', 'parent')\ndep(name = 'dep')\nparent(name = 'parent', dep = ':dep')\n",
    )
    .unwrap();
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:parent").unwrap(),
        test_configuration(),
    );
    let error = analyze_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        &key,
        None,
        false,
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("depset depth 3501 exceeds limit (3500)"),
        "{error}"
    );
}

#[tokio::test]
async fn ctx_runfiles_preserves_typed_fields_merge_identity_and_default_info_modes() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _impl(ctx):
    out = ctx.actions.declare_file("data.txt")
    ctx.actions.write(out, "data\n")
    empty = ctx.runfiles()
    value = ctx.runfiles(
        files = [out],
        symlinks = {"logical/data.txt": out},
        root_symlinks = {"root-data.txt": out},
    )
    if type(value) != "runfiles":
        fail("expected dedicated runfiles value")
    if empty.merge(value) != value or value.merge(empty) != value:
        fail("empty merge must retain the nonempty runfiles identity")
    if empty.merge_all([value, empty]) != value:
        fail("unique merge_all must retain the nonempty runfiles identity")
    entries = value.symlinks.to_list()
    if len(entries) != 1 or type(entries[0]) != "SymlinkEntry":
        fail("expected typed SymlinkEntry depset")
    if entries[0].path != "logical/data.txt" or entries[0].target_file != out:
        fail("unexpected SymlinkEntry fields")
    duplicate = ctx.runfiles(symlinks = {"logical/data.txt": out})
    duplicate_entries = value.merge(duplicate).symlinks
    if len(duplicate_entries.to_list()) != 2:
        fail("distinct SymlinkEntry occurrences must survive depset deduplication")
    if len(ctx.runfiles(symlinks = duplicate_entries).symlinks.to_list()) != 2:
        fail("SymlinkEntry depset topology must round trip through ctx.runfiles")
    deep = depset([ctx.runfiles(symlinks = {"logical/data.txt": out}).symlinks.to_list()[0]])
    for _ in range(3497):
        fresh = ctx.runfiles(symlinks = {"logical/data.txt": out}).symlinks.to_list()[0]
        deep = depset([fresh], transitive = [deep])
    left_entry = ctx.runfiles(symlinks = {"logical/data.txt": out}).symlinks.to_list()[0]
    right_entry = ctx.runfiles(symlinks = {"logical/data.txt": out}).symlinks.to_list()[0]
    left_branch = depset([left_entry], transitive = [deep])
    right_branch = depset([right_entry], transitive = [deep])
    diamond = depset(transitive = [left_branch, right_branch])
    if len(ctx.runfiles(symlinks = diamond).symlinks.to_list()) != 3500:
        fail("depth-3500 shared SymlinkEntry diamond must round trip")
    return [DefaultInfo(default_runfiles = value, data_runfiles = empty)]

def _bad_collect_data(ctx):
    ctx.runfiles(collect_data = True)

def _bad_collect_default(ctx):
    ctx.runfiles(collect_default = True)

def _bad_skip(ctx):
    ctx.runfiles(skip_conflict_checking = True)

def _bad_files(ctx):
    ctx.runfiles(files = None)

def _bad_path(ctx):
    out = ctx.actions.declare_file("bad.txt")
    ctx.runfiles(symlinks = {"../bad.txt": out})

def _bad_default_info(ctx):
    value = ctx.runfiles()
    return [DefaultInfo(runfiles = value, default_runfiles = value)]

sample = rule(implementation = _impl)
bad_collect_data = rule(implementation = _bad_collect_data)
bad_collect_default = rule(implementation = _bad_collect_default)
bad_skip = rule(implementation = _bad_skip)
bad_files = rule(implementation = _bad_files)
bad_path = rule(implementation = _bad_path)
bad_default_info = rule(implementation = _bad_default_info)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"bad_collect_data\", \"bad_collect_default\", \"bad_default_info\", \"bad_files\", \"bad_path\", \"bad_skip\", \"sample\")\nsample(name = \"sample\")\nbad_collect_data(name = \"bad_collect_data\")\nbad_collect_default(name = \"bad_collect_default\")\nbad_skip(name = \"bad_skip\")\nbad_files(name = \"bad_files\")\nbad_path(name = \"bad_path\")\nbad_default_info(name = \"bad_default_info\")\n",
    )
    .unwrap();

    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:sample").unwrap(),
        test_configuration(),
    );
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let result = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    let info = result.providers().default_info().unwrap();
    assert!(info.files().is_empty());
    let data_path = expected_output_path(key.configuration(), "data.txt");
    assert_eq!(runfiles_paths(info.default_runfiles()), [data_path.clone()]);
    let symlinks = info.default_runfiles().symlinks.to_list();
    assert_eq!(symlinks.len(), 1);
    assert_eq!(symlinks[0].path, "logical/data.txt");
    assert_eq!(symlinks[0].artifact.path().as_ref(), data_path);
    assert_eq!(
        info.default_runfiles().root_symlinks.to_list()[0].path,
        "root-data.txt"
    );
    assert!(info.data_runfiles().is_empty());

    for (target, expected) in [
        ("bad_collect_data", "collect_data and collect_default"),
        ("bad_collect_default", "collect_data and collect_default"),
        ("bad_skip", "skip_conflict_checking is unsupported/deferred"),
        ("bad_files", "expected `list | tuple`"),
        ("bad_path", "must be normalized and relative"),
        ("bad_default_info", "cannot be combined"),
    ] {
        let key = ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
            test_configuration(),
        );
        let error = analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{target}: {error}");
    }
}

#[tokio::test]
async fn default_info_executable_is_narrow_and_requires_an_executable_for_executable_rules() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _implicit(ctx):
    out = ctx.actions.declare_file(ctx.label.name)
    ctx.actions.write(out, "tool\n")
    return [DefaultInfo(executable = out)]

def _explicit(ctx):
    out = ctx.actions.declare_file(ctx.label.name)
    extra = ctx.actions.declare_file(ctx.label.name + ".txt")
    ctx.actions.write(out, "tool\n")
    ctx.actions.write(extra, "extra\n")
    return [DefaultInfo(files = depset([extra]), executable = out)]

def _omitted(ctx):
    return [DefaultInfo()]

def _none(ctx):
    return [DefaultInfo(files = None, executable = None)]

def _wrong_files(ctx):
    out = ctx.actions.declare_file("wrong-files")
    return [DefaultInfo(files = out)]

def _wrong_executable(ctx):
    return [DefaultInfo(executable = "not-a-file")]

def _missing(ctx):
    return [DefaultInfo()]

def _consumer(ctx):
    files_to_run = ctx.attr.dep[DefaultInfo].files_to_run
    if type(files_to_run) != "FilesToRunProvider":
        fail("expected dedicated FilesToRunProvider")
    if files_to_run.executable.path != files_to_run.executable.root.path + "/implicit":
        fail("expected typed executable File")
    if files_to_run.runfiles_manifest.path != files_to_run.executable.root.path + "/implicit.runfiles/MANIFEST":
        fail("expected public runfiles manifest")
    if files_to_run.repo_mapping_manifest.path != files_to_run.executable.root.path + "/implicit.repo_mapping":
        fail("expected repository mapping manifest")
    return [DefaultInfo()]

CarrierBox = provider(fields = {"nested": "nested FilesToRun value"})

def _wrapper(ctx):
    files_to_run = ctx.attr.dep[DefaultInfo].files_to_run
    return [CarrierBox(nested = struct(values = [files_to_run]))]

def _inspect(ctx, nested):
    files_to_run = nested.values[0]
    if files_to_run.executable.path != files_to_run.executable.root.path + "/implicit":
        fail("nested carrier lost executable")
    if files_to_run.runfiles_manifest.path != files_to_run.executable.root.path + "/implicit.runfiles/MANIFEST":
        fail("nested carrier lost complete support")

inspect = subrule(implementation = _inspect)

def _nested_consumer(ctx):
    inspect(ctx.attr.dep[CarrierBox].nested)
    return [DefaultInfo()]

def _predeclared(ctx):
    return [DefaultInfo()]

implicit = rule(implementation = _implicit, executable = True)
explicit = rule(implementation = _explicit, executable = True)
omitted = rule(implementation = _omitted)
none = rule(implementation = _none)
wrong_files = rule(implementation = _wrong_files)
wrong_executable = rule(implementation = _wrong_executable)
missing = rule(implementation = _missing, executable = True)
consumer = rule(implementation = _consumer, attrs = {"dep": attr.label()})
wrapper = rule(implementation = _wrapper, attrs = {"dep": attr.label()})
nested_consumer = rule(
    implementation = _nested_consumer,
    attrs = {"dep": attr.label()},
    subrules = [inspect],
)
predeclared = rule(implementation = _predeclared, attrs = {"out": attr.output()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"consumer\", \"explicit\", \"implicit\", \"missing\", \"nested_consumer\", \"none\", \"omitted\", \"predeclared\", \"wrapper\", \"wrong_executable\", \"wrong_files\")\nimplicit(name = \"implicit\")\nexplicit(name = \"explicit\")\nconsumer(name = \"consumer\", dep = \":implicit\")\nwrapper(name = \"wrapper\", dep = \":implicit\")\nnested_consumer(name = \"nested_consumer\", dep = \":wrapper\")\nomitted(name = \"omitted\")\nnone(name = \"none\")\npredeclared(name = \"predeclared\", out = \"fallback.txt\")\nwrong_files(name = \"wrong_files\")\nwrong_executable(name = \"wrong_executable\")\nmissing(name = \"missing\")\n",
    )
    .unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = |name: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
            typed_action_test_configuration(),
        )
    };

    let implicit = analyze_request(&dice, &workspace, &key("implicit"), None, false)
        .await
        .unwrap();
    let implicit = implicit.providers().default_info().unwrap();
    let path = |relative: &str| expected_output_path(key("implicit").configuration(), relative);
    assert_eq!(default_file_paths(implicit), [path("implicit")]);
    assert_eq!(
        implicit.executable().map(|value| value.path()),
        Some(path("implicit").into())
    );
    assert_eq!(implicit.files_to_run().executable(), implicit.executable());
    assert!(implicit.files_to_run().support.is_some());
    let support = implicit.files_to_run().support.as_ref().unwrap();
    assert_eq!(support.tree.path(), path("implicit.runfiles"));
    assert!(matches!(
        &support.tree,
        slug_build_api_v2::AnalysisArtifact::Derived { output, .. }
            if output.kind() == ActionOutputKind::RunfilesTree
    ));
    assert_eq!(
        support.input_manifest.path(),
        path("implicit.runfiles_manifest")
    );
    assert_eq!(
        support.manifest.as_ref().unwrap().path(),
        path("implicit.runfiles/MANIFEST")
    );
    assert_eq!(
        support.repo_mapping_manifest.as_ref().unwrap().path(),
        path("implicit.repo_mapping")
    );
    assert_eq!(
        runfiles_paths(implicit.default_runfiles()),
        [path("implicit")]
    );
    assert_eq!(runfiles_paths(implicit.data_runfiles()), [path("implicit")]);

    let consumer = analyze_request(&dice, &workspace, &key("consumer"), None, false)
        .await
        .unwrap();
    assert!(consumer.actions().is_empty());
    let nested_consumer = analyze_request(&dice, &workspace, &key("nested_consumer"), None, false)
        .await
        .unwrap();
    assert!(nested_consumer.actions().is_empty());

    let explicit = analyze_request(&dice, &workspace, &key("explicit"), None, false)
        .await
        .unwrap();
    let explicit = explicit.providers().default_info().unwrap();
    assert_eq!(default_file_paths(explicit), [path("explicit.txt")]);
    assert_eq!(
        explicit.executable().map(|value| value.path()),
        Some(path("explicit").into())
    );
    assert_eq!(
        runfiles_paths(explicit.default_runfiles()),
        [path("explicit")]
    );
    assert_eq!(runfiles_paths(explicit.data_runfiles()), [path("explicit")]);

    let implicit_result = analyze_request(&dice, &workspace, &key("implicit"), None, false)
        .await
        .unwrap();
    assert_eq!(
        implicit_result
            .actions()
            .iter()
            .map(|action| action.mnemonic())
            .collect::<Vec<_>>(),
        [
            "FileWrite",
            "RepoMappingManifest",
            "SourceSymlinkManifest",
            "SymlinkTree",
            "RunfilesTree",
        ]
    );
    let support = implicit_result
        .providers()
        .default_info()
        .unwrap()
        .files_to_run()
        .support
        .as_ref()
        .unwrap();
    assert!(implicit_result.actions()[1..].iter().all(|action| {
        std::sync::Arc::ptr_eq(action.runfiles_support_spec().unwrap().support(), support)
    }));

    let omitted = analyze_request(&dice, &workspace, &key("omitted"), None, false)
        .await
        .unwrap();
    let none = analyze_request(&dice, &workspace, &key("none"), None, false)
        .await
        .unwrap();
    assert!(omitted.actions().is_empty() && none.actions().is_empty());
    assert_eq!(
        omitted.providers().default_info(),
        none.providers().default_info()
    );
    let predeclared = analyze_request(&dice, &workspace, &key("predeclared"), None, false)
        .await
        .unwrap();
    assert_eq!(
        default_file_paths(predeclared.providers().default_info().unwrap()),
        [path("fallback.txt")]
    );

    for (target, expected) in [
        (
            "wrong_files",
            "DefaultInfo.files must be the result of depset([...])",
        ),
        (
            "wrong_executable",
            "DefaultInfo.executable must be a declared file",
        ),
    ] {
        let error = analyze_request(&dice, &workspace, &key(target), None, false)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{target}: {error}");
    }

    let error = analyze_request_typed(&dice, &workspace, &key("missing"), None, false)
        .await
        .unwrap_err();
    assert!(matches!(
        error.kind(),
        AnalysisErrorKind::ExecutableRuleMissingExecutable { rule_class }
            if rule_class == "missing"
    ));
    assert_eq!(
        error.to_string(),
        "The rule 'missing' is executable. It needs to create an executable File and pass it as the 'executable' parameter to the DefaultInfo it returns."
    );

    let windows = typed_action_test_configuration_for(
        HostPathFlavor::Windows,
        ActionEnvironmentHostOs::Windows,
    );
    let windows_key = |name: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
            windows.clone(),
        )
    };
    let error = analyze_request_typed(&dice, &workspace, &windows_key("implicit"), None, false)
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("runfiles support is unsupported on Windows"),
        "{error}"
    );
    let omitted = analyze_request(&dice, &workspace, &windows_key("omitted"), None, false)
        .await
        .unwrap();
    assert!(omitted.actions().is_empty());
    assert!(
        omitted
            .providers()
            .default_info()
            .unwrap()
            .files_to_run()
            .support
            .is_none()
    );
}

#[tokio::test]
async fn implicit_rule_outputs_feed_ctx_outputs_actions_and_default_files_in_bazel_order() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _impl(ctx):
    implicit = ctx.outputs.implicit
    unusual = getattr(ctx.outputs, "not-an-identifier")
    ctx.actions.write(implicit, unusual.path)
    return [DefaultInfo()]

def _collision(ctx):
    fail("implementation must not run")

def _no_default(ctx):
    return []

subject = rule(
    implementation = _impl,
    attrs = {"explicit": attr.output_list()},
    outputs = {"implicit": "%{name}.gen", "not-an-identifier": "%{name}.odd"},
    output_to_genfiles = True,
)
collision = rule(
    implementation = _collision,
    attrs = {"implicit": attr.output_list()},
    outputs = {"implicit": "%{name}.gen"},
)
synthesized = rule(implementation = _no_default, attrs = {"explicit": attr.output_list()}, outputs = {"implicit": "%{name}.gen"})
reserved_executable = rule(implementation = _collision, outputs = {"executable": "%{name}.bin"}, executable = True)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"collision\", \"reserved_executable\", \"subject\", \"synthesized\")\nsubject(name = \"subject\", explicit = [\"explicit.out\"])\ncollision(name = \"collision\", implicit = [])\nsynthesized(name = \"synthesized\", explicit = [\"synthesized.out\"])\nreserved_executable(name = \"reserved_executable\")\n",
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = |name: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
            typed_action_test_configuration(),
        )
    };

    let result = analyze_request(&dice, &workspace, &key("subject"), None, false)
        .await
        .unwrap();
    assert_eq!(
        default_file_paths(result.providers().default_info().unwrap()),
        ["subject.gen", "subject.odd", "explicit.out"]
            .map(|path| expected_output_path(key("subject").configuration(), path))
    );
    assert_eq!(result.actions().len(), 1);
    assert_eq!(
        result.actions()[0].outputs()[0].path(),
        expected_output_path(key("subject").configuration(), "subject.gen")
    );
    let error = analyze_request(&dice, &workspace, &key("collision"), None, false)
        .await
        .unwrap_err();
    let collision_error = "multiple outputs with the same key: implicit";
    assert!(error.contains(collision_error), "{error}");
    assert!(!error.contains("implementation must not run"), "{error}");
    let synthesized = analyze_request(&dice, &workspace, &key("synthesized"), None, false)
        .await
        .unwrap();
    assert_eq!(
        default_file_paths(synthesized.providers().default_info().unwrap()),
        ["synthesized.gen", "synthesized.out"]
            .map(|path| expected_output_path(key("synthesized").configuration(), path))
    );
    let reserved_error = "multiple outputs with the same key: executable";
    let error = analyze_request(&dice, &workspace, &key("reserved_executable"), None, false)
        .await
        .unwrap_err();
    assert!(error.contains(reserved_error), "{error}");
    assert!(!error.contains("implementation must not run"), "{error}");
}

#[tokio::test]
async fn executable_default_info_recomputes_and_restores_structural_results() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    let definitions = |explicit_files: bool| {
        let files = explicit_files
            .then_some(
                "    extra = ctx.actions.declare_file(ctx.label.name + \".txt\")\n    ctx.actions.write(extra, \"extra\\n\")\n    runfiles = ctx.runfiles(files = [extra])\n    return [DefaultInfo(files = depset([extra]), default_runfiles = runfiles, executable = out)]",
            )
            .unwrap_or("    return [DefaultInfo(executable = out)]");
        format!(
            "def _impl(ctx):\n    out = ctx.actions.declare_file(ctx.label.name)\n    ctx.actions.write(out, \"tool\\n\")\n{files}\n\nprobe = rule(implementation = _impl, executable = True)\n"
        )
    };
    let defs = workspace.join("defs.bzl");
    fs::write(&defs, definitions(false)).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(\":defs.bzl\", \"probe\")\nprobe(name = \"probe\")\n",
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:probe").unwrap(),
        typed_action_test_configuration(),
    );

    let initial = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    fs::write(&defs, definitions(true)).unwrap();
    let changed = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    fs::write(&defs, definitions(false)).unwrap();
    let restored = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();

    assert_eq!(
        default_file_paths(initial.providers().default_info().unwrap()),
        [expected_output_path(key.configuration(), "probe")]
    );
    assert_eq!(
        default_file_paths(changed.providers().default_info().unwrap()),
        [expected_output_path(key.configuration(), "probe.txt")]
    );
    assert_eq!(
        runfiles_paths(
            &changed
                .providers()
                .default_info()
                .unwrap()
                .default_runfiles()
        ),
        ["probe.txt", "probe"].map(|path| expected_output_path(key.configuration(), path))
    );
    assert_ne!(initial, changed);
    assert_eq!(initial, restored);
    assert_eq!(initial.actions().len(), 5);
    assert_eq!(changed.actions().len(), 6);

    fs::write(
        workspace.join("MODULE.bazel"),
        "module(name = \"renamed_root\")\n",
    )
    .unwrap();
    let mapping_changed = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    let mapping_restored = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_ne!(initial, mapping_changed);
    assert_eq!(initial, mapping_restored);
    assert_eq!(initial.actions()[0], mapping_changed.actions()[0]);
}

#[tokio::test]
async fn runfiles_support_output_conflicts_publish_no_configured_result() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _impl(ctx):
    out = ctx.actions.declare_file(ctx.label.name)
    collision = ctx.actions.declare_file(ctx.label.name + ctx.attr.suffix)
    ctx.actions.write(out, "tool\n")
    ctx.actions.write(collision, "collision\n")
    return [DefaultInfo(executable = out)]

probe = rule(implementation = _impl, executable = True, attrs = {"suffix": attr.string()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "probe")
probe(name = "repo", suffix = ".repo_mapping")
probe(name = "source", suffix = ".runfiles_manifest")
probe(name = "manifest", suffix = ".runfiles/MANIFEST")
probe(name = "tree", suffix = ".runfiles")
probe(name = "clear", suffix = ".unrelated")
"#,
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = |name: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
            typed_action_test_configuration(),
        )
    };

    for (name, path) in [
        ("repo", "repo.repo_mapping"),
        ("source", "source.runfiles_manifest"),
        ("manifest", "manifest.runfiles/MANIFEST"),
        ("tree", "tree.runfiles"),
    ] {
        let error = analyze_request(&dice, &workspace, &key(name), None, false)
            .await
            .unwrap_err();
        assert!(error.contains(path), "{name}: {error}");
    }

    let clear = analyze_request(&dice, &workspace, &key("clear"), None, false)
        .await
        .unwrap();
    assert_eq!(clear.actions().len(), 6);
    assert!(
        clear
            .providers()
            .default_info()
            .unwrap()
            .files_to_run()
            .support
            .is_some()
    );
}

#[tokio::test]
async fn recursive_custom_rules_preserve_provider_identity_dependency_order_and_local_actions() {
    let workspace = scratch();
    for package in ["rules", "leaf", "parent"] {
        fs::create_dir_all(workspace.join(package)).unwrap();
    }
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(workspace.join("rules/BUILD.bazel"), "").unwrap();
    fs::write(
        workspace.join("rules/defs.bzl"),
        r#"LeafInfo = provider(fields = {"value": "leaf target name"})
ParentInfo = provider(fields = {"value": "dependency leaf names in declaration order"})

def _leaf_impl(ctx):
    out = ctx.actions.declare_file(ctx.label.name + ".txt")
    ctx.actions.write(out, ctx.label.name + "\n")
    return [DefaultInfo(files = depset([out])), LeafInfo(value = ctx.label.name)]

def _parent_impl(ctx):
    values = [dep[LeafInfo].value for dep in ctx.attr.deps]
    out = ctx.actions.declare_file("parent.txt")
    ctx.actions.write(out, ",".join(values) + "\n")
    return [DefaultInfo(files = depset([out])), ParentInfo(value = ",".join(values))]

leaf_rule = rule(implementation = _leaf_impl)
parent_rule = rule(implementation = _parent_impl, attrs = {"deps": attr.label_list()})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("leaf/BUILD.bazel"),
        "load(\"//rules:defs.bzl\", \"leaf_rule\")\nleaf_rule(name = \"first\")\nleaf_rule(name = \"second\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("parent/BUILD.bazel"),
        "load(\"//rules:defs.bzl\", \"parent_rule\")\nparent_rule(name = \"parent\", deps = [\"//leaf:second\", \"//leaf:first\"])\n",
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let mut updater = dice.updater_with_data(UserComputationData {
        cycle_detector: Some(analysis_cycle_detector()),
        ..Default::default()
    });
    inject_root_target_inputs(&mut updater, &workspace, root_epoch(&workspace), &[]);
    let mut transaction = updater.commit().await;
    let configuration = test_configuration();
    let outcome = transaction
        .compute(
            &ConfiguredNodeAnalysisKey::new(
                NormalizedAbsolutePath::new(workspace.clone()).unwrap(),
                ConfiguredTargetKey::new(
                    CanonicalLabel::parse("@@//parent:parent").unwrap(),
                    configuration.clone(),
                ),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let AnalysisPreparationOutcome::Complete(result) = outcome else {
        panic!("configured target analysis retained Needs");
    };
    let result = result.as_ref().as_ref().unwrap();

    let dependencies = result
        .configured_dependencies()
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        &dependencies[..2],
        &[
            ConfiguredTargetKey::new(
                CanonicalLabel::parse("@@//leaf:second").unwrap(),
                configuration.clone(),
            ),
            ConfiguredTargetKey::new(
                CanonicalLabel::parse("@@//leaf:first").unwrap(),
                configuration.clone(),
            ),
        ]
    );
    assert_eq!(
        dependencies[2].label().to_string(),
        "@@//.slug_test_host:host"
    );
    assert!(matches!(
        result.edges()[0].kind(),
        slug_analysis_v2::ConfiguredEdgeKind::Attribute {
            attribute,
            index: 0,
            hidden: false,
            dependency: ConfiguredAttributeDependency::Target,
        } if attribute == "deps"
    ));
    assert!(matches!(
        result.edges()[1].kind(),
        slug_analysis_v2::ConfiguredEdgeKind::Attribute {
            attribute,
            index: 1,
            hidden: false,
            dependency: ConfiguredAttributeDependency::Target,
        } if attribute == "deps"
    ));
    let parent_id = ProviderId::new("//rules:defs.bzl", "ParentInfo").unwrap();
    assert_eq!(
        result
            .providers()
            .user(&parent_id)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some("second,first")
    );
    let parent_path = expected_output_path(&configuration, "parent/parent.txt");
    assert_eq!(result.declared_outputs(), [parent_path.clone()]);
    assert_eq!(
        default_file_paths(result.providers().default_info().unwrap()),
        [parent_path.clone()]
    );
    assert_eq!(result.actions().len(), 1);
    assert_eq!(result.actions()[0].outputs()[0].path(), parent_path);
    assert_eq!(
        result.actions()[0].kind(),
        &ActionKind::Write {
            content: "second,first\n".to_owned(),
            is_executable: false,
        }
    );

    let outcome = transaction
        .compute(
            &ConfiguredNodeAnalysisKey::new(
                NormalizedAbsolutePath::new(workspace.clone()).unwrap(),
                ConfiguredTargetKey::new(
                    CanonicalLabel::parse("@@//leaf:second").unwrap(),
                    configuration,
                ),
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let AnalysisPreparationOutcome::Complete(leaf) = outcome else {
        panic!("configured target analysis retained Needs");
    };
    let leaf = leaf.as_ref().as_ref().unwrap();
    let leaf_id = ProviderId::new("//rules:defs.bzl", "LeafInfo").unwrap();
    assert_eq!(
        leaf.providers()
            .user(&leaf_id)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some("second")
    );
    assert_eq!(leaf.actions().len(), 1);
    assert_eq!(
        leaf.actions()[0].outputs()[0].path(),
        expected_output_path(
            leaf.configured_target_key().unwrap().configuration(),
            "leaf/second.txt"
        )
    );
}

fn write_spawn_envelope_fixture(workspace: &PathBuf) -> PathBuf {
    let package = workspace.join("pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        package.join("defs.bzl"),
        r#"def _mutate(ctx, args):
    if args.add("from-subrule") != args:
        fail("Args.add must return the same object")

mutate = subrule(implementation = _mutate)

def _impl(ctx):
    source = ctx.actions.declare_file("source.tool")
    first = ctx.actions.declare_file("first.out")
    second = ctx.actions.declare_file("second.out")
    later = ctx.actions.declare_file("later.out")
    shell = ctx.actions.declare_file("shell.out")
    shell_empty = ctx.actions.declare_file("shell-empty.out")
    link = ctx.actions.declare_file("linked.out")
    ctx.actions.write(source, "tool", is_executable = True)
    args = ctx.actions.args()
    if args.add("first") != args:
        fail("one-position Args.add did not chain")
    args.add("--number", 7, format = "n=%s")
    args.add("--file", source, format = "f=%s%%")
    args.add(source.basename)
    args.add(source.dirname)
    args.add(source.path)
    args.add(source.short_path)
    mutate(args)
    requirements = {"requires-network": "explicit", "ordinary-key": "discarded"}
    environment = {"K": "V"}
    arguments = ["head", args, "literal/looks/like/a/path"]
    ctx.actions.run(
        outputs = [first, second],
        executable = source,
        arguments = arguments,
        inputs = [source],
        tools = [depset([source])],
        env = environment,
        mnemonic = "Compile",
        progress_message = "first snapshot",
        use_default_shell_env = True,
        unused_inputs_list = source,
        execution_requirements = requirements,
        input_manifests = ["ignored", struct(value = "also ignored")],
        exec_group = None,
        shadowed_action = None,
        resource_set = None,
        toolchain = None,
    )
    requirements["requires-network"] = "late"
    environment["K"] = "late"
    arguments.append("late-list")
    args.add("late")
    ctx.actions.run(
        outputs = [later],
        executable = "tools/../tools/runner",
        arguments = [args],
        env = {"ONLY": "action"},
    )
    empty = ctx.actions.args()
    ctx.actions.run_shell(
        outputs = [shell],
        command = "echo shell",
        arguments = [empty],
        inputs = [source],
        env = None,
        execution_requirements = None,
        input_manifests = None,
        exec_group = None,
        shadowed_action = None,
        resource_set = None,
        toolchain = None,
    )
    ctx.actions.run_shell(outputs = [shell_empty], command = "echo empty")
    ctx.actions.symlink(
        output = link,
        target_file = source,
        is_executable = True,
        progress_message = "link source",
    )
    return [DefaultInfo(files = depset([first, second, later, shell, shell_empty, link]))]

subject = rule(implementation = _impl, subrules = [mutate])
"#,
    )
    .unwrap();
    fs::write(
        package.join("BUILD.bazel"),
        "load(':defs.bzl', 'subject')\nsubject(name = 'subject', tags = ['no-cache', 'requires-network', 'no-cache', 'ordinary-tag'])\n",
    )
    .unwrap();

    package
}

#[tokio::test]
async fn args_run_and_symlink_snapshot_through_the_generic_action_sink() {
    let workspace = scratch();
    let package = write_spawn_envelope_fixture(&workspace);

    let result = analyze_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//pkg:subject").unwrap(),
            typed_action_test_configuration(),
        ),
        None,
        false,
    )
    .await
    .unwrap();

    assert_eq!(result.actions().len(), 6);
    assert!(matches!(
        result.actions()[0].kind(),
        ActionKind::Write { .. }
    ));
    let first = result.actions()[1].spawn_spec().unwrap();
    assert!(matches!(
        first.invocation(),
        RetainedSpawnInvocation::Executable(SpawnExecutable::Artifact(_))
    ));
    let configuration = result.configured_target_key().unwrap().configuration();
    let tool = expected_output_path(configuration, "pkg/source.tool");
    let tool_dir = expected_output_path(configuration, "pkg");
    let formatted_tool = format!("f={tool}%");
    assert_eq!(
        first.render_argv().unwrap(),
        [
            tool.as_str(),
            "head",
            "first",
            "--number",
            "n=7",
            "--file",
            formatted_tool.as_str(),
            "source.tool",
            tool_dir.as_str(),
            tool.as_str(),
            "pkg/source.tool",
            "from-subrule",
            "literal/looks/like/a/path",
        ]
    );
    assert_eq!(
        first
            .outputs()
            .iter()
            .map(|output| output.path())
            .collect::<Vec<_>>(),
        ["pkg/first.out", "pkg/second.out"].map(|path| expected_output_path(
            result.configured_target_key().unwrap().configuration(),
            path
        ))
    );
    assert_eq!(first.inputs().sources().len(), 1);
    assert!(matches!(
        first.inputs().sources()[0],
        ArtifactInputSource::Direct(_)
    ));
    assert!(matches!(
        first.tools().sources()[0],
        ArtifactInputSource::Depset(_)
    ));
    assert_eq!(first.environment().fixed().get("K"), Some("V"));
    assert_eq!(first.mnemonic(), "Compile");
    assert_eq!(first.progress_message(), Some("first snapshot"));
    assert_eq!(
        first
            .unused_inputs_list()
            .map(|artifact| artifact.path().into_owned()),
        Some(tool)
    );
    assert_eq!(
        first.execution_requirements().iter().collect::<Vec<_>>(),
        [("no-cache", ""), ("requires-network", "explicit")]
    );

    let later = result.actions()[2].spawn_spec().unwrap();
    assert!(matches!(
        later.invocation(),
        RetainedSpawnInvocation::Executable(SpawnExecutable::Path(path))
            if path.as_str() == "tools/runner"
    ));
    assert_eq!(
        later.render_argv().unwrap().last().map(String::as_str),
        Some("late")
    );
    assert_eq!(later.environment().fixed().get("ONLY"), Some("action"));
    assert_eq!(later.environment().fixed().iter().len(), 1);

    let shell = result.actions()[3].spawn_spec().unwrap();
    assert!(matches!(
        shell.invocation(),
        RetainedSpawnInvocation::Shell {
            shell_executable,
            command,
            pad_dollar_zero: true,
        } if shell_executable == "/bin/bash" && command == "echo shell"
    ));
    assert_eq!(
        shell.render_argv().unwrap(),
        ["/bin/bash", "-c", "echo shell", ""]
    );

    let shell_empty = result.actions()[4].spawn_spec().unwrap();
    assert!(matches!(
        shell_empty.invocation(),
        RetainedSpawnInvocation::Shell {
            shell_executable,
            command,
            pad_dollar_zero: false,
        } if shell_executable == "/bin/bash" && command == "echo empty"
    ));
    assert_eq!(
        shell_empty.render_argv().unwrap(),
        ["/bin/bash", "-c", "echo empty"]
    );

    let link = result.actions()[5].symlink_spec().unwrap();
    assert_eq!(link.progress_message(), Some("link source"));
    assert!(matches!(
        link.target(),
        SymlinkTarget::Artifact {
            require_executable: true,
            use_exec_root_for_source: false,
            ..
        }
    ));

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//pkg:subject").unwrap(),
        typed_action_test_configuration(),
    );
    let warm = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(result.actions()[1], warm.actions()[1]);
    let warm_again = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(warm.actions()[1], warm_again.actions()[1]);
    let definitions = package.join("defs.bzl");
    let original = fs::read_to_string(&definitions).unwrap();
    let changed = original.replace(
        "tools = [depset([source])],",
        "tools = [depset([source]), depset([source])],",
    );
    assert_ne!(original, changed);
    fs::write(&definitions, changed).unwrap();
    let topology_changed = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_ne!(result.actions()[1], topology_changed.actions()[1]);
    fs::write(&definitions, original).unwrap();
    let restored = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(result.actions()[1], restored.actions()[1]);
}

#[tokio::test]
async fn configured_run_shell_rejects_non_linux_selected_platforms() {
    let workspace = scratch();
    write_spawn_envelope_fixture(&workspace);
    let dice = Dice::builder().build(DetectCycles::Enabled);
    for host_os in [
        ActionEnvironmentHostOs::Macos,
        ActionEnvironmentHostOs::Unknown,
    ] {
        let error = analyze_request(
            &dice,
            &workspace,
            &ConfiguredTargetKey::new(
                CanonicalLabel::parse("@@//pkg:subject").unwrap(),
                typed_action_test_configuration_for(HostPathFlavor::Unix, host_os),
            ),
            None,
            false,
        )
        .await
        .unwrap_err();
        assert!(
            error.contains("selected Linux execution platform"),
            "{host_os:?}: {error}"
        );
    }
}

#[tokio::test]
async fn spawn_executable_provenance_is_scope_local_and_container_sensitive() {
    let workspace = scratch();
    let package = workspace.join("pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        package.join("defs.bzl"),
        r#"def _tool(ctx):
    out = ctx.actions.declare_file(ctx.label.name)
    ctx.actions.write(out, "tool", is_executable = True)
    return [DefaultInfo(executable = out)]

tool = rule(implementation = _tool, executable = True)

def _empty(ctx):
    return [DefaultInfo()]

empty = rule(implementation = _empty)

def _source(ctx, **kwargs):
    return kwargs["_exec"].executable

source = subrule(
    implementation = _source,
    attrs = {"_exec": attr.label(default = "//pkg:tool_b", cfg = "exec", executable = True)},
)

def _nested(ctx, foreign, **kwargs):
    out = ctx.actions.declare_file("nested.out")
    ctx.actions.run(
        outputs = [out],
        executable = foreign,
        tools = [depset([kwargs["_exec"].executable])],
    )
    return out

nested = subrule(
    implementation = _nested,
    attrs = {"_exec": attr.label(default = "//pkg:tool_a", cfg = "exec", executable = True)},
)

def _positive(ctx):
    foreign = source()
    nested_out = nested(foreign)
    root_out = ctx.actions.declare_file("root.out")
    ctx.actions.run(outputs = [root_out], executable = foreign)
    return [DefaultInfo(files = depset([nested_out, root_out]))]

positive = rule(implementation = _positive, subrules = [source, nested])

def _top(ctx, **kwargs):
    out = ctx.actions.declare_file("top.out")
    ctx.actions.run(outputs = [out], executable = "runner", tools = depset([kwargs["_exec"].executable]))

def _direct(ctx, **kwargs):
    out = ctx.actions.declare_file("direct.out")
    ctx.actions.run(outputs = [out], executable = kwargs["_exec"].executable)

def _list(ctx, **kwargs):
    out = ctx.actions.declare_file("list.out")
    ctx.actions.run(outputs = [out], executable = "runner", tools = [kwargs["_exec"].executable])

def _provider(ctx, **kwargs):
    out = ctx.actions.declare_file("provider.out")
    ctx.actions.run(outputs = [out], executable = "runner", tools = [kwargs["_exec"]])
    return out

def _provider_exec(ctx, **kwargs):
    out = ctx.actions.declare_file("provider-exec.out")
    ctx.actions.run(outputs = [out], executable = kwargs["_exec"])
    return out

top = subrule(implementation = _top, attrs = {"_exec": attr.label(default = "//pkg:tool_a", cfg = "exec", executable = True)})
direct = subrule(implementation = _direct, attrs = {"_exec": attr.label(default = "//pkg:tool_a", cfg = "exec", executable = True)})
listed = subrule(implementation = _list, attrs = {"_exec": attr.label(default = "//pkg:tool_a", cfg = "exec", executable = True)})
provider = subrule(implementation = _provider, attrs = {"_exec": attr.label(default = "//pkg:tool_a", cfg = "exec", executable = True)})
provider_exec = subrule(implementation = _provider_exec, attrs = {"_exec": attr.label(default = "//pkg:tool_a", cfg = "exec", executable = True)})

def _top_subject(ctx): top(); return []
def _direct_subject(ctx): direct(); return []
def _list_subject(ctx): listed(); return []
def _provider_subject(ctx): return [DefaultInfo(files = depset([provider()]))]
def _provider_exec_subject(ctx): return [DefaultInfo(files = depset([provider_exec()]))]
top_subject = rule(implementation = _top_subject, subrules = [top])
direct_subject = rule(implementation = _direct_subject, subrules = [direct])
list_subject = rule(implementation = _list_subject, subrules = [listed])
provider_subject = rule(implementation = _provider_subject, subrules = [provider])
provider_exec_subject = rule(implementation = _provider_exec_subject, subrules = [provider_exec])

def _root_subject(ctx):
    provider = ctx.attr._exec[DefaultInfo].files_to_run
    executable = provider.executable
    outputs = [ctx.actions.declare_file("root-%d.out" % i) for i in range(6)]
    ctx.actions.run(outputs = [outputs[0]], executable = executable)
    ctx.actions.run(outputs = [outputs[1]], executable = provider)
    ctx.actions.run(outputs = [outputs[2]], executable = "runner", tools = [executable])
    ctx.actions.run(outputs = [outputs[3]], executable = "runner", tools = [provider])
    ctx.actions.run(outputs = [outputs[4]], executable = "runner", tools = depset([executable]))
    ctx.actions.run(outputs = [outputs[5]], executable = "runner", tools = [depset([executable])])
    return [DefaultInfo(files = depset(outputs))]

root_subject = rule(
    implementation = _root_subject,
    attrs = {"_exec": attr.label(default = configuration_field(fragment = "cpp", name = "fdo_profile"), cfg = "exec", executable = True)},
)

def _missing_provider_exec(ctx):
    out = ctx.actions.declare_file("missing-provider-exec.out")
    ctx.actions.run(outputs = [out], executable = ctx.attr.dep[DefaultInfo].files_to_run)
    return [DefaultInfo(files = depset([out]))]

missing_provider_exec = rule(
    implementation = _missing_provider_exec,
    attrs = {"dep": attr.label()},
)
"#,
    )
    .unwrap();
    fs::write(
        package.join("BUILD.bazel"),
        r#"load(':defs.bzl', 'direct_subject', 'empty', 'list_subject', 'missing_provider_exec', 'positive', 'provider_exec_subject', 'provider_subject', 'root_subject', 'tool', 'top_subject')
tool(name = 'tool_a')
tool(name = 'tool_b')
empty(name = 'empty')
positive(name = 'positive')
top_subject(name = 'top')
direct_subject(name = 'direct')
list_subject(name = 'list')
provider_subject(name = 'provider')
provider_exec_subject(name = 'provider_exec')
root_subject(name = 'root')
missing_provider_exec(name = 'missing_provider_exec', dep = ':empty')
"#,
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let base = typed_action_test_configuration()
        .slug_configuration()
        .unwrap()
        .clone();
    let overlay: CommandConfigurationOverlay = vec![CommandConfigurationOccurrence::native(
        NativeCommandOption::FdoProfile,
        Some("//pkg:tool_a"),
        false,
    )]
    .into();
    let configuration = ConfigurationKey::from_slug(
        base.with_command_configuration(base.starlark_options().clone(), &overlay)
            .unwrap(),
    );
    let key = |target: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//pkg:{target}")).unwrap(),
            configuration.clone(),
        )
    };
    let positive = analyze_request(&dice, &workspace, &key("positive"), None, false)
        .await
        .unwrap();
    assert_eq!(positive.actions().len(), 2);
    assert!(matches!(
        positive.actions()[0]
            .spawn_spec()
            .unwrap()
            .tools()
            .sources()[0],
        ArtifactInputSource::Depset(_)
    ));
    for target in ["top", "direct", "list"] {
        let error = analyze_request(&dice, &workspace, &key(target), None, false)
            .await
            .unwrap_err();
        assert!(
            error.contains("expected FilesToRunProvider, got File"),
            "{target}: {error}"
        );
    }
    let provider = analyze_request(&dice, &workspace, &key("provider"), None, false)
        .await
        .unwrap();
    assert_eq!(provider.actions().len(), 1);
    assert!(matches!(
        provider.actions()[0]
            .spawn_spec()
            .unwrap()
            .tools()
            .sources(),
        [ArtifactInputSource::FilesToRun(_)]
    ));
    let provider_exec = analyze_request(&dice, &workspace, &key("provider_exec"), None, false)
        .await
        .unwrap();
    assert_eq!(provider_exec.actions().len(), 1);
    assert!(matches!(
        provider_exec.actions()[0]
            .spawn_spec()
            .unwrap()
            .invocation(),
        RetainedSpawnInvocation::Executable(SpawnExecutable::FilesToRun(_))
    ));
    let missing_provider_exec = analyze_request(
        &dice,
        &workspace,
        &key("missing_provider_exec"),
        None,
        false,
    )
    .await
    .unwrap_err();
    assert!(
        missing_provider_exec.contains("FilesToRunProvider has no executable"),
        "{missing_provider_exec}"
    );

    let root = analyze_request(&dice, &workspace, &key("root"), None, false)
        .await
        .unwrap();
    assert_eq!(root.actions().len(), 6);
    for index in [0, 1] {
        assert!(matches!(
            root.actions()[index].spawn_spec().unwrap().invocation(),
            RetainedSpawnInvocation::Executable(SpawnExecutable::FilesToRun(_))
        ));
    }
    assert!(matches!(
        root.actions()[2].spawn_spec().unwrap().tools().sources(),
        [
            ArtifactInputSource::Direct(_),
            ArtifactInputSource::FilesToRun(_)
        ]
    ));
    assert!(matches!(
        root.actions()[3].spawn_spec().unwrap().tools().sources(),
        [ArtifactInputSource::FilesToRun(_)]
    ));
    assert!(matches!(
        root.actions()[4].spawn_spec().unwrap().tools().sources(),
        [
            ArtifactInputSource::Depset(_),
            ArtifactInputSource::FilesToRun(_)
        ]
    ));
    assert!(matches!(
        root.actions()[5].spawn_spec().unwrap().tools().sources(),
        [ArtifactInputSource::Depset(_)]
    ));
    let mut provider_tool_paths = Vec::new();
    root.actions()[3]
        .spawn_spec()
        .unwrap()
        .tools()
        .visit(|artifact| provider_tool_paths.push(artifact.path().into_owned()))
        .unwrap();
    let tool_configuration = root
        .configured_dependencies()
        .find(|dependency| dependency.label().to_string() == "@@//pkg:tool_a")
        .unwrap()
        .configuration();
    assert_eq!(
        provider_tool_paths,
        ["pkg/tool_a", "pkg/tool_a.runfiles"]
            .map(|path| expected_output_path(tool_configuration, path))
    );

    let warm = analyze_request(&dice, &workspace, &key("root"), None, false)
        .await
        .unwrap();
    assert_eq!(root, warm);
    let definitions = package.join("defs.bzl");
    let original = fs::read_to_string(&definitions).unwrap();
    let changed = original.replace("tools = [provider])", "tools = [provider, provider])");
    assert_ne!(original, changed);
    fs::write(&definitions, changed).unwrap();
    let topology_changed = analyze_request(&dice, &workspace, &key("root"), None, false)
        .await
        .unwrap();
    assert_ne!(root.actions()[3], topology_changed.actions()[3]);
    fs::write(&definitions, original).unwrap();
    let restored = analyze_request(&dice, &workspace, &key("root"), None, false)
        .await
        .unwrap();
    assert_eq!(root, restored);
}

#[tokio::test]
async fn spawn_deferred_and_invalid_fields_fail_closed() {
    let workspace = scratch();
    let package = workspace.join("pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        package.join("defs.bzl"),
        r#"Info = provider()

def _resource(os_name, input_count): return {}

def _impl(ctx):
    out = ctx.actions.declare_file("out")
    mode = ctx.attr.mode
    if mode == "arguments_none":
        ctx.actions.run(outputs = [out], executable = "tool", arguments = None)
    elif mode == "inputs_none":
        ctx.actions.run(outputs = [out], executable = "tool", inputs = None)
    elif mode == "tools_none":
        ctx.actions.run(outputs = [out], executable = "tool", tools = None)
    elif mode == "shell_list":
        ctx.actions.run_shell(outputs = [out], command = ["echo", "bad"])
    elif mode == "shell_too_long":
        ctx.actions.run_shell(outputs = [out], command = "x" * 64001)
    elif mode == "resource_dict":
        ctx.actions.run(outputs = [out], executable = "tool", resource_set = {})
    elif mode == "resource_callable":
        ctx.actions.run(outputs = [out], executable = "tool", resource_set = _resource)
    elif mode == "exec_group":
        ctx.actions.run(outputs = [out], executable = "tool", exec_group = "named")
    elif mode == "toolchain":
        ctx.actions.run(outputs = [out], executable = "tool", toolchain = "//pkg:type")
    elif mode == "shadow":
        ctx.actions.run(outputs = [out], executable = "tool", shadowed_action = "action")
    elif mode == "manifests":
        ctx.actions.run(outputs = [out], executable = "tool", input_manifests = "not-a-sequence")
    elif mode == "unused":
        ctx.actions.run(outputs = [out], executable = "tool", unused_inputs_list = "not-a-file")
    elif mode == "run_precedence":
        ctx.actions.run(outputs = "not-a-sequence", inputs = None, executable = 1)
    elif mode == "shell_precedence":
        ctx.actions.run_shell(outputs = [out], inputs = None, command = 1)
    elif mode == "executable_provider_precedence":
        ctx.actions.run(outputs = [out], executable = Info(), tools = None)
    return []

probe = rule(implementation = _impl, attrs = {"mode": attr.string()})
"#,
    )
    .unwrap();
    let modes = [
        "arguments_none",
        "inputs_none",
        "tools_none",
        "shell_list",
        "shell_too_long",
        "resource_dict",
        "resource_callable",
        "exec_group",
        "toolchain",
        "shadow",
        "manifests",
        "unused",
        "run_precedence",
        "shell_precedence",
        "executable_provider_precedence",
    ];
    fs::write(
        package.join("BUILD.bazel"),
        format!(
            "load(':defs.bzl', 'probe')\n{}",
            modes
                .iter()
                .map(|mode| format!("probe(name = '{mode}', mode = '{mode}')"))
                .collect::<Vec<_>>()
                .join("\n")
        ),
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    for (mode, expected) in [
        ("arguments_none", "arguments must be a sequence"),
        ("inputs_none", "inputs must be a sequence or depset"),
        ("tools_none", "tools must be a sequence or depset"),
        ("shell_list", "command must be a string"),
        ("shell_too_long", "deferred long-command helper script"),
        ("resource_dict", "resource_set"),
        ("exec_group", "unknown execution group 'named'"),
        ("shadow", "shadowed_action is not supported"),
        ("manifests", "input_manifests must be a sequence"),
        ("unused", "unused_inputs_list must be a File or None"),
        ("run_precedence", "outputs must be a sequence"),
        ("shell_precedence", "inputs must be a sequence or depset"),
        (
            "executable_provider_precedence",
            "executable must be a File, string, or FilesToRunProvider",
        ),
    ] {
        let error = analyze_request(
            &dice,
            &workspace,
            &ConfiguredTargetKey::new(
                CanonicalLabel::parse(&format!("@@//pkg:{mode}")).unwrap(),
                typed_action_test_configuration(),
            ),
            None,
            false,
        )
        .await
        .unwrap_err();
        assert!(error.contains(expected), "{mode}: {error}");
    }
    let valid = analyze_request(
        &dice,
        &workspace,
        &ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//pkg:resource_callable").unwrap(),
            typed_action_test_configuration(),
        ),
        None,
        false,
    )
    .await
    .unwrap();
    assert!(
        valid.actions()[0]
            .spawn_spec()
            .unwrap()
            .resource_set()
            .is_some()
    );
}

#[tokio::test]
async fn spawn_omitted_and_explicit_none_defaults_publish_equally() {
    let workspace = scratch();
    let package = workspace.join("pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        package.join("defs.bzl"),
        r#"def _impl(ctx):
    out = ctx.actions.declare_file("out")
    if ctx.attr.explicit:
        ctx.actions.run(
            outputs = [out],
            executable = "",
            unused_inputs_list = None,
            mnemonic = None,
            progress_message = None,
            env = None,
            execution_requirements = None,
            input_manifests = None,
            exec_group = None,
            shadowed_action = None,
            resource_set = None,
            toolchain = None,
        )
    else:
        ctx.actions.run(outputs = [out], executable = "")
    return [DefaultInfo(files = depset([out]))]

probe = rule(implementation = _impl, attrs = {"explicit": attr.bool()})
"#,
    )
    .unwrap();
    fs::write(
        package.join("BUILD.bazel"),
        "load(':defs.bzl', 'probe')\nprobe(name = 'omitted', explicit = False)\nprobe(name = 'explicit', explicit = True)\n",
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = |target: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//pkg:{target}")).unwrap(),
            typed_action_test_configuration(),
        )
    };
    let omitted = analyze_request(&dice, &workspace, &key("omitted"), None, false)
        .await
        .unwrap();
    let explicit = analyze_request(&dice, &workspace, &key("explicit"), None, false)
        .await
        .unwrap();
    let omitted_spec: &ActionSpec = &omitted.actions()[0];
    let explicit_spec: &ActionSpec = &explicit.actions()[0];
    assert_eq!(omitted_spec, explicit_spec);
    assert!(matches!(
        omitted_spec.spawn_spec().unwrap().invocation(),
        RetainedSpawnInvocation::Executable(SpawnExecutable::Path(path)) if path.as_str().is_empty()
    ));
}

#[tokio::test]
async fn vector_args_param_policy_and_args_write_use_one_generic_recipe() {
    let workspace = scratch();
    let package = workspace.join("pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        package.join("defs.bzl"),
        r#"def _impl(ctx):
    source = ctx.attr.src[DefaultInfo].files.to_list()[0]
    tool = ctx.actions.declare_file("tool")
    first = ctx.actions.declare_file("first.out")
    second = ctx.actions.declare_file("second.out")
    params = ctx.actions.declare_file("args.params")
    ctx.actions.write(tool, "tool", is_executable = True)
    values = ["a", "b", "a"]
    args = ctx.actions.args()
    args.add("scalar")
    if args.add_all("--all", values, format_each = "v=%s%%", before_each = "-B", uniquify = True, terminate_with = "--end") != args:
        fail("add_all must chain")
    values.append("late-list")
    args.add_all((source,))
    if args.add_joined("--files", depset([tool]), join_with = ":", format_each = "p=%s", format_joined = "[%s]", expand_directories = False) != args:
        fail("add_joined must chain")
    args.add_joined("--empty", [], join_with = ",", omit_if_empty = False)
    if args.use_param_file("--params=%s", use_always = True) != args:
        fail("use_param_file must chain")
    if args.set_param_file_format("flag_per_line") != args:
        fail("set_param_file_format must chain")
    ctx.actions.run(outputs = [first], executable = tool, arguments = ["head", args])
    args.add_all(["late-action"])
    args.use_param_file("@%s", use_always = False)
    ctx.actions.run(outputs = [second], executable = tool, arguments = [args])
    ctx.actions.write(output = params, content = args, is_executable = True)
    return [DefaultInfo(files = depset([first, second, params]))]

subject = rule(implementation = _impl, attrs = {"src": attr.label(allow_files = True)})
"#,
    )
    .unwrap();
    fs::write(
        package.join("BUILD.bazel"),
        "load(':defs.bzl', 'subject')\nsubject(name = 'subject', src = 'source.txt')\n",
    )
    .unwrap();
    fs::write(package.join("source.txt"), "source").unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//pkg:subject").unwrap(),
        typed_action_test_configuration(),
    );
    let result = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();

    assert_eq!(result.actions().len(), 4);
    let first = result.actions()[1].spawn_spec().unwrap();
    let tool_path = expected_output_path(key.configuration(), "pkg/tool");
    assert_eq!(
        first.render_argv().unwrap(),
        [
            tool_path.clone(),
            "head".to_owned(),
            "scalar".to_owned(),
            "--all=-B v=a% -B v=b% --end".to_owned(),
            "pkg/source.txt".to_owned(),
            format!("--files=[p={tool_path}]"),
            "--empty=".to_owned(),
        ]
    );
    assert!(
        !first
            .render_argv()
            .unwrap()
            .iter()
            .any(|value| value == "late-list")
    );
    assert!(
        !first
            .render_argv()
            .unwrap()
            .iter()
            .any(|value| value == "late-action")
    );
    let RetainedCommandLineSegment::ArgsSnapshot(first_args) = &first.command_line().segments()[1]
    else {
        panic!("second command-line segment must retain Args")
    };
    assert_eq!(
        first_args.param_file().unwrap().flag_format(),
        "--params=%s"
    );
    assert!(first_args.param_file().unwrap().use_always());

    let second = result.actions()[2].spawn_spec().unwrap();
    assert_eq!(
        second.render_argv().unwrap().last().map(String::as_str),
        Some("late-action")
    );
    let RetainedCommandLineSegment::ArgsSnapshot(second_args) =
        &second.command_line().segments()[0]
    else {
        panic!("command-line segment must retain Args")
    };
    assert_eq!(second_args.param_file().unwrap().flag_format(), "@%s");
    assert!(!second_args.param_file().unwrap().use_always());

    let write = result.actions()[3].args_write_spec().unwrap();
    assert!(write.is_executable());
    assert_eq!(
        write.render_content().unwrap(),
        format!(
            "scalar\n--all=-B v=a% -B v=b% --end\npkg/source.txt\n--files=[p={tool_path}]\n--empty=\nlate-action\n"
        )
    );
    let warm = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(result.actions(), warm.actions());

    let separate = analyze_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        &key,
        None,
        false,
    )
    .await
    .unwrap();
    let a1_spec: &ActionSpec = &result.actions()[1];
    let a2_spec: &ActionSpec = &separate.actions()[1];
    let a1 = Arc::new(a1_spec.clone());
    let a2 = Arc::new(a2_spec.clone());
    assert!(!Arc::ptr_eq(&a1, &a2));
    assert_eq!(a1, a2);
    let b_spec: &ActionSpec = &result.actions()[2];
    let b = Arc::new(b_spec.clone());
    let a3 = a1.clone();
    let a4 = a2.clone();
    let cutoff_dice = Dice::builder().build(DetectCycles::Enabled);
    let evaluations = Arc::new(AtomicUsize::new(0));
    let parent = ArgsActionParentKey {
        evaluations: evaluations.clone(),
    };
    for (value, expected_evaluations) in [(a1, 1), (a2, 1), (b, 2), (a3, 3), (a4, 3)] {
        let mut updater = cutoff_dice.updater();
        updater
            .changed_to(vec![(ArgsActionInputKey, value)])
            .unwrap();
        let mut transaction = updater.commit().await;
        transaction.compute(&parent).await.unwrap();
        assert_eq!(evaluations.load(Ordering::SeqCst), expected_evaluations);
    }
}

#[tokio::test]
async fn scalar_args_reject_vector_and_invalid_format_before_action_publication() {
    let workspace = scratch();
    let package = workspace.join("pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        package.join("defs.bzl"),
        r#"def _vector(ctx):
    ctx.actions.args().add(["not", "scalar"])
    return []

def _format(ctx):
    ctx.actions.args().add("value", format = "%s:%s")
    return []

def _get_crate_root_path(value):
    return value

def _deferred(value):
    fail("consumer-only deliberate failure")

def _bad_args(ctx):
    args = ctx.actions.args()
    mode = ctx.attr.mode
    if mode == "source_order":
        args.add_all(1, map_each = _get_crate_root_path)
    elif mode == "name_order":
        args.add_all(1, [], map_each = _get_crate_root_path)
    elif mode == "callback_order":
        args.add_all("--x", 1, map_each = _get_crate_root_path)
    elif mode == "callback":
        args.add_all(["first", "second"], map_each = _get_crate_root_path)
    elif mode == "joined_source_order":
        args.add_joined(1, join_with = ",", map_each = _get_crate_root_path)
    elif mode == "joined_name_order":
        args.add_joined(1, [], join_with = ",", map_each = _get_crate_root_path)
    elif mode == "joined_callback_order":
        args.add_joined("--x", 1, join_with = ",", map_each = _get_crate_root_path)
    elif mode == "joined_callback":
        args.add_joined(["first", "second"], join_with = ",", map_each = _get_crate_root_path)
    elif mode == "closure":
        def local(value):
            return mode + ":" + value
        args.add_all(["value"], map_each = local, allow_closure = True)
    elif mode == "deferred":
        args.add_all(["value"], map_each = _deferred)
    elif mode == "value":
        out = ctx.actions.declare_file("bad.out")
        args.add_all([struct(x = 1)])
        ctx.actions.run(outputs = [out], executable = "tool", arguments = [args])
    elif mode == "format_each":
        args.add_all([], format_each = "%s:%s")
    elif mode == "format_joined":
        args.add_joined([], join_with = ",", format_joined = "%s:%s")
    elif mode == "flag_format":
        args.use_param_file("%s:%s")
    elif mode == "file_format":
        args.set_param_file_format("unknown")
    elif mode == "format_twice":
        args.set_param_file_format("shell")
        args.set_param_file_format("multiline")
    if mode in ["callback", "joined_callback", "closure", "deferred"]:
        ctx.actions.write(ctx.actions.declare_file(mode + ".out"), args)
    return []

def _empty(ctx):
    ctx.actions.run(outputs = [], executable = "tool")
    return []

def _producer(ctx):
    out = ctx.actions.declare_file("producer.out")
    ctx.actions.write(out, "producer")
    return [DefaultInfo(files = depset([out]))]

def _cross_owner(ctx):
    foreign = ctx.attr.dep[DefaultInfo].files.to_list()[0]
    ctx.actions.run(outputs = [foreign], executable = "tool")
    return []

vector = rule(implementation = _vector)
bad_format = rule(implementation = _format)
bad_args = rule(implementation = _bad_args, attrs = {"mode": attr.string()})
empty = rule(implementation = _empty)
producer = rule(implementation = _producer)
cross_owner = rule(implementation = _cross_owner, attrs = {"dep": attr.label()})
"#,
    )
    .unwrap();
    fs::write(
        package.join("BUILD.bazel"),
        r#"load(':defs.bzl', 'bad_args', 'bad_format', 'cross_owner', 'empty', 'producer', 'vector')
vector(name = 'vector')
bad_format(name = 'bad_format')
bad_args(name = 'source_order', mode = 'source_order')
bad_args(name = 'name_order', mode = 'name_order')
bad_args(name = 'callback_order', mode = 'callback_order')
bad_args(name = 'callback', mode = 'callback')
bad_args(name = 'joined_source_order', mode = 'joined_source_order')
bad_args(name = 'joined_name_order', mode = 'joined_name_order')
bad_args(name = 'joined_callback_order', mode = 'joined_callback_order')
bad_args(name = 'joined_callback', mode = 'joined_callback')
bad_args(name = 'closure', mode = 'closure')
bad_args(name = 'deferred', mode = 'deferred')
bad_args(name = 'value', mode = 'value')
bad_args(name = 'format_each', mode = 'format_each')
bad_args(name = 'format_joined', mode = 'format_joined')
bad_args(name = 'flag_format', mode = 'flag_format')
bad_args(name = 'file_format', mode = 'file_format')
bad_args(name = 'format_twice', mode = 'format_twice')
empty(name = 'empty')
producer(name = 'producer')
cross_owner(name = 'cross_owner', dep = ':producer')
"#,
    )
    .unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    for (target, expected) in [
        (
            "vector",
            "supports only strings, integers, and regular Files",
        ),
        ("bad_format", "exactly one %s placeholder"),
        ("source_order", "values must be a sequence or depset"),
        ("name_order", "arg name must be a string"),
        ("callback_order", "values must be a sequence or depset"),
        ("joined_source_order", "values must be a sequence or depset"),
        ("joined_name_order", "arg name must be a string"),
        (
            "joined_callback_order",
            "values must be a sequence or depset",
        ),
        (
            "value",
            "supports only strings, integers, and regular Files",
        ),
        ("format_each", "exactly one %s placeholder"),
        ("format_joined", "exactly one %s placeholder"),
        ("flag_format", "exactly one %s placeholder"),
        ("file_format", "Invalid value for parameter format"),
        ("format_twice", "may only be called once"),
        ("empty", "requires at least one output"),
        ("cross_owner", "requires a declared file"),
    ] {
        let error = analyze_request(
            &dice,
            &workspace,
            &ConfiguredTargetKey::new(
                CanonicalLabel::parse(&format!("@@//pkg:{target}")).unwrap(),
                typed_action_test_configuration(),
            ),
            None,
            false,
        )
        .await
        .unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
    for (target, expected) in [
        ("callback", Some("first\nsecond\n")),
        ("joined_callback", Some("first,second\n")),
        ("closure", Some("closure:value\n")),
        ("deferred", None),
    ] {
        let result = analyze_request(
            &dice,
            &workspace,
            &ConfiguredTargetKey::new(
                CanonicalLabel::parse(&format!("@@//pkg:{target}")).unwrap(),
                typed_action_test_configuration(),
            ),
            None,
            false,
        )
        .await
        .unwrap();
        assert_eq!(result.actions().len(), 1);
        let write = result.actions()[0].args_write_spec().unwrap();
        match expected {
            Some(expected) => assert_eq!(write.render_content().unwrap(), expected),
            None => {
                let error = write.render_content().unwrap_err().to_string();
                assert!(
                    error.contains("consumer-only deliberate failure"),
                    "{error}"
                );
                assert!(error.contains("defs.bzl"), "{error}");
            }
        }
    }
}

const FILE_ADMISSIBILITY_DEFS: &str = r#"
def _producer(ctx):
    files = []
    for name in ctx.attr.names:
        out = ctx.actions.declare_file(name)
        ctx.actions.write(out, name)
        files.append(out)
    return [DefaultInfo(files = depset(files))]

producer = rule(implementation = _producer, attrs = {"names": attr.string_list()})

def _generated_file(ctx):
    ctx.actions.write(ctx.outputs.out, "generated")
    return [DefaultInfo(files = depset([ctx.outputs.out]))]

generated_file = rule(
    implementation = _generated_file,
    attrs = {"out": attr.output(mandatory = True)},
)

def _pass(ctx):
    return [DefaultInfo()]

suffix = rule(
    implementation = _pass,
    attrs = {"dep": attr.label(allow_files = [".rs"], mandatory = True)},
)
skip_generated_filetypes = rule(
    implementation = _pass,
    attrs = {
        "dep": attr.label(
            allow_files = [".rs"],
            mandatory = True,
            flags = ["SKIP_ANALYSIS_TIME_FILETYPE_CHECK"],
        ),
    },
)

def _hidden(ctx, **kwargs):
    pass

strict_hidden = subrule(
    implementation = _hidden,
    attrs = {"_dep": attr.label(default = "//:bad", allow_files = [".rs"])},
)
skip_hidden = subrule(
    implementation = _hidden,
    attrs = {
        "_dep": attr.label(
            default = "//:bad",
            allow_files = [".rs"],
            flags = ["SKIP_ANALYSIS_TIME_FILETYPE_CHECK"],
        ),
    },
)
strict_hidden_rule = rule(implementation = _pass, subrules = [strict_hidden])
skip_hidden_rule = rule(implementation = _pass, subrules = [skip_hidden])
default_files = rule(
    implementation = _pass,
    attrs = {"dep": attr.label(mandatory = True)},
)
no_files = rule(
    implementation = _pass,
    attrs = {"dep": attr.label(allow_files = False, mandatory = True)},
)
any_files = rule(
    implementation = _pass,
    attrs = {"dep": attr.label(allow_files = True, mandatory = True)},
)
single = rule(
    implementation = _pass,
    attrs = {"dep": attr.label(allow_single_file = True, mandatory = True)},
)
single_suffix = rule(
    implementation = _pass,
    attrs = {"dep": attr.label(allow_single_file = [".rs"], mandatory = True)},
)
single_false = rule(
    implementation = _pass,
    attrs = {"dep": attr.label(allow_single_file = False, mandatory = True)},
)
string_map = rule(
    implementation = _pass,
    attrs = {"dep": attr.string_keyed_label_dict(allow_files = [".rs"], mandatory = True)},
)
label_map = rule(
    implementation = _pass,
    attrs = {"dep": attr.label_keyed_string_dict(allow_files = [".rs"], mandatory = True)},
)
list_map = rule(
    implementation = _pass,
    attrs = {"dep": attr.label_list_dict(allow_files = [".rs"], mandatory = True)},
)

def _nonempty(ctx):
    if ctx.attr.values != [1, -2]: fail("integer-list projection changed")
    return [DefaultInfo()]

nonempty = rule(
    implementation = _nonempty,
    attrs = {
        "dep": attr.label(allow_files = [".rs"], mandatory = True),
        "values": attr.int_list(allow_empty = False),
    },
)

def _shape(ctx):
    if ctx.attr.source.label.name != "source.rs": fail("scalar source shape changed")
    if not hasattr(ctx.file, "single_false") or ctx.file.single_false != ctx.attr.single_false[DefaultInfo].files.to_list()[0]:
        fail("explicit allow_single_file=False lost SINGLE_ARTIFACT projection")
    if ctx.attr.generated_file.label.name != "generated.rs": fail("generated-file shape changed")
    if ctx.attr.generated_rule.label.name != "good": fail("generated-rule shape changed")
    if ctx.attr.mapped["m"].label.name != "source.rs": fail("string-keyed value changed")
    reverse = ctx.attr.reverse.items()
    if len(reverse) != 1 or reverse[0][0].label.name != "source.rs" or reverse[0][1] != "r":
        fail("label-keyed entry changed")
    if len(ctx.attr.grouped["g"]) != 1 or ctx.attr.grouped["g"][0].label.name != "source.rs":
        fail("label-list dictionary value changed")
    return [DefaultInfo()]

shape = rule(
    implementation = _shape,
    attrs = {
        "source": attr.label(allow_files = [".rs"], mandatory = True),
        "generated_file": attr.label(allow_files = [".rs"], mandatory = True),
        "generated_rule": attr.label(allow_files = [".rs"], mandatory = True),
        "mixed_rule": attr.label(allow_files = [".rs"], mandatory = True),
        "mapped": attr.string_keyed_label_dict(allow_files = [".rs"], mandatory = True),
        "reverse": attr.label_keyed_string_dict(allow_files = [".rs"], mandatory = True),
        "grouped": attr.label_list_dict(allow_files = [".rs"], mandatory = True),
        "no_files_rule": attr.label(allow_files = False, mandatory = True),
        "any_upper": attr.label(allow_files = True, mandatory = True),
        "single": attr.label(allow_single_file = [".rs"], mandatory = True),
        "single_false": attr.label(allow_single_file = False, mandatory = True),
    },
)
"#;

const FILE_ADMISSIBILITY_BUILD: &str = r#"
load(
    ":defs.bzl",
    "any_files",
    "default_files",
    "generated_file",
    "label_map",
    "list_map",
    "no_files",
    "nonempty",
    "producer",
    "shape",
    "skip_generated_filetypes",
    "skip_hidden_rule",
    "single",
    "single_false",
    "single_suffix",
    "string_map",
    "strict_hidden_rule",
    "suffix",
)

producer(name = "zero")
producer(name = "good", names = ["one.rs"])
producer(name = "bad", names = ["one.bin"])
producer(name = "mixed", names = ["one.bin", "two.rs"])
producer(name = "multi", names = ["one.rs", "two.rs"])
generated_file(name = "file_owner", out = "generated.rs")
generated_file(name = "bad_file_owner", out = "generated.bin")

shape(
    name = "shape",
    source = "source.rs",
    generated_file = ":generated.rs",
    generated_rule = ":good",
    mixed_rule = ":mixed",
    mapped = {"m": "source.rs"},
    reverse = {"source.rs": "r"},
    grouped = {"g": ["source.rs"]},
    no_files_rule = ":multi",
    any_upper = "upper.RS",
    single = ":good",
    single_false = ":good",
)

suffix(name = "source_ok", dep = "source.rs")
suffix(name = "source_bad", dep = "source.bin")
suffix(name = "generated_file_ok", dep = ":generated.rs")
suffix(name = "generated_file_bad", dep = ":generated.bin")
suffix(name = "generated_rule_ok", dep = ":good")
suffix(name = "generated_rule_bad", dep = ":bad")
suffix(name = "generated_rule_mixed", dep = ":mixed")
suffix(name = "upper", dep = "upper.RS")
skip_generated_filetypes(name = "skip_source_bad", dep = "source.bin")
skip_generated_filetypes(name = "skip_generated_file_bad", dep = ":generated.bin")
skip_generated_filetypes(name = "skip_generated_rule_bad", dep = ":bad")
strict_hidden_rule(name = "strict_hidden_bad")
skip_hidden_rule(name = "skip_hidden_bad")
default_files(name = "default_source", dep = "source.rs")
no_files(name = "false_source", dep = "source.rs")
no_files(name = "no_files_rule", dep = ":zero")
any_files(name = "any_upper", dep = "upper.RS")
single(name = "zero_single", dep = ":zero")
single(name = "one_single", dep = ":good")
single(name = "multi_single", dep = ":multi")
single_suffix(name = "bad_single_suffix", dep = ":bad")
single_false(name = "single_false_multi", dep = ":multi")
string_map(name = "mapped_bad", dep = {"m": "source.bin"})
label_map(name = "reverse_bad", dep = {"source.bin": "r"})
list_map(name = "grouped_bad", dep = {"g": ["source.bin"]})
nonempty(name = "nonempty_ok", dep = "source.rs", values = [1, -2])
nonempty(name = "nonempty_empty", dep = "source.rs")
nonempty(name = "nonempty_precedence", dep = "source.bin")
"#;

#[tokio::test]
async fn ordinary_file_admissibility_covers_sources_outputs_platforms_and_dictionaries() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(workspace.join("defs.bzl"), FILE_ADMISSIBILITY_DEFS).unwrap();
    fs::write(workspace.join("BUILD.bazel"), FILE_ADMISSIBILITY_BUILD).unwrap();
    for file in ["source.rs", "source.bin", "upper.RS"] {
        fs::write(workspace.join(file), file).unwrap();
    }

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = |target: &str, configuration: ConfigurationKey| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
            configuration,
        )
    };
    for target in [
        "shape",
        "source_ok",
        "generated_file_ok",
        "generated_rule_ok",
        "generated_rule_mixed",
        "skip_generated_file_bad",
        "skip_generated_rule_bad",
        "skip_hidden_bad",
        "no_files_rule",
        "nonempty_ok",
        "any_upper",
        "one_single",
    ] {
        let result = analyze_request(
            &dice,
            &workspace,
            &key(target, typed_action_test_configuration()),
            None,
            false,
        )
        .await;
        assert!(result.is_ok(), "{target}: {result:?}");
    }

    for (target, expected) in [
        (
            "single_false_multi",
            "ctx.file.dep requires exactly one File",
        ),
        ("source_bad", "does not match its admitted file types"),
        ("skip_source_bad", "does not match its admitted file types"),
        ("strict_hidden_bad", "does not produce any file matching"),
        (
            "generated_file_bad",
            "does not match its admitted file types",
        ),
        ("generated_rule_bad", "does not produce any file matching"),
        ("default_source", "does not match its admitted file types"),
        ("false_source", "does not match its admitted file types"),
        ("zero_single", "must provide exactly one file, got 0"),
        ("multi_single", "must provide exactly one file, got 2"),
        ("bad_single_suffix", "does not produce any file matching"),
        ("upper", "does not match its admitted file types"),
        ("mapped_bad", "does not match its admitted file types"),
        ("reverse_bad", "does not match its admitted file types"),
        ("grouped_bad", "does not match its admitted file types"),
        ("nonempty_empty", "attribute `values` must be non empty"),
        (
            "nonempty_precedence",
            "does not match its admitted file types",
        ),
    ] {
        let error = analyze_request(
            &dice,
            &workspace,
            &key(target, typed_action_test_configuration()),
            None,
            false,
        )
        .await
        .unwrap_err();
        assert!(error.contains(expected), "{target}: {error}");
    }

    let windows = typed_action_test_configuration_for(
        HostPathFlavor::Windows,
        ActionEnvironmentHostOs::Windows,
    );
    assert!(
        analyze_request(&dice, &workspace, &key("upper", windows), None, false)
            .await
            .is_ok()
    );

    // Preserve conversion inputs, but omit the retained action Host facts used
    // by suffix validation; the shared configuration fixture now supplies both.
    let no_host = ConfigurationKey::from_slug(
        SlugConfiguration::default_target(
            &HostConversionInputs::new(
                Some(AutoCpuToken::K8),
                Some(HostPathFlavor::Unix),
                None,
                Arc::from([]),
                Arc::from([]),
            )
            .unwrap(),
        )
        .unwrap()
        .with_host_platform_label(&CanonicalLabel::parse("@@//.slug_test_host:host").unwrap()),
    );
    for target in ["any_upper", "no_files_rule"] {
        let result = analyze_request(
            &dice,
            &workspace,
            &key(target, test_configuration()),
            None,
            false,
        )
        .await;
        assert!(result.is_ok(), "{target}: {result:?}");
    }
    let missing_host = analyze_request(&dice, &workspace, &key("source_ok", no_host), None, false)
        .await
        .unwrap_err();
    assert!(
        missing_host.contains("is missing structural Host path flavor"),
        "{missing_host}"
    );
}

#[tokio::test]
async fn ordinary_file_policy_invalidates_and_restores_configured_results_and_errors_a_b_a() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl', 'probe')\nprobe(name = 'rs', dep = 'source.rs')\nprobe(name = 'bin', dep = 'source.bin')\n",
    )
    .unwrap();
    for file in ["source.rs", "source.bin"] {
        fs::write(workspace.join(file), file).unwrap();
    }
    let definition = |suffix: &str| {
        format!(
            "def _impl(ctx): return [DefaultInfo()]\nprobe = rule(implementation = _impl, attrs = {{'dep': attr.label(allow_files = ['{suffix}'], mandatory = True)}})\n"
        )
    };
    let definitions = workspace.join("defs.bzl");
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = |target: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
            typed_action_test_configuration(),
        )
    };

    fs::write(&definitions, definition(".rs")).unwrap();
    let initial_result = analyze_request(&dice, &workspace, &key("rs"), None, false)
        .await
        .unwrap();
    let initial_error = analyze_request(&dice, &workspace, &key("bin"), None, false)
        .await
        .unwrap_err();

    fs::write(&definitions, definition(".bin")).unwrap();
    let changed_error = analyze_request(&dice, &workspace, &key("rs"), None, false)
        .await
        .unwrap_err();
    let changed_result = analyze_request(&dice, &workspace, &key("bin"), None, false)
        .await
        .unwrap();

    fs::write(&definitions, definition(".rs")).unwrap();
    let restored_result = analyze_request(&dice, &workspace, &key("rs"), None, false)
        .await
        .unwrap();
    let restored_error = analyze_request(&dice, &workspace, &key("bin"), None, false)
        .await
        .unwrap_err();

    assert_eq!(initial_result, restored_result);
    assert_eq!(initial_error, restored_error);
    assert_ne!(initial_result, changed_result);
    assert_ne!(initial_error, changed_error);
}

#[tokio::test]
async fn ordinary_provider_constraints_cover_dnf_files_aliases_and_dictionary_entries() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"P = provider()
Q = provider()

def _p(ctx): return [P()]
def _q(ctx): return [Q()]
def _pq(ctx): return [P(), Q()]
def _advertised_only(ctx): return [DefaultInfo()]
def _absent(ctx): return [DefaultInfo()]
def _consumer(ctx): return [DefaultInfo()]
def _generated(ctx):
    ctx.actions.write(ctx.outputs.out, "generated")
    return [DefaultInfo(files = depset([ctx.outputs.out]))]

p_rule = rule(implementation = _p)
q_rule = rule(implementation = _q)
pq_rule = rule(implementation = _pq)
advertised_only = rule(implementation = _advertised_only, provides = [P])
absent = rule(implementation = _absent)
generated = rule(implementation = _generated, attrs = {"out": attr.output(mandatory = True)})
consumer = rule(
    implementation = _consumer,
    attrs = {
        "scalar": attr.label(providers = [[P], [Q]], allow_files = True),
        "sequence": attr.label_list(providers = [[P], [Q]], allow_files = True),
        "mapped": attr.string_keyed_label_dict(providers = [[P], [Q]], allow_files = True),
        "reverse": attr.label_keyed_string_dict(providers = [[P], [Q]], allow_files = True),
        "grouped": attr.label_list_dict(providers = [[P], [Q]], allow_files = True),
    },
)
conjunction_consumer = rule(
    implementation = _consumer,
    attrs = {"dep": attr.label(providers = [[P, Q]])},
)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "absent", "advertised_only", "conjunction_consumer", "consumer", "generated", "p_rule", "pq_rule", "q_rule")
p_rule(name = "p")
q_rule(name = "q")
pq_rule(name = "pq")
absent(name = "absent")
advertised_only(name = "advertised")
generated(name = "owner", out = "generated.txt")
alias(name = "p_alias", actual = ":p")
alias(name = "absent_alias", actual = ":absent")
conjunction_consumer(name = "conjunction_good", dep = ":pq")
conjunction_consumer(name = "conjunction_bad", dep = ":p")

consumer(
    name = "all_good",
    scalar = "source.txt",
    sequence = [":q", ":generated.txt"],
    mapped = {"p": ":p", "alias": ":p_alias"},
    reverse = {":q": "q", ":p": "p"},
    grouped = {"both": [":p", ":q"]},
)
consumer(name = "advertised_bad", scalar = ":advertised")
consumer(name = "alias_bad", scalar = ":absent_alias")
consumer(name = "sequence_bad", sequence = [":p", ":absent"])
consumer(name = "mapped_bad", mapped = {"ok": ":p", "bad": ":absent"})
consumer(name = "reverse_bad", reverse = {":p": "ok", ":absent": "bad"})
consumer(name = "grouped_bad", grouped = {"mixed": [":p", ":absent"]})
consumer(name = "generated_owner_bad", scalar = ":owner")
"#,
    )
    .unwrap();
    fs::write(workspace.join("source.txt"), "source\n").unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let configuration = typed_action_test_configuration();
    let key = |target: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
            configuration.clone(),
        )
    };
    analyze_request(&dice, &workspace, &key("all_good"), None, false)
        .await
        .unwrap();
    analyze_request(&dice, &workspace, &key("conjunction_good"), None, false)
        .await
        .unwrap();
    let error = analyze_request(&dice, &workspace, &key("conjunction_bad"), None, false)
        .await
        .unwrap_err();
    assert!(
        error.contains(
            "target `@@//:p` does not provide any admitted provider alternative: \
             //:defs.bzl%P and //:defs.bzl%Q"
        ),
        "conjunction_bad: {error}"
    );
    for (target, dependency) in [
        ("advertised_bad", "@@//:advertised"),
        ("alias_bad", "@@//:absent_alias"),
        ("sequence_bad", "@@//:absent"),
        ("mapped_bad", "@@//:absent"),
        ("reverse_bad", "@@//:absent"),
        ("grouped_bad", "@@//:absent"),
        ("generated_owner_bad", "@@//:owner"),
    ] {
        let error = analyze_request(&dice, &workspace, &key(target), None, false)
            .await
            .unwrap_err();
        assert!(
            error.contains(&format!(
                "target `{dependency}` does not provide any admitted provider alternative: \
                 //:defs.bzl%P or //:defs.bzl%Q"
            )),
            "{target}: {error}"
        );
    }
}

#[tokio::test]
async fn xcode_version_info_default_provider_methods_and_source_a_b_a() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    let definitions = |availability: &str| {
        r#"ObservedInfo = provider(fields = ["value"])
KEY = apple_common.XcodeVersionConfig

def _producer(ctx):
    return [KEY(
        ios_sdk_version = "8.4",
        ios_minimum_os_version = "8.4",
        visionos_sdk_version = "1.0",
        visionos_minimum_os_version = "1.0",
        watchos_sdk_version = "2.0",
        watchos_minimum_os_version = "2.0",
        tvos_sdk_version = "9.0",
        tvos_minimum_os_version = "9.0",
        macos_sdk_version = "10.11",
        macos_minimum_os_version = "10.11",
        xcode_version = None,
        availability = "AVAILABILITY",
        xcode_version_flag = None,
        include_xcode_execution_info = False,
    )]

def _consumer(ctx):
    dep = ctx.attr.dep
    if KEY not in dep:
        fail("typed XcodeVersionInfo provider is missing")
    info = dep[KEY]
    if info.xcode_version() != None:
        fail("empty Xcode version changed")
    if info.availability() != "unknown":
        fail("default Xcode availability changed: %s" % info.availability())
    if info.execution_info() != {
        "requires-darwin": "",
        "supports-xcode-requirements-set": "",
    }:
        fail("default Xcode execution requirements changed")

    sdk_versions = [
        (apple_common.platform.ios_device, "8.4"),
        (apple_common.platform.ios_simulator, "8.4"),
        (apple_common.platform.visionos_device, "1.0"),
        (apple_common.platform.visionos_simulator, "1.0"),
        (apple_common.platform.watchos_device, "2.0"),
        (apple_common.platform.watchos_simulator, "2.0"),
        (apple_common.platform.tvos_device, "9.0"),
        (apple_common.platform.tvos_simulator, "9.0"),
        (apple_common.platform.macos, "10.11"),
        (apple_common.platform.catalyst, "10.11"),
    ]
    for platform, expected in sdk_versions:
        actual = info.sdk_version_for_platform(platform)
        if type(actual) != "DottedVersion" or str(actual) != expected:
            fail("SDK version for %s: %s" % (platform.name, actual))

    minimum_versions = [
        (apple_common.platform_type.ios, "8.4"),
        (apple_common.platform_type.visionos, "1.0"),
        (apple_common.platform_type.watchos, "2.0"),
        (apple_common.platform_type.tvos, "9.0"),
        (apple_common.platform_type.macos, "10.11"),
        (apple_common.platform_type.catalyst, "8.4"),
    ]
    for platform_type, expected in minimum_versions:
        actual = info.minimum_os_for_platform_type(platform_type)
        if type(actual) != "DottedVersion" or str(actual) != expected:
            fail("minimum OS for %s: %s" % (platform_type, actual))
    selected_platform_type = ctx.fragments.apple.single_arch_platform.platform_type
    selected_minimum = info.minimum_os_for_platform_type(selected_platform_type)
    if selected_platform_type != "macos" or type(selected_minimum) != "DottedVersion" or str(selected_minimum) != "10.11":
        fail("default Apple platform did not select the macOS minimum OS")
    if str(info.sdk_version_for_platform(struct(name = "catalyst"))) != "10.11":
        fail("equivalent platform struct changed the Catalyst SDK")
    return [ObservedInfo(value = "default Xcode methods verified")]

producer = rule(implementation = _producer, provides = [KEY])
consumer = rule(
    implementation = _consumer,
    attrs = {"dep": attr.label(providers = [KEY])},
    fragments = ["apple"],
)
"#
        .replace("AVAILABILITY", availability)
    };
    let source = workspace.join("defs.bzl");
    fs::write(&source, definitions("UNKNOWN")).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl', 'consumer', 'producer')\nproducer(name = 'xcode')\nconsumer(name = 'observed', dep = ':xcode')\n",
    )
    .unwrap();

    let prepared_repositories = builtin_fixture::prepare(&workspace);
    let repositories = prepared_repositories
        .iter()
        .map(|(name, path)| (name.as_str(), path.as_str()))
        .collect::<Vec<_>>();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let configuration = test_configuration();
    let key = |target: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
            configuration.clone(),
        )
    };
    let producer = analyze_request_with_repositories(
        &dice,
        &workspace,
        &key("xcode"),
        None,
        false,
        &repositories,
        false,
    )
    .await
    .unwrap();
    assert!(
        producer.providers().contains(&ProviderIdentity::user(
            ProviderId::new(
                "@@_builtins//:common/xcode/providers.bzl",
                "XcodeVersionInfo"
            )
            .unwrap()
        ))
    );
    let observed = ProviderId::new("//:defs.bzl", "ObservedInfo").unwrap();
    let initial = analyze_request_with_repositories(
        &dice,
        &workspace,
        &key("observed"),
        None,
        false,
        &repositories,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        provider_value(&initial, &observed),
        "default Xcode methods verified"
    );

    fs::write(&source, definitions("LOCAL")).unwrap();
    let error = analyze_request_with_repositories(
        &dice,
        &workspace,
        &key("observed"),
        None,
        false,
        &repositories,
        false,
    )
    .await
    .unwrap_err();
    assert!(
        error.contains("default Xcode availability changed: local"),
        "{error}"
    );

    fs::write(&source, definitions("UNKNOWN")).unwrap();
    let restored = analyze_request_with_repositories(
        &dice,
        &workspace,
        &key("observed"),
        None,
        false,
        &repositories,
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        provider_value(&restored, &observed),
        "default Xcode methods verified"
    );
    assert_eq!(initial, restored);
}

#[tokio::test]
async fn feature_flag_info_configured_return_lookup_and_fail_closed_boundaries() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"FeatureFlagInfo = provider(fields = ["value"])
ObservedInfo = provider(fields = ["value"])
NestedInfo = provider(fields = ["flag"])
KEY = config_common.FeatureFlagInfo

def _user_flag(ctx):
    return [FeatureFlagInfo(value = "user")]

def _empty(ctx):
    return [DefaultInfo()]

def _construct(ctx):
    return [KEY(value = "native")]

def _forward(ctx):
    return [ctx.attr.dep[KEY]]

def _observe(ctx):
    dep = ctx.attr.dep
    if KEY not in dep:
        fail("real FeatureFlagInfo is missing")
    if FeatureFlagInfo in dep:
        fail("same-name user provider leaked into builtin lookup")
    info = dep[KEY]
    if type(info) != "FeatureFlagInfo" or repr(info) != 'struct(error = None, value = "native")':
        fail("FeatureFlagInfo instance shape changed")
    if info.error != None or not info.is_valid_value("not-allowed"):
        fail("Starlark-created FeatureFlagInfo validity changed")
    return [ObservedInfo(value = info.value)]

def _observe_user(ctx):
    dep = ctx.attr.dep
    if KEY in dep or FeatureFlagInfo not in dep:
        fail("same-name user provider confused with builtin")
    return [ObservedInfo(value = dep[FeatureFlagInfo].value)]

def _missing(ctx):
    if KEY in ctx.attr.dep:
        fail("advertised or absent provider was fabricated")
    return [ObservedInfo(value = "missing")]

def _index_user(ctx):
    return [ObservedInfo(value = ctx.attr.dep[KEY].value)]

def _duplicate(ctx):
    return [KEY("first"), KEY("second")]

def _nested(ctx):
    return [NestedInfo(flag = KEY("nested"))]

user_flag = rule(
    implementation = _user_flag,
    provides = [KEY],
)
advertised_only = rule(implementation = _empty, provides = [KEY])
empty = rule(implementation = _empty)
construct = rule(implementation = _construct, provides = [KEY])
forward = rule(implementation = _forward, attrs = {"dep": attr.label(providers = [KEY])}, provides = [KEY])
observe = rule(implementation = _observe, attrs = {"dep": attr.label(providers = [KEY])})
observe_user = rule(implementation = _observe_user, attrs = {"dep": attr.label()})
missing = rule(implementation = _missing, attrs = {"dep": attr.label()})
index_user = rule(implementation = _index_user, attrs = {"dep": attr.label()})
duplicate = rule(implementation = _duplicate)
nested = rule(implementation = _nested)
needs_flag = rule(
    implementation = _empty,
    attrs = {"dep": attr.label(providers = [[KEY]])},
)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "advertised_only", "construct", "duplicate", "empty", "forward", "index_user", "missing", "needs_flag", "nested", "observe", "observe_user", "user_flag")
user_flag(name = "user")
advertised_only(name = "advertised")
empty(name = "empty")
construct(name = "constructed")
forward(name = "forwarded", dep = ":constructed")
observe(name = "observed", dep = ":constructed")
observe(name = "observed_forwarded", dep = ":forwarded")
observe_user(name = "observed_user", dep = ":user")
missing(name = "missing_empty", dep = ":empty")
missing(name = "missing_advertised", dep = ":advertised")
index_user(name = "indexed_user", dep = ":user")
needs_flag(name = "required_user", dep = ":user")
needs_flag(name = "required_advertised", dep = ":advertised")
needs_flag(name = "required_builtin", dep = ":constructed")
needs_flag(name = "required_forwarded", dep = ":forwarded")
duplicate(name = "duplicate")
nested(name = "nested")
"#,
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let configuration = test_configuration();
    let key = |target: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
            configuration.clone(),
        )
    };
    let user = analyze_request(&dice, &workspace, &key("user"), None, false)
        .await
        .unwrap();
    assert_eq!(
        user.providers()
            .user(&ProviderId::new("//:defs.bzl", "FeatureFlagInfo").unwrap())
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some("user")
    );
    for target in ["constructed", "forwarded"] {
        let result = analyze_request(&dice, &workspace, &key(target), None, false)
            .await
            .unwrap();
        assert!(
            result
                .providers()
                .contains(&ProviderIdentity::builtin("FeatureFlagInfo")),
            "{target} must publish a real builtin provider"
        );
    }
    for target in [
        "observed",
        "observed_forwarded",
        "observed_user",
        "missing_empty",
        "missing_advertised",
        "required_builtin",
        "required_forwarded",
    ] {
        let result = analyze_request(&dice, &workspace, &key(target), None, false)
            .await
            .unwrap();
        if let Some(expected) = match target {
            "observed" | "observed_forwarded" => Some("native"),
            "observed_user" => Some("user"),
            "missing_empty" | "missing_advertised" => Some("missing"),
            _ => None,
        } {
            assert_eq!(
                result
                    .providers()
                    .user(&ProviderId::new("//:defs.bzl", "ObservedInfo").unwrap())
                    .unwrap()
                    .field("value")
                    .and_then(slug_build_api_v2::AnalysisValue::as_str),
                Some(expected),
                "{target}"
            );
        }
    }
    for (target, dependency) in [
        ("required_user", "user"),
        ("required_advertised", "advertised"),
    ] {
        let error = analyze_request(&dice, &workspace, &key(target), None, false)
            .await
            .unwrap_err();
        assert!(
            error.contains(&format!(
                "target `@@//:{dependency}` does not provide any admitted provider alternative"
            )) && error.contains("FeatureFlagInfo"),
            "{target}: {error}"
        );
    }
    for target in ["indexed_user", "duplicate", "nested"] {
        let error = analyze_request(&dice, &workspace, &key(target), None, false)
            .await
            .unwrap_err();
        assert!(error.contains("FeatureFlagInfo"), "{target}: {error}");
    }
}

#[tokio::test]
async fn feature_flag_info_source_and_configuration_revisions_restore_on_one_dice() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    let definitions = |prefix: &str| {
        format!(
            r#"ObservedInfo = provider(fields = ["value"])
def _flag(ctx):
    return [config_common.FeatureFlagInfo(value = "{prefix}" + ctx.build_setting_value)]
flag = rule(implementation = _flag, build_setting = config.string(flag = True))
def _consumer(ctx):
    info = ctx.attr.dep[config_common.FeatureFlagInfo]
    return [ObservedInfo(value = info.value)]
consumer = rule(implementation = _consumer, attrs = {{"dep": attr.label(providers = [config_common.FeatureFlagInfo])}})
"#
        )
    };
    let source = workspace.join("defs.bzl");
    fs::write(&source, definitions("")).unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl', 'consumer', 'flag')\nflag(name='setting', build_setting_default='default')\nconsumer(name='observed', dep=':setting')\n",
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let base = test_configuration();
    let overridden = base.with_starlark_option(StarlarkOption::string(
        CanonicalLabel::parse("@@//:setting").unwrap(),
        "explicit",
        StarlarkOptionScope::Default,
    ));
    let key = |configuration| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:observed").unwrap(),
            configuration,
        )
    };
    let observed = ProviderId::new("//:defs.bzl", "ObservedInfo").unwrap();
    let value = |result: &ConfiguredNodeResult| {
        result
            .providers()
            .user(&observed)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str)
            .unwrap()
            .to_owned()
    };

    let initial = analyze_request(&dice, &workspace, &key(base.clone()), None, false)
        .await
        .unwrap();
    assert_eq!(value(&initial), "default");
    let configured = analyze_request(&dice, &workspace, &key(overridden.clone()), None, false)
        .await
        .unwrap();
    assert_eq!(value(&configured), "explicit");
    let restored_config = analyze_request(&dice, &workspace, &key(base.clone()), None, false)
        .await
        .unwrap();
    assert_eq!(initial, restored_config);

    fs::write(&source, definitions("source:")).unwrap();
    let changed_source = analyze_request(&dice, &workspace, &key(base.clone()), None, false)
        .await
        .unwrap();
    assert_eq!(value(&changed_source), "source:default");
    assert_ne!(initial, changed_source);
    fs::write(&source, definitions("")).unwrap();
    let restored_source = analyze_request(&dice, &workspace, &key(base), None, false)
        .await
        .unwrap();
    assert_eq!(initial, restored_source);
    let restored_override = analyze_request(&dice, &workspace, &key(overridden), None, false)
        .await
        .unwrap();
    assert_eq!(configured, restored_override);
}

fn write_rule_class_restriction_definitions(workspace: &PathBuf) -> &'static str {
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    let definitions = r#"P = provider()
SeenInfo = provider(fields = {"value": "configured observation"})

def _plain(ctx):
    return []

def _provided(ctx):
    return [P()]

allowed_rule = rule(implementation = _plain)
other_rule = rule(implementation = _plain)
provided_rule = rule(implementation = _provided)

def _producer(ctx):
    return [DefaultInfo(files = depset([ctx.outputs.out]))]

producer_rule = rule(
    implementation = _producer,
    attrs = {"out": attr.output(mandatory = True)},
)

def _shape(ctx):
    return [SeenInfo(value = "%s|%s|%s|%s|%s" % (
        ctx.attr.scalar.label.name,
        len(ctx.attr.sequence),
        len(ctx.attr.string_keyed),
        len(ctx.attr.label_keyed),
        len(ctx.attr.grouped["group"]),
    ))]

shape_consumer = rule(
    implementation = _shape,
    attrs = {
        "scalar": attr.label(default = Label("//:allowed"), allow_rules = ["allowed_rule"]),
        "sequence": attr.label_list(default = [Label("//:allowed")], allow_rules = ["allowed_rule"]),
        "string_keyed": attr.string_keyed_label_dict(default = {"key": Label("//:allowed")}, allow_rules = ["allowed_rule"]),
        "label_keyed": attr.label_keyed_string_dict(default = {Label("//:allowed"): "value"}, allow_rules = ["allowed_rule"]),
        "grouped": attr.label_list_dict(default = {"group": [Label("//:allowed")]}, allow_rules = ["allowed_rule"]),
    },
)

def _provider_consumer(ctx):
    return [SeenInfo(value = ctx.attr.dep.label.name)]

provider_consumer = rule(
    implementation = _provider_consumer,
    attrs = {
        "dep": attr.label(allow_rules = ["allowed_rule"], providers = [[P]]),
    },
)

empty_consumer = rule(
    implementation = _provider_consumer,
    attrs = {"dep": attr.label(allow_rules = [])},
)

file_consumer = rule(
    implementation = _provider_consumer,
    attrs = {"dep": attr.label(allow_rules = [], allow_files = True)},
)

nonrule_consumer = rule(
    implementation = _provider_consumer,
    attrs = {"dep": attr.label(allow_rules = [], providers = [[P]])},
)

suffix_consumer = rule(
    implementation = _provider_consumer,
    attrs = {"dep": attr.label(allow_files = [".wanted"])},
)

precedence_consumer = rule(
    implementation = _provider_consumer,
    attrs = {"dep": attr.label(allow_rules = ["allowed_rule"], providers = [[P]], allow_files = [".wanted"])},
)

def _silent(ctx):
    return [SeenInfo(value = "%s|%s|%s|%s|%s" % (
        ctx.attr.scalar == None,
        len(ctx.attr.deps),
        len(ctx.attr.reverse),
        len(ctx.attr.provider_or),
        ctx.executable.tool == None,
    ))]

silent_consumer = rule(
    implementation = _silent,
    attrs = {
        "scalar": attr.label(allow_rules = ["allowed_rule"], flags = ["SILENT_RULECLASS_FILTER"]),
        "deps": attr.label_list(allow_rules = ["allowed_rule"], allow_files = True, flags = ["SILENT_RULECLASS_FILTER"]),
        "reverse": attr.label_keyed_string_dict(allow_rules = ["allowed_rule"], allow_files = True, flags = ["SILENT_RULECLASS_FILTER"]),
        "provider_or": attr.label_list(allow_rules = ["allowed_rule"], providers = [[P]], flags = ["SILENT_RULECLASS_FILTER"]),
        "tool": attr.label(allow_rules = ["allowed_rule"], executable = True, cfg = "exec", flags = ["SILENT_RULECLASS_FILTER"]),
    },
)

silent_string_keyed = rule(
    implementation = _plain,
    attrs = {"deps": attr.string_keyed_label_dict(allow_rules = ["allowed_rule"], flags = ["SILENT_RULECLASS_FILTER"])},
)

silent_grouped = rule(
    implementation = _plain,
    attrs = {"deps": attr.label_list_dict(allow_rules = ["allowed_rule"], flags = ["SILENT_RULECLASS_FILTER"])},
)

def _filtered_subrule_impl(ctx, **kwargs):
    return str(kwargs["_dep"] == None)

filtered_subrule = subrule(
    implementation = _filtered_subrule_impl,
    attrs = {"_dep": attr.label(default = "//:other", allow_rules = ["allowed_rule"], flags = ["SILENT_RULECLASS_FILTER"])},
)

strict_subrule = subrule(
    implementation = _filtered_subrule_impl,
    attrs = {"_dep": attr.label(default = "//:other", allow_rules = ["allowed_rule"])},
)

def _filtered_subrule_subject(ctx):
    return [SeenInfo(value = filtered_subrule())]

def _strict_subrule_subject(ctx):
    strict_subrule()
    return []

filtered_subrule_subject = rule(implementation = _filtered_subrule_subject, subrules = [filtered_subrule])
strict_subrule_subject = rule(implementation = _strict_subrule_subject, subrules = [strict_subrule])

aba_consumer = rule(
    implementation = _provider_consumer,
    attrs = {"dep": attr.label(allow_rules = ["allowed_rule"])},
)
"#;
    fs::write(workspace.join("defs.bzl"), definitions).unwrap();
    definitions
}

fn write_rule_class_restriction_build(workspace: &PathBuf) {
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "aba_consumer", "allowed_rule", "empty_consumer", "file_consumer", "filtered_subrule_subject", "nonrule_consumer", "other_rule", "precedence_consumer", "provided_rule", "producer_rule", "provider_consumer", "shape_consumer", "silent_consumer", "silent_grouped", "silent_string_keyed", "strict_subrule_subject", "suffix_consumer")

allowed_rule(name = "allowed")
allowed_rule(name = "allowed_two")
other_rule(name = "other")
provided_rule(name = "provided")
producer_rule(name = "producer", out = "generated.txt")
alias(name = "allowed_alias_inner", actual = ":allowed")
alias(name = "allowed_alias_outer", actual = ":allowed_alias_inner")
alias(name = "generated_alias", actual = ":generated.txt")
package_group(name = "visibility_group", packages = ["//..."])

shape_consumer(name = "good")
shape_consumer(name = "alias_good", scalar = ":allowed_alias_outer")
shape_consumer(name = "bad_scalar", scalar = ":other")
shape_consumer(name = "bad_sequence", sequence = [":other"])
shape_consumer(name = "bad_string_keyed", string_keyed = {"bad": ":other"})
shape_consumer(name = "bad_label_keyed", label_keyed = {":other": "bad"})
shape_consumer(name = "bad_grouped", grouped = {"group": [":other"]})

provider_consumer(name = "class_or", dep = ":allowed")
provider_consumer(name = "provider_or", dep = ":provided")
provider_consumer(name = "combined_bad", dep = ":other")
empty_consumer(name = "empty_bad", dep = ":allowed")
file_consumer(name = "source_ok", dep = ":source.txt")
file_consumer(name = "generated_ok", dep = ":generated.txt")
nonrule_consumer(name = "package_group_ok", dep = ":visibility_group")
nonrule_consumer(name = "generated_alias_ok", dep = ":generated_alias")
suffix_consumer(name = "suffix_bad", dep = ":producer")
precedence_consumer(name = "precedence_bad", dep = ":producer")

silent_consumer(
    name = "silent",
    scalar = ":other",
    deps = [":allowed", ":other", ":source.txt", ":generated.txt", ":allowed_alias_outer"],
    reverse = {":allowed": "allowed", ":allowed_two": "allowed_two", ":other": "other", ":source.txt": "source"},
    provider_or = [":allowed", ":provided"],
    tool = ":other",
)
silent_string_keyed(name = "silent_string_bad", deps = {"bad": ":other"})
silent_grouped(name = "silent_grouped_bad", deps = {"bad": [":other"]})
filtered_subrule_subject(name = "subrule_filtered")
strict_subrule_subject(name = "subrule_bad")
aba_consumer(name = "aba", dep = ":allowed")
"#,
    )
    .unwrap();
    fs::write(workspace.join("source.txt"), "source\n").unwrap();
}

fn assert_configured_nonrule_alias(result: &ConfiguredNodeResult, actual: ConfiguredNodeKey) {
    assert_eq!(result.kind(), &ConfiguredNodeKind::Alias);
    assert_eq!(
        result.edges()[0].kind(),
        &ConfiguredEdgeKind::AliasActual { rule_class: None }
    );
    assert_eq!(result.edges()[0].target(), &actual);
}

fn assert_silent_rule_class_topology(result: &ConfiguredNodeResult) {
    let attribute_edges = result
        .edges()
        .iter()
        .filter(|edge| matches!(edge.kind(), ConfiguredEdgeKind::Attribute { .. }))
        .collect::<Vec<_>>();
    assert_eq!(attribute_edges.len(), 13);
    for retained in ["@@//:other", "@@//:source.txt", "@@//:provided"] {
        assert!(
            attribute_edges
                .iter()
                .any(|edge| edge.target().label().to_string() == retained),
            "missing filtered topology edge {retained}"
        );
    }
}

#[tokio::test]
async fn rule_class_restrictions_cover_shapes_aliases_providers_silent_views_and_a_b_a() {
    let workspace = scratch();
    let definitions = write_rule_class_restriction_definitions(&workspace);
    write_rule_class_restriction_build(&workspace);

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let configuration = typed_action_test_configuration();
    let key = |target: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
            configuration.clone(),
        )
    };
    let seen = ProviderId::new("//:defs.bzl", "SeenInfo").unwrap();

    let good = analyze_request(&dice, &workspace, &key("good"), None, false)
        .await
        .unwrap();
    assert_eq!(provider_value(&good, &seen), "allowed|1|1|1|1");
    let alias = analyze_request(&dice, &workspace, &key("alias_good"), None, false)
        .await
        .unwrap();
    assert_eq!(provider_value(&alias, &seen), "allowed|1|1|1|1");
    for (target, attribute) in [
        ("bad_scalar", "scalar"),
        ("bad_sequence", "sequence"),
        ("bad_string_keyed", "string_keyed"),
        ("bad_label_keyed", "label_keyed"),
        ("bad_grouped", "grouped"),
    ] {
        let error = analyze_request(&dice, &workspace, &key(target), None, false)
            .await
            .unwrap_err();
        assert!(
            error.contains(attribute) && error.contains("allowed_rule"),
            "{target}: {error}"
        );
    }

    for target in [
        "class_or",
        "provider_or",
        "source_ok",
        "generated_ok",
        "generated_alias_ok",
    ] {
        analyze_request(&dice, &workspace, &key(target), None, false)
            .await
            .unwrap_or_else(|error| panic!("{target}: {error}"));
    }
    let package_group = analyze_request(&dice, &workspace, &key("package_group_ok"), None, false)
        .await
        .unwrap();
    assert_eq!(provider_value(&package_group, &seen), "visibility_group");
    let generated_alias = analyze_request(&dice, &workspace, &key("generated_alias"), None, false)
        .await
        .unwrap();
    assert_configured_nonrule_alias(
        &generated_alias,
        ConfiguredNodeKey::Configured(key("generated.txt")),
    );
    let combined = analyze_request(&dice, &workspace, &key("combined_bad"), None, false)
        .await
        .unwrap_err();
    assert!(
        combined.contains("rule class expected allowed_rule")
            && combined.contains("providers expected //:defs.bzl%P"),
        "{combined}"
    );
    let empty = analyze_request(&dice, &workspace, &key("empty_bad"), None, false)
        .await
        .unwrap_err();
    assert!(empty.contains("rule class expected nothing"), "{empty}");
    let suffix = analyze_request(&dice, &workspace, &key("suffix_bad"), None, false)
        .await
        .unwrap_err();
    assert!(
        suffix.contains("does not produce any file matching its admitted file types"),
        "{suffix}"
    );
    let precedence = analyze_request(&dice, &workspace, &key("precedence_bad"), None, false)
        .await
        .unwrap_err();
    assert!(
        precedence.contains("rule class expected allowed_rule")
            && precedence.contains("providers expected //:defs.bzl%P")
            && !precedence.contains("admitted file types"),
        "{precedence}"
    );

    let silent = analyze_request(&dice, &workspace, &key("silent"), None, false)
        .await
        .unwrap();
    assert_eq!(provider_value(&silent, &seen), "True|2|2|1|True");
    assert_silent_rule_class_topology(&silent);
    for target in ["silent_string_bad", "silent_grouped_bad"] {
        let error = analyze_request(&dice, &workspace, &key(target), None, false)
            .await
            .unwrap_err();
        assert!(
            error.contains("unsupported silent-filter projection"),
            "{target}: {error}"
        );
    }
    let subrule_filtered =
        analyze_request(&dice, &workspace, &key("subrule_filtered"), None, false)
            .await
            .unwrap();
    assert_eq!(provider_value(&subrule_filtered, &seen), "True");
    let subrule_bad = analyze_request(&dice, &workspace, &key("subrule_bad"), None, false)
        .await
        .unwrap_err();
    assert!(
        subrule_bad.contains("allowed_rule") && subrule_bad.contains("_dep"),
        "{subrule_bad}"
    );

    let initial = analyze_request(&dice, &workspace, &key("aba"), None, false)
        .await
        .unwrap();
    let changed_definitions = definitions.replacen(
        "attrs = {\"dep\": attr.label(allow_rules = [\"allowed_rule\"])}",
        "attrs = {\"dep\": attr.label(allow_rules = [\"other_rule\"])}",
        1,
    );
    fs::write(workspace.join("defs.bzl"), changed_definitions).unwrap();
    let changed = analyze_request(&dice, &workspace, &key("aba"), None, false)
        .await
        .unwrap_err();
    assert!(changed.contains("other_rule"), "{changed}");
    fs::write(workspace.join("defs.bzl"), definitions).unwrap();
    let restored = analyze_request(&dice, &workspace, &key("aba"), None, false)
        .await
        .unwrap();
    assert_eq!(initial, restored);
}

#[tokio::test]
async fn configured_attributes_select_specialize_allocate_dicts_and_predeclare_outputs() {
    let workspace = scratch();
    for package in ["rules", "leaf", "parent"] {
        fs::create_dir_all(workspace.join(package)).unwrap();
    }
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(workspace.join("rules/BUILD.bazel"), "").unwrap();
    fs::write(
        workspace.join("rules/defs.bzl"),
        r#"LeafInfo = provider(fields = {"value": ""})
ParentInfo = provider(fields = {"value": ""})
def _leaf(ctx):
    return [LeafInfo(value = ctx.label.name)]

def _parent(ctx):
    value = "|".join([
        ctx.attr.text,
        ctx.attr.words[1],
        ctx.attr.dep[LeafInfo].value,
        ctx.attr.mapped["key"][LeafInfo].value,
        ctx.attr.reverse[ctx.attr.dep],
        str(ctx.attr.dep in ctx.attr.reverse),
        ctx.attr.grouped["group"][0][LeafInfo].value,
        ctx.outputs.out.path,
        ctx.outputs.outs[0].path,
    ])
    ctx.actions.write(ctx.outputs.out, value)
    return [ParentInfo(value = value), DefaultInfo(files = depset([ctx.outputs.out]))]

leaf = rule(implementation = _leaf)
parent = rule(
    implementation = _parent,
    attrs = {
        "text": attr.string(mandatory = True),
        "words": attr.string_list(mandatory = True),
        "dep": attr.label(mandatory = True),
        "mapped": attr.string_keyed_label_dict(mandatory = True),
        "reverse": attr.label_keyed_string_dict(mandatory = True),
        "grouped": attr.label_list_dict(mandatory = True),
        "out": attr.output(mandatory = True),
        "outs": attr.output_list(mandatory = True),
    },
)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("leaf/BUILD.bazel"),
        "load(\"//rules:defs.bzl\", \"leaf\")\nleaf(name = \"selected\")\nleaf(name = \"mapped\")\nleaf(name = \"grouped\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("parent/BUILD.bazel"),
        r#"load("//rules:defs.bzl", "parent")
config_setting(name = "base", values = {"compilation_mode": "fastbuild"})
config_setting(name = "specific", values = {"compilation_mode": "fastbuild", "stamp": "false"})
config_setting(name = "equal_a", values = {"compilation_mode": "fastbuild"})
config_setting(name = "equal_b", values = {"stamp": "false"})
parent(
    name = "parent",
    text = select({":base": "base", ":specific": "specific"}, no_match_error = "no matching compilation mode"),
    words = select({":equal_a": select({":base": ["same"]}), ":equal_b": ["same"]}) + ["tail"],
    dep = select({":base": "//leaf:selected", "//conditions:default": "//leaf:unselected_missing"}),
    mapped = select({"//conditions:default": {"key": "//leaf:mapped"}}, no_match_error = "default must win"),
    reverse = {"//leaf:selected": "reverse"},
    grouped = {"group": ["//leaf:grouped"]},
    out = "result.txt",
    outs = ["extra.txt"],
)
"#,
    )
    .unwrap();

    let result = root_target_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        "@@//parent:parent",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    let parent_id = ProviderId::new("//rules:defs.bzl", "ParentInfo").unwrap();
    assert_eq!(
        result
            .providers()
            .user(&parent_id)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some(
            format!(
                "specific|tail|selected|mapped|reverse|True|grouped|{}|{}",
                expected_output_path(
                    result.configured_target_key().unwrap().configuration(),
                    "parent/result.txt"
                ),
                expected_output_path(
                    result.configured_target_key().unwrap().configuration(),
                    "parent/extra.txt"
                )
            )
            .as_str()
        )
    );
    assert_eq!(
        result
            .configured_dependencies()
            .map(|key| key.label().to_string())
            .collect::<Vec<_>>(),
        [
            "@@//leaf:selected",
            "@@//leaf:mapped",
            "@@//leaf:selected",
            "@@//leaf:grouped",
            "@@//.slug_test_host:host",
        ]
    );
    assert_eq!(
        result.declared_outputs(),
        [expected_output_path(
            result.configured_target_key().unwrap().configuration(),
            "parent/result.txt"
        )]
    );
}

#[tokio::test]
async fn configured_attribute_no_match_and_ambiguity_fail_before_rule_evaluation() {
    for (name, conditions, selection, expected) in [
        (
            "no_default",
            "config_setting(name = \"opt\", values = {\"compilation_mode\": \"opt\"})",
            "select({\":opt\": \"value\"})",
            "no matching condition and no default",
        ),
        (
            "empty_message",
            r#"config_setting(name = "opt", values = {"compilation_mode": "opt"})"#,
            r#"select({":opt": "value"}, no_match_error = "")"#,
            "no matching condition and no default",
        ),
        (
            "custom_no_default",
            r#"config_setting(name = "opt", values = {"compilation_mode": "opt"})"#,
            r#""prefix" + select({"//conditions:default": "fallback"}, no_match_error = "DEFAULT_BRANCH_ERROR") + REQUIRED"#,
            "choose opt mode for this attribute",
        ),
        (
            "ambiguous",
            "config_setting(name = \"mode\", values = {\"compilation_mode\": \"fastbuild\"})\nconfig_setting(name = \"stamp\", values = {\"stamp\": \"false\"})",
            "select({\":mode\": \"one\", \":stamp\": \"two\"})",
            "ambiguous matching conditions",
        ),
    ] {
        let workspace = scratch();
        fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
        fs::write(
            workspace.join("defs.bzl"),
            r#"REQUIRED = select({":opt": "selected"}, no_match_error = "choose opt mode for this attribute")
def _impl(ctx):
    fail("RULE_EVALUATED")
probe = rule(implementation = _impl, attrs = {"value": attr.string()})
"#,
        )
        .unwrap();
        fs::write(
            workspace.join("BUILD.bazel"),
            format!(
                "load(\":defs.bzl\", \"probe\", \"REQUIRED\")\n{conditions}\nprobe(name = \"probe\", value = {selection})\n"
            ),
        )
        .unwrap();
        let error = root_target_request(
            &Dice::builder().build(DetectCycles::Enabled),
            &workspace,
            "@@//:probe",
            Arc::new(RootActivationTracker::default()),
        )
        .await
        .unwrap_err();
        assert!(error.contains(expected), "{name}: {error}");
        assert!(!error.contains("RULE_EVALUATED"), "{name}: {error}");
        assert!(!error.contains("DEFAULT_BRANCH_ERROR"), "{name}: {error}");
    }
}

#[tokio::test]
async fn selected_configurable_transition_ignores_unselected_branch_and_authenticates_output() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _empty(ctx): return []
setting = rule(implementation = _empty, build_setting = config.string(flag = True))
leaf = rule(implementation = _empty)
def _transition(settings, attr): return {"//:setting": "changed"}
def _empty_transition(settings, attr): return {}
def _multi(settings, attr): return {"//:setting": "first", "//:other": "second"}
configured = transition(implementation = _transition, inputs = [], outputs = ["//:setting"])
empty = transition(implementation = _empty_transition, inputs = [], outputs = [])
multi = transition(implementation = _multi, inputs = [], outputs = ["//:setting", "//:other"])
parent = rule(implementation = _empty, attrs = {"dep": attr.label(cfg = configured), "empty": attr.label(cfg = empty), "multi": attr.label(cfg = multi)})
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "leaf", "parent", "setting")
setting(name = "setting", build_setting_default = "default")
setting(name = "other", build_setting_default = "default")
leaf(name = "selected")
config_setting(name = "choose", values = {"compilation_mode": "fastbuild"})
parent(name = "parent", dep = select({":choose": ":selected", "//conditions:default": ":unselected_missing"}), empty = ":selected", multi = ":selected")
"#,
    )
    .unwrap();

    let result = root_target_request(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        "@@//:parent",
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    let dependency = result.configured_dependencies().next().unwrap();
    assert_eq!(dependency.label().to_string(), "@@//:selected");
    assert_eq!(
        dependency
            .configuration()
            .starlark_option(&CanonicalLabel::parse("@@//:setting").unwrap())
            .and_then(|option| option.value().as_str()),
        Some("changed")
    );
    assert_eq!(result.configured_dependencies().count(), 4);
    let transition_edges = result
        .edges()
        .iter()
        .filter_map(|edge| match edge.kind() {
            ConfiguredEdgeKind::Attribute {
                attribute,
                index,
                dependency:
                    ConfiguredAttributeDependency::Starlark {
                        outputs,
                        exec_group: None,
                    },
                ..
            } => Some((
                attribute.to_string(),
                *index,
                outputs.iter().map(ToString::to_string).collect::<Vec<_>>(),
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        transition_edges,
        [
            ("dep".to_owned(), 0, vec!["@@//:setting".to_owned()]),
            ("empty".to_owned(), 0, vec![]),
            (
                "multi".to_owned(),
                0,
                vec!["@@//:other".to_owned(), "@@//:setting".to_owned()],
            ),
        ]
    );
    assert!(matches!(
        result.edges()[3].kind(),
        slug_analysis_v2::ConfiguredEdgeKind::CandidateExecutionPlatform { index: 0 }
    ));
}

#[tokio::test]
async fn exec_and_executable_attributes_reach_dependency_validation_before_rule_evaluation() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    fs::write(workspace.join("plain.txt"), "plain\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"def _unsupported(ctx):
    fail("RULE_EVALUATED")
def _ok(ctx):
    return [DefaultInfo()]
exec_rule = rule(implementation = _unsupported, attrs = {"dep": attr.label(cfg = "exec")})
executable_rule = rule(implementation = _unsupported, attrs = {"dep": attr.label(cfg = "target", executable = True)})
ok_rule = rule(implementation = _ok)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(":defs.bzl", "exec_rule", "executable_rule", "ok_rule")
exec_rule(name = "exec", dep = ":plain.txt")
executable_rule(name = "executable", dep = ":ok")
ok_rule(name = "ok")
"#,
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    for target in ["exec", "executable"] {
        let tracker = Arc::new(RootActivationTracker::default());
        let key = ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
            typed_action_test_configuration(),
        );
        let error = analyze_request_typed(&dice, &workspace, &key, Some(tracker.clone()), false)
            .await
            .unwrap_err();
        assert!(
            !error.to_string().contains("RULE_EVALUATED"),
            "{target}: {error}"
        );
        assert!(
            !error.to_string().contains("does not yet support attribute"),
            "{target}: {error}"
        );
        let _ = tracker.take();
    }

    // The dependency checks above already analyze :ok in this configuration.
    // Start the explicit cold/warm assertion from an independently cold graph.
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let tracker = Arc::new(RootActivationTracker::default());
    let ok = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:ok").unwrap(),
        test_configuration(),
    );
    let first = analyze_request_typed(&dice, &workspace, &ok, Some(tracker.clone()), false)
        .await
        .unwrap();
    let second = analyze_request_typed(&dice, &workspace, &ok, Some(tracker.clone()), false)
        .await
        .unwrap();
    assert_eq!(first, second);
    assert!(first.actions().is_empty());
    let codes = activation_codes(&tracker.take().0);
    assert!(
        codes
            .iter()
            .any(|code| code == "resolved/@@//:ok=<default>:E"),
        "missing evaluated activation: {codes:#?}"
    );
    assert!(
        codes
            .iter()
            .any(|code| code == "resolved/@@//:ok=<default>:R"),
        "missing warm reuse activation: {codes:#?}"
    );
}

#[tokio::test]
async fn default_exec_configuration_covers_all_label_shapes_selects_first_and_keeps_tool_edges() {
    let workspace = scratch();
    let package = workspace.join("pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(package.join("data.txt"), "source\n").unwrap();
    fs::write(
        package.join("defs.bzl"),
r#"ProbeInfo = provider(fields = {"value": "configured attribute shape proof"})

def _setting(ctx):
    return []

string_setting = rule(
    implementation = _setting,
    attrs = {"scope": attr.string()},
    build_setting = config.string(flag = True),
)

def _tool(ctx):
    out = ctx.actions.declare_file(ctx.label.name)
    ctx.actions.write(out, "tool", is_executable = True)
    return [DefaultInfo(executable = out)]

tool = rule(implementation = _tool, executable = True)

def _probe(ctx):
    if type(ctx.executable.scalar) != "File" or type(ctx.executable.target_tool) != "File":
        fail("ctx.executable did not project executable Files")
    if ctx.executable.optional_tool != None or ctx.attr.optional_tool != None:
        fail("omitted optional executable did not remain None")
    if hasattr(ctx.executable, "ordinary"):
        fail("nonexecutable attribute leaked into ctx.executable")
    if ctx.attr.scalar.label.name != "chosen":
        fail("scalar select was not resolved in the target configuration")
    if [dep.label.name for dep in ctx.attr.vector] != ["chosen", "other"]:
        fail("label_list order changed")
    if [ctx.attr.string_keyed["first"].label.name, ctx.attr.string_keyed["second"].label.name] != ["chosen", "other"]:
        fail("string_keyed_label_dict orientation changed")
    label_keyed = []
    for dep, value in ctx.attr.label_keyed.items():
        label_keyed.append(dep.label.name + ":" + value)
    if label_keyed != ["chosen:first", "other:second"]:
        fail("label_keyed_string_dict orientation changed: %s" % label_keyed)
    if [dep.label.name for dep in ctx.attr.list_dict["group"]] != ["other", "chosen"]:
        fail("label_list_dict orientation changed")
    if ctx.attr.source[DefaultInfo].files.to_list()[0].basename != "data.txt":
        fail("exec source file did not materialize")
    return [ProbeInfo(value = ctx.executable.scalar.basename + ":" + ctx.executable.target_tool.basename)]

probe = rule(
    implementation = _probe,
    attrs = {
        "scalar": attr.label(cfg = "exec", executable = True),
        "target_tool": attr.label(cfg = "target", executable = True),
        "optional_tool": attr.label(cfg = "exec", executable = True),
        "ordinary": attr.label(),
        "vector": attr.label_list(cfg = "exec"),
        "string_keyed": attr.string_keyed_label_dict(cfg = "exec"),
        "label_keyed": attr.label_keyed_string_dict(cfg = "exec"),
        "list_dict": attr.label_list_dict(cfg = "exec"),
        "source": attr.label(cfg = "exec", allow_files = True),
    },
)
"#,
    )
    .unwrap();
    fs::write(
        package.join("BUILD.bazel"),
        r#"load(":defs.bzl", "probe", "string_setting", "tool")
string_setting(name = "switch", build_setting_default = "default", scope = "target")
config_setting(name = "selected", flag_values = {":switch": "selected"})
tool(name = "chosen")
tool(name = "other")
probe(
    name = "probe",
    scalar = select({":selected": ":chosen", "//conditions:default": ":other"}),
    target_tool = ":other",
    vector = [":chosen", ":other"],
    string_keyed = {"first": ":chosen", "second": ":other"},
    label_keyed = {":chosen": "first", ":other": "second"},
    list_dict = {"group": [":other", ":chosen"]},
    source = ":data.txt",
)
"#,
    )
    .unwrap();

    let switch = CanonicalLabel::parse("@@//pkg:switch").unwrap();
    let request_configuration = typed_action_test_configuration().with_starlark_option(
        StarlarkOption::string(switch.clone(), "selected", StarlarkOptionScope::Target),
    );
    let result = root_target_request_with_configuration(
        &Dice::builder().build(DetectCycles::Enabled),
        &workspace,
        "@@//pkg:probe",
        request_configuration.clone(),
        Arc::new(RootActivationTracker::default()),
    )
    .await
    .unwrap();
    assert_eq!(
        provider_value(
            &result,
            &ProviderId::new("//pkg:defs.bzl", "ProbeInfo").unwrap()
        ),
        "chosen:other"
    );
    assert_eq!(
        result
            .configured_target_key()
            .unwrap()
            .configuration()
            .starlark_option(&switch)
            .and_then(|option| option.value().as_str()),
        Some("selected")
    );

    let mut exec_attribute_edges = 0;
    let mut saw_selected_scalar = false;
    let mut saw_source = false;
    let mut saw_target_tool = false;
    for edge in result.edges() {
        let ConfiguredEdgeKind::Attribute {
            attribute,
            hidden: false,
            dependency,
            ..
        } = edge.kind()
        else {
            continue;
        };
        match dependency {
            ConfiguredAttributeDependency::Exec(ConfiguredExecGroup::Default) => {
                exec_attribute_edges += 1;
                assert!(edge.tool(), "{attribute}");
                if attribute == "scalar" {
                    saw_selected_scalar = edge.target().label().to_string() == "@@//pkg:chosen";
                }
                if attribute == "source" {
                    saw_source = edge.target().configured_target().is_none()
                        && edge.target().label().to_string() == "@@//pkg:data.txt";
                    continue;
                }
                let child = edge
                    .configured_target()
                    .expect("rule dependency is configured");
                assert_eq!(
                    child.configuration().kind(),
                    slug_analysis_v2::ConfigurationKind::Exec
                );
                assert!(
                    child.configuration().starlark_option(&switch).is_none(),
                    "target-scoped option leaked to exec dependency {attribute}"
                );
                assert_eq!(
                    child
                        .configuration()
                        .slug_configuration()
                        .unwrap()
                        .target_platform_label()
                        .unwrap()
                        .to_string(),
                    "@@//.slug_test_host:host"
                );
            }
            ConfiguredAttributeDependency::Target => {
                assert_eq!(attribute, "target_tool");
                assert!(!edge.tool());
                saw_target_tool = edge
                    .configured_target()
                    .is_some_and(|child| child.configuration() == &request_configuration);
            }
            ConfiguredAttributeDependency::Starlark { .. } => {
                panic!("unexpected Starlark transition edge for {attribute}")
            }
            ConfiguredAttributeDependency::Exec(ConfiguredExecGroup::Named(name)) => {
                panic!("unexpected named exec group {name}")
            }
            ConfiguredAttributeDependency::Exec(ConfiguredExecGroup::Automatic(label)) => {
                panic!("unexpected automatic exec group {label}")
            }
        }
    }
    assert_eq!(exec_attribute_edges, 10);
    assert!(saw_selected_scalar);
    assert!(saw_source);
    assert!(saw_target_tool);
}

#[tokio::test]
async fn analysis_event_capture_is_target_local_empty_replacing_and_failure_prefix_preserving() {
    let workspace = scratch();
    for package in ["rules", "leaf", "parent"] {
        fs::create_dir_all(workspace.join(package)).unwrap();
    }
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    let definitions = |leaf_body: &str, parent_body: &str| {
        format!(
            r#"LeafInfo = provider(fields = {{"value": "leaf target name"}})
ParentInfo = provider(fields = {{"value": "dependency leaf names"}})

def _leaf_impl(ctx):
{leaf_body}    return [DefaultInfo(files = depset([])), LeafInfo(value = ctx.label.name)]

def _parent_impl(ctx):
{parent_body}    values = [dep[LeafInfo].value for dep in ctx.attr.deps]
    return [DefaultInfo(files = depset([])), ParentInfo(value = ",".join(values))]

leaf = rule(implementation = _leaf_impl)
parent = rule(implementation = _parent_impl, attrs = {{"deps": attr.label_list()}})
"#
        )
    };
    fs::write(
        workspace.join("rules/defs.bzl"),
        definitions(
            "    print(\"LEAF_LOCAL\")\n",
            "    print(\"PARENT_LOCAL\")\n",
        ),
    )
    .unwrap();
    fs::write(workspace.join("rules/BUILD.bazel"), "").unwrap();
    fs::write(
        workspace.join("leaf/BUILD.bazel"),
        "load(\"//rules:defs.bzl\", \"leaf\")\nleaf(name = \"leaf\")\n",
    )
    .unwrap();
    fs::write(
        workspace.join("parent/BUILD.bazel"),
        "load(\"//rules:defs.bzl\", \"parent\")\nparent(name = \"parent\", deps = [\"//leaf:leaf\"])\n",
    )
    .unwrap();
    let configuration = test_configuration();
    let leaf_key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//leaf:leaf").unwrap(),
        configuration.clone(),
    );
    let parent_key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//parent:parent").unwrap(),
        configuration,
    );

    let direct_dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let direct_tracker = Arc::new(AnalysisEventTracker::default());
    analyze_request(
        &direct_dice,
        &workspace,
        &parent_key,
        Some(direct_tracker.clone()),
        false,
    )
    .await
    .unwrap();
    let direct = direct_tracker.take();
    assert!(
        analysis_event(&direct, &workspace, &leaf_key)
            .batch
            .is_none(),
        "{direct:#?}"
    );
    assert!(
        analysis_event(&direct, &workspace, &parent_key)
            .batch
            .is_none(),
        "{direct:#?}"
    );

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(AnalysisEventTracker::default());
    analyze_request(&dice, &workspace, &parent_key, Some(tracker.clone()), true)
        .await
        .unwrap();
    let initial = tracker.take();
    assert_eq!(
        analysis_event(&initial, &workspace, &leaf_key)
            .batch
            .as_ref()
            .map(event_texts),
        Some(vec!["LEAF_LOCAL"])
    );
    assert_eq!(
        analysis_event(&initial, &workspace, &parent_key)
            .batch
            .as_ref()
            .map(event_texts),
        Some(vec!["PARENT_LOCAL"])
    );
    let leaf_batch = analysis_event(&initial, &workspace, &leaf_key)
        .batch
        .as_ref()
        .unwrap();
    let parent_batch = analysis_event(&initial, &workspace, &parent_key)
        .batch
        .as_ref()
        .unwrap();
    assert!(matches!(
        leaf_batch.events(),
        [EvaluationEvent::StarlarkPrint { location, text }]
            if text == "LEAF_LOCAL"
                && location.to_string()
                    == format!("{}:5:10", workspace.join("rules/defs.bzl").display())
    ));
    assert!(matches!(
        parent_batch.events(),
        [EvaluationEvent::StarlarkPrint { location, text }]
            if text == "PARENT_LOCAL"
                && location.to_string()
                    == format!("{}:9:10", workspace.join("rules/defs.bzl").display())
    ));

    fs::write(
        workspace.join("rules/defs.bzl"),
        definitions("    print(\"LEAF_LOCAL\")\n", ""),
    )
    .unwrap();
    analyze_request(&dice, &workspace, &parent_key, Some(tracker.clone()), true)
        .await
        .unwrap();
    let empty = tracker.take();
    assert_eq!(
        analysis_event(&empty, &workspace, &parent_key)
            .batch
            .as_ref()
            .map(event_texts),
        Some(Vec::new())
    );

    fs::write(
        workspace.join("rules/defs.bzl"),
        definitions(
            "    print(\"LEAF_LOCAL\")\n",
            "    print(\"PARENT_RUNTIME_PREFIX\")\n    fail(\"parent runtime\")\n    print(\"PARENT_RUNTIME_AFTER\")\n",
        ),
    )
    .unwrap();
    let error = analyze_request(&dice, &workspace, &parent_key, Some(tracker.clone()), true)
        .await
        .unwrap_err();
    assert!(error.contains("parent runtime"), "{error}");
    let local_failure = tracker.take();
    assert_eq!(
        analysis_event(&local_failure, &workspace, &parent_key)
            .batch
            .as_ref()
            .map(event_texts),
        Some(vec!["PARENT_RUNTIME_PREFIX"])
    );

    fs::write(
        workspace.join("rules/defs.bzl"),
        definitions(
            "    print(\"LEAF_LOCAL\")\n",
            "    print(\"PARENT_RECOVERED\")\n",
        ),
    )
    .unwrap();
    analyze_request(&dice, &workspace, &parent_key, Some(tracker.clone()), true)
        .await
        .unwrap();
    let recovered = tracker.take();
    assert_eq!(
        analysis_event(&recovered, &workspace, &parent_key)
            .batch
            .as_ref()
            .map(event_texts),
        Some(vec!["PARENT_RECOVERED"])
    );

    fs::write(
        workspace.join("rules/defs.bzl"),
        definitions(
            "    print(\"LEAF_RUNTIME_PREFIX\")\n    fail(\"leaf runtime\")\n    print(\"LEAF_RUNTIME_AFTER\")\n",
            "    print(\"PARENT_MUST_NOT_RUN\")\n",
        ),
    )
    .unwrap();
    let error = analyze_request(&dice, &workspace, &parent_key, Some(tracker.clone()), true)
        .await
        .unwrap_err();
    assert!(error.contains("leaf runtime"), "{error}");
    let failed = tracker.take();
    assert_eq!(
        analysis_event(&failed, &workspace, &leaf_key)
            .batch
            .as_ref()
            .map(event_texts),
        Some(vec!["LEAF_RUNTIME_PREFIX"])
    );
    assert_eq!(
        analysis_event(&failed, &workspace, &parent_key)
            .batch
            .as_ref()
            .map(event_texts),
        Some(Vec::new())
    );
}

#[tokio::test]
async fn retained_dice_recomputes_recursive_analysis_only_for_semantic_revisions() {
    let workspace = scratch();
    for package in ["rules", "leaf", "parent", "unrelated"] {
        fs::create_dir_all(workspace.join(package)).unwrap();
    }
    fs::write(workspace.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
    let definitions = |prefix: &str| {
        format!(
            r#"LeafInfo = provider(fields = {{"value": "leaf value"}})
ParentInfo = provider(fields = {{"value": "ordered leaf values"}})

def _leaf_impl(ctx):
    out = ctx.actions.declare_file(ctx.label.name + ".txt")
    ctx.actions.write(out, "{prefix}" + ctx.label.name + "\n")
    return [DefaultInfo(files = depset([out])), LeafInfo(value = "{prefix}" + ctx.label.name)]

def _parent_impl(ctx):
    values = [dep[LeafInfo].value for dep in ctx.attr.deps]
    out = ctx.actions.declare_file(ctx.label.name + ".txt")
    ctx.actions.write(out, ",".join(values) + "\n")
    return [DefaultInfo(files = depset([out])), ParentInfo(value = ",".join(values))]

leaf = rule(implementation = _leaf_impl)
parent = rule(implementation = _parent_impl, attrs = {{"deps": attr.label_list()}})
"#
        )
    };
    fs::write(workspace.join("rules/defs.bzl"), definitions("")).unwrap();
    fs::write(workspace.join("rules/BUILD.bazel"), "").unwrap();
    let complete_leaf_build =
        "load(\"//rules:defs.bzl\", \"leaf\")\nleaf(name = \"first\")\nleaf(name = \"second\")\n";
    fs::write(workspace.join("leaf/BUILD.bazel"), complete_leaf_build).unwrap();
    fs::write(
        workspace.join("parent/BUILD.bazel"),
        "load(\"//rules:defs.bzl\", \"parent\")\nparent(name = \"parent\", deps = [\"//leaf:second\", \"//leaf:first\"])\n",
    )
    .unwrap();

    let dice = Dice::builder().build(DetectCycles::Enabled);
    let tracker = Arc::new(AnalysisTracker::default());
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//parent:parent").unwrap(),
        test_configuration(),
    );

    let (initial, events) = analyze_revision(&dice, &tracker, &workspace, &key).await;
    let parent_id = ProviderId::new("//rules:defs.bzl", "ParentInfo").unwrap();
    assert_eq!(
        initial
            .unwrap()
            .providers()
            .user(&parent_id)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some("second,first")
    );
    assert_analysis_events(
        &events,
        &[
            ("@@//leaf:first", EventKind::Evaluated),
            ("@@//leaf:second", EventKind::Evaluated),
            ("@@//parent:parent", EventKind::Evaluated),
        ],
    );

    let (identical, events) = analyze_revision(&dice, &tracker, &workspace, &key).await;
    assert_eq!(
        identical
            .unwrap()
            .providers()
            .user(&parent_id)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some("second,first")
    );
    assert_analysis_events(&events, &[("@@//parent:parent", EventKind::Reused)]);

    fs::write(workspace.join("unrelated/file.txt"), "unrelated\n").unwrap();
    let (unrelated, events) = analyze_revision(&dice, &tracker, &workspace, &key).await;
    assert_eq!(
        unrelated
            .unwrap()
            .providers()
            .user(&parent_id)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some("second,first")
    );
    assert_analysis_events(
        &events,
        &[
            ("@@//leaf:first", EventKind::Reused),
            ("@@//leaf:second", EventKind::Reused),
            ("@@//parent:parent", EventKind::Reused),
        ],
    );

    fs::write(workspace.join("rules/defs.bzl"), definitions("edited-")).unwrap();
    let (edited, events) = analyze_revision(&dice, &tracker, &workspace, &key).await;
    assert_eq!(
        edited
            .unwrap()
            .providers()
            .user(&parent_id)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some("edited-second,edited-first")
    );
    assert_analysis_events(
        &events,
        &[
            ("@@//leaf:first", EventKind::Evaluated),
            ("@@//leaf:second", EventKind::Evaluated),
            ("@@//parent:parent", EventKind::Evaluated),
        ],
    );

    fs::write(
        workspace.join("leaf/BUILD.bazel"),
        "load(\"//rules:defs.bzl\", \"leaf\")\nleaf(name = \"second\")\n",
    )
    .unwrap();
    let (deleted, events) = analyze_revision(&dice, &tracker, &workspace, &key).await;
    let error = deleted.unwrap_err();
    assert!(
        error.contains("target `@@//leaf:first` was not found"),
        "{error}"
    );
    assert_analysis_events(&events, &[("@@//parent:parent", EventKind::Evaluated)]);

    fs::write(workspace.join("leaf/BUILD.bazel"), complete_leaf_build).unwrap();
    let (recreated, events) = analyze_revision(&dice, &tracker, &workspace, &key).await;
    assert_eq!(
        recreated
            .unwrap()
            .providers()
            .user(&parent_id)
            .unwrap()
            .field("value")
            .and_then(slug_build_api_v2::AnalysisValue::as_str),
        Some("edited-second,edited-first")
    );
    assert_analysis_events(
        &events,
        &[
            ("@@//leaf:first", EventKind::Evaluated),
            ("@@//leaf:second", EventKind::Evaluated),
            ("@@//parent:parent", EventKind::Evaluated),
        ],
    );
}

#[tokio::test]
async fn symbolic_macro_namespace_violation_is_enforced_only_during_analysis_and_restores() {
    let workspace = scratch();
    let package = workspace.join("pkg");
    fs::create_dir_all(&package).unwrap();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        package.join("defs.bzl"),
        r#"def _rule_impl(ctx):
    return [DefaultInfo(files = depset([]))]

made = rule(implementation = _rule_impl)

def _macro_impl(name, visibility, target_name):
    made(name = name, visibility = visibility)
    made(name = target_name, visibility = visibility)

made_macro = macro(
    implementation = _macro_impl,
    attrs = {"target_name": attr.string(mandatory = True, configurable = False)},
)
"#,
    )
    .unwrap();
    let violating_build =
        "load(':defs.bzl', 'made_macro')\nmade_macro(name = 'abc', target_name = 'libabc.so')\n";
    fs::write(package.join("BUILD.bazel"), violating_build).unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let configuration = test_configuration();
    let compliant = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//pkg:abc").unwrap(),
        configuration.clone(),
    );
    let generated = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//pkg:libabc.so").unwrap(),
        configuration,
    );

    analyze_request(&dice, &workspace, &compliant, None, false)
        .await
        .unwrap();
    let first = analyze_request(&dice, &workspace, &generated, None, false)
        .await
        .unwrap_err();
    let expected = "Target @@//pkg:libabc.so declared in symbolic macro 'abc' violates macro naming rules and cannot be built. Name must be the same as the macro's name, or the macro's name followed by '_' (recommended), '-', or '.', and a non-empty string.";
    assert_eq!(first, expected);

    fs::write(
        package.join("BUILD.bazel"),
        "load(':defs.bzl', 'made_macro')\nmade_macro(name = 'libabc', target_name = 'libabc.so')\n",
    )
    .unwrap();
    analyze_request(&dice, &workspace, &generated, None, false)
        .await
        .unwrap();

    fs::write(package.join("BUILD.bazel"), violating_build).unwrap();
    let restored = analyze_request(&dice, &workspace, &generated, None, false)
        .await
        .unwrap_err();
    assert_eq!(restored, expected);
}

#[tokio::test]
async fn native_genrule_and_generated_output_fail_before_configured_work() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def emit():\n    native.genrule(name='blocked',srcs=['missing-src'],toolchains=['missing-toolchain'],cmd='must not run',outs=['blocked.out'])\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl','emit')\nemit()\n",
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    for target in ["blocked", "blocked.out"] {
        let key = ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{target}")).unwrap(),
            test_configuration(),
        );
        let error = analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap_err();
        assert!(
            error.contains("target `@@//:blocked` is not a Starlark rule"),
            "{error}"
        );
        assert!(!error.contains("missing-src") && !error.contains("missing-toolchain"));
    }
}

#[tokio::test]
async fn configurable_alias_selects_actual_and_restores_same_key() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _leaf(ctx): return [DefaultInfo()]\nleaf = rule(implementation = _leaf)\n",
    )
    .unwrap();
    for package in ["cond", "left", "right"] {
        fs::create_dir(workspace.join(package)).unwrap();
    }
    fs::write(
        workspace.join("BUILD.bazel"),
        "platform(name='platform')\nalias(name='selected', actual=select({'//cond:on':'//left:leaf', '//conditions:default':'//right:leaf'}))\n",
    )
    .unwrap();
    let condition = workspace.join("cond/BUILD.bazel");
    fs::write(
        &condition,
        "config_setting(name='on', values={'compilation_mode':'fastbuild'})\n",
    )
    .unwrap();
    for package in ["left", "right"] {
        fs::write(
            workspace.join(format!("{package}/BUILD.bazel")),
            "load('//:defs.bzl', 'leaf')\nleaf(name='leaf')\n",
        )
        .unwrap();
    }
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let configuration = test_configuration();
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:selected").unwrap(),
        configuration.clone(),
    );
    let first = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(first.kind(), &ConfiguredNodeKind::Alias);
    assert_eq!(first.edges().len(), 1);
    assert_eq!(
        first.edges()[0].target().label().to_string(),
        "@@//left:leaf"
    );
    assert_eq!(
        first.edges()[0]
            .target()
            .configured_target()
            .unwrap()
            .configuration(),
        &configuration
    );
    let packages = runfiles_package_names(&first);
    assert!(packages.contains("@@//cond") && packages.contains("@@//left"));

    fs::write(
        &condition,
        "config_setting(name='on', values={'compilation_mode':'opt'})\n",
    )
    .unwrap();
    let changed = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(
        changed.edges()[0].target().label().to_string(),
        "@@//right:leaf"
    );
    assert!(runfiles_package_names(&changed).contains("@@//cond"));
    fs::write(
        &condition,
        "config_setting(name='on', values={'compilation_mode':'fastbuild'})\n",
    )
    .unwrap();
    assert_eq!(
        analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap(),
        first
    );

    let exec = ConfigurationKey::from_slug(
        configuration
            .slug_configuration()
            .unwrap()
            .to_exec_for_platform(&CanonicalLabel::parse("@@//:platform").unwrap())
            .unwrap(),
    );
    let exec_key = ConfiguredTargetKey::new(key.label().clone(), exec.clone());
    let exec_result = analyze_request(&dice, &workspace, &exec_key, None, false)
        .await
        .unwrap();
    assert_eq!(
        exec_result.edges()[0]
            .target()
            .configured_target()
            .unwrap()
            .configuration(),
        &exec
    );
}

#[tokio::test]
async fn native_alias_direct_constraint_selects_target_exec_defaults_and_restores() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name='root')\n").unwrap();
    let build = workspace.join("BUILD.bazel");
    let source = |fallback: &str| {
        format!(
            r#"constraint_setting(name='os', default_constraint_value=':none')
constraint_value(name='none', constraint_setting=':os')
constraint_value(name='linux', constraint_setting=':os')
constraint_value(name='windows', constraint_setting=':os')
constraint_value(name='wasi', constraint_setting=':os')
platform(name='linux_platform', constraint_values=[':linux'])
platform(name='windows_platform', constraint_values=[':windows'])
platform(name='omitted_platform')
filegroup(name='default_leaf', srcs=[])
filegroup(name='changed_leaf', srcs=[])
filegroup(name='none_leaf', srcs=[])
filegroup(name='windows_leaf', srcs=[])
filegroup(name='wasi_leaf', srcs=[])
alias(name='windows_key', actual=':windows')
alias(name='selected', actual=select({{
    ':none': ':none_leaf',
    ':wasi': ':wasi_leaf',
    ':windows_key': ':windows_leaf',
    '//conditions:default': ':{fallback}',
}}))
"#
        )
    };
    fs::write(&build, source("default_leaf")).unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let selected_label = CanonicalLabel::parse("@@//:selected").unwrap();
    let configuration = |platform: &str, exec: bool| {
        let platform = CanonicalLabel::parse(&format!("@@//:{platform}")).unwrap();
        let target = test_configuration()
            .slug_configuration()
            .unwrap()
            .with_host_platform_label(&platform);
        ConfigurationKey::from_slug(if exec {
            target.to_exec_for_platform(&platform).unwrap()
        } else {
            target
        })
    };
    let linux = ConfiguredTargetKey::new(
        selected_label.clone(),
        configuration("linux_platform", false),
    );
    let first = analyze_request(&dice, &workspace, &linux, None, false)
        .await
        .unwrap();
    assert_eq!(
        first.edges()[0].target().label().to_string(),
        "@@//:default_leaf"
    );

    let windows = ConfiguredTargetKey::new(
        selected_label.clone(),
        configuration("windows_platform", false),
    );
    let selected_windows = analyze_request(&dice, &workspace, &windows, None, false)
        .await
        .unwrap();
    assert_eq!(
        selected_windows.edges()[0].target().label().to_string(),
        "@@//:windows_leaf",
        "alias-to-constraint selector key must match the terminal value"
    );
    assert_ne!(selected_windows, first);
    assert_eq!(
        analyze_request(&dice, &workspace, &linux, None, false)
            .await
            .unwrap(),
        first,
        "target-platform A/B/A must restore the original configured result"
    );

    let omitted = ConfiguredTargetKey::new(
        selected_label.clone(),
        configuration("omitted_platform", false),
    );
    let selected_default = analyze_request(&dice, &workspace, &omitted, None, false)
        .await
        .unwrap();
    assert_eq!(
        selected_default.edges()[0].target().label().to_string(),
        "@@//:none_leaf",
        "an omitted platform setting must use its default constraint value"
    );
    for (platform, expected) in [
        ("linux_platform", "@@//:default_leaf"),
        ("windows_platform", "@@//:windows_leaf"),
        ("omitted_platform", "@@//:none_leaf"),
    ] {
        let key = ConfiguredTargetKey::new(selected_label.clone(), configuration(platform, true));
        let result = analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap();
        assert_eq!(result.edges()[0].target().label().to_string(), expected);
        assert_eq!(
            result.edges()[0]
                .target()
                .configured_target()
                .unwrap()
                .configuration(),
            key.configuration(),
            "selected alias child must retain the exec configuration"
        );
    }

    fs::write(&build, source("changed_leaf")).unwrap();
    let changed = analyze_request(&dice, &workspace, &linux, None, false)
        .await
        .unwrap();
    assert_eq!(
        changed.edges()[0].target().label().to_string(),
        "@@//:changed_leaf"
    );
    assert_ne!(changed, first);
    fs::write(&build, source("default_leaf")).unwrap();
    assert_eq!(
        analyze_request(&dice, &workspace, &linux, None, false)
            .await
            .unwrap(),
        first,
        "source A/B/A must restore the original configured result"
    );

    fs::write(
        &build,
        source("default_leaf").replace(
            "default_constraint_value=':none'",
            "default_constraint_value=':windows'",
        ),
    )
    .unwrap();
    let changed_default = analyze_request(&dice, &workspace, &omitted, None, false)
        .await
        .unwrap();
    assert_eq!(
        changed_default.edges()[0].target().label().to_string(),
        "@@//:windows_leaf",
        "editing the setting default must invalidate direct-key truth"
    );
    assert_ne!(changed_default, selected_default);
    assert_eq!(
        analyze_request(&dice, &workspace, &linux, None, false)
            .await
            .unwrap()
            .edges()[0]
            .target()
            .label()
            .to_string(),
        "@@//:default_leaf",
        "an explicit platform value must override the edited setting default"
    );
    fs::write(&build, source("default_leaf")).unwrap();
    assert_eq!(
        analyze_request(&dice, &workspace, &omitted, None, false)
            .await
            .unwrap(),
        selected_default,
        "setting-default source A/B/A must restore the original configured result"
    );
}

#[tokio::test]
async fn native_alias_direct_constraint_rejects_wrong_kind_and_ineligible_owner() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name='root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "Selected = provider(fields={'value':''})\ndef _probe(ctx): return [DefaultInfo(), Selected(value=ctx.attr.text)]\nprobe = rule(implementation=_probe, attrs={'text':attr.string()})\ndisabled_probe = rule(implementation=_probe, attrs={'text':attr.string()}, build_setting=config.bool(flag=True))\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        r#"load(':defs.bzl', 'probe', 'disabled_probe')
constraint_setting(name='os')
constraint_value(name='linux', constraint_setting=':os')
constraint_setting(name='cpu')
constraint_value(name='x86', constraint_setting=':cpu')
platform(name='linux_platform', constraint_values=[':linux', ':x86'])
config_setting(name='fast', values={'compilation_mode':'fastbuild'})
config_setting(name='opt', values={'compilation_mode':'opt'})
filegroup(name='plain', srcs=[])
filegroup(name='first', srcs=[])
filegroup(name='second', srcs=[])
alias(name='linux_key', actual=':linux')
alias(name='nested_setting_key', actual=select({':linux':':fast', '//conditions:default':':opt'}))
alias(name='nested_constraint_key', actual=select({':linux':':linux', '//conditions:default':':x86'}))
alias(name='nested_selected', actual=select({':nested_constraint_key':':first', '//conditions:default':':second'}))
alias(name='equal', actual=select({':linux':':first', ':x86':':first'}))
alias(name='ambiguous', actual=select({':linux':':first', ':x86':':second'}))
alias(name='mixed', actual=select({':linux':':first', ':fast':':second'}))
alias(name='mixed_nonmatch', actual=select({':linux':':first', ':opt':':second'}))
alias(name='wrong_kind', actual=select({':plain':':first', '//conditions:default':':second'}))
alias(name='cycle_a', actual=':cycle_b')
alias(name='cycle_b', actual=':cycle_a')
alias(name='cycle', actual=select({':cycle_a':':first', '//conditions:default':':second'}))
alias(name='selector_cycle', actual=select({':selector_cycle':':linux', '//conditions:default':':linux'}))
alias(name='nested_cycle', actual=select({':selector_cycle':':first', '//conditions:default':':second'}))
disabled_probe(name='ineligible', build_setting_default=False, text=select({':linux':'yes', '//conditions:default':'no'}))
disabled_probe(name='ineligible_alias', build_setting_default=False, text=select({':linux_key':'yes', '//conditions:default':'no'}))
probe(name='nested_setting', text=select({':nested_setting_key':'yes', '//conditions:default':'no'}))
disabled_probe(name='ineligible_nested', build_setting_default=False, text=select({':nested_constraint_key':'yes', '//conditions:default':'no'}))
"#,
    )
    .unwrap();
    let configuration = ConfigurationKey::from_slug(
        test_configuration()
            .slug_configuration()
            .unwrap()
            .with_host_platform_label(&CanonicalLabel::parse("@@//:linux_platform").unwrap()),
    );
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = |name: &str| {
        ConfiguredTargetKey::new(
            CanonicalLabel::parse(&format!("@@//:{name}")).unwrap(),
            configuration.clone(),
        )
    };
    let ineligible_first = analyze_request(&dice, &workspace, &key("ineligible"), None, false)
        .await
        .unwrap_err();
    assert!(
        ineligible_first.contains("not a valid select() condition"),
        "{ineligible_first}"
    );
    let equal = analyze_request(&dice, &workspace, &key("equal"), None, false)
        .await
        .unwrap();
    assert_eq!(equal.edges()[0].target().label().to_string(), "@@//:first");
    let nested_setting = analyze_request(&dice, &workspace, &key("nested_setting"), None, false)
        .await
        .unwrap();
    assert_eq!(
        provider_value(
            &nested_setting,
            &ProviderId::new("//:defs.bzl", "Selected").unwrap(),
        ),
        "yes",
        "a nested alias obtains direct-key eligibility before returning a config_setting"
    );
    let nested_selected = analyze_request(&dice, &workspace, &key("nested_selected"), None, false)
        .await
        .unwrap();
    assert_eq!(
        nested_selected.edges()[0].target().label().to_string(),
        "@@//:first"
    );
    let mixed_nonmatch = analyze_request(&dice, &workspace, &key("mixed_nonmatch"), None, false)
        .await
        .unwrap();
    assert_eq!(
        mixed_nonmatch.edges()[0].target().label().to_string(),
        "@@//:first"
    );
    for (name, expected) in [
        ("ambiguous", "ambiguous matching conditions"),
        (
            "mixed",
            "mixed matching constraint_value and config_setting",
        ),
        ("wrong_kind", "not a config_setting"),
        ("cycle", "cycle"),
        ("nested_cycle", "cycle"),
        ("ineligible", "not a valid select() condition"),
        ("ineligible_alias", "not a valid select() condition"),
        ("ineligible_nested", "not a valid select() condition"),
    ] {
        let error = analyze_request(&dice, &workspace, &key(name), None, false)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{name}: {error}");
    }
    assert_eq!(
        analyze_request(&dice, &workspace, &key("equal"), None, false)
            .await
            .unwrap(),
        equal,
        "cached ineligible errors must not contaminate the eligible condition key"
    );
}

#[tokio::test]
async fn native_alias_direct_constraint_condition_need_recovers_without_partial_result() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name='root')\n").unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "constraint_value(name='linux', constraint_setting='//missing_setting:os')\nplatform(name='platform', constraint_values=[':linux'])\nfilegroup(name='leaf', srcs=[])\nalias(name='selected', actual=select({':linux':':leaf'}))\n",
    )
    .unwrap();
    let configuration = ConfigurationKey::from_slug(
        test_configuration()
            .slug_configuration()
            .unwrap()
            .with_host_platform_label(&CanonicalLabel::parse("@@//:platform").unwrap()),
    );
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:selected").unwrap(),
        configuration,
    );
    let observation = ConfiguredNodeAnalysisObservationKey::new(
        NormalizedAbsolutePath::new(workspace.clone()).unwrap(),
        key.clone(),
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let mut updater = dice.updater_with_data(UserComputationData {
        cycle_detector: Some(analysis_cycle_detector()),
        ..Default::default()
    });
    inject_root_target_inputs(&mut updater, &workspace, root_epoch(&workspace), &[]);
    let outcome = updater.commit().await.compute(&observation).await.unwrap();
    let AnalysisPreparationOutcome::Need(needs) = outcome else {
        panic!("missing constraint setting did not produce Need: {outcome:?}")
    };
    let paths = needs
        .path_observations()
        .unwrap()
        .demands()
        .iter()
        .map(|demand| demand.path().as_path().to_path_buf())
        .collect::<Vec<_>>();
    assert!(
        paths.contains(&workspace.join("missing_setting")),
        "{paths:?}"
    );

    fs::create_dir(workspace.join("missing_setting")).unwrap();
    fs::write(
        workspace.join("missing_setting/BUILD.bazel"),
        "constraint_setting(name='os')\n",
    )
    .unwrap();
    let mut updater = dice.updater();
    updater
        .changed_to(path_observation_shards(&root_epoch(&workspace)))
        .unwrap();
    updater.commit().await;
    let result = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(result.edges()[0].target().label().to_string(), "@@//:leaf");
}

#[tokio::test]
async fn configurable_alias_propagates_condition_and_child_needs_without_publication() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _empty(ctx): return []\nsetting = rule(implementation=_empty, attrs={'dep':attr.label(default='//condition_dep:leaf')}, build_setting=config.string(flag=True))\nleaf = rule(implementation=_empty)\n",
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "config_setting(name='on', flag_values={'//flags:mode':'ready'})\nalias(name='selected', actual=select({':on':'//late:leaf'}))\n",
    )
    .unwrap();
    fs::create_dir(workspace.join("flags")).unwrap();
    fs::write(
        workspace.join("flags/BUILD.bazel"),
        "load('//:defs.bzl','setting')\nsetting(name='mode', build_setting_default='ready')\n",
    )
    .unwrap();
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:selected").unwrap(),
        test_configuration().with_starlark_option(StarlarkOption::string(
            CanonicalLabel::parse("@@//flags:mode").unwrap(),
            "ready",
            StarlarkOptionScope::Default,
        )),
    );
    let observation = ConfiguredNodeAnalysisObservationKey::new(
        NormalizedAbsolutePath::new(workspace.clone()).unwrap(),
        key.clone(),
    )
    .unwrap();
    async fn observed_need(
        dice: &Arc<Dice>,
        workspace: &std::path::Path,
        key: &ConfiguredNodeAnalysisObservationKey,
    ) -> Vec<PathBuf> {
        let mut updater = dice.updater_with_data(UserComputationData {
            cycle_detector: Some(analysis_cycle_detector()),
            ..Default::default()
        });
        let epoch = root_epoch(workspace);
        inject_root_target_inputs(&mut updater, workspace, epoch, &[]);
        let outcome = updater.commit().await.compute(key).await.unwrap();
        let AnalysisPreparationOutcome::Need(needs) = outcome else {
            panic!("missing alias dependencies did not produce Need: {outcome:?}")
        };
        needs
            .path_observations()
            .unwrap()
            .demands()
            .iter()
            .map(|demand| demand.path().as_path().to_path_buf())
            .collect()
    }
    let paths = observed_need(&dice, &workspace, &observation).await;
    assert!(
        paths.contains(&workspace.join("condition_dep")),
        "{paths:?}"
    );
    // Selected-prerequisite validation must prepare the condition's setting
    // before the alias branch is knowable. The second frontier then asks for
    // the selected child without prematurely publishing the alias node.
    fs::create_dir(workspace.join("condition_dep")).unwrap();
    fs::write(
        workspace.join("condition_dep/BUILD.bazel"),
        "load('//:defs.bzl', 'leaf')\nleaf(name='leaf')\n",
    )
    .unwrap();
    let mut updater = dice.updater();
    updater
        .changed_to(path_observation_shards(&root_epoch(&workspace)))
        .unwrap();
    updater.commit().await;
    let paths = observed_need(&dice, &workspace, &observation).await;
    assert!(paths.contains(&workspace.join("late")), "{paths:?}");
    fs::create_dir(workspace.join("late")).unwrap();
    fs::write(
        workspace.join("late/BUILD.bazel"),
        "load('//:defs.bzl', 'leaf')\nleaf(name='leaf')\n",
    )
    .unwrap();
    let mut updater = dice.updater();
    updater
        .changed_to(path_observation_shards(&root_epoch(&workspace)))
        .unwrap();
    updater.commit().await;
    let result = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    assert_eq!(
        result.edges()[0].target().label().to_string(),
        "@@//late:leaf"
    );
}

#[tokio::test]
async fn configurable_alias_rejects_invalid_configured_selections() {
    for (name, conditions, actual, expected) in [
        (
            "none",
            "",
            "select({'//conditions:default':None})",
            "must resolve to a label",
        ),
        (
            "no_match",
            "config_setting(name='opt', values={'compilation_mode':'opt'})",
            "select({':opt':':leaf'})",
            "no matching condition and no default",
        ),
        (
            "ambiguous",
            "config_setting(name='a', values={'compilation_mode':'fastbuild'})\nconfig_setting(name='b', values={'stamp':'false'})",
            "select({':a':':leaf', ':b':':other'})",
            "ambiguous matching conditions",
        ),
    ] {
        let workspace = scratch();
        fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
        fs::write(
            workspace.join("BUILD.bazel"),
            format!("{conditions}\nalias(name='selected', actual={actual})\n"),
        )
        .unwrap();
        let key = ConfiguredTargetKey::new(
            CanonicalLabel::parse("@@//:selected").unwrap(),
            test_configuration(),
        );
        let error = analyze_request(
            &Dice::builder().build(DetectCycles::Enabled),
            &workspace,
            &key,
            None,
            false,
        )
        .await
        .unwrap_err();
        assert!(error.contains(expected), "{name}: {error}");
    }

    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name='root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        "def _leaf(ctx): return []\nleaf=rule(implementation=_leaf)\n",
    )
    .unwrap();
    let build = workspace.join("BUILD.bazel");
    let valid =
        "load(':defs.bzl','leaf')\nleaf(name='leaf')\nalias(name='selected', actual=':leaf')\n";
    let invalid = "load(':defs.bzl','leaf')\nleaf(name='leaf')\nalias(name='selected', actual=select({'//conditions:default':None}))\n";
    fs::write(&build, valid).unwrap();
    let dice = Dice::builder().build(DetectCycles::Enabled);
    let key = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:selected").unwrap(),
        test_configuration(),
    );
    let first = analyze_request(&dice, &workspace, &key, None, false)
        .await
        .unwrap();
    fs::write(&build, invalid).unwrap();
    assert!(
        analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap_err()
            .contains("must resolve to a label")
    );
    fs::write(&build, valid).unwrap();
    assert_eq!(
        analyze_request(&dice, &workspace, &key, None, false)
            .await
            .unwrap(),
        first
    );
}

#[tokio::test]
async fn nonempty_attached_aspect_fails_before_child_analysis_and_preserves_siblings() {
    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name = 'root')\n").unwrap();
    fs::write(
        workspace.join("defs.bzl"),
        r#"ChildInfo = provider(fields = {"value": ""})

def _scan(target, ctx):
    fail("aspect-implementation-ran")

scan = aspect(implementation = _scan)

def _child(ctx):
    out = ctx.actions.declare_file("child.txt")
    ctx.actions.write(out, "child")
    return [ChildInfo(value = "child"), DefaultInfo(files = depset([out]))]

child = rule(implementation = _child)

def _probe(ctx):
    value = ctx.attr.deps[0][ChildInfo].value if ctx.attr.deps else "zero"
    out = ctx.actions.declare_file(ctx.label.name + ".txt")
    ctx.actions.write(out, value)
    return [ChildInfo(value = value), DefaultInfo(files = depset([out]))]

probe = rule(
    implementation = _probe,
    attrs = {"deps": attr.label_list(aspects = [scan], providers = [ChildInfo])},
)

def _plain(ctx):
    return [ChildInfo(value = "plain")]

plain = rule(implementation = _plain)
"#,
    )
    .unwrap();
    fs::write(
        workspace.join("BUILD.bazel"),
        "load(':defs.bzl', 'child', 'plain', 'probe')\nchild(name = 'child')\nprobe(name = 'attached', deps = [':child'])\nprobe(name = 'zero', deps = [])\nplain(name = 'sibling')\n",
    )
    .unwrap();

    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let tracker = Arc::new(AnalysisTracker::default());
    let attached = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:attached").unwrap(),
        test_configuration(),
    );
    let error = analyze_request(&dice, &workspace, &attached, Some(tracker.clone()), false)
        .await
        .unwrap_err();
    assert!(
        error
            .contains("configured attached aspect application for attribute 'deps' is unsupported"),
        "{error}"
    );
    let activations = tracker.take();
    assert!(
        !activations
            .iter()
            .any(|activation| activation.label == "@@//:child"),
        "child analysis ran before the aspect guard: {activations:#?}"
    );

    let provider = ProviderId::new("//:defs.bzl", "ChildInfo").unwrap();
    let sibling = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:sibling").unwrap(),
        test_configuration(),
    );
    let sibling = analyze_request(&dice, &workspace, &sibling, None, false)
        .await
        .unwrap();
    assert_eq!(provider_value(&sibling, &provider), "plain");

    let zero = ConfiguredTargetKey::new(
        CanonicalLabel::parse("@@//:zero").unwrap(),
        test_configuration(),
    );
    let zero = analyze_request(&dice, &workspace, &zero, None, false)
        .await
        .unwrap();
    assert_eq!(provider_value(&zero, &provider), "zero");
    assert_eq!(zero.actions().len(), 1);
}

/// Pinned ActionFactory141-162 and StarlarkRuleContextTest1144-1189: sibling
/// location is independent of current output ownership; symlink remains native.
/// Actions191-220 and SymlinkAction429-448: equivalent registrations retain the
/// first action despite progress differences; input/executable differences conflict.
#[tokio::test]
async fn declared_file_siblings_feed_native_symlinks_and_restore_source_configuration() {
    use slug_build_api_v2::AnalysisArtifact;

    let workspace = scratch();
    fs::write(workspace.join("MODULE.bazel"), "module(name='root')\nbazel_dep(name='dep',version='1.0.0')\nlocal_path_override(module_name='dep',path='dep')\n").unwrap();
    fs::create_dir_all(workspace.join("dep")).unwrap();
    fs::write(
        workspace.join("dep/MODULE.bazel"),
        "module(name='dep',version='1.0.0')\n",
    )
    .unwrap();
    fs::write(workspace.join("dep/REPO.bazel"), "").unwrap();
    fs::write(workspace.join("dep/.bazelignore"), "").unwrap();
    let source = r#"def _producer(ctx):
    out = ctx.actions.declare_file('sub/input.o')
    ctx.actions.write(out, 'producer')
    return [DefaultInfo(files=depset([out]))]
producer = rule(implementation=_producer)
def _probe(ctx):
    src = ctx.actions.declare_file('source.link', sibling=ctx.file.src)
    same = ctx.actions.declare_file(filename='./source.link', sibling=ctx.file.src)
    if src != same: fail('sibling declaration identity changed')
    dep = ctx.actions.declare_file(filename='dependency.link', sibling=ctx.file.dep)
    ctx.actions.symlink(output=src, target_file=ctx.file.src, progress_message='first source')
    ctx.actions.symlink(output=src, target_file=ctx.file.src, progress_message='repeat source')
    ctx.actions.symlink(output=dep, target_file=ctx.file.dep, progress_message='first dependency')
    ctx.actions.symlink(output=dep, target_file=ctx.file.dep, progress_message='repeat dependency')
    return [DefaultInfo(files=depset([src, dep]))]
probe = rule(implementation=_probe, attrs={'src':attr.label(allow_single_file=True), 'dep':attr.label(allow_single_file=True, cfg='exec')})
"#;
    let build = "load(':defs.bzl','producer','probe')\nexports_files(['lib/input.h','lib/other.h'])\nproducer(name='producer')\nprobe(name='subject',src='lib/input.h',dep=':producer')\n";
    for package in [
        &workspace,
        &workspace.join("pkg"),
        &workspace.join("dep/pkg"),
    ] {
        fs::create_dir_all(package.join("lib")).unwrap();
        fs::write(package.join("defs.bzl"), source).unwrap();
        fs::write(package.join("BUILD.bazel"), build).unwrap();
        for file in ["input.h", "other.h"] {
            fs::write(package.join("lib").join(file), "source\n").unwrap();
        }
    }
    for observed in [false, true] {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        for (package, label, prefix) in [
            (workspace.clone(), "@@//:subject", ""),
            (workspace.join("pkg"), "@@//pkg:subject", "pkg/"),
            (
                workspace.join("dep/pkg"),
                "@@dep+//pkg:subject",
                "external/dep+/pkg/",
            ),
        ] {
            let request = |config: ConfigurationKey| {
                let workspace = &workspace;
                let dice = &dice;
                async move {
                    let tracker = Arc::new(RootActivationTracker::default());
                    let epoch = root_epoch(workspace);
                    if observed {
                        observed_root_target_request_with_inputs(
                            dice,
                            workspace,
                            label,
                            config,
                            tracker,
                            epoch,
                            &[("dep+", "dep")],
                        )
                        .await
                    } else {
                        root_target_request_with_inputs(
                            dice,
                            workspace,
                            label,
                            config,
                            tracker,
                            epoch,
                            &[("dep+", "dep")],
                        )
                        .await
                    }
                }
            };
            let target = cc_configure_features::config(&[]);
            let execution = ConfigurationKey::from_slug(
                target.slug_configuration().unwrap().to_exec().unwrap(),
            );
            for (execution, config) in [(false, target), (true, execution)] {
                let first = request(config.clone()).await.unwrap_or_else(|error| {
                    panic!("observed={observed} execution={execution} {label}: {error}")
                });
                assert_eq!(first.actions().len(), 2);
                let owner = first.configured_target_key().unwrap().artifact_owner();
                let files = first.providers().default_info().unwrap().file_artifacts();
                for (index, relative) in ["lib/source.link", "sub/dependency.link"]
                    .into_iter()
                    .enumerate()
                {
                    let AnalysisArtifact::Derived {
                        owner: actual,
                        output,
                    } = &files[index]
                    else {
                        panic!("current declaration")
                    };
                    assert_eq!(actual, &owner);
                    assert_eq!(
                        output.root().configuration(),
                        config.slug_configuration().unwrap()
                    );
                    assert_eq!(output.root_relative_path(), format!("{prefix}{relative}"));
                    let link = first.actions()[index].symlink_spec().unwrap();
                    assert_eq!(link.output(), output);
                    assert_eq!(
                        link.progress_message(),
                        Some(["first source", "first dependency"][index])
                    );
                    let SymlinkTarget::Artifact { input, .. } = link.target() else {
                        panic!("artifact symlink")
                    };
                    if index == 0 {
                        assert!(matches!(input, AnalysisArtifact::Source(_)));
                        assert_eq!(input.path(), format!("{prefix}lib/input.h"));
                    } else {
                        let AnalysisArtifact::Derived {
                            owner: dependency,
                            output: input,
                        } = input
                        else {
                            panic!("derived dependency")
                        };
                        assert_ne!(dependency, &owner);
                        assert_eq!(input.root_relative_path(), format!("{prefix}sub/input.o"));
                        let structural = config.slug_configuration().unwrap();
                        let expected = structural
                            .to_exec_for_platform(&structural.host_platform_label().unwrap())
                            .unwrap();
                        assert!(
                            input.root().configuration() == &expected,
                            "dependency must use the selected host execution platform"
                        );
                    }
                }
                for (path, original, changed) in [
                    (
                        package.join("BUILD.bazel"),
                        build,
                        build.replace("src='lib/input.h'", "src='lib/other.h'"),
                    ),
                    (
                        package.join("defs.bzl"),
                        source,
                        source.replace("source.link", "changed.link"),
                    ),
                ] {
                    fs::write(&path, changed).unwrap();
                    assert_ne!(request(config.clone()).await.unwrap(), first);
                    fs::write(path, original).unwrap();
                    assert_eq!(request(config.clone()).await.unwrap(), first);
                }
                for replacement in [
                    "target_file=ctx.file.dep, progress_message='repeat source'",
                    "target_file=ctx.file.src, is_executable=True, progress_message='repeat source'",
                ] {
                    fs::write(
                        package.join("defs.bzl"),
                        source.replace(
                            "target_file=ctx.file.src, progress_message='repeat source'",
                            replacement,
                        ),
                    )
                    .unwrap();
                    let error = request(config.clone()).await.unwrap_err();
                    assert!(
                        error.contains("action output declared more than once:"),
                        "observed={observed} execution={execution} {label}: {error}"
                    );
                    fs::write(package.join("defs.bzl"), source).unwrap();
                    assert_eq!(request(config.clone()).await.unwrap(), first);
                }
                let changed = cc_configure_features::config(&[(
                    NativeCommandOption::ExperimentalSaveFeatureState,
                    "true",
                )]);
                let changed = if execution {
                    ConfigurationKey::from_slug(
                        changed.slug_configuration().unwrap().to_exec().unwrap(),
                    )
                } else {
                    changed
                };
                assert_ne!(request(changed).await.unwrap(), first);
                assert_eq!(request(config).await.unwrap(), first);
            }
        }
    }
    fs::remove_dir_all(workspace).unwrap();
}

#[path = "starlark_rule/make_variable_context_tests.rs"]
mod make_variable_context_tests;

#[path = "starlark_rule/shell_environment_context_tests.rs"]
mod shell_environment_context_tests;

#[path = "starlark_rule/depset_truth_context_tests.rs"]
mod depset_truth_context_tests;

#[path = "starlark_rule/args_callback_context_tests.rs"]
mod args_callback_context_tests;

#[path = "starlark_rule/args_callback_lifecycle_tests.rs"]
mod args_callback_lifecycle_tests;

#[path = "starlark_rule/run_environment_info_tests.rs"]
mod run_environment_info_tests;

mod provider_callables;

#[path = "starlark_rule/apple_builtin_tests.rs"]
mod apple_builtin_tests;

#[path = "starlark_rule/source_table_sharing_tests.rs"]
mod source_table_sharing_tests;

#[path = "starlark_rule/builtin_fixture.rs"]
mod builtin_fixture;

#[path = "starlark_rule/resource_set_tests.rs"]
mod resource_set_tests;

#[path = "starlark_rule/build_info_transform_tests.rs"]
mod build_info_transform_tests;
