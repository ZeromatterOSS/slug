/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::borrow::Borrow;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;
use std::future::Future;
use std::hash::Hash;
use std::hash::Hasher;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::task::Poll;

#[cfg(feature = "resource-set-test-support")]
#[path = "resource_set_counter_support.rs"]
mod resource_set_counter_support;

#[cfg(all(test, target_os = "linux"))]
#[path = "progress_refusal_diagnostic.rs"]
mod progress_refusal_diagnostic;

#[cfg(feature = "native-probe-observer")]
macro_rules! begin_probe_phase {
    ($binding:ident, $runtime:expr, $phase:ident) => {
        let $binding = $runtime.probe_phase(super::probe_observer::Phase::$phase);
    };
}
#[cfg(not(feature = "native-probe-observer"))]
macro_rules! begin_probe_phase {
    ($binding:ident, $runtime:expr, $phase:ident) => {};
}
#[cfg(feature = "native-probe-observer")]
macro_rules! finish_probe_phase {
    ($binding:ident) => {
        if let Some(phase) = $binding {
            phase.finish();
        }
    };
}
#[cfg(not(feature = "native-probe-observer"))]
macro_rules! finish_probe_phase {
    ($binding:ident) => {};
}

use allocative::Allocative;
use anyhow::Context;
use async_trait::async_trait;
#[cfg(test)]
use dice::ActivationData;
#[cfg(test)]
use dice::ActivationTracker;
use dice::DetectCycles;
use dice::Dice;
use dice::DiceComputations;
use dice::DiceLiveContextId;
use dice::DiceTransactionUpdater;
#[cfg(test)]
use dice::DynKey;
use dice::InjectedKey;
use dice::Key;
#[cfg(test)]
use dice::RichActivation;
#[cfg(test)]
use dice::RootActivation;
use dice::UserComputationData;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;
use slug_analysis_v2::AnalysisError;
use slug_analysis_v2::AnalysisErrorKind;
use slug_analysis_v2::CommandConfigurationPreparationKey;
use slug_analysis_v2::CommandConfigurationPreparationObservationKey;
use slug_analysis_v2::CommandConfigurationPreparationOuterError;
use slug_analysis_v2::ConfigurationKey;
use slug_analysis_v2::ConfigurationKind;
use slug_analysis_v2::ConfiguredActionPlatformConstraint;
use slug_analysis_v2::ConfiguredActionView;
use slug_analysis_v2::ConfiguredEdge;
use slug_analysis_v2::ConfiguredNodeAnalysisKey;
use slug_analysis_v2::ConfiguredNodeAnalysisObservationKey;
use slug_analysis_v2::ConfiguredNodeKey;
use slug_analysis_v2::ConfiguredNodeKind;
use slug_analysis_v2::ConfiguredNodeResult;
use slug_analysis_v2::ConfiguredTargetKey;
#[cfg(test)]
use slug_analysis_v2::analysis_cycle_detector;
use slug_analysis_v2::prepare_configured_node_analysis;
use slug_analysis_v2::prepare_configured_node_analysis_observed;
use slug_bzlmod_v2::BzlmodCommandPolicyKey;
use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
use slug_bzlmod_v2::HostRepositorySourceFileKey;
use slug_bzlmod_v2::HostRepositorySourceFileObservationKey;
use slug_bzlmod_v2::HostRepositorySourceFileValue;
use slug_bzlmod_v2::HostRepositorySourceObservation;
use slug_bzlmod_v2::HostRepositorySourceObservationEpochKey;
use slug_bzlmod_v2::HostRepositorySourceObservationError;
use slug_bzlmod_v2::HostRepositorySourceObservationKey;
use slug_bzlmod_v2::HostRepositorySourceRoute;
use slug_bzlmod_v2::HostSelectedExtensionOwner;
use slug_bzlmod_v2::LockfileMode;
use slug_bzlmod_v2::RegistryRequestGeneration;
use slug_bzlmod_v2::RegistryRequestGenerationKey;
use slug_bzlmod_v2::RegistryUrls;
use slug_bzlmod_v2::RepositoryExecuteEpoch;
use slug_bzlmod_v2::RepositoryExecuteEpochKey;
use slug_bzlmod_v2::RepositoryExecuteTranscript;
use slug_bzlmod_v2::RepositoryFilesystemEpoch;
use slug_bzlmod_v2::RepositoryFilesystemEpochKey;
use slug_bzlmod_v2::RepositoryFilesystemRecord;
use slug_bzlmod_v2::RepositoryFilesystemTranscript;
use slug_bzlmod_v2::RepositoryMaterializationGeneration;
use slug_bzlmod_v2::RepositoryMaterializationGenerationKey;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::RepositoryMaterializationRequestId;
use slug_bzlmod_v2::RepositoryMaterializationResultEpoch;
use slug_bzlmod_v2::RepositoryMaterializationResultEpochKey;
use slug_bzlmod_v2::RepositorySourceFileError;
use slug_bzlmod_v2::RootModuleCommandPolicyKey;
use slug_bzlmod_v2::RootModuleEnvironmentPolicyKey;
use slug_bzlmod_v2::RootModuleGraph;
use slug_bzlmod_v2::RootModuleGraphKey;
use slug_bzlmod_v2::RootModuleLoadingAnchor;
use slug_bzlmod_v2::RootModuleLoadingAnchorError;
use slug_bzlmod_v2::RootModuleLoadingAnchorKey;
use slug_bzlmod_v2::RootModuleLoadingAnchorObservationKey;
use slug_bzlmod_v2::RootModuleLockfileModeKey;
use slug_bzlmod_v2::RootModuleRegistryUrlsKey;
use slug_bzlmod_v2::RootPackagePolicyInputs;
#[cfg(test)]
use slug_bzlmod_v2::RootRepositoryRouteKey;
#[cfg(test)]
use slug_bzlmod_v2::RootRepositoryRouteObservationKey;
use slug_bzlmod_v2::SelectedExtensionDownloadEpoch;
use slug_bzlmod_v2::SelectedExtensionDownloadEpochKey;
use slug_bzlmod_v2::SelectedExtensionDownloadRequest;
use slug_bzlmod_v2::SelectedExtensionDownloadTransaction;
use slug_bzlmod_v2::SelectedExtensionDownloadVerified;
use slug_bzlmod_v2::SourcePreparationOutcome as PreparationOutcome;
use slug_bzlmod_v2::host_repository_relative_path;
use slug_bzlmod_v2::inject_registry_request_inputs;
use slug_bzlmod_v2::inject_root_module_request_inputs;
use slug_bzlmod_v2::inject_root_package_policy_inputs;
use slug_configuration_v2::CommandConfigurationOverlay;
use slug_configuration_v2::SlugConfiguration;
use slug_configuration_v2::SlugConfigurationProjection;
use slug_events_v2::EvaluationEvent;
use slug_events_v2::EventBatch;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::PackagePath;
use slug_identity_v2::TargetName;
use slug_identity_v2::TargetPattern;
use slug_loading_v2::BzlModuleEvaluator;
use slug_loading_v2::HostRootRepositoryLoadRouteError;
use slug_loading_v2::HostRootRepositoryLoadRouteKey;
use slug_loading_v2::HostRootRepositoryLoadRouteObservationError;
use slug_loading_v2::HostRootRepositoryLoadRouteObservationKey;
use slug_loading_v2::LegacyLoadedPackage;
use slug_loading_v2::LoadedPackage;
use slug_loading_v2::ObservedRootPackageLoad;
use slug_loading_v2::RepositoryPackageLoadError;
use slug_loading_v2::RepositoryPackageLoadKey;
use slug_loading_v2::RepositoryPackageLoadObservationKey;
use slug_loading_v2::RootPackageLoadError;
use slug_loading_v2::RootPackageLoadKey;
use slug_loading_v2::RootPackageLoadObservationKey;
#[cfg(test)]
use slug_loading_v2::bzl_load_cycle_detector;
use slug_loading_v2::keys::WorkspaceDirectoryEntry;
use slug_loading_v2::keys::WorkspaceDirectoryEntryKind;
use slug_loading_v2::keys::WorkspaceDirectoryKey;
use slug_loading_v2::keys::WorkspaceDirectorySnapshot;
use slug_loading_v2::keys::WorkspaceDirectorySnapshotKey;
use slug_loading_v2::keys::WorkspaceDirectoryValue;
use slug_query_v2::CqueryQueryEnvironment;
use slug_query_v2::ObservedRootQueryCommand;
use slug_query_v2::QueryError;
use slug_query_v2::QueryExpression;
use slug_query_v2::QueryOrder;
use slug_query_v2::QueryOutput;
use slug_query_v2::QueryOutputCompletion;
use slug_query_v2::QueryPolicy;
use slug_query_v2::RootQueryCommandKey;
use slug_query_v2::RootQueryCommandObservationKey;
use slug_query_v2::TargetSet;
use slug_query_v2::cquery_literals;
use slug_query_v2::evaluate_cquery_query;
use slug_query_v2::evaluate_loading_query_with_policy_and_output_completion;
use slug_query_v2::preflight_cquery_query;
use slug_query_v2::render_sorted_unfactored_dot;
use slug_query_v2::validate_cquery_query;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::ObservedPathFrontierError;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationEpochKey;
use slug_workspace_v2::PathObservationKey;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;
use slug_workspace_v2::PathOutcome;
use slug_workspace_v2::WorkspaceFileKey;
use slug_workspace_v2::WorkspaceFileValue;
use slug_workspace_v2::WorkspaceRawFileValue;
use slug_workspace_v2::WorkspaceRawSnapshot;
use slug_workspace_v2::WorkspaceRawSnapshotKey;
use slug_workspace_v2::WorkspaceSnapshot;
use slug_workspace_v2::WorkspaceSnapshotKey;
#[cfg(test)]
use slug_workspace_v2::path_observation_shards;
use starlark_map::Hashed;
use starlark_map::small_map::SmallMap;
use starlark_map::sorted_map::SortedMap;
use starlark_map::small_set::SmallSet;

use super::RuntimeMode;
use super::configured_action_closure::ConfiguredActionClosureError;
use super::configured_action_closure::ValidatedActionClosure;
use super::demands::SelectedWorkspaceDemands;
use super::demands::WorkspaceDemandOwner;
use super::events::AcceptedCommand;
use super::events::AcceptedEventEpoch;
use super::events::AttemptEffectTracker;
use super::events::CommandEffectError;
use super::events::CommandEffectOwner;
use super::events::EventReconciliationPolicy;
use super::events::ProvisionalEventEpoch;
use super::events::SealedCommandAttempt;
use super::events::SelectedCommandSidecars;
use super::events::SelectedTerminalToken;
use super::events::TerminalOutput;
use super::request_revision::NativeFinalization;
use super::request_revision::RequestRevisionError;
use super::request_revision::RequestRevisionKey;
use super::request_revision::SourceCertificate;
use super::starlark::evaluate_file;

pub trait IncrementalEngine {
    fn runtime_mode(&self) -> RuntimeMode;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OneShotIncrementalEngine;

impl IncrementalEngine for OneShotIncrementalEngine {
    fn runtime_mode(&self) -> RuntimeMode {
        RuntimeMode::OneShot
    }
}

/// The result of evaluating the root Starlark files for one workspace.
///
/// This is intentionally just the Stage 2 runtime boundary. Stage 4 owns
/// Bazel file loading and Stage 5 owns the full `MODULE.bazel` global surface.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct WorkspaceEvaluation {
    pub module: EvaluatedFile,
    pub build: EvaluatedFile,
    pub revision: WorkspaceRevision,
}

/// The one committed request revision shared by root and package loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative)]
pub struct WorkspaceRevision(u64);

/// A complete external observation of one workspace file.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct WorkspaceFileObservation {
    pub path: PathBuf,
    pub value: WorkspaceFileValue,
}

impl WorkspaceFileObservation {
    /// Read one path outside DICE and retain missing and failed reads distinctly.
    pub fn read(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let value = match std::fs::read_to_string(&path) {
            Ok(source) => WorkspaceFileValue::Present(Arc::new(source)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                WorkspaceFileValue::Absent
            }
            Err(error) => WorkspaceFileValue::ReadError(Arc::new(error.to_string())),
        };
        Self { path, value }
    }
}

/// A complete raw-byte observation of one workspace file.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct WorkspaceRawFileObservation {
    pub path: PathBuf,
    pub value: WorkspaceRawFileValue,
}

impl WorkspaceRawFileObservation {
    fn from_text(observation: &WorkspaceFileObservation) -> Self {
        Self {
            path: observation.path.clone(),
            value: match &observation.value {
                WorkspaceFileValue::Present(source) => {
                    WorkspaceRawFileValue::Present(Arc::from(source.as_bytes()))
                }
                WorkspaceFileValue::Absent => WorkspaceRawFileValue::Absent,
                WorkspaceFileValue::ReadError(error) => {
                    WorkspaceRawFileValue::ReadError(error.clone())
                }
            },
        }
    }
}

/// A complete external observation of one direct workspace directory.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct WorkspaceDirectoryObservation {
    pub path: PathBuf,
    pub value: WorkspaceDirectoryValue,
}

/// Externally observed workspace state supplied to one runtime request.
///
/// Files-only callers remain convenient through 'Self::from_files', but the
/// resulting request still injects an explicit empty directory snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct WorkspaceObservation {
    pub files: Vec<WorkspaceFileObservation>,
    pub raw_files: Vec<WorkspaceRawFileObservation>,
    pub directories: Vec<WorkspaceDirectoryObservation>,
}

impl WorkspaceObservation {
    pub fn from_files(files: impl IntoIterator<Item = WorkspaceFileObservation>) -> Self {
        let files = files.into_iter().collect::<Vec<_>>();
        Self {
            raw_files: files
                .iter()
                .map(WorkspaceRawFileObservation::from_text)
                .collect(),
            files,
            directories: Vec::new(),
        }
    }
}

/// Read a complete workspace snapshot outside DICE.
///
/// This initial M1 adapter observes every regular file, including hidden
/// paths, so a missing requested `.bzl` is represented by `Absent` rather than
/// an uninitialized DICE input. It deliberately makes no freshness decision;
/// `WorkspaceRuntime` owns that through `changed_to` equality.
pub fn observe_workspace(workspace: &Path) -> anyhow::Result<WorkspaceObservation> {
    let workspace = workspace
        .canonicalize()
        .with_context(|| format!("canonicalizing workspace {}", workspace.display()))?;
    let mut observation = WorkspaceObservation::from_files([]);
    collect_workspace_observations(&workspace, &workspace, &mut observation);
    Ok(observation)
}

/// The legacy focused-test adapter. Production callers should use
/// 'observe_workspace' so direct directory observations travel with files.
pub fn observe_workspace_files(workspace: &Path) -> anyhow::Result<Vec<WorkspaceFileObservation>> {
    Ok(observe_workspace(workspace)?.files)
}

fn collect_workspace_observations(
    workspace: &Path,
    directory: &Path,
    observation: &mut WorkspaceObservation,
) {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            observation.directories.push(WorkspaceDirectoryObservation {
                path: directory.to_path_buf(),
                value: WorkspaceDirectoryValue::Absent,
            });
            return;
        }
        Err(error) => {
            observation.directories.push(WorkspaceDirectoryObservation {
                path: directory.to_path_buf(),
                value: WorkspaceDirectoryValue::ReadError(Arc::new(error.to_string())),
            });
            return;
        }
    };
    let mut direct_entries = Vec::new();
    let mut children = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                observation.directories.push(WorkspaceDirectoryObservation {
                    path: directory.to_path_buf(),
                    value: WorkspaceDirectoryValue::ReadError(Arc::new(error.to_string())),
                });
                return;
            }
        };
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                observation.directories.push(WorkspaceDirectoryObservation {
                    path: directory.to_path_buf(),
                    value: WorkspaceDirectoryValue::ReadError(Arc::new(error.to_string())),
                });
                return;
            }
        };
        let kind = if file_type.is_file() {
            WorkspaceDirectoryEntryKind::RegularFile
        } else if file_type.is_dir() {
            WorkspaceDirectoryEntryKind::Directory
        } else if file_type.is_symlink() {
            WorkspaceDirectoryEntryKind::Symlink
        } else {
            WorkspaceDirectoryEntryKind::Other
        };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            observation.directories.push(WorkspaceDirectoryObservation {
                path: directory.to_path_buf(),
                value: WorkspaceDirectoryValue::ReadError(Arc::new(format!(
                    "directory entry name is not valid UTF-8: {}",
                    path.display()
                ))),
            });
            return;
        };
        // Configured outputs and collision sidecars are build products, never
        // source inputs. Excluding the root-owned tree also prevents its
        // creation from fabricating a workspace invalidation in a retained
        // daemon.
        if directory == workspace && name == "bazel-out" {
            continue;
        }
        direct_entries.push(WorkspaceDirectoryEntry {
            name: name.into(),
            kind,
        });
        match kind {
            WorkspaceDirectoryEntryKind::RegularFile => {
                let (text, raw) = read_file_observations(path);
                observation.files.push(text);
                observation.raw_files.push(raw);
            }
            WorkspaceDirectoryEntryKind::Directory => children.push(path),
            WorkspaceDirectoryEntryKind::Symlink | WorkspaceDirectoryEntryKind::Other => {}
        }
    }
    observation.directories.push(WorkspaceDirectoryObservation {
        path: directory.to_path_buf(),
        value: WorkspaceDirectoryValue::present(direct_entries),
    });
    for child in children {
        // 'file_type()' identified a directory. Symlinks were already recorded
        // above and deliberately never arrive here.
        collect_workspace_observations(workspace, &child, observation);
    }
}

fn read_file_observations(
    path: PathBuf,
) -> (WorkspaceFileObservation, WorkspaceRawFileObservation) {
    let (text, raw) = match std::fs::read(&path) {
        Ok(bytes) => {
            let text = match String::from_utf8(bytes.clone()) {
                Ok(source) => WorkspaceFileValue::Present(Arc::new(source)),
                Err(error) => WorkspaceFileValue::ReadError(Arc::new(error.to_string())),
            };
            (text, WorkspaceRawFileValue::Present(Arc::from(bytes)))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            (WorkspaceFileValue::Absent, WorkspaceRawFileValue::Absent)
        }
        Err(error) => {
            let error = Arc::new(error.to_string());
            (
                WorkspaceFileValue::ReadError(error.clone()),
                WorkspaceRawFileValue::ReadError(error),
            )
        }
    };
    (
        WorkspaceFileObservation {
            path: path.clone(),
            value: text,
        },
        WorkspaceRawFileObservation { path, value: raw },
    )
}

#[path = "guest_namespace.rs"]
pub(in crate::runtime) mod guest_namespace;
#[path = "input_image_bridge.rs"]
mod input_image_bridge;
#[path = "materialization_inputs.rs"]
mod materialization_inputs;
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "anchored_file_reads.rs"]
mod anchored_file_reads;
#[cfg(all(test, feature = "native-probe-observer"))]
pub(super) use anchored_file_reads::WorkspacePathPair;
#[path = "path_inputs.rs"]
mod path_inputs;
#[path = "repository_workspace_driver.rs"]
mod repository_workspace_driver;
#[path = "repository_workspace_inputs.rs"]
mod repository_workspace_inputs;
#[cfg(all(
    feature = "repository-workspace-test-support",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "repository_workspace_test_support.rs"]
mod repository_workspace_test_support;
#[cfg(all(
    feature = "repository-workspace-test-support",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub use repository_workspace_test_support::RepositoryWorkspaceIntegrationTestResources;
#[cfg(all(
    feature = "repository-workspace-test-support",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub use repository_workspace_test_support::RepositoryWorkspaceIntegrationTestSnapshot;
#[path = "runtime_sources.rs"]
mod runtime_sources;
#[path = "selected_label_data.rs"]
mod selected_label_data;
#[path = "selected_scratch_source.rs"]
mod selected_scratch_source;
#[path = "selected_tool_source.rs"]
mod selected_tool_source;
#[path = "source_preparation.rs"]
mod source_preparation;
#[path = "source_service.rs"]
pub(super) mod source_service;

/// The sole DICE owner for one canonical workspace identity.
pub struct WorkspaceRuntime {
    workspace: PathBuf,
    source_scope: Option<Arc<source_service::SourceServiceScope>>,
    image_resources: super::input_image::WorkspaceImageResources,
    // Native streaming work never enters prepared DICE values. One workspace-
    // shared finite bank survives every in-flight reader/job that retains it.
    source_readers: Arc<super::native_source_access::NativeReaderResources>,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    local_registry_jobs: Option<Arc<super::registry_io::LocalRegistryJobs>>,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    registry_tls: Option<super::registry_io::RegistryTls>,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    general_workspaces: Option<repository_workspace_driver::GeneralWorkspaceRuntime>,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    installed_cquery_admission: Option<super::installed_cquery_admission::InstalledCqueryAdmission>,
    #[cfg(all(
        test,
        feature = "installed-cquery-diagnostic",
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    blocked_query_comparison: Option<Box<source_preparation::locked_query::Comparison>>,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    installed_bootstrap_build: bool,
    scratch_resources: slug_bzlmod_v2::SelectedScratchResources,
    // Retained now so the request-projection packet cannot accidentally create
    // a second process owner at observation time.
    #[allow(dead_code)]
    process_host: Arc<super::ProcessHostOwner>,
    configured_output: Arc<super::configured_output::ConfiguredOutputOwner>,
    dice: Arc<Dice>,
    demand_owner: Arc<WorkspaceDemandOwner>,
    loader: BzlModuleEvaluator,
    runtime: tokio::runtime::Runtime,
    next_revision: AtomicU64,
    next_registry_generation: AtomicU64,
    next_repository_materialization_generation: AtomicU64,
    #[allow(dead_code)] // Activated by the later retry-driver packet.
    repository_materializer: Arc<super::repository_io::RepositoryMaterializer>,
    #[allow(dead_code)] // Dormant until the shared retry-driver packet.
    native_demand_sessions: NativeDemandSessionOwner,
    request_revision: Arc<super::request_revision::RequestRevisionRuntime>,
    #[cfg(test)]
    activation_audit: Option<Arc<ExternalQueryActivationAudit>>,
    #[cfg(feature = "native-probe-observer")]
    probe_observer: Option<Arc<super::probe_observer::Observer>>,
}

#[cfg(test)]
#[derive(Default)]
struct ExternalQueryActivationAudit {
    forbidden: Mutex<Vec<String>>,
    typed_roots: AtomicUsize,
    configured_roots: Mutex<Vec<ConfiguredTargetKey>>,
    legacy_packages: AtomicUsize,
    observed_packages: AtomicUsize,
    legacy_analyses: AtomicUsize,
    observed_analyses: AtomicUsize,
    observed_build_roots: AtomicUsize,
    legacy_build_roots: AtomicUsize,
    neutral_build_roots: AtomicUsize,
}

#[cfg(test)]
impl ExternalQueryActivationAudit {
    fn checkpoint(&self) -> (usize, usize) {
        (
            self.forbidden.lock().unwrap().len(),
            self.typed_roots.load(Ordering::Relaxed),
        )
    }

    fn assert_phase_clean(
        &self,
        checkpoint: (usize, usize),
        minimum_typed_root_activations: usize,
    ) {
        let forbidden = self.forbidden.lock().unwrap();
        assert_eq!(
            forbidden.len(),
            checkpoint.0,
            "external query activated forbidden legacy keys: {:?}",
            &forbidden[checkpoint.0..]
        );
        assert!(
            self.typed_roots.load(Ordering::Relaxed)
                >= checkpoint.1 + minimum_typed_root_activations,
            "external query did not activate the typed root enough times to prove the requested phase"
        );
    }

    fn record_key(&self, key: &DynKey) {
        let key_text = key.to_string();
        if key
            .downcast_ref::<slug_bzlmod_v2::RepositoryMaterializationKey>()
            .is_some()
            || key.downcast_ref::<RootModuleGraphKey>().is_some()
            || key
                .downcast_ref::<slug_bzlmod_v2::RootModuleFilesKey>()
                .is_some()
            || key.downcast_ref::<WorkspaceEvaluationKey>().is_some()
            || key
                .downcast_ref::<slug_loading_v2::keys::PackageLoadKey>()
                .is_some()
            || key
                .downcast_ref::<slug_loading_v2::keys::WorkspaceDirectorySnapshotKey>()
                .is_some()
            || key
                .downcast_ref::<slug_loading_v2::keys::WorkspaceDirectoryKey>()
                .is_some()
            || key.downcast_ref::<RootRepositoryRouteKey>().is_some()
            || key.downcast_ref::<RepositoryPackageLoadKey>().is_some()
            || key.downcast_ref::<HostRepositorySourceFileKey>().is_some()
            || key.downcast_ref::<WorkspaceSnapshotKey>().is_some()
            || key.downcast_ref::<WorkspaceRawSnapshotKey>().is_some()
            || key.downcast_ref::<WorkspaceFileKey>().is_some()
            || key
                .downcast_ref::<slug_workspace_v2::WorkspaceRawFileKey>()
                .is_some()
            || key_text.starts_with("root-module-evaluation:")
        {
            self.forbidden.lock().unwrap().push(key_text);
        }
    }

    fn record_root(&self, key: &DynKey) {
        if key.downcast_ref::<RootQueryCommandKey>().is_some()
            || key
                .downcast_ref::<RootQueryCommandObservationKey>()
                .is_some()
        {
            self.typed_roots.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(key) = key.downcast_ref::<ConfiguredNodeAnalysisKey>() {
            self.legacy_analyses.fetch_add(1, Ordering::Relaxed);
            if let Some(configured_target) = key.configured_target() {
                self.configured_roots
                    .lock()
                    .unwrap()
                    .push(configured_target.clone());
            }
        }
        if let Some(key) = key.downcast_ref::<ConfiguredNodeAnalysisObservationKey>() {
            self.observed_analyses.fetch_add(1, Ordering::Relaxed);
            if let Some(configured_target) = key.configured_target() {
                self.configured_roots
                    .lock()
                    .unwrap()
                    .push(configured_target.clone());
            }
        }
        if key.downcast_ref::<RootPackageLoadKey>().is_some() {
            self.legacy_packages.fetch_add(1, Ordering::Relaxed);
        }
        if key
            .downcast_ref::<RootPackageLoadObservationKey>()
            .is_some()
        {
            self.observed_packages.fetch_add(1, Ordering::Relaxed);
        }
        if key
            .downcast_ref::<BuildCommandRootObservationKey>()
            .is_some()
        {
            self.observed_build_roots.fetch_add(1, Ordering::Relaxed);
        }
        if key.downcast_ref::<BuildCommandRootKey>().is_some() {
            self.legacy_build_roots.fetch_add(1, Ordering::Relaxed);
        }
        if key
            .downcast_ref::<SingletonRootSingleBuildCommandKey>()
            .is_some()
        {
            self.neutral_build_roots.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn build_root_counts(&self) -> (usize, usize) {
        (
            self.observed_build_roots.load(Ordering::Relaxed),
            self.legacy_build_roots.load(Ordering::Relaxed)
                + self.neutral_build_roots.load(Ordering::Relaxed),
        )
    }

    fn exact_build_root_counts(&self) -> (usize, usize, usize) {
        (
            self.observed_build_roots.load(Ordering::Relaxed),
            self.neutral_build_roots.load(Ordering::Relaxed),
            self.legacy_build_roots.load(Ordering::Relaxed),
        )
    }

    fn take_configured_roots(&self) -> Vec<ConfiguredTargetKey> {
        std::mem::take(&mut *self.configured_roots.lock().unwrap())
    }

    fn cquery_family_counts(&self) -> (usize, usize, usize, usize) {
        (
            self.legacy_packages.load(Ordering::Relaxed),
            self.observed_packages.load(Ordering::Relaxed),
            self.legacy_analyses.load(Ordering::Relaxed),
            self.observed_analyses.load(Ordering::Relaxed),
        )
    }
}

#[cfg(test)]
struct AuditedRuntimeActivationTracker {
    runtime: Arc<dyn ActivationTracker>,
    audit: Arc<ExternalQueryActivationAudit>,
}

#[cfg(test)]
impl ActivationTracker for AuditedRuntimeActivationTracker {
    fn key_activated(
        &self,
        key: &DynKey,
        deps: &mut dyn Iterator<Item = &DynKey>,
        activation: ActivationData,
    ) {
        // RuntimeActivationTracker's legacy callback is deliberately empty;
        // preserve its rich callback below and give the audit the one legacy
        // dependency iterator.
        let _ = (deps, activation);
        self.audit.record_key(key);
    }

    fn tracks_rich_activations(&self) -> bool {
        self.runtime.tracks_rich_activations()
    }

    fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
        self.audit.record_key(key);
        self.runtime.key_activated_rich(key, activation);
    }

    fn root_activated(&self, key: &DynKey, activation: RootActivation) {
        self.runtime.root_activated(key, activation);
        self.audit.record_root(key);
    }

    fn root_completed(&self, key: &DynKey, activation: RootActivation, is_transient: bool) {
        self.runtime.root_completed(key, activation, is_transient);
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct NativeDemandLeaseToken(u64);

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Allocative)]
struct NativeDemandGenerationBundle {
    workspace_revision: WorkspaceRevision,
    registry: RegistryRequestGeneration,
    repository: RepositoryMaterializationGeneration,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq)]
struct NativeDemandRequestInputBundle {
    archive_distdirs: crate::runtime::ArchiveDistdirPolicy,
    runtime_sources: Option<slug_bzlmod_v2::RuntimeSourceDeclarationPolicy>,
    guest_namespace: Option<slug_bzlmod_v2::GuestNamespacePolicy>,
    command_policy: BzlmodCommandPolicyKey,
    environment_policy: BzlmodEnvironmentPolicyKey,
    lockfile_mode: LockfileMode,
    registry_urls: RegistryUrls,
    repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq)]
struct NativeDemandInputBundle {
    request: NativeDemandRequestInputBundle,
    generations: NativeDemandGenerationBundle,
}

#[allow(dead_code)]
impl NativeDemandRequestInputBundle {
    fn normalized_initial() -> Self {
        Self {
            archive_distdirs: crate::runtime::ArchiveDistdirPolicy::default(),
            runtime_sources: None,
            guest_namespace: None,
            command_policy: BzlmodCommandPolicyKey::from_flags(None, false)
                .expect("default bzlmod command policy is valid"),
            environment_policy: BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
                .expect("default bzlmod environment policy is valid"),
            lockfile_mode: LockfileMode::Update,
            registry_urls: RegistryUrls::default_bazel_registry(),
            repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct NativeDemandWorkspaceRevisionKey {
    workspace: PathBuf,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Allocative)]
struct NativeDemandWorkspaceRevision(WorkspaceRevision);

impl Dupe for NativeDemandWorkspaceRevision {}

impl fmt::Display for NativeDemandWorkspaceRevisionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "native-demand-workspace-revision:{}",
            self.workspace.display()
        )
    }
}

#[async_trait]
impl InjectedKey for NativeDemandWorkspaceRevisionKey {
    type Value = NativeDemandWorkspaceRevision;

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }
}

type SelectedDownloadResults =
    SmallMap<Arc<HostSelectedExtensionOwner>, SelectedExtensionDownloadVerified>;

#[allow(dead_code)]
#[derive(Clone)]
struct AcceptedNativeDemandSnapshot {
    inputs: NativeDemandInputBundle,
    repository_results: RepositoryMaterializationResultEpoch,
    path_observations: PathObservationEpoch,
    repository_environment_frontier: slug_bzlmod_v2::RepositoryEnvironmentNameFrontier,
    download_results: SelectedDownloadResults,
    selected: SelectedWorkspaceDemands,
    events: AcceptedEventEpoch,
    #[cfg(target_os = "linux")]
    _command_paths_credit: Option<Arc<slug_workspace_v2::ImageDescriptorReservation>>,
}

#[allow(dead_code)]
enum NativeDemandLeasePhase {
    Idle,
    Open {
        lease: NativeDemandLeaseToken,
        repository: Option<super::repository_io::RepositorySessionToken>,
    },
}

#[allow(dead_code)]
struct NativeDemandSessionState {
    next_lease: u64,
    phase: NativeDemandLeasePhase,
    accepted: AcceptedNativeDemandSnapshot,
    #[cfg(test)]
    fail_next_restoration: bool,
    #[cfg(test)]
    fail_next_selected_injection: bool,
    #[cfg(test)]
    fail_next_replace_accepted: bool,
    #[cfg(test)]
    fail_next_close: bool,
    #[cfg(test)]
    trace: Vec<NativeDemandTestTrace>,
}

#[allow(dead_code)]
struct NativeDemandSessionOwner {
    state: Mutex<NativeDemandSessionState>,
    #[cfg(test)]
    workspace_stage: Mutex<&'static str>,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[derive(Debug)]
pub(in crate::runtime) struct SourceSelectionCensus {
    paths: usize,
    unique_paths: usize,
    validation_scopes: usize,
    validation_paths: usize,
    partition_peak: usize,
    retained_upper: usize,
    snapshot_peak: usize,
    prior_credit_bytes: usize,
    current_rows: usize,
}

#[allow(dead_code)]
#[derive(Debug)]
pub(in crate::runtime) enum NativeDemandSessionError {
    Busy,
    LeaseTokenExhausted,
    StaleLease,
    Repository(super::repository_io::RepositorySessionError),
    SourceService(source_service::SourceServiceError),
    ConflictingRepository(slug_identity_v2::CanonicalRepoName),
    RepositoryInternalNonProgress,
    EnvironmentInternalNonProgress,
    DownloadInternalNonProgress,
    DownloadRequestConflict(slug_identity_v2::CanonicalRepoName),
    ForeignDownloadWorkspace {
        expected: NormalizedAbsolutePath,
        actual: NormalizedAbsolutePath,
    },
    DownloadCapture(String),
    InputImage(super::input_image::InputImageCaptureError),
    MissingSelectedDownload(slug_identity_v2::CanonicalRepoName),
    ForeignEnvironmentWorkspace {
        expected: NormalizedAbsolutePath,
        actual: NormalizedAbsolutePath,
    },
    PathInternalNonProgress,
    LegacyRepositoryExecuteUnsupported,
    SelectedExtensionProcessRefused,
    SelectedExtensionCheckpointRefused {
        ordinal: usize,
        stage: &'static str,
        reason: String,
    },
    SelectedExtensionProcessPending(slug_loading_v2::ObservedSelectedExtensionScratchPrefix),
    ArchiveInternalNonProgress,
    RepositoryFilesystem(super::repository_io::ArchiveMaterializationError),
    ArchiveTranscript(slug_bzlmod_v2::RepositoryFilesystemTranscriptError),
    ExecuteEnvironmentMismatch,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    RepositoryWorkspace(super::repository_physical_root::PhysicalRootError),
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    RepositoryWorkspaceAt {
        error: super::repository_physical_root::PhysicalRootError,
        stage: &'static str,
        operation: Option<(&'static str, usize)>,
        source_selection: Option<Box<SourceSelectionCensus>>,
    },
    RevisionInternalNonProgress,
    Revision(RequestRevisionError),
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    RetainedSourceReservationAt {
        error: Box<NativeDemandSessionError>,
        site: source_service::RetainedSourceReservationSite,
        caller: &'static std::panic::Location<'static>,
    },
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    InstalledRepositoryAbort {
        cleanup: Box<NativeDemandSessionError>,
        principal: String,
    },
    TerminalBuildAt {
        error: Box<NativeDemandSessionError>,
        progress: String,
    },
    AfterOutputPublication(Box<NativeDemandSessionError>),
    OutputPublicationAbort {
        publication: Box<NativeDemandSessionError>,
        abort: Box<NativeDemandSessionError>,
    },
    MissingSelectedPath(PathObservationDemand),
    PathEpoch(slug_workspace_v2::PathObservationEpochError),
    ObservedTerminal(ObservedTerminalMismatch),
    Effect(CommandEffectError),
    ForeignEffects,
    Computation(anyhow::Error),
    Injection(anyhow::Error),
    Restoration(anyhow::Error),
}

#[cfg(any(
    test,
    all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )
))]
fn fmt_repository_session_diagnostic(
    error: &super::repository_io::RepositorySessionError,
    f: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    use super::path_observation::PathObservationKernelError;
    use super::repository_io::RepositorySessionError as E;
    if let E::SourceService(error)
    | E::NativeObservation(PathObservationKernelError::SourceService(error)) = error
    {
        return write!(f, "repository session failed (source_service: {error})");
    }
    #[cfg(target_os = "linux")]
    if let E::NativeStorageLimit {
        stage,
        bank,
        used,
        requested,
        limit,
        replay_comparison,
    } = error
    {
        write!(
            f,
            "repository session failed (native_storage stage={stage:?} bank={bank:?} used={used} requested={requested} limit={limit})"
        )?;
        if let Some(receipt) = replay_comparison {
            write!(f, "{receipt}")?;
        }
        return Ok(());
    }
    if let E::NativeWorkspace(message) = error {
        // Only fixed observation-frontier categories are exposed;
        // arbitrary native error payloads remain redacted.
        if matches!(
            message.as_ref(),
            "missing physical selection domain"
                | "physical observation storage overflow"
                | "physical observation association differs"
                | "physical observation path limit"
                | "physical demand refused before IO"
                | "physical batch refused before IO"
                | "physical path escapes anchor"
                | "physical path exceeds root bounds"
                | "physical observation requires original scope"
                | "mixed native observation epoch refused"
                | "physical observation association changed"
                | "physical observation lacks command scope"
                | "native observation demand limit"
                | "native request comparison refused"
                | "general request comparison lacks original native scope/resources"
                | "selected epoch storage overflow"
                | "selected general epoch lacks native history guard"
                | "selected general epoch has ambiguous native owner"
                | "selected epoch guard storage unavailable"
                | "selected epoch association changed during comparison"
                | "missing native observation merge domain"
                | "kernel returned a different certificate demand set"
                | "selected immutable result lacks native owner"
                | "selected immutable result has ambiguous owner"
                | "selected association changed during acceptance"
        ) {
            return write!(f, "repository session failed (native_workspace: {message})");
        }
    }
    let code = match error {
        E::Busy => "busy",
        E::StaleToken { .. } => "stale_token",
        E::TokenExhausted => "token_exhausted",
        E::InstanceExhausted => "instance_exhausted",
        E::WrongWorkspace => "wrong_workspace",
        E::KindMismatch => "kind_mismatch",
        E::ConflictingRequest(_) => "conflicting_request",
        E::NonSuccessSelection(_) => "non_success_selection",
        E::UnknownSelection(_) => "unknown_selection",
        E::DuplicateSelection(_) => "duplicate_selection",
        E::InvalidValidation(_) => "invalid_validation",
        E::ValidationAlreadyStarted => "validation_already_started",
        E::ValidationIncomplete => "validation_incomplete",
        E::InvalidRetainedRoot(_) => "invalid_retained_root",
        E::NativeObservation(_) => "native_observation",
        E::NativeWorkspace(_) => "native_workspace",
        #[cfg(target_os = "linux")]
        E::NativeRootObservation(refusal) => {
            return write!(
                f,
                "repository session failed (root_observation owner={:?} phase={:?} cause={:?})",
                refusal.owner, refusal.phase, refusal.cause
            );
        }
        #[cfg(target_os = "linux")]
        E::NativeStorageLimit { .. } => unreachable!(),
        #[cfg(target_os = "linux")]
        E::NativeStorageRefused(stage) => {
            return write!(
                f,
                "repository session failed (native_storage stage={stage:?})"
            );
        }
        #[cfg(target_os = "linux")]
        E::AdoptWorkspaceRefused(check) => {
            return write!(
                f,
                "repository session failed (adopt_workspace check={check:?})"
            );
        }
        E::InvalidImageAuthority => "invalid_image_authority",
        E::SourceService(_) => unreachable!(),
    };
    write!(f, "repository session failed ({code})")
}

#[cfg(any(
    test,
    all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    )
))]
fn installed_repository_step_detail(error: &NativeDemandSessionError) -> impl fmt::Display + '_ {
    struct Detail<'a>(&'a NativeDemandSessionError);

    impl fmt::Display for Detail<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self.0 {
                NativeDemandSessionError::Repository(error) => {
                    fmt_repository_session_diagnostic(error, f)
                }
                error => fmt::Display::fmt(error, f),
            }
        }
    }

    Detail(error)
}

impl fmt::Display for NativeDemandSessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("another workspace command is already active"),
            Self::LeaseTokenExhausted => f.write_str("workspace command lease tokens exhausted"),
            Self::StaleLease => f.write_str("workspace command lease is stale"),
            Self::Repository(error) => {
                #[cfg(test)]
                {
                    fmt_repository_session_diagnostic(error, f)
                }
                #[cfg(not(test))]
                {
                    let _ = error;
                    f.write_str("repository session failed")
                }
            }
            Self::SourceService(error) => write!(f, "source service failed: {error}"),
            Self::ConflictingRepository(repository) => {
                write!(f, "conflicting repository requests for {repository}")
            }
            Self::RepositoryInternalNonProgress => {
                f.write_str("repository preparation made no progress")
            }
            Self::EnvironmentInternalNonProgress => {
                f.write_str("repository environment preparation made no progress")
            }
            Self::DownloadInternalNonProgress => {
                f.write_str("selected extension download preparation made no progress")
            }
            Self::DownloadRequestConflict(owner) => {
                write!(
                    f,
                    "conflicting selected extension download requests for {owner}"
                )
            }
            Self::ForeignDownloadWorkspace { expected, actual } => write!(
                f,
                "selected extension download need belongs to {actual}, expected {expected}"
            ),
            Self::InputImage(error) => write!(f, "input image failed: {error:?}"),
            Self::DownloadCapture(category) => {
                write!(f, "selected extension download capture failed: {category}")
            }
            Self::MissingSelectedDownload(owner) => {
                write!(f, "selected extension {owner} download was not prepared")
            }
            Self::ForeignEnvironmentWorkspace { expected, actual } => write!(
                f,
                "repository environment need belongs to {actual}, expected {expected}"
            ),
            Self::PathInternalNonProgress => f.write_str("path preparation made no progress"),
            Self::LegacyRepositoryExecuteUnsupported => {
                f.write_str("legacy repository execution is unsupported; general repository execution remains gated")
            }
            Self::SelectedExtensionProcessRefused => {
                f.write_str("selected extension process checkpoint was refused")
            }
            Self::SelectedExtensionCheckpointRefused {
                ordinal,
                stage,
                reason,
            } => write!(
                f,
                "selected extension process checkpoint was refused (ordinal={ordinal} stage={stage} reason={reason})"
            ),
            Self::SelectedExtensionProcessPending(_) => {
                f.write_str("selected extension process awaits native preparation")
            }
            Self::ExecuteEnvironmentMismatch => {
                f.write_str("repository execution environment changed before launch")
            }
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::RepositoryWorkspace(error) => write!(f, "repository workspace: {error:?}"),
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::RepositoryWorkspaceAt {
                error,
                stage,
                operation,
                source_selection,
            } => {
                write!(f, "repository workspace: {error:?} at {stage}")?;
                if let Some((kind, index)) = operation {
                    write!(f, " ({kind} index={index})")?;
                }
                if let Some(census) = source_selection {
                    write!(
                        f,
                        concat!(
                            " (source selection paths={} unique_paths={} validation_scopes={} validation_paths={}",
                            " partition_peak={} retained_upper={} snapshot_peak={}",
                            " prior_credit_bytes={} current_rows={})"
                        ),
                        census.paths,
                        census.unique_paths,
                        census.validation_scopes,
                        census.validation_paths,
                        census.partition_peak,
                        census.retained_upper,
                        census.snapshot_peak,
                        census.prior_credit_bytes,
                        census.current_rows,
                    )?;
                }
                Ok(())
            }
            Self::ArchiveInternalNonProgress => {
                f.write_str("repository archive preparation made no progress")
            }
            Self::RepositoryFilesystem(error) => {
                write!(f, "repository filesystem: {}", error.message)
            }
            Self::ArchiveTranscript(_) => f.write_str("repository archive transcript conflict"),
            Self::RevisionInternalNonProgress => {
                f.write_str("request revision made no bounded progress")
            }
            Self::Revision(error) => write!(f, "request revision failed: {error}"),
            Self::AfterOutputPublication(error) => write!(
                f,
                "native acceptance failed after action outputs were published (outputs may have changed): {error}"
            ),
            Self::OutputPublicationAbort { publication, abort } => write!(
                f,
                "{publication}; native abort also failed (outputs may have changed): {abort}"
            ),
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::RetainedSourceReservationAt { error, site, caller } => {
                use source_service::RetainedSourceReservationSite;
                use source_service::SourceServiceError;
                write!(f, "{error}")?;
                if let Some(SourceServiceError::RetainedBytes { used, requested, limit }) =
                    error.source_service_cause()
                {
                    write!(f, " (retained bytes {used} + {requested} > {limit})")?;
                }
                match site {
                    RetainedSourceReservationSite::Buffer(site) => {
                        f.write_str(" (retained source buffer: ")?;
                        if let Some(parser) = site.archive_tar_parser() {
                            f.write_str(parser)?;
                        } else {
                            write!(f, "{site:?}")?;
                        }
                    }
                    RetainedSourceReservationSite::GzipDecoder => {
                        f.write_str(" (retained source decoder: gzip")?;
                    }
                }
                let file = caller.file().rsplit('/').next().unwrap_or_default();
                write!(f, " at {file}:{})", caller.line())
            }
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::InstalledRepositoryAbort { cleanup, principal } => write!(
                f,
                "{} (repository restoration failed; principal: {principal})",
                installed_repository_step_detail(cleanup)
            ),
            Self::TerminalBuildAt { error, progress } => write!(f, "{error} ({progress})"),
            Self::MissingSelectedPath(_) => {
                f.write_str("a selected path observation was not materialized")
            }
            Self::PathEpoch(error) => write!(f, "path observation epoch failed: {error}"),
            Self::ObservedTerminal(error) => write!(f, "observed terminal failed: {error}"),
            Self::Effect(error) => write!(f, "command effect selection failed: {error}"),
            Self::ForeignEffects => f.write_str("command effects belong to another command"),
            Self::Computation(error) => write!(f, "command computation failed: {error}"),
            Self::Injection(error) => write!(f, "command input injection failed: {error}"),
            Self::Restoration(error) => write!(f, "command restoration failed: {error}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ObservedTerminalMismatch {
    RepositoryRequests,
    RepositoryValidations,
    Length,
    Demand,
    Value,
    ResultArc,
}

impl fmt::Display for ObservedTerminalMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for NativeDemandSessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::SourceService(error) => Some(error),
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::RetainedSourceReservationAt { error, .. }
            | Self::InstalledRepositoryAbort { cleanup: error, .. } => Some(error.as_ref()),
            Self::Computation(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl NativeDemandSessionError {
    fn with_source_selection_census(mut self, census: SourceSelectionCensus) -> Self {
        use super::repository_physical_root::NativeResourceBank;
        use super::repository_physical_root::PhysicalRootError;

        if let Self::RepositoryWorkspaceAt {
            stage: "source_selection",
            error:
                PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes,
                    ..
                },
            source_selection,
            ..
        } = &mut self
        {
            *source_selection = Some(Box::new(census));
        }
        self
    }

    fn with_retained_source_reservation_site(
        self,
        scope: Option<&source_service::SourceServiceScope>,
    ) -> Self {
        if let Some((site, caller)) = scope.and_then(|scope| {
            self.source_service_cause()
                .and_then(|error| scope.retained_reservation_site(error))
        }) {
            Self::RetainedSourceReservationAt {
                error: Box::new(self),
                site,
                caller,
            }
        } else {
            self
        }
    }

    fn with_installed_repository_abort_principal(self, original: &Self) -> Self {
        let principal = if let Self::Repository(_) = original {
            installed_repository_step_detail(original).to_string()
        } else if let Some(error) = original.source_service_cause() {
            error.to_string()
        } else {
            match original {
                Self::RepositoryWorkspace(_) | Self::RepositoryWorkspaceAt { .. } => {
                    "repository_workspace"
                }
                Self::Revision(_) => "request_revision",
                Self::Computation(_) => "command_computation",
                Self::Injection(_) => "command_injection",
                Self::Restoration(_) => "command_restoration",
                Self::Effect(_) => "command_effect",
                _ => "native_command",
            }
            .into()
        };
        Self::InstalledRepositoryAbort {
            cleanup: Box::new(self),
            principal,
        }
    }

    fn source_service_cause(&self) -> Option<&source_service::SourceServiceError> {
        use super::path_observation::PathObservationKernelError;
        use super::repository_io::RepositorySessionError;
        use super::repository_physical_root::PhysicalRootError;

        match self {
            Self::SourceService(error)
            | Self::Repository(
                RepositorySessionError::SourceService(error)
                | RepositorySessionError::NativeObservation(
                    PathObservationKernelError::SourceService(error),
                ),
            )
            | Self::RepositoryWorkspace(PhysicalRootError::SourceService(error))
            | Self::RepositoryWorkspaceAt {
                error: PhysicalRootError::SourceService(error),
                ..
            } => Some(error),
            Self::RetainedSourceReservationAt { error, .. }
            | Self::InstalledRepositoryAbort { cleanup: error, .. } => error.source_service_cause(),
            Self::Computation(error) => error
                .downcast_ref::<source_service::SourceServiceError>()
                .or_else(|| {
                    error
                        .downcast_ref::<Self>()
                        .and_then(Self::source_service_cause)
                }),
            _ => None,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NativeDemandProgress {
    Repositories,
    Environment,
    Downloads,
    Paths,
    Archives,
    Workspaces,
}

enum PathObservationRound {
    Ordinary,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    ValidatedWorkspaceFrontier,
}

#[allow(dead_code)]
struct NativeDemandCommand<'a> {
    runtime: &'a WorkspaceRuntime,
    command_scope: Option<Arc<source_service::SourceServiceScope>>,
    owns_command_scope: bool,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    xz_archive_opening: Option<super::repository_physical_root::XzArchiveRetainedOpening>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    query_path_census: Option<Box<anchored_file_reads::QueryPathCensus>>,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    registry_epoch: Mutex<Option<Arc<super::registry_io::pooled_epoch::RegistryPoolEpoch>>>,
    lease: NativeDemandLeaseToken,
    repository_session: super::repository_io::RepositorySessionToken,
    inputs: NativeDemandInputBundle,
    workspace_status: Option<Arc<super::workspace_status_inputs::WorkspaceStatusCapture>>,
    effects: Arc<CommandEffectOwner>,
    prior: AcceptedNativeDemandSnapshot,
    reusable_requests:
        SmallMap<RepositoryMaterializationRequestId, Arc<RepositoryMaterializationRequest>>,
    issued_requests:
        SmallMap<RepositoryMaterializationRequestId, Arc<RepositoryMaterializationRequest>>,
    image_request: Option<input_image_bridge::DeclaredImageRequest>,
    scratch_metadata: Option<selected_tool_source::ScratchMetadataState>,
    selected_extension_process: Option<slug_loading_v2::SelectedExtensionProcessInput>,
    extension_stage_parent: Option<crate::runtime::input_image::CaptureStageParent>,
    extension_replay_memo: Option<slug_loading_v2::SelectedExtensionReplayMemo>,
    repository_results: RepositoryMaterializationResultEpoch,
    // Immutable facts only. A globally fresh lease precedes graph/prepared reuse.
    workspace_epoch: slug_bzlmod_v2::RepositoryWorkspaceEpoch,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    workspace_progress: Option<repository_workspace_driver::NativeWorkspaceProgress>,
    execute_transcript: RepositoryExecuteTranscript,
    filesystem_transcript: RepositoryFilesystemTranscript,
    filesystem_progress: super::repository_filesystem_progress::RepositoryFilesystemProgress,
    path_observations: PathObservationEpoch,
    path_input_ledger: path_inputs::NativePathInputLedger,
    materialization_input_ledger: materialization_inputs::NativeMaterializationInputLedger,
    workspace_input_ledger: repository_workspace_inputs::NativeWorkspaceInputLedger,
    repository_environment_frontier: slug_bzlmod_v2::RepositoryEnvironmentNameFrontier,
    repository_environment_cells_committed: bool,
    download_results:
        SmallMap<Arc<HostSelectedExtensionOwner>, SelectedExtensionDownloadVerified>,
    issued_downloads:
        SmallMap<Arc<HostSelectedExtensionOwner>, Arc<SelectedExtensionDownloadRequest>>,
    #[cfg(test)]
    restoration_host_inputs: Option<slug_bzlmod_v2::RepositoryHostInputTransaction>,
}

#[allow(dead_code)]
struct NativeDemandPreflight<'a> {
    command: NativeDemandCommand<'a>,
}

enum NativeDemandSourceScope<'a> {
    Default,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    Offline,
    Shared(&'a Arc<source_service::SourceServiceScope>),
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    Installed(source_service::InstalledCommandClock),
}

#[allow(dead_code)]
struct NativeDemandAttempt {
    effects: Arc<CommandEffectOwner>,
    tracker: Arc<AttemptEffectTracker>,
}

#[allow(dead_code)]
struct NativeDemandSealedAttempt {
    effects: Arc<CommandEffectOwner>,
    sealed: SealedCommandAttempt,
}

#[allow(dead_code)]
struct NativeDemandTerminalSelection {
    effects: Arc<CommandEffectOwner>,
    sidecars: SelectedCommandSidecars,
}

#[allow(dead_code)]
struct NativeDemandPreparedAcceptance {
    events: super::events::SelectedEventBatches,
    provisional_events: ProvisionalEventEpoch,
    // An uncommitted updater and validation can hold aliases of selected paths.
    selected_updater: Option<DiceTransactionUpdater>,
    validation: super::repository_io::RepositoryAcceptanceValidation,
    snapshot: AcceptedNativeDemandSnapshot,
    terminal_token: SelectedTerminalToken,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NativeDemandAbortPhase {
    Restorable,
    Irreversible,
    FailClosed,
    Closed,
}

#[allow(dead_code)]
struct NativeDemandAbortGuard<'a> {
    command: Option<NativeDemandCommand<'a>>,
    attempt: Option<NativeDemandAttempt>,
    phase: NativeDemandAbortPhase,
    qualification_graph: Option<QualificationGraphProgress>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    action_source_lookahead: Option<Arc<action_chain_staging::ActionSourceLookahead>>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    used_action_source_lookahead: bool,
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    query_paths: QueryPathProgress,
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    query_path_budget: Option<QueryPathBudgetRefusal>,
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Default)]
enum QueryPathProgress {
    #[default]
    Available,
    Active(Arc<QueryPathFrame>),
    Spent,
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
struct QueryPathBudgetRefusal {
    scope: std::sync::Weak<source_service::SourceServiceScope>,
    required: usize,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl QueryPathBudgetRefusal {
    fn permits(
        &self,
        scope: &Arc<source_service::SourceServiceScope>,
        memo: &slug_loading_v2::SelectedExtensionReplayMemo,
    ) -> bool {
        self.scope.as_ptr() != Arc::as_ptr(scope) || memo.query_path_cursor_has_room(self.required)
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
struct QueryPathFrame {
    scope: std::sync::Weak<source_service::SourceServiceScope>,
    cursor: Mutex<Option<slug_query_v2::evaluator::QueryPathFrontier>>,
    _credit: slug_workspace_v2::ImageDescriptorReservation,
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Clone, Copy, PartialEq, Eq, Allocative, Dupe)]
struct QueryPathAttemptId(u64, usize);

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Clone)]
struct QueryPathAttempt {
    id: QueryPathAttemptId,
    frame: std::sync::Weak<QueryPathFrame>,
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Clone, Debug, Eq, PartialEq, Hash, Allocative)]
struct ProvisionalQueryPaths;

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
impl fmt::Display for ProvisionalQueryPaths {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("provisional-query-paths")
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
#[async_trait]
impl Key for ProvisionalQueryPaths {
    type Value = Option<(
        QueryPathAttemptId,
        Result<slug_bzlmod_v2::SourcePreparationNeeds, usize>,
    )>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        cancellations: &CancellationContext,
    ) -> Self::Value {
        let (id, frame) = {
            let attempt = ctx
                .per_transaction_data()
                .data
                .get::<QueryPathAttempt>()
                .ok()?;
            (attempt.id, attempt.frame.upgrade()?)
        };
        let scope = frame.scope.upgrade()?;
        scope.check().ok()?;
        let cursor = frame.cursor.lock().expect("Query path cursor").take()?;
        let mut refused_cursor_bytes = None;
        let advanced = cursor
            .advance(ctx, cancellations, &mut refused_cursor_bytes)
            .await;
        scope.check().ok()?;
        if cancellations.is_cancelled() {
            return None;
        }
        if let Some((cursor, needs)) = advanced {
            needs.only_path_observations()?;
            *frame.cursor.lock().expect("Query path cursor") = Some(cursor);
            Some((id, Ok(needs)))
        } else {
            let required = refused_cursor_bytes?.checked_add(frame._credit.charged_bytes())?;
            Some((id, Err(required)))
        }
    }

    fn equality(_: &Self::Value, _: &Self::Value) -> bool {
        false
    }

    fn validity(_: &Self::Value) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QualificationNeed {
    PathOne,
    PathMany,
    MixedPaths,
    Reservation,
    Archive,
    WorkspaceOperation,
    SourceSnapshot,
    Materialization,
    EnvironmentOrDownload,
    ExtensionProcess,
    Other,
}

impl QualificationNeed {
    fn classify(needs: &slug_bzlmod_v2::SourcePreparationNeeds) -> Self {
        if needs.selected_extension_process_request().is_some() {
            Self::ExtensionProcess
        } else if let Some(paths) = needs.only_path_observations() {
            match paths.demands().len() {
                0 => Self::Other,
                1 => Self::PathOne,
                _ => Self::PathMany,
            }
        } else if needs.path_observations().is_some() {
            Self::MixedPaths
        } else if let Some(operation) = needs.workspace_operations().values().next() {
            if matches!(
                operation.request().operation(),
                slug_bzlmod_v2::RepositoryWorkspaceOperation::Archive(_)
            ) {
                Self::Archive
            } else {
                Self::WorkspaceOperation
            }
        } else if !needs.source_snapshots().is_empty() {
            Self::SourceSnapshot
        } else if !needs.workspace_reservations().is_empty() {
            Self::Reservation
        } else if !needs.repository_materializations().is_empty() {
            Self::Materialization
        } else if needs.repository_environment().is_some()
            || !needs.selected_extension_downloads().is_empty()
        {
            Self::EnvironmentOrDownload
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
enum QualificationGraphPhase {
    #[default]
    Setup,
    Root,
    Drain,
    Progress,
    Claim,
    Terminal,
}

#[derive(Default)]
struct QualificationGraphProgress {
    phase: QualificationGraphPhase,
    phase_started: Option<std::time::Instant>,
    phase_wall: [std::time::Duration; QualificationGraphPhase::Terminal as usize + 1],
    roots: u32,
    complete: u32,
    failed: u32,
    needs: [u32; QualificationNeed::Other as usize + 1],
    last_need: Option<QualificationNeed>,
    loading_query_work: Option<Arc<slug_loading_v2::LoadingQueryWork>>,
    #[cfg(feature = "installed-cquery-diagnostic")]
    action_staging: Arc<action_chain_staging::QualificationActionStaging>,
    #[cfg(feature = "installed-cquery-diagnostic")]
    action_source_rounds: u32,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    replay_comparison_parked: Option<super::repository_io::ReplayComparisonBoundary>,
}

fn bounded_terminal_diagnostic(error: &impl fmt::Display) -> String {
    struct OneLine(String);

    impl fmt::Write for OneLine {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            for ch in text.chars() {
                let ch = if ch.is_control() { ' ' } else { ch };
                if self.0.len() + ch.len_utf8() > 512 {
                    return Err(fmt::Error);
                }
                self.0.push(ch);
            }
            Ok(())
        }
    }

    let mut message = OneLine(String::new());
    if fmt::write(&mut message, format_args!("{error}")).is_err() {
        message.0.push_str("...");
    }
    message.0
}

impl QualificationGraphProgress {
    fn set_phase(&mut self, phase: QualificationGraphPhase) {
        let now = std::time::Instant::now();
        if let Some(start) = self.phase_started.replace(now) {
            self.phase_wall[self.phase as usize] += now.saturating_duration_since(start);
        }
        self.phase = phase;
    }

    fn wall_millis(&self) -> [u128; QualificationGraphPhase::Terminal as usize + 1] {
        let mut totals = self.phase_wall;
        if let Some(start) = self.phase_started {
            totals[self.phase as usize] += start.elapsed();
        }
        totals.map(|elapsed| elapsed.as_millis())
    }

    fn start_root(&mut self) {
        self.set_phase(QualificationGraphPhase::Root);
        if let Some(work) = &self.loading_query_work {
            work.start_attempt();
        }
        self.roots = self.roots.saturating_add(1);
    }

    fn finish_root<T>(
        &mut self,
        outcome: &Result<PreparationOutcome<T>, NativeDemandSessionError>,
    ) {
        match outcome {
            Ok(PreparationOutcome::Need(needs)) => {
                let need = QualificationNeed::classify(needs);
                let count = &mut self.needs[need as usize];
                *count = count.saturating_add(1);
                self.last_need = Some(need);
                if need == QualificationNeed::ExtensionProcess {
                    self.set_phase(QualificationGraphPhase::Claim);
                }
            }
            Ok(PreparationOutcome::Complete(_)) => {
                self.set_phase(QualificationGraphPhase::Terminal);
                self.complete = self.complete.saturating_add(1);
            }
            Err(_) => self.failed = self.failed.saturating_add(1),
        }
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq, Allocative, Dupe)]
enum SyntheticCommandValue {
    Build(Arc<str>),
    Query(Arc<[Arc<str>]>),
}

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq, Allocative, Dupe)]
struct SyntheticCommandError(Arc<str>);

#[allow(dead_code)]
type SyntheticCommandOutcome =
    slug_bzlmod_v2::SourcePreparationOutcome<Result<SyntheticCommandValue, SyntheticCommandError>>;

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq, Allocative)]
struct SyntheticCommandPlan {
    id: u64,
    workspace: NormalizedAbsolutePath,
    repositories: Arc<[Arc<RepositoryMaterializationRequest>]>,
    paths: Arc<[PathObservationDemand]>,
    terminal: Result<SyntheticCommandValue, SyntheticCommandError>,
    retry_event: Option<Arc<str>>,
    terminal_event: Option<Arc<str>>,
    behavior: SyntheticRootBehavior,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Allocative)]
struct SyntheticBuildRootKey {
    plan: Arc<SyntheticCommandPlan>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Allocative)]
struct SyntheticQueryRootKey {
    plan: Arc<SyntheticCommandPlan>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
enum SyntheticCommandRoot {
    Build(SyntheticBuildRootKey),
    Query(SyntheticQueryRootKey),
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Allocative)]
enum SyntheticRootBehavior {
    Normal,
    PanicAfterInputs,
    PendForCancellation,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Allocative)]
struct SyntheticRepositoryDemandKey {
    plan_id: u64,
    index: usize,
    request: Arc<RepositoryMaterializationRequest>,
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Allocative)]
enum SyntheticEventKind {
    Retry,
    Terminal,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, Hash, PartialEq, Allocative)]
struct SyntheticEventKey {
    plan_id: u64,
    kind: SyntheticEventKind,
    text: Arc<str>,
}

#[allow(dead_code)]
#[derive(Debug)]
struct DrivenCommand<T> {
    accepted: AcceptedCommand<T>,
    attempts: usize,
    terminal_root_count: usize,
}
const MAX_NATIVE_REVISION_RETRIES: usize = 8;

#[allow(dead_code)]
enum CommandAttemptResult<T> {
    Retry(slug_bzlmod_v2::SourcePreparationNeeds),
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    RetryWhole { query_budget: Option<usize> },
    PrepareSelected(slug_loading_v2::ObservedSelectedExtensionScratchPrefix),
    ClaimExtension(slug_loading_v2::ObservedSelectedExtensionScratchPrefix),
    RevisionRetry {
        epoch: Option<Box<PathObservationEpoch>>,
        events: ProvisionalEventEpoch,
    },
    Terminal(T, NativeDemandPreparedAcceptance, usize),
}

enum NativeCommandOutcome<'a, T> {
    Complete(DrivenCommand<T>),
    Prepared(guest_namespace::ActiveSelectedExtension<'a>),
    Claimed(guest_namespace::ClaimedExtensionCheckpoint<'a>),
}

type SyntheticCommandResult = DrivenCommand<Result<SyntheticCommandValue, SyntheticCommandError>>;

#[derive(Clone, Copy)]
enum ObservedSelectionAssociation {
    StrictPathOnly,
    ClosureRepositories,
    SelectedDependencySuperset,
}

#[derive(Clone, Copy)]
enum TerminalDemandAssociation {
    ClosureOnly,
    TransientTerminalLocal,
}

/// Current consumer output policy. Never retained in semantic or attempt results.
type NativeCallbackOutput<'a> =
    dyn Fn(&str) -> Result<(), slug_build_api_v2::BuildInfoTransformError> + 'a;

fn with_terminal_source_permit<T>(
    permit: Option<&source_service::TerminalSourcePermit>,
    run: impl FnOnce() -> T,
) -> T {
    match permit {
        Some(permit) => permit.run_sync(run),
        None => run(),
    }
}

/// Borrowed only during one selected native attempt; never exposed to transport.
struct NativeCommandCompletionContext<'a, 'runtime> {
    callback_output: Option<&'a NativeCallbackOutput<'a>>,
    command: &'a NativeDemandCommand<'runtime>,
    transaction: &'a dice::DiceTransaction,
    selected_repository_requests: &'a [Arc<slug_bzlmod_v2::RepositoryMaterializationRequest>],
    selected_repository_results: &'a slug_bzlmod_v2::RepositoryMaterializationResultEpoch,
    terminal_handoff: &'a repository_workspace_driver::TerminalSourceHandoff,
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    used_action_source_lookahead: bool,
}

impl NativeCommandCompletionContext<'_, '_> {
    fn native_source_inputs(
        &self,
        prepared: Arc<PreparedSourceActionInputs>,
    ) -> Result<super::native_source_access::NativeSourceActionInputs, NativeDemandSessionError>
    {
        let roots = self
            .command
            .runtime
            .repository_materializer
            .pin_selected_roots(
                self.command.repository_session,
                self.selected_repository_requests,
                self.selected_repository_results,
                &self.command.current_source_snapshot_epoch(),
                &self.command.runtime.source_readers,
            )
            .map_err(|error| {
                NativeDemandSessionError::Computation(anyhow::anyhow!(
                    "native source selection: {error:?}"
                ))
            })?;
        super::native_source_access::NativeSourceActionInputs::new(
            prepared,
            roots,
            self.command.command_scope.clone(),
            self.command.runtime.source_readers.clone(),
        )
    }
    fn native_action_chain_inputs(
        &self,
        prepared: Arc<PreparedActionChainInputs>,
    ) -> Result<super::native_source_access::NativeActionChainInputs, NativeDemandSessionError>
    {
        let roots = self
            .command
            .runtime
            .repository_materializer
            .pin_selected_roots(
                self.command.repository_session,
                self.selected_repository_requests,
                self.selected_repository_results,
                &self.command.current_source_snapshot_epoch(),
                &self.command.runtime.source_readers,
            )
            .map_err(|error| {
                NativeDemandSessionError::Computation(anyhow::anyhow!(
                    "native source selection: {error:?}"
                ))
            })?;
        super::native_source_access::NativeActionChainInputs::new(
            prepared,
            roots,
            self.command.command_scope.clone(),
            self.command.runtime.source_readers.clone(),
        )
    }
    fn retain_source_generations<'a>(
        &self,
        sources: impl Iterator<Item = &'a crate::runtime::SourceArtifactInput>,
    ) -> Result<super::repository_io::NativeSourceGenerations, NativeDemandSessionError> {
        self.command
            .runtime
            .repository_materializer
            .retain_source_generations(
                self.command.repository_session,
                self.selected_repository_requests,
                self.selected_repository_results,
                &self.command.current_source_snapshot_epoch(),
                sources,
                &self.command.runtime.source_readers,
            )
            .map_err(|error| NativeDemandSessionError::Computation(anyhow::anyhow!("{error}")))
    }

    async fn validate_sources(
        &self,
        certificate: &SourceCertificate,
    ) -> Result<(), NativeDemandSessionError> {
        self.command
            .runtime
            .request_revision
            .precheck_native(
                self.transaction,
                certificate,
                &self.command.path_observations,
                |certificate| {
                    let materializer = &self.command.runtime.repository_materializer;
                    #[cfg(all(test, target_os = "linux"))]
                    let context = super::source_attempt_context::SourceAttemptContext::certificate_precheck(
                        materializer.workspace(), Some(self.selected_repository_results),
                    );
                    materializer
                        .compare_native_certificate(
                            self.command.repository_session,
                            certificate,
                            #[cfg(all(test, target_os = "linux"))]
                            &mut |demand| context.report(demand),
                            #[cfg(all(test, target_os = "linux"))]
                            &mut |scope, demand, record| context.report_charge(scope, demand, record),
                        )
                        .map_err(|error| RequestRevisionError::Observation(format!("{error:?}")))
                },
            )
            .await
            .map_err(NativeDemandSessionError::Revision)
    }
}

#[async_trait]
trait NativeCommandRoot: Clone {
    type Terminal: Clone;

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn uses_build_glob_prefix(&self) -> bool {
        false
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn query_path_root(&self) -> Option<&RootQueryCommandObservationKey> {
        None
    }

    fn uses_protected_terminal_clock(&self) -> bool {
        false
    }

    fn pin_terminal_sources(
        &self,
        _terminal: &mut Self::Terminal,
        _context: &NativeCommandCompletionContext<'_, '_>,
    ) -> Result<Option<std::num::NonZeroUsize>, NativeDemandSessionError> {
        Ok(None)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn provisional_source_needs<'a>(
        &'a self,
        _transaction: &'a mut dice::DiceTransaction,
        _frame: &'a action_chain_staging::ActionSourceLookaheadFrame,
    ) -> impl std::future::Future<Output = action_chain_staging::ActionSourceLookaheadOutcome> + 'a {
        async { action_chain_staging::ActionSourceLookaheadOutcome::Inactive }
    }

    #[cfg(all(test, feature = "native-probe-observer"))]
    fn profile_root_frontiers(&self) -> bool {
        false
    }

    #[cfg(all(test, target_os = "linux"))]
    fn progress_observed(
        &self,
        _needs: &slug_bzlmod_v2::SourcePreparationNeeds,
        _command: &NativeDemandCommand<'_>,
        _attempt: usize,
        _result: Option<&Result<NativeDemandProgress, NativeDemandSessionError>>,
    ) {
    }

    #[cfg(all(test, target_os = "linux"))]
    fn progress_refused(
        &self,
        _needs: &slug_bzlmod_v2::SourcePreparationNeeds,
        _command: &NativeDemandCommand<'_>,
        _attempt: usize,
        _error: &NativeDemandSessionError,
    ) {
    }

    // Local driver future: adding completion does not impose new Send bounds on
    // ordinary roots. Only this private owner receives graph/session authority.
    fn complete<'a>(
        &'a self,
        _terminal: &'a mut Self::Terminal,
        _context: NativeCommandCompletionContext<'a, '_>,
    ) -> impl std::future::Future<Output = Result<(), NativeDemandSessionError>> + 'a {
        async { Ok(()) }
    }

    // Only roots with a pending capability publish. No DICE compute or async
    // effects may run here: finalization still owns the source-validation lock.
    fn publish(&self, _terminal: &mut Self::Terminal) -> std::io::Result<()> {
        Ok(())
    }

    fn publication_completed(&self, _terminal: &Self::Terminal) -> bool {
        false
    }

    fn initializes_request_revision(&self) -> bool {
        false
    }

    fn requires_workspace_status_inputs(&self) -> bool {
        false
    }

    fn source_certificate<'a>(
        &self,
        _terminal: &'a Self::Terminal,
    ) -> Option<&'a SourceCertificate> {
        None
    }

    fn observations<'a>(&self, _terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        None
    }

    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        ObservedSelectionAssociation::StrictPathOnly
    }

    fn terminal_observed_selection_association(
        &self,
        _terminal: &Self::Terminal,
    ) -> ObservedSelectionAssociation {
        self.observed_selection_association()
    }

    fn terminal_demand_association(&self, _terminal: &Self::Terminal) -> TerminalDemandAssociation {
        TerminalDemandAssociation::ClosureOnly
    }

    fn event_reconciliation_policy(&self, _terminal: &Self::Terminal) -> EventReconciliationPolicy {
        EventReconciliationPolicy::Strict
    }

    fn allows_empty_terminal(&self) -> bool {
        false
    }

    fn allows_unavailable_terminal_roots(&self, _terminal: &Self::Terminal) -> bool {
        false
    }

    fn requires_completed_transient_root(&self, _terminal: &Self::Terminal) -> bool {
        false
    }

    fn qualification_terminal_diagnostic(&self, _terminal: &Self::Terminal) -> Option<String> {
        None
    }

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>;
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NativeDemandTestTrace {
    FirstArchiveProjectionSelected,
    OrderedFileWriteAdvanced,
    WorkspaceWriterStageAdvanced,
    WorkspaceWriterStageReserved,
    CompletedRootClosureSelected,
    SelectedInjectionCommitted,
    TerminalTransactionDropped,
    MaterializerAccepted,
    AcceptedSnapshotReplaced,
    OutputBufferMoved,
    LeaseClosed,
    AttemptTransactionDroppedBeforeAbort,
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    QueryPathRetryWhole,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Allocative)]
struct RepositoryHostRestorationProbeKey(u64);

#[cfg(test)]
impl fmt::Display for RepositoryHostRestorationProbeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "repository-host-restoration-probe:{}", self.0)
    }
}

#[cfg(test)]
#[async_trait]
impl Key for RepositoryHostRestorationProbeKey {
    type Value = slug_bzlmod_v2::RepositoryHostInputTransaction;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        ctx.per_transaction_data()
            .data
            .get::<slug_bzlmod_v2::RepositoryHostInputTransaction>()
            .expect("every core transaction installs repository Host inputs")
            .clone()
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }
}

macro_rules! impl_synthetic_root_identity {
    ($key:ty, $name:literal) => {
        impl PartialEq for $key {
            fn eq(&self, other: &Self) -> bool {
                self.plan == other.plan
            }
        }

        impl Eq for $key {}

        impl Hash for $key {
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.plan.id.hash(state);
            }
        }

        impl fmt::Display for $key {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}:{}", $name, self.plan.id)
            }
        }
    };
}

impl_synthetic_root_identity!(SyntheticBuildRootKey, "synthetic-build-root");
impl_synthetic_root_identity!(SyntheticQueryRootKey, "synthetic-query-root");

impl PartialEq for SyntheticRepositoryDemandKey {
    fn eq(&self, other: &Self) -> bool {
        self.plan_id == other.plan_id && self.index == other.index && self.request == other.request
    }
}

impl Eq for SyntheticRepositoryDemandKey {}

impl Hash for SyntheticRepositoryDemandKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.plan_id.hash(state);
        self.index.hash(state);
    }
}

impl fmt::Display for SyntheticRepositoryDemandKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "synthetic-repository-demand:{}:{}",
            self.plan_id, self.index
        )
    }
}

impl fmt::Display for SyntheticEventKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "synthetic-{:?}-event:{}", self.kind, self.plan_id)
    }
}

#[async_trait]
impl Key for SyntheticRepositoryDemandKey {
    type Value = ();

    async fn compute(
        &self,
        _ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
    }

    fn equality(_x: &Self::Value, _y: &Self::Value) -> bool {
        true
    }

    fn provide<'a>(&'a self, demand: &mut dice::Demand<'a>) {
        demand.provide_value_with(|| self.request.clone());
    }
}

#[async_trait]
impl Key for SyntheticEventKey {
    type Value = ();

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        ctx.store_evaluation_data(EventBatch::from_events([EvaluationEvent::StarlarkPrint {
            location: slug_events_v2::StarlarkSourceLocation::new(Arc::from("synthetic.bzl"), 1, 6),
            text: self.text.as_ref().into(),
        }]))
        .expect("synthetic event capture is installed");
    }

    fn equality(_x: &Self::Value, _y: &Self::Value) -> bool {
        true
    }
}

async fn compute_synthetic_command_root(
    plan: &SyntheticCommandPlan,
    ctx: &mut DiceComputations<'_>,
) -> SyntheticCommandOutcome {
    let workspace_path = plan.workspace.as_path().to_path_buf();
    // Every attempt depends on the entire immutable command input bundle.
    // The values themselves are consumed by real production keys later; this
    // private root proves the retry driver does not silently mix snapshots.
    ctx.compute(&NativeDemandWorkspaceRevisionKey {
        workspace: workspace_path.clone(),
    })
    .await
    .expect("synthetic command workspace revision is injected");
    ctx.compute(&RegistryRequestGenerationKey {
        workspace: workspace_path.clone(),
    })
    .await
    .expect("synthetic command registry generation is injected");
    ctx.compute(&RepositoryMaterializationGenerationKey {
        workspace: workspace_path.clone(),
    })
    .await
    .expect("synthetic command repository generation is injected");
    ctx.compute(&RootModuleCommandPolicyKey {
        workspace: workspace_path.clone(),
    })
    .await
    .expect("synthetic command policy is injected");
    ctx.compute(&RootModuleEnvironmentPolicyKey {
        workspace: workspace_path.clone(),
    })
    .await
    .expect("synthetic environment policy is injected");
    ctx.compute(&RootModuleLockfileModeKey {
        workspace: workspace_path.clone(),
    })
    .await
    .expect("synthetic lockfile mode is injected");
    ctx.compute(&RootModuleRegistryUrlsKey {
        workspace: workspace_path,
    })
    .await
    .expect("synthetic registry URLs are injected");
    match plan.behavior {
        SyntheticRootBehavior::Normal => {}
        SyntheticRootBehavior::PanicAfterInputs => {
            panic!("forced synthetic command root panic");
        }
        SyntheticRootBehavior::PendForCancellation => {
            std::future::pending::<()>().await;
            unreachable!("a pending synthetic command root cannot complete");
        }
    }

    ctx.store_evaluation_data(EventBatch::empty())
        .expect("synthetic root event capture is installed");
    for (index, request) in plan.repositories.iter().enumerate() {
        ctx.compute(&SyntheticRepositoryDemandKey {
            plan_id: plan.id,
            index,
            request: request.clone(),
        })
        .await
        .expect("synthetic repository demand computes");
    }

    let epoch = ctx
        .compute(&RepositoryMaterializationResultEpochKey {
            workspace: plan.workspace.clone(),
        })
        .await
        .expect("synthetic command repository epoch is injected");
    let expected_epoch = RepositoryMaterializationResultEpoch::new(
        plan.workspace.clone(),
        plan.repositories.iter().map(|request| {
            slug_bzlmod_v2::RepositoryMaterializationEpochEntry {
                request: request.clone(),
                result: slug_bzlmod_v2::RepositoryMaterializationResult::Success(
                    slug_bzlmod_v2::RepositoryMaterializationSuccess::Local,
                ),
            }
        }),
    )
    .expect("synthetic repository requests are distinct");
    if epoch != expected_epoch {
        let mut needs: Option<slug_bzlmod_v2::SourcePreparationNeeds> = None;
        for request in plan.repositories.iter() {
            let repository_need =
                slug_bzlmod_v2::SourcePreparationNeeds::repository(request.as_ref().clone());
            needs = Some(match needs {
                Some(existing) => existing
                    .try_union(&repository_need)
                    .expect("synthetic repository requests are distinct"),
                None => repository_need,
            });
        }
        if let Some(path) = plan.paths.first() {
            if let PathOutcome::Need(path_need) = ctx
                .compute(&PathObservationKey::new(path.clone()))
                .await
                .expect("synthetic path projection computes")
            {
                let path_need = slug_bzlmod_v2::SourcePreparationNeeds::path(path_need);
                needs = Some(match needs {
                    Some(existing) => existing
                        .try_union(&path_need)
                        .expect("repository and path needs compose"),
                    None => path_need,
                });
            }
        }
        if let Some(text) = &plan.retry_event {
            ctx.compute(&SyntheticEventKey {
                plan_id: plan.id,
                kind: SyntheticEventKind::Retry,
                text: text.clone(),
            })
            .await
            .expect("synthetic retry event computes");
        }
        return slug_bzlmod_v2::SourcePreparationOutcome::Need(
            needs.expect("a mismatched repository epoch has a repository need"),
        );
    }

    for path in plan.paths.iter() {
        if let PathOutcome::Need(need) = ctx
            .compute(&PathObservationKey::new(path.clone()))
            .await
            .expect("synthetic path projection computes")
        {
            if let Some(text) = &plan.retry_event {
                ctx.compute(&SyntheticEventKey {
                    plan_id: plan.id,
                    kind: SyntheticEventKind::Retry,
                    text: text.clone(),
                })
                .await
                .expect("synthetic retry event computes");
            }
            return slug_bzlmod_v2::SourcePreparationOutcome::Need(
                slug_bzlmod_v2::SourcePreparationNeeds::path(need),
            );
        }
    }

    if let Some(text) = &plan.terminal_event {
        ctx.compute(&SyntheticEventKey {
            plan_id: plan.id,
            kind: SyntheticEventKind::Terminal,
            text: text.clone(),
        })
        .await
        .expect("synthetic terminal event computes");
    }
    slug_bzlmod_v2::SourcePreparationOutcome::Complete(plan.terminal.clone())
}

macro_rules! impl_synthetic_root_key {
    ($key:ty) => {
        #[async_trait]
        impl Key for $key {
            type Value = SyntheticCommandOutcome;

            async fn compute(
                &self,
                ctx: &mut DiceComputations,
                _cancellations: &CancellationContext,
            ) -> Self::Value {
                compute_synthetic_command_root(&self.plan, ctx).await
            }

            fn equality(x: &Self::Value, y: &Self::Value) -> bool {
                x.complete_eq(y)
            }

            fn validity(value: &Self::Value) -> bool {
                value.is_complete()
            }
        }
    };
}

impl_synthetic_root_key!(SyntheticBuildRootKey);
impl_synthetic_root_key!(SyntheticQueryRootKey);

#[async_trait]
impl NativeCommandRoot for SyntheticCommandRoot {
    type Terminal = Result<SyntheticCommandValue, SyntheticCommandError>;

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<SyntheticCommandOutcome, NativeDemandSessionError> {
        if self.plan().behavior == SyntheticRootBehavior::PendForCancellation {
            return match self {
                Self::Build(key) => poll_then_cancel_synthetic_compute(transaction, key).await,
                Self::Query(key) => poll_then_cancel_synthetic_compute(transaction, key).await,
            };
        }
        match self {
            Self::Build(key) => transaction.compute(key).await,
            Self::Query(key) => transaction.compute(key).await,
        }
        .map_err(|error| NativeDemandSessionError::Computation(anyhow::anyhow!("{error:#}")))
    }
}

impl SyntheticCommandRoot {
    fn plan(&self) -> &SyntheticCommandPlan {
        match self {
            Self::Build(key) => &key.plan,
            Self::Query(key) => &key.plan,
        }
    }
}

#[async_trait]
impl NativeCommandRoot for RootQueryCommandKey {
    type Terminal = Arc<Result<QueryOutput, QueryError>>;

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        transaction
            .compute(self)
            .await
            .map_err(|error| NativeDemandSessionError::Computation(anyhow::anyhow!("{error:#}")))
    }
}

#[async_trait]
impl NativeCommandRoot for RootQueryCommandObservationKey {
    type Terminal = ObservedRootQueryCommand;

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn query_path_root(&self) -> Option<&RootQueryCommandObservationKey> {
        Some(self)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn uses_build_glob_prefix(&self) -> bool {
        true
    }

    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        Some(terminal.observations())
    }

    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        ObservedSelectionAssociation::ClosureRepositories
    }

    fn requires_completed_transient_root(&self, terminal: &Self::Terminal) -> bool {
        terminal
            .result()
            .as_ref()
            .as_ref()
            .is_err_and(QueryError::is_host_bzl_load_cycle)
    }

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        project_native_observed_terminal(
            transaction.compute(self).await.map_err(|error| {
                NativeDemandSessionError::Computation(anyhow::anyhow!("{error:#}"))
            })?,
        )
    }
}

#[async_trait]
impl NativeCommandRoot for BuildCommandRootKey {
    type Terminal = Arc<Result<BuildCommandEvaluation, BuildCommandError>>;

    fn initializes_request_revision(&self) -> bool {
        let [pattern] = self.targets.as_ref() else {
            return false;
        };
        matches!(
            TargetPattern::parse(pattern.as_ref()),
            Ok(TargetPattern::Single(label)) if label.repo().is_root()
        )
    }

    fn source_certificate<'a>(
        &self,
        terminal: &'a Self::Terminal,
    ) -> Option<&'a SourceCertificate> {
        match terminal.as_ref() {
            Ok(evaluation) => evaluation.source_certificate(),
            Err(error) => error.source_certificate(),
        }
    }

    fn allows_unavailable_terminal_roots(&self, terminal: &Self::Terminal) -> bool {
        matches!(
            terminal.as_ref(),
            Err(error) if error.is_analysis_error()
        )
    }

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        transaction
            .compute(self)
            .await
            .map_err(|error| NativeDemandSessionError::Computation(anyhow::anyhow!("{error:#}")))
    }
}

#[async_trait]
impl NativeCommandRoot for BuildCommandRootObservationKey {
    type Terminal = ObservedBuildCommandRoot;

    fn initializes_request_revision(&self) -> bool {
        self.0.singleton_external_single().is_some() || self.0.observed_multi_root()
    }

    fn source_certificate<'a>(
        &self,
        terminal: &'a Self::Terminal,
    ) -> Option<&'a SourceCertificate> {
        terminal.source_certificate()
    }

    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        Some(terminal.observations())
    }

    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        if self.0.singleton_external_single().is_some() {
            ObservedSelectionAssociation::ClosureRepositories
        } else if self.0.observed_multi_root() {
            ObservedSelectionAssociation::SelectedDependencySuperset
        } else {
            ObservedSelectionAssociation::StrictPathOnly
        }
    }

    fn terminal_observed_selection_association(
        &self,
        terminal: &Self::Terminal,
    ) -> ObservedSelectionAssociation {
        let certified_metadata = self.0.singleton_external_single().is_some()
            && terminal.source_certificate().is_some()
            && match terminal.result.as_ref() {
                Ok(evaluation) => matches!(evaluation.targets.as_ref(), [target]
                    if target.analysis.is_some()),
                Err(error) => error.is_analysis_error(),
            };
        if certified_metadata {
            // The authoritative file node contributes tracked metadata in
            // addition to the external source driver's reported byte frontier.
            ObservedSelectionAssociation::SelectedDependencySuperset
        } else {
            self.observed_selection_association()
        }
    }

    fn terminal_demand_association(&self, terminal: &Self::Terminal) -> TerminalDemandAssociation {
        if self.allows_unavailable_terminal_roots(terminal) {
            TerminalDemandAssociation::TransientTerminalLocal
        } else {
            TerminalDemandAssociation::ClosureOnly
        }
    }

    fn event_reconciliation_policy(&self, terminal: &Self::Terminal) -> EventReconciliationPolicy {
        if (self.0.singleton_external_single().is_some() || self.0.observed_multi_root())
            && terminal.source_certificate().is_some()
        {
            EventReconciliationPolicy::SourceCertifiedCurrentClosure
        } else {
            EventReconciliationPolicy::Strict
        }
    }

    fn allows_unavailable_terminal_roots(&self, terminal: &Self::Terminal) -> bool {
        (self.0.observed_multi_root()
            || self.0.singleton_external_single().is_some()
                && terminal.source_certificate().is_some())
            && matches!(terminal.result.as_ref(), Err(error) if error.is_analysis_error())
    }

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        project_native_observed_terminal(
            transaction.compute(self).await.map_err(|error| {
                NativeDemandSessionError::Computation(anyhow::anyhow!("{error:#}"))
            })?,
        )
    }
}

fn project_native_observed_terminal<T>(
    outcome: ObservedBuildOutcome<T>,
) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<T>, NativeDemandSessionError> {
    match outcome {
        slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
            Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need))
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(result) => result
            .map(slug_bzlmod_v2::SourcePreparationOutcome::Complete)
            .map_err(|error| {
                NativeDemandSessionError::Computation(anyhow::anyhow!(error.to_string()))
            }),
    }
}

#[async_trait]
impl NativeCommandRoot for SingletonRootSingleBuildCommandKey {
    type Terminal = SingletonRootSingleBuildCommandTerminal;

    fn initializes_request_revision(&self) -> bool {
        true
    }

    fn source_certificate<'a>(
        &self,
        terminal: &'a Self::Terminal,
    ) -> Option<&'a SourceCertificate> {
        terminal.source_certificate()
    }

    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        terminal.observations.as_ref()
    }

    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        if self.0.configuration_overlay.is_empty() {
            ObservedSelectionAssociation::StrictPathOnly
        } else {
            ObservedSelectionAssociation::SelectedDependencySuperset
        }
    }

    fn terminal_observed_selection_association(
        &self,
        terminal: &Self::Terminal,
    ) -> ObservedSelectionAssociation {
        // Package loading and authoritative source metadata can add repository
        // dependencies even when a source read fails. A source certificate does
        // not replace full selected-dependency validation.
        let certified_source = terminal.source_certificate().is_some()
            && match terminal.result.as_ref() {
                Ok(evaluation) => matches!(evaluation.targets.as_ref(), [target]
                    if target.analysis.as_ref().is_some_and(|analysis|
                        analysis.kind() == &ConfiguredNodeKind::SourceFile
                            || analysis.kind() == &ConfiguredNodeKind::Alias
                                && analysis.actual_configured_target().is_none())),
                Err(error) => match &error.kind {
                    BuildCommandErrorKind::RootSource { .. } => true,
                    BuildCommandErrorKind::SourceCertified { error, .. } => {
                        matches!(error.kind, BuildCommandErrorKind::SourceArtifactInput(_))
                            || error.is_analysis_error()
                    }
                    _ => false,
                },
            };
        if certified_source {
            ObservedSelectionAssociation::SelectedDependencySuperset
        } else {
            self.observed_selection_association()
        }
    }

    fn allows_unavailable_terminal_roots(&self, terminal: &Self::Terminal) -> bool {
        matches!(
            terminal.result.as_ref(),
            Err(error) if error.is_analysis_error()
        )
    }

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        project_native_observed_terminal(
            transaction.compute(self).await.map_err(|error| {
                NativeDemandSessionError::Computation(anyhow::anyhow!("{error:#}"))
            })?,
        )
    }
}

#[async_trait]
impl NativeCommandRoot for CqueryCommandRoot {
    type Terminal = CqueryCommandTerminal;

    fn qualification_terminal_diagnostic(&self, terminal: &Self::Terminal) -> Option<String> {
        Some(match terminal.result.as_ref() {
            Ok(_) => "cquery computed a successful result".to_owned(),
            Err(error) => format!(
                "cquery computed an error: {}",
                bounded_terminal_diagnostic(error)
            ),
        })
    }

    #[cfg(all(test, feature = "native-probe-observer"))]
    fn profile_root_frontiers(&self) -> bool {
        true
    }

    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        terminal.observations.as_ref()
    }

    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        if self.configuration_overlay.is_empty() {
            ObservedSelectionAssociation::StrictPathOnly
        } else {
            ObservedSelectionAssociation::SelectedDependencySuperset
        }
    }

    fn allows_empty_terminal(&self) -> bool {
        true
    }

    fn allows_unavailable_terminal_roots(&self, terminal: &Self::Terminal) -> bool {
        matches!(
            terminal.result.as_ref(),
            Err(CqueryCommandError::MissingTarget { .. }
                | CqueryCommandError::ExecutableRuleMissingExecutable(_)
                | CqueryCommandError::Analysis(_))
        )
    }

    async fn compute(
        &self,
        transaction: &mut dice::DiceTransaction,
    ) -> Result<slug_bzlmod_v2::SourcePreparationOutcome<Self::Terminal>, NativeDemandSessionError>
    {
        if let Err(error) = preflight_cquery_query(&self.expression) {
            return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                CqueryCommandTerminal::new(
                    Arc::new(Err(CqueryCommandError::from_evaluator_error(error))),
                    None,
                ),
            ));
        }
        let (configuration, preparation_observations) = if self.configuration_overlay.is_empty() {
            (self.base_configuration.clone(), None)
        } else {
            let preparation = match CommandConfigurationPreparationKey::new(
                self.workspace.dupe(),
                self.base_configuration.clone(),
                self.configuration_overlay.clone(),
            ) {
                Ok(preparation) => preparation,
                Err(error) => {
                    return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                        CqueryCommandTerminal::new(
                            Arc::new(Err(CqueryCommandError::Analysis(error))),
                            None,
                        ),
                    ));
                }
            };
            match transaction
                .compute(&CommandConfigurationPreparationObservationKey::new(
                    preparation,
                ))
                .await
                .map_err(|error| {
                    NativeDemandSessionError::Computation(anyhow::anyhow!("{error:#}"))
                })? {
                slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
                    return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need));
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
                    return Err(NativeDemandSessionError::Computation(anyhow::anyhow!(
                        error.to_string()
                    )));
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(observed)) => {
                    let observations = (!observed.observations().observations().is_empty())
                        .then(|| observed.observations().dupe());
                    match observed.result() {
                        Ok(configuration) => (configuration.clone(), observations),
                        Err(error) => {
                            return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                                CqueryCommandTerminal::new(
                                    Arc::new(Err(CqueryCommandError::Analysis(error.clone()))),
                                    observations,
                                ),
                            ));
                        }
                    }
                }
            }
        };
        let wrap_terminal = |result| {
            CqueryCommandTerminal::new(result, preparation_observations.as_ref().map(Dupe::dupe))
        };
        let mut batch = CqueryBatchAccumulator::new();
        let mut results = Vec::with_capacity(self.roots.len());
        for root in self.roots.iter() {
            let prepared = prepare_configured_node_analysis_observed(
                transaction,
                self.workspace.dupe(),
                root.canonical.clone(),
                configuration.clone(),
            )
            .await;
            match prepared {
                slug_bzlmod_v2::SourcePreparationOutcome::Need(next) => {
                    batch.need(next, "incompatible cquery preparation needs");
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
                    batch.outer(error);
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(Err(error))) => {
                    batch.semantic(root.map_analysis_error(&error));
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(Ok(analysis_key))) => {
                    match transaction.compute(&analysis_key).await.map_err(|error| {
                        NativeDemandSessionError::Computation(anyhow::anyhow!("{error:#}"))
                    })? {
                        slug_bzlmod_v2::SourcePreparationOutcome::Need(next) => {
                            batch.need(next, "incompatible cquery analysis needs");
                        }
                        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
                            batch.outer(error);
                        }
                        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(result)) => {
                            match result.as_ref() {
                                Ok(analysis) => results.push(analysis.dupe()),
                                Err(error) => batch.semantic(root.map_analysis_error(error)),
                            }
                        }
                    }
                }
            }
        }
        match batch.finish()? {
            Some(CqueryBatchTerminal::Need(needs)) => {
                return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(needs));
            }
            Some(CqueryBatchTerminal::Semantic(error)) => {
                return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                    wrap_terminal(Arc::new(Err(error))),
                ));
            }
            None => {}
        }

        let mut targets = Vec::with_capacity(self.roots.len());
        let mut analyses = Vec::with_capacity(self.roots.len());
        for (root, result) in self.roots.iter().zip(results) {
            let target = match cquery_result_target(result.dupe(), root.requested.clone()) {
                Ok(target) => target,
                Err(error) => {
                    return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                        wrap_terminal(Arc::new(Err(error))),
                    ));
                }
            };
            targets.push(target);
            analyses.push(result);
        }

        let mut node_indices = SmallMap::new();
        for (index, analysis) in analyses.iter().enumerate() {
            node_indices.insert(analysis.key().clone(), index);
        }
        if let Some(deps) = self.expression.cquery_preactivation_deps_spec() {
            if self.include_implicit {
                return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                    wrap_terminal(Arc::new(Err(CqueryCommandError::request(
                        "cquery deps() currently requires --noimplicit_deps",
                    )))),
                ));
            }
            let root_index = self
                .literal_roots
                .iter()
                .find(|(literal, _)| literal.as_ref() == deps.target())
                .map(|(_, index)| *index)
                .expect("validated cquery deps root literal");
            match compute_cquery_deps_closure(
                transaction,
                &self.workspace,
                analyses[root_index].dupe(),
                deps.depth(),
                self.include_tool,
            )
            .await?
            {
                slug_bzlmod_v2::SourcePreparationOutcome::Need(needs) => {
                    return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(needs));
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
                    return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                        wrap_terminal(Arc::new(Err(error))),
                    ));
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok((nodes, indices))) => {
                    analyses = nodes;
                    node_indices = indices;
                }
            }
        }
        if let Some(raw_seed) = self.expression.cquery_rdeps_seed() {
            let TargetPattern::Single(seed) =
                TargetPattern::parse(raw_seed).expect("validated cquery rdeps seed is one target")
            else {
                unreachable!("validated cquery rdeps seed is concrete")
            };
            if !seed.repo().is_root() {
                return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                    wrap_terminal(Arc::new(Err(CqueryCommandError::request(
                        "cquery rdeps() seed must be in the root repository",
                    )))),
                ));
            }
            let workspace = self.workspace.dupe();
            let package = match transaction
                .compute(&RootPackageLoadObservationKey::new(
                    workspace,
                    seed.package().clone(),
                ))
                .await
                .map_err(|error| {
                    NativeDemandSessionError::Computation(anyhow::anyhow!("{error:#}"))
                })? {
                slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
                    return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need));
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
                    return Err(NativeDemandSessionError::Computation(anyhow::anyhow!(
                        error.to_string()
                    )));
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) => {
                    match value.result().as_ref() {
                        Ok(package) => package.clone(),
                        Err(error) => {
                            return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                                wrap_terminal(Arc::new(Err(CqueryCommandError::Analysis(
                                    AnalysisError::message(error.to_string()),
                                )))),
                            ));
                        }
                    }
                }
            };
            if !package
                .targets
                .iter()
                .any(|target| target.name == seed.target().as_str())
            {
                let label =
                    CanonicalLabel::parse(&format!("@@//{}:{}", seed.package(), seed.target()))
                        .expect("validated root seed has a canonical projection");
                return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                    wrap_terminal(Arc::new(Err(CqueryCommandError::MissingTarget {
                        requested: Arc::from(raw_seed),
                        label,
                        build_file: package.build_file.clone(),
                    }))),
                ));
            }
        }
        let mut environment = CquerySetEnvironment::new(
            &self.literal_roots,
            &targets,
            analyses.into(),
            node_indices,
            self.include_tool,
        );
        let terminal = evaluate_cquery_query(&mut environment, &self.expression)
            .await
            .map(|targets| CqueryCommandEvaluation {
                targets,
                include_tool: self.include_tool,
            })
            .map_err(CqueryCommandError::from_evaluator_error);
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
            wrap_terminal(Arc::new(terminal)),
        ))
    }
}

enum CqueryBatchTerminal<E> {
    Need(slug_bzlmod_v2::SourcePreparationNeeds),
    Semantic(E),
}

struct CqueryBatchAccumulator<E> {
    needs: Option<slug_bzlmod_v2::SourcePreparationNeeds>,
    first_need_error: Option<anyhow::Error>,
    first_outer: Option<ObservedPathFrontierError>,
    first_semantic: Option<E>,
}

impl<E> CqueryBatchAccumulator<E> {
    fn new() -> Self {
        Self {
            needs: None,
            first_need_error: None,
            first_outer: None,
            first_semantic: None,
        }
    }

    fn need(&mut self, next: slug_bzlmod_v2::SourcePreparationNeeds, context: &'static str) {
        let Some(current) = self.needs.take() else {
            self.needs = Some(next);
            return;
        };
        match current.try_union(&next) {
            Ok(merged) => self.needs = Some(merged),
            Err(error) => {
                self.needs = Some(current);
                self.first_need_error
                    .get_or_insert_with(|| anyhow::anyhow!("{context}: {error:?}"));
            }
        }
    }

    fn outer(&mut self, error: ObservedPathFrontierError) {
        self.first_outer.get_or_insert(error);
    }

    fn semantic(&mut self, error: E) {
        self.first_semantic.get_or_insert(error);
    }

    fn finish(self) -> Result<Option<CqueryBatchTerminal<E>>, NativeDemandSessionError> {
        if let Some(error) = self.first_outer {
            return Err(NativeDemandSessionError::Computation(anyhow::anyhow!(
                error.to_string()
            )));
        }
        if let Some(error) = self.first_need_error {
            return Err(NativeDemandSessionError::Computation(error));
        }
        Ok(self
            .needs
            .map(CqueryBatchTerminal::Need)
            .or_else(|| self.first_semantic.map(CqueryBatchTerminal::Semantic)))
    }
}

type CqueryDepsClosureOutcome = slug_bzlmod_v2::SourcePreparationOutcome<
    Result<
        (
            Vec<Arc<ConfiguredNodeResult>>,
            SmallMap<ConfiguredNodeKey, usize>,
        ),
        CqueryCommandError,
    >,
>;

fn cquery_result_target(
    analysis: Arc<ConfiguredNodeResult>,
    display_label: Arc<str>,
) -> Result<CqueryResultTarget, CqueryCommandError> {
    let projection = match analysis.key().configured_target() {
        Some(configured) => Some(
            configured
                .configuration()
                .slug_configuration()
                .ok_or_else(|| {
                    CqueryCommandError::infrastructure(
                        "production cquery analysis returned an opaque configuration",
                    )
                })?
                .projection(),
        ),
        None => None,
    };
    Ok(CqueryResultTarget {
        key: analysis.key().clone(),
        analysis,
        display_label,
        projection,
    })
}

fn cquery_label_mode_label(key: &ConfiguredNodeKey) -> Arc<str> {
    let canonical = key.label().to_string();
    Arc::from(canonical.strip_prefix("@@").unwrap_or(&canonical))
}

fn cquery_edge_visible(
    parent: &ConfiguredNodeKey,
    edge: &ConfiguredEdge,
    include_tool: bool,
) -> bool {
    if edge.implicit() {
        return false;
    }
    // Bazel's --notool_deps compares configuration roles, including when the
    // queried owner is exec-configured. A null configuration is non-tool even
    // if an explicit cfg = "exec" attribute reached that source file.
    let is_exec = |node: &ConfiguredNodeKey| {
        node.configured_target()
            .is_some_and(|key| key.configuration().kind() == ConfigurationKind::Exec)
    };
    include_tool || is_exec(parent) == is_exec(edge.target())
}

async fn compute_cquery_deps_closure(
    transaction: &mut dice::DiceTransaction,
    workspace: &NormalizedAbsolutePath,
    root: Arc<ConfiguredNodeResult>,
    depth: Option<i32>,
    include_tool: bool,
) -> Result<CqueryDepsClosureOutcome, NativeDemandSessionError> {
    let mut nodes = vec![root];
    let mut node_indices = SmallMap::new();
    node_indices.insert(nodes[0].key().clone(), 0);
    let mut frontier = vec![nodes[0].key().clone()];
    let mut level = 0;

    while !frontier.is_empty() {
        // Bazel's deps(root, 0) returns the root without observing its edges.
        if depth.is_some_and(|limit| level >= limit) {
            break;
        }

        let mut next = Vec::new();
        let mut next_seen = SmallSet::new();
        for node in &frontier {
            let index = *node_indices
                .get(node)
                .expect("cquery frontier must refer to an activated node");
            for edge in nodes[index].edges() {
                if !cquery_edge_visible(node, edge, include_tool) {
                    continue;
                }
                let target = edge.target().clone();
                if node_indices.contains_key(&target) || !next_seen.insert(target.clone()) {
                    continue;
                }
                next.push(target);
            }
        }
        if next.is_empty() {
            break;
        }

        let outcomes = transaction
            .compute_join(next, |ctx, node| {
                Box::pin(async move {
                    let key =
                        ConfiguredNodeAnalysisObservationKey::new(workspace.dupe(), node.clone())
                            .map_err(|error| error.to_string());
                    let outcome = match key {
                        Ok(key) => ctx.compute(&key).await.map_err(|error| error.to_string()),
                        Err(error) => Err(error),
                    };
                    (node, outcome)
                })
            })
            .await;

        let mut batch = CqueryBatchAccumulator::new();
        let mut completed = Vec::with_capacity(outcomes.len());
        for (node, outcome) in outcomes {
            let outcome = outcome.map_err(|error| {
                NativeDemandSessionError::Computation(anyhow::anyhow!(
                    "cquery deps analysis failed: {error}"
                ))
            })?;
            match outcome {
                slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
                    batch.need(need, "incompatible cquery deps analysis needs");
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
                    batch.outer(error);
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) => {
                    match value.as_ref() {
                        Ok(analysis) => completed.push((node, analysis.dupe())),
                        Err(error) => batch.semantic(CqueryCommandError::Analysis(error.clone())),
                    }
                }
            }
        }
        match batch.finish()? {
            Some(CqueryBatchTerminal::Need(needs)) => {
                return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(needs));
            }
            Some(CqueryBatchTerminal::Semantic(error)) => {
                return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(
                    error,
                )));
            }
            None => {}
        }

        frontier = Vec::with_capacity(completed.len());
        for (node, analysis) in completed {
            assert_eq!(analysis.key(), &node, "cquery deps analysis key mismatch");
            let index = nodes.len();
            node_indices.insert(node.clone(), index);
            nodes.push(analysis);
            frontier.push(node);
        }
        level += 1;
    }

    Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok((
        nodes,
        node_indices,
    ))))
}

impl CqueryRootTarget {
    fn map_analysis_error(&self, error: &AnalysisError) -> CqueryCommandError {
        match error.kind() {
            AnalysisErrorKind::TargetNotFound { label, build_file } if label == &self.canonical => {
                CqueryCommandError::MissingTarget {
                    requested: self.requested.clone(),
                    label: label.clone(),
                    build_file: build_file.clone(),
                }
            }
            AnalysisErrorKind::ExecutableRuleMissingExecutable { .. } => {
                CqueryCommandError::ExecutableRuleMissingExecutable(error.clone())
            }
            _ => CqueryCommandError::Analysis(error.clone()),
        }
    }
}

async fn poll_then_cancel_synthetic_compute<K>(
    transaction: &mut dice::DiceTransaction,
    key: &K,
) -> Result<SyntheticCommandOutcome, NativeDemandSessionError>
where
    K: Key<Value = SyntheticCommandOutcome>,
{
    let mut compute = Box::pin(transaction.compute(key));
    std::future::poll_fn(|context| match compute.as_mut().poll(context) {
        Poll::Pending => Poll::Ready(()),
        Poll::Ready(_) => panic!("the cancellation seam's synthetic root unexpectedly completed"),
    })
    .await;
    drop(compute);
    Err(NativeDemandSessionError::Computation(anyhow::anyhow!(
        "synthetic root compute future cancelled after its first pending poll"
    )))
}

#[allow(dead_code)]
impl NativeDemandSessionOwner {
    fn new(workspace: NormalizedAbsolutePath) -> Self {
        let generations = NativeDemandGenerationBundle {
            workspace_revision: WorkspaceRevision(0),
            registry: RegistryRequestGeneration(0),
            repository: RepositoryMaterializationGeneration(0),
        };
        Self {
            #[cfg(test)]
            workspace_stage: Mutex::new("not_started"),
            state: Mutex::new(NativeDemandSessionState {
                next_lease: 1,
                phase: NativeDemandLeasePhase::Idle,
                accepted: AcceptedNativeDemandSnapshot {
                    inputs: NativeDemandInputBundle {
                        request: NativeDemandRequestInputBundle::normalized_initial(),
                        generations,
                    },
                    repository_results: RepositoryMaterializationResultEpoch::new(workspace, [])
                        .expect("empty repository epoch is valid"),
                    path_observations: PathObservationEpoch::empty(),
                    repository_environment_frontier:
                        slug_bzlmod_v2::RepositoryEnvironmentNameFrontier::empty(),
                    download_results: SmallMap::new(),
                    selected: SelectedWorkspaceDemands::empty(),
                    events: AcceptedEventEpoch::empty(),
                    #[cfg(target_os = "linux")]
                    _command_paths_credit: None,
                },
                #[cfg(test)]
                fail_next_restoration: false,
                #[cfg(test)]
                fail_next_selected_injection: false,
                #[cfg(test)]
                fail_next_replace_accepted: false,
                #[cfg(test)]
                fail_next_close: false,
                #[cfg(test)]
                trace: Vec::new(),
            }),
        }
    }
    #[cfg(test)]
    fn mark_workspace_stage(&self, stage: &'static str) {
        *self
            .workspace_stage
            .lock()
            .expect("workspace stage mutex poisoned") = stage;
    }
    #[cfg(test)]
    fn workspace_stage(&self) -> &'static str {
        *self
            .workspace_stage
            .lock()
            .expect("workspace stage mutex poisoned")
    }

    fn acquire(
        &self,
    ) -> Result<(NativeDemandLeaseToken, AcceptedNativeDemandSnapshot), NativeDemandSessionError>
    {
        let mut state = self
            .state
            .lock()
            .expect("native demand session mutex poisoned");
        if !matches!(state.phase, NativeDemandLeasePhase::Idle) {
            return Err(NativeDemandSessionError::Busy);
        }
        let current = state.next_lease;
        if current == 0 {
            return Err(NativeDemandSessionError::LeaseTokenExhausted);
        }
        state.next_lease = current
            .checked_add(1)
            .ok_or(NativeDemandSessionError::LeaseTokenExhausted)?;
        let lease = NativeDemandLeaseToken(current);
        state.phase = NativeDemandLeasePhase::Open {
            lease,
            repository: None,
        };
        Ok((lease, state.accepted.clone()))
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn xz_archive_restored_bytes(
        &self,
        lease: NativeDemandLeaseToken,
        bank: &super::repository_physical_root::RepositoryRootResources,
    ) -> Option<usize> {
        let state = self.state.lock().ok()?;
        // A new command can acquire as soon as restoration closes the old
        // lease. Omit this read if another command has acquired in between.
        (matches!(state.phase, NativeDemandLeasePhase::Idle)
            && lease.0.checked_add(1) == Some(state.next_lease))
        .then(|| bank.retained_descriptor_budget().used_bytes())
    }

    fn attach_repository(
        &self,
        lease: NativeDemandLeaseToken,
        repository: super::repository_io::RepositorySessionToken,
    ) -> Result<(), NativeDemandSessionError> {
        let mut state = self
            .state
            .lock()
            .expect("native demand session mutex poisoned");
        match &mut state.phase {
            NativeDemandLeasePhase::Open {
                lease: active,
                repository: slot,
            } if *active == lease && slot.is_none() => {
                *slot = Some(repository);
                Ok(())
            }
            _ => Err(NativeDemandSessionError::StaleLease),
        }
    }

    fn replace_accepted(
        &self,
        lease: NativeDemandLeaseToken,
        snapshot: AcceptedNativeDemandSnapshot,
    ) -> Result<(), NativeDemandSessionError> {
        let mut state = self
            .state
            .lock()
            .expect("native demand session mutex poisoned");
        #[cfg(test)]
        if std::mem::take(&mut state.fail_next_replace_accepted) {
            return Err(NativeDemandSessionError::StaleLease);
        }
        match state.phase {
            NativeDemandLeasePhase::Open { lease: active, .. } if active == lease => {
                state.accepted = snapshot;
                Ok(())
            }
            _ => Err(NativeDemandSessionError::StaleLease),
        }
    }

    fn close(&self, lease: NativeDemandLeaseToken) -> Result<(), NativeDemandSessionError> {
        let mut state = self
            .state
            .lock()
            .expect("native demand session mutex poisoned");
        #[cfg(test)]
        if std::mem::take(&mut state.fail_next_close) {
            return Err(NativeDemandSessionError::StaleLease);
        }
        match state.phase {
            NativeDemandLeasePhase::Open { lease: active, .. } if active == lease => {
                state.phase = NativeDemandLeasePhase::Idle;
                Ok(())
            }
            _ => Err(NativeDemandSessionError::StaleLease),
        }
    }

    #[cfg(test)]
    fn force_next_restoration_failure(&self) {
        self.state
            .lock()
            .expect("native demand session mutex poisoned")
            .fail_next_restoration = true;
    }

    #[cfg(test)]
    fn force_next_selected_injection_failure(&self) {
        self.state
            .lock()
            .expect("native demand session mutex poisoned")
            .fail_next_selected_injection = true;
    }

    #[cfg(test)]
    fn force_next_replace_accepted_failure(&self) {
        self.state
            .lock()
            .expect("native demand session mutex poisoned")
            .fail_next_replace_accepted = true;
    }

    #[cfg(test)]
    fn force_next_close_failure(&self) {
        self.state
            .lock()
            .expect("native demand session mutex poisoned")
            .fail_next_close = true;
    }

    #[cfg(test)]
    fn take_selected_injection_failure(
        &self,
        lease: NativeDemandLeaseToken,
    ) -> Result<bool, NativeDemandSessionError> {
        let mut state = self
            .state
            .lock()
            .expect("native demand session mutex poisoned");
        if !matches!(
            state.phase,
            NativeDemandLeasePhase::Open { lease: active, .. } if active == lease
        ) {
            return Err(NativeDemandSessionError::StaleLease);
        }
        Ok(std::mem::take(&mut state.fail_next_selected_injection))
    }

    #[cfg(test)]
    fn record_trace(&self, event: NativeDemandTestTrace) {
        self.state
            .lock()
            .expect("native demand session mutex poisoned")
            .trace
            .push(event);
    }

    #[cfg(test)]
    fn take_trace(&self) -> Vec<NativeDemandTestTrace> {
        std::mem::take(
            &mut self
                .state
                .lock()
                .expect("native demand session mutex poisoned")
                .trace,
        )
    }

    #[cfg(test)]
    fn take_restoration_failure(
        &self,
        lease: NativeDemandLeaseToken,
    ) -> Result<bool, NativeDemandSessionError> {
        let mut state = self
            .state
            .lock()
            .expect("native demand session mutex poisoned");
        if !matches!(
            state.phase,
            NativeDemandLeasePhase::Open { lease: active, .. } if active == lease
        ) {
            return Err(NativeDemandSessionError::StaleLease);
        }
        Ok(std::mem::take(&mut state.fail_next_restoration))
    }
}

/// Stage 4 package-loading evidence attached to a requested target pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedPackageEvaluation {
    pub target_pattern: String,
    pub package: LegacyLoadedPackage,
    pub analysis: Option<ConfiguredNodeResult>,
    pub revision: WorkspaceRevision,
}

/// The V2 runtime result after the first configured-rule analysis packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceBuildEvaluation {
    pub workspace: WorkspaceEvaluation,
    pub root_module_graph: Arc<RootModuleGraph>,
    pub packages: Vec<RequestedPackageEvaluation>,
    pub revision: WorkspaceRevision,
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
struct BuildCommandRootKey {
    workspace: NormalizedAbsolutePath,
    targets: Arc<[Arc<str>]>,
    base_configuration: ConfigurationKey,
    configuration_overlay: CommandConfigurationOverlay,
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
struct BuildCommandRootObservationKey(BuildCommandRootKey);

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
struct SingletonRootSingleBuildCommandKey(BuildCommandRootKey);

#[derive(Debug, Clone, Eq, PartialEq, Allocative, Dupe)]
struct ObservedBuildCommandRoot {
    result: Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
    observations: PathObservationEpoch,
    aggregate_source_certificate: Option<SourceCertificate>,
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative, Dupe)]
struct SingletonRootSingleBuildCommandTerminal {
    result: Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
    observations: Option<PathObservationEpoch>,
}

#[cfg(test)]
struct ForceBuildCommandRootObservationOuter(ObservedPathFrontierError);

impl ObservedBuildCommandRoot {
    #[cfg(test)]
    fn result(&self) -> &Arc<Result<BuildCommandEvaluation, BuildCommandError>> {
        &self.result
    }

    fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }

    fn source_certificate(&self) -> Option<&SourceCertificate> {
        self.aggregate_source_certificate
            .as_ref()
            .or_else(|| match self.result.as_ref() {
                Ok(evaluation) => evaluation.source_certificate(),
                Err(error) => error.source_certificate(),
            })
    }
}

impl SingletonRootSingleBuildCommandTerminal {
    fn source_certificate(&self) -> Option<&SourceCertificate> {
        match self.result.as_ref() {
            Ok(evaluation) => evaluation.source_certificate(),
            Err(error) => error.source_certificate(),
        }
    }
}

#[derive(Clone)]
struct CqueryCommandRoot {
    expression: QueryExpression,
    workspace: NormalizedAbsolutePath,
    base_configuration: ConfigurationKey,
    configuration_overlay: CommandConfigurationOverlay,
    roots: Arc<[CqueryRootTarget]>,
    literal_roots: Arc<[(Arc<str>, usize)]>,
    include_implicit: bool,
    include_tool: bool,
}

#[derive(Clone, Debug)]
struct CqueryCommandTerminal {
    result: Arc<Result<CqueryCommandEvaluation, CqueryCommandError>>,
    observations: Option<PathObservationEpoch>,
}

impl AsRef<Result<CqueryCommandEvaluation, CqueryCommandError>> for CqueryCommandTerminal {
    fn as_ref(&self) -> &Result<CqueryCommandEvaluation, CqueryCommandError> {
        self.result.as_ref()
    }
}

impl CqueryCommandTerminal {
    fn new(
        result: Arc<Result<CqueryCommandEvaluation, CqueryCommandError>>,
        observations: Option<PathObservationEpoch>,
    ) -> Self {
        Self {
            result,
            observations,
        }
    }
}

#[derive(Clone)]
struct CqueryRootTarget {
    requested: Arc<str>,
    canonical: CanonicalLabel,
}

#[derive(Debug, Clone, Allocative)]
pub struct CqueryCommandEvaluation {
    targets: TargetSet<CqueryResultTarget>,
    include_tool: bool,
}

#[derive(Debug, Clone, Allocative)]
struct CqueryResultTarget {
    key: ConfiguredNodeKey,
    analysis: Arc<ConfiguredNodeResult>,
    display_label: Arc<str>,
    projection: Option<SlugConfigurationProjection>,
}

impl PartialEq for CqueryResultTarget {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for CqueryResultTarget {}

impl Borrow<ConfiguredNodeKey> for CqueryResultTarget {
    fn borrow(&self) -> &ConfiguredNodeKey {
        &self.key
    }
}

impl Hash for CqueryResultTarget {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

struct CquerySetEnvironment {
    targets: SmallMap<Arc<str>, TargetSet<CqueryResultTarget>>,
    nodes: Arc<[Arc<ConfiguredNodeResult>]>,
    node_indices: SmallMap<ConfiguredNodeKey, usize>,
    include_tool: bool,
}

impl CquerySetEnvironment {
    fn new(
        literal_roots: &[(Arc<str>, usize)],
        roots: &[CqueryResultTarget],
        nodes: Arc<[Arc<ConfiguredNodeResult>]>,
        node_indices: SmallMap<ConfiguredNodeKey, usize>,
        include_tool: bool,
    ) -> Self {
        let mut targets = SmallMap::new();
        for (literal, root) in literal_roots {
            targets.insert(literal.clone(), TargetSet::singleton(roots[*root].clone()));
        }
        Self {
            targets,
            nodes,
            node_indices,
            include_tool,
        }
    }

    fn union_all(sets: &[TargetSet<CqueryResultTarget>]) -> TargetSet<CqueryResultTarget> {
        let mut result = TargetSet::default();
        for set in sets {
            for target in set.iter() {
                result.insert(target.clone());
            }
        }
        result
    }
}

fn is_cquery_executable_non_test(capability: Option<&slug_loading_v2::RuleCapability>) -> bool {
    capability.is_some_and(|capability| {
        capability.executable && !capability.rule_class.ends_with("_test")
    })
}

fn filter_cquery_executable_non_tests<T>(
    targets: &TargetSet<T>,
    is_executable_non_test: impl Fn(&T) -> bool,
) -> TargetSet<T>
where
    T: Clone + Eq + Hash,
{
    let mut result = TargetSet::default();
    for target in targets.iter() {
        if is_executable_non_test(target) {
            result.insert(target.clone());
        }
    }
    result
}

fn filter_cquery_kind<T>(
    targets: &TargetSet<T>,
    matches: impl Fn(&T) -> Result<bool, QueryError>,
) -> Result<TargetSet<T>, QueryError>
where
    T: Clone + Eq + Hash,
{
    let mut result = TargetSet::default();
    for target in targets.iter() {
        if matches(target)? {
            result.insert(target.clone());
        }
    }
    Ok(result)
}

fn cquery_post_analysis_siblings<T>(targets: &TargetSet<T>) -> Result<TargetSet<T>, QueryError>
where
    T: Clone + Eq + Hash,
{
    if targets.iter().next().is_none() {
        Ok(targets.clone())
    } else {
        Err(QueryError::evaluation(
            "siblings() not supported for post analysis queries",
        ))
    }
}

fn cquery_post_analysis_visible<T>(
    callers: &TargetSet<T>,
    targets: &TargetSet<T>,
) -> Result<TargetSet<T>, QueryError>
where
    T: Clone + Eq + Hash,
{
    if callers.iter().next().is_none() || targets.iter().next().is_none() {
        Ok(targets.clone())
    } else {
        Err(QueryError::evaluation(
            "visible() is not supported on configured targets",
        ))
    }
}

#[async_trait]
impl CqueryQueryEnvironment for CquerySetEnvironment {
    type Set = TargetSet<CqueryResultTarget>;
    type VisibleCallers = TargetSet<CqueryResultTarget>;

    fn one_delivery(&self, sets: &[Self::Set]) -> Self::Set {
        Self::union_all(sets)
    }

    fn union(&self, left: Self::Set, right: Self::Set) -> Self::Set {
        Self::union_all(&[left, right])
    }

    fn intersection(&self, left: &Self::Set, right: &Self::Set) -> Self::Set {
        let mut result = TargetSet::default();
        for target in left.iter() {
            if right.contains(target) {
                result.insert(target.clone());
            }
        }
        result
    }

    fn except(&self, left: &Self::Set, right: &Self::Set) -> Self::Set {
        let mut result = TargetSet::default();
        for target in left.iter() {
            if !right.contains(target) {
                result.insert(target.clone());
            }
        }
        result
    }

    fn select_some(&self, targets: &Self::Set, count: i32) -> Result<Self::Set, QueryError> {
        let mut selected = TargetSet::default();
        if count > 0 {
            for target in targets.iter().take(count as usize) {
                selected.insert(target.clone());
            }
        }
        if selected.iter().next().is_none() {
            Err(QueryError::evaluation("argument set is empty"))
        } else {
            Ok(selected)
        }
    }

    async fn resolve_literal(&mut self, literal: &str) -> Result<Self::Set, QueryError> {
        self.targets
            .get(literal)
            .cloned()
            .ok_or_else(|| QueryError::evaluation(format!("unresolved cquery literal '{literal}'")))
    }

    async fn deps(
        &mut self,
        targets: &Self::Set,
        depth: Option<i32>,
    ) -> Result<Self::Set, QueryError> {
        let mut result = targets.clone();
        if depth == Some(0) {
            return Ok(result);
        }

        let mut seen = SmallSet::new();
        let mut frontier = Vec::new();
        for target in targets.iter() {
            if seen.insert(target.key.clone()) {
                frontier.push(target.key.clone());
            }
        }
        let mut level = 0;
        while !frontier.is_empty() {
            if depth.is_some_and(|limit| level >= limit) {
                break;
            }
            let mut next = Vec::new();
            for key in frontier {
                let index = *self.node_indices.get(&key).ok_or_else(|| {
                    QueryError::evaluation(format!(
                        "cquery deps() target '{key}' was not preactivated"
                    ))
                })?;
                for edge in self.nodes[index].edges() {
                    if !cquery_edge_visible(&key, edge, self.include_tool) {
                        continue;
                    }
                    let child = edge.target().clone();
                    if !seen.insert(child.clone()) {
                        continue;
                    }
                    let child_index = *self.node_indices.get(&child).ok_or_else(|| {
                        QueryError::evaluation(format!(
                            "cquery deps() target '{child}' was not preactivated"
                        ))
                    })?;
                    let child_target = cquery_result_target(
                        self.nodes[child_index].dupe(),
                        cquery_label_mode_label(&child),
                    )
                    .map_err(|error| QueryError::evaluation(error.to_string()))?;
                    result.insert(child_target);
                    next.push(child);
                }
            }
            frontier = next;
            level += 1;
        }
        Ok(result)
    }

    async fn rdeps(
        &mut self,
        universe: &Self::Set,
        from: &str,
        depth: Option<i32>,
    ) -> Result<Self::Set, QueryError> {
        let TargetPattern::Single(from) =
            TargetPattern::parse(from).map_err(QueryError::evaluation)?
        else {
            return Err(QueryError::evaluation(
                "cquery rdeps() seed must be one target",
            ));
        };
        if !from.repo().is_root() {
            return Err(QueryError::evaluation(
                "cquery rdeps() seed must be in the root repository",
            ));
        }
        let from = CanonicalLabel::parse(&format!("@@//{}:{}", from.package(), from.target()))
            .map_err(QueryError::evaluation)?;
        let mut result = TargetSet::default();
        if depth.is_some_and(|depth| depth < 0) {
            return Ok(result);
        }
        let mut frontier = SmallSet::new();
        for target in universe.iter() {
            if target.key.label() == &from {
                result.insert(target.clone());
                frontier.insert(target.key.clone());
            }
        }
        let mut level = 0;
        while !frontier.is_empty() && depth.is_none_or(|depth| level < depth as usize) {
            let mut next = SmallSet::new();
            for parent in universe.iter() {
                if result.contains(parent) {
                    continue;
                }
                for edge in parent.analysis.edges() {
                    if cquery_edge_visible(&parent.key, edge, self.include_tool)
                        && frontier.contains(edge.target())
                    {
                        result.insert(parent.clone());
                        next.insert(parent.key.clone());
                        break;
                    }
                }
            }
            frontier = next;
            level += 1;
        }
        Ok(result)
    }

    async fn siblings(&mut self, targets: &Self::Set) -> Result<Self::Set, QueryError> {
        cquery_post_analysis_siblings(targets)
    }

    fn materialize_visible_callers(&self, callers: &Self::Set) -> Self::VisibleCallers {
        callers.clone()
    }

    async fn visible(
        &mut self,
        callers: &Self::VisibleCallers,
        targets: &Self::Set,
    ) -> Result<Self::Set, QueryError> {
        cquery_post_analysis_visible(callers, targets)
    }

    async fn executables(&mut self, targets: &Self::Set) -> Result<Self::Set, QueryError> {
        Ok(filter_cquery_executable_non_tests(targets, |target| {
            is_cquery_executable_non_test(target.analysis.rule_capability())
        }))
    }

    async fn kind(
        &mut self,
        regex: &regex::Regex,
        targets: &Self::Set,
    ) -> Result<Self::Set, QueryError> {
        filter_cquery_kind(targets, |target| {
            let candidate = cquery_target_kind_for_query(
                target.analysis.kind(),
                target.analysis.rule_capability(),
            )?;
            Ok(regex.find(candidate.as_str()).is_some())
        })
    }

    async fn filter(
        &mut self,
        regex: &regex::Regex,
        targets: &Self::Set,
    ) -> Result<Self::Set, QueryError> {
        let mut result = TargetSet::default();
        for target in targets.iter() {
            if regex.find(&target.display_label).is_some() {
                result.insert(target.clone());
            }
        }
        Ok(result)
    }
}

#[path = "build_requested_target.rs"]
mod build_requested_target;
use build_requested_target::compute_loaded_build_branch;

#[path = "requested_artifacts.rs"]
mod requested_artifacts;
pub use requested_artifacts::RequestedArtifacts;
pub use requested_artifacts::RequestedOutputGroup;
pub use requested_artifacts::RequestedTargetArtifacts;

#[path = "runfiles_manifest.rs"]
mod runfiles_manifest;
pub use runfiles_manifest::PreparedAqueryText;
pub use runfiles_manifest::PreparedRunfilesManifests;
pub(super) use runfiles_manifest::RunfilesManifestPaths;

// Private native preparation bridge; execution consumers remain deferred.
#[allow(dead_code)]
#[path = "build_info_template_inputs.rs"]
mod build_info_template_inputs;

#[allow(dead_code)]
#[path = "build_info_file_inputs.rs"]
mod build_info_file_inputs;
#[allow(dead_code)]
#[path = "build_info_header_publication.rs"]
mod build_info_header_publication;
#[allow(dead_code)]
#[path = "build_info_native_inputs.rs"]
mod build_info_native_inputs;
#[allow(dead_code)]
#[path = "workspace_status_content.rs"]
mod workspace_status_content;
#[allow(dead_code)]
#[path = "workspace_status_file_inputs.rs"]
mod workspace_status_file_inputs;
#[allow(dead_code)]
#[path = "workspace_status_publication.rs"]
mod workspace_status_publication;

#[path = "action_chain_staging.rs"]
mod action_chain_staging;
pub use action_chain_staging::PreparedActionChainInputs;
pub use action_chain_staging::PreparedActionPlan;
pub use action_chain_staging::PreparedArtifactSymlink;
pub use action_chain_staging::PreparedRunfilesAction;
#[path = "action_chain_execution.rs"]
mod action_chain_execution;
pub use action_chain_execution::ActionChainCacheProbe;
pub use action_chain_execution::ActionChainOutputTransport;
pub use action_chain_execution::ActionChainResult;
pub use action_chain_execution::ActionChainStage;
pub use action_chain_execution::ActionChainTransport;
pub use action_chain_execution::CompletedActionFailure;
#[cfg(all(
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub use action_chain_execution::InstalledBuildQualification;
pub use action_chain_execution::RequestedActionResult;

#[path = "source_staging.rs"]
pub(super) mod source_staging;
pub use source_staging::PreparedSourceActionInputs;
#[path = "source_execution.rs"]
mod source_execution;
pub use source_execution::SourceActionResult;
pub use source_execution::SourceActionTransport;

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub enum CqueryCommandError {
    MissingTarget {
        requested: Arc<str>,
        label: CanonicalLabel,
        build_file: PathBuf,
    },
    Evaluation(Arc<str>),
    ExecutableRuleMissingExecutable(AnalysisError),
    Analysis(AnalysisError),
    Request(Arc<str>),
    Infrastructure(Arc<str>),
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
enum BuildCommandRequestError {
    ExternalRepository { pattern: Arc<str> },
    RecursivePattern { pattern: Arc<str> },
    AllTargetsPattern { pattern: Arc<str> },
}

#[derive(Clone, Eq, PartialEq, Allocative)]
pub struct BuildCommandEvaluation {
    workspace: NormalizedAbsolutePath,
    anchor: RootModuleLoadingAnchor,
    targets: Arc<[BuildRequestedTarget]>,
    action_closure: ValidatedActionClosure,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ResolvedFileWriteSemanticView<'a> {
    action: ConfiguredActionView<'a>,
}
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ResolvedRunSemanticView<'a> {
    owner: &'a ConfiguredNodeResult,
    default_info: &'a slug_build_api_v2::DefaultInfo,
    file_write: ResolvedFileWriteSemanticView<'a>,
    executable: &'a str,
}

impl<'a> ResolvedFileWriteSemanticView<'a> {
    #[doc(hidden)]
    pub fn from_configured_action(action: ConfiguredActionView<'a>) -> Self {
        Self { action }
    }

    pub fn action(&self) -> &ConfiguredActionView<'a> {
        &self.action
    }
    pub fn platform_fact(&self) -> &'a slug_analysis_v2::PlatformSemanticFact {
        self.action.platform_fact()
    }
    pub fn raw_platform_fact(&self) -> &'a slug_analysis_v2::PlatformSemanticFact {
        self.action.raw_platform_fact()
    }
    pub fn platform_constraints(&self) -> &'a [ConfiguredActionPlatformConstraint] {
        self.action.platform_constraints()
    }
}

impl<'a> ResolvedRunSemanticView<'a> {
    pub fn owner(&self) -> &'a ConfiguredNodeResult {
        self.owner
    }

    pub fn default_info(&self) -> &'a slug_build_api_v2::DefaultInfo {
        self.default_info
    }

    pub fn file_write(&self) -> &ResolvedFileWriteSemanticView<'a> {
        &self.file_write
    }

    pub fn executable(&self) -> &'a str {
        self.executable
    }
}
#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
struct BuildRequestedTarget {
    pattern: Arc<str>,
    package: LoadedPackage,
    analysis: Option<Arc<ConfiguredNodeResult>>,
    completion: BuildTargetCompletion,
    source_certificate: Option<SourceCertificate>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
enum BuildTargetCompletion {
    Analyzed,
    ObservedExportedSource,
    LoadedOnly,
}

#[derive(Clone, Eq, PartialEq, Allocative)]
pub struct BuildCommandError {
    kind: BuildCommandErrorKind,
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
enum BuildCommandErrorKind {
    RootAnchor(RootModuleLoadingAnchorError),
    Package(RootPackageLoadError),
    RepositoryRoute(HostRootRepositoryLoadRouteError),
    CanonicalRepositoryRoute(CanonicalBuildRouteError),
    CanonicalRepositoryRouteObservation(
        slug_loading_v2::HostCanonicalRepositoryLoadRouteObservationError,
    ),
    GeneratedRouteObservation {
        apparent_repo: slug_identity_v2::ApparentRepoName,
        error: HostRootRepositoryLoadRouteObservationError,
    },
    RepositoryPackage(RepositoryPackageLoadError),
    RepositorySource(RepositorySourceFileError, Option<Box<SourceCertificate>>),
    RepositorySourceObservation(
        HostRepositorySourceObservationError,
        Option<Box<SourceCertificate>>,
    ),
    SourceMissing(CanonicalLabel, Option<Box<SourceCertificate>>),
    RootSource {
        observation: PathObservationResult,
        source_certificate: Option<Box<SourceCertificate>>,
    },
    ExternalTargetKind,
    TargetNotFound {
        pattern: Arc<str>,
        package: PackagePath,
        target: TargetName,
        build_file: PathBuf,
    },
    Analysis(AnalysisError),
    SourceCertified {
        error: Box<BuildCommandError>,
        source_certificate: Option<Box<SourceCertificate>>,
    },
    SourceArtifactInput(super::source_input::SourceArtifactInputError),
    ExternalRepository {
        pattern: Arc<str>,
    },
    RecursivePattern {
        pattern: Arc<str>,
    },
    AllTargetsPattern {
        pattern: Arc<str>,
    },
    Infrastructure(Arc<str>),
    ActionClosure(ConfiguredActionClosureError),
    ActionFailed {
        owner: CanonicalLabel,
        index: usize,
        failure: Arc<CompletedActionFailure>,
    },
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
enum CanonicalBuildRouteError {
    Route(slug_loading_v2::HostCanonicalRepositoryLoadRouteError),
    DirectLocalIncludeCycle(slug_bzlmod_v2::DirectLocalUnsupportedCycle),
}

type BuildCommandOutcome = slug_bzlmod_v2::SourcePreparationOutcome<
    Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
>;

type BuildActionClosureOutcome =
    slug_bzlmod_v2::SourcePreparationOutcome<Result<ValidatedActionClosure, BuildCommandError>>;
type BuildActionAnalysisOutcome =
    slug_bzlmod_v2::SourcePreparationOutcome<Arc<Result<Arc<ConfiguredNodeResult>, AnalysisError>>>;
type BuildActionFrontierOutcome =
    slug_bzlmod_v2::SourcePreparationOutcome<Result<Vec<Arc<ConfiguredNodeResult>>, AnalysisError>>;

enum BuildBranchResult {
    Outcome(PreparationOutcome<Result<BuildRequestedTarget, BuildCommandError>>),
    Infrastructure(Arc<str>),
    ObservedOuter(ObservedPathFrontierError),
}

type ExternalBuildBranchOutcome = ObservedBuildOutcome<(
    Result<BuildRequestedTarget, BuildCommandError>,
    PathObservationEpoch,
)>;
type ExternalBuildBranchResult = Result<ExternalBuildBranchOutcome, Arc<str>>;

#[derive(Clone)]
struct ObservedMultiBuildBranch {
    result: Result<BuildRequestedTarget, BuildCommandError>,
    observations: PathObservationEpoch,
    source_certificate: Option<SourceCertificate>,
}

type ObservedMultiBuildBranchOutcome = ObservedBuildOutcome<ObservedMultiBuildBranch>;

fn external_build_complete(
    result: Result<BuildRequestedTarget, BuildCommandError>,
    observations: PathObservationEpoch,
) -> ExternalBuildBranchResult {
    Ok(PreparationOutcome::Complete(Ok((result, observations))))
}

fn external_build_generated_route_outer(
    apparent_repo: slug_identity_v2::ApparentRepoName,
    error: HostRootRepositoryLoadRouteObservationError,
    observations: PathObservationEpoch,
) -> ExternalBuildBranchResult {
    external_build_complete(
        Err(BuildCommandError::new(
            BuildCommandErrorKind::GeneratedRouteObservation {
                apparent_repo,
                error,
            },
        )),
        observations,
    )
}

fn external_build_compute_error(
    mode: BuildAnalysisMode,
    error: impl fmt::Display,
    observations: PathObservationEpoch,
) -> ExternalBuildBranchResult {
    match mode {
        BuildAnalysisMode::Legacy => Err(Arc::from(error.to_string())),
        BuildAnalysisMode::Observed => {
            external_build_complete(Err(BuildCommandError::infrastructure(error)), observations)
        }
    }
}

fn build_branch_need(need: slug_bzlmod_v2::SourcePreparationNeeds) -> BuildBranchResult {
    BuildBranchResult::Outcome(PreparationOutcome::Need(need))
}

fn build_branch_complete(
    result: Result<BuildRequestedTarget, BuildCommandError>,
) -> BuildBranchResult {
    BuildBranchResult::Outcome(PreparationOutcome::Complete(result))
}

#[derive(Clone, Copy)]
enum BuildAnalysisMode {
    Legacy,
    Observed,
}

enum BuildActionClosureFailure {
    Infrastructure(Arc<str>),
    ObservedOuter(ObservedPathFrontierError),
}

enum BuildActionChildResult {
    Outcome(ConfiguredTargetKey, BuildActionAnalysisOutcome),
    Infrastructure(Arc<str>),
    ObservedOuter(ObservedPathFrontierError),
}

impl BuildCommandRootKey {
    #[cfg(test)]
    fn new(
        workspace: NormalizedAbsolutePath,
        targets: &[TargetPattern],
        base_configuration: ConfigurationKey,
    ) -> Result<Self, BuildCommandRequestError> {
        Self::new_with_overlay(
            workspace,
            targets,
            base_configuration,
            CommandConfigurationOverlay::default(),
        )
    }

    fn new_with_overlay(
        workspace: NormalizedAbsolutePath,
        targets: &[TargetPattern],
        base_configuration: ConfigurationKey,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<Self, BuildCommandRequestError> {
        let permits_one_external_single = matches!(
            targets,
            [TargetPattern::Single(label)] if !label.repo().is_root()
        );
        let mut canonical = Vec::with_capacity(targets.len());
        for target in targets {
            let pattern: Arc<str> = Arc::from(target.to_string());
            let repo = match target {
                TargetPattern::Single(label) => label.repo(),
                TargetPattern::PackageWildcard { repo, .. }
                | TargetPattern::Recursive { repo, .. } => repo,
            };
            if !repo.is_root() && !permits_one_external_single {
                return Err(BuildCommandRequestError::ExternalRepository { pattern });
            }
            if matches!(target, TargetPattern::Recursive { .. }) {
                return Err(BuildCommandRequestError::RecursivePattern { pattern });
            }
            if matches!(
                target,
                TargetPattern::PackageWildcard { wildcard, .. } if !wildcard.rules_only()
            ) {
                return Err(BuildCommandRequestError::AllTargetsPattern { pattern });
            }
            canonical.push(pattern);
        }
        Ok(Self {
            workspace,
            targets: canonical.into(),
            base_configuration,
            configuration_overlay,
        })
    }

    fn singleton_root_package_all(&self) -> Option<PackagePath> {
        let [pattern] = self.targets.as_ref() else {
            return None;
        };
        match TargetPattern::parse(pattern).ok()? {
            TargetPattern::PackageWildcard {
                repo,
                package,
                wildcard,
            } if repo.is_root() && wildcard.rules_only() => Some(package),
            _ => None,
        }
    }

    fn singleton_external_single(&self) -> Option<slug_identity_v2::ApparentLabel> {
        let [pattern] = self.targets.as_ref() else {
            return None;
        };
        match TargetPattern::parse(pattern).ok()? {
            TargetPattern::Single(label) if !label.repo().is_root() => Some(label),
            _ => None,
        }
    }

    fn observed_multi_root(&self) -> bool {
        self.targets.len() > 1
    }
}

#[allow(dead_code)]
impl BuildCommandRootObservationKey {
    fn new(key: BuildCommandRootKey) -> Option<Self> {
        (key.singleton_root_package_all().is_some()
            || key.singleton_external_single().is_some()
            || key.observed_multi_root())
        .then_some(Self(key))
    }

    // Staging needs a complete observed frontier even for a single rule. Keep
    // the ordinary build entrypoint's accepted dispatch unchanged.
    fn for_source_staging(key: BuildCommandRootKey) -> Option<Self> {
        if key.initializes_request_revision() || key.targets.is_empty() {
            Some(Self(key))
        } else {
            Self::new(key)
        }
    }
}

impl SingletonRootSingleBuildCommandKey {
    fn new(key: BuildCommandRootKey) -> Option<Self> {
        key.initializes_request_revision().then_some(Self(key))
    }
}

impl BuildCommandEvaluation {
    /// Immutable command-key workspace storage; no path reconstruction or read.
    pub(super) fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.workspace
    }

    /// Plan declared prerequisites from this validated closure only. This view
    /// neither observes input bytes nor authorizes execution or publication.
    pub fn action_prerequisites(
        &self,
        owner: &ConfiguredTargetKey,
        action: usize,
    ) -> Result<super::ActionPrerequisitePlan, Arc<str>> {
        super::ActionPrerequisitePlan::new(&self.action_closure, owner, action)
    }

    /// Plan all ordinary requested artifacts through one shared prerequisite
    /// forest. This metadata view does not authorize execution or publication.
    pub fn requested_action_prerequisites(
        &self,
    ) -> Result<super::RequestedActionPrerequisitePlan, Arc<str>> {
        super::RequestedActionPrerequisitePlan::new(
            &self.action_closure,
            self.requested_artifacts()?,
        )
    }

    #[cfg(test)]
    pub(super) fn source_observations_for_test(&self) -> Option<&PathObservationEpoch> {
        self.source_certificate()
            .map(SourceCertificate::observations)
    }

    pub fn loaded_package_count(&self) -> usize {
        self.targets.len()
    }

    pub fn analyzed_target_count(&self) -> usize {
        self.targets
            .iter()
            .filter(|target| target.analysis.is_some())
            .count()
    }

    /// Kinds of analyzed requested roots in command order. Loading-only roots
    /// are omitted; this does not enumerate dependency/action owners.
    pub fn requested_target_kinds(&self) -> impl Iterator<Item = &ConfiguredNodeKind> {
        self.targets
            .iter()
            .filter_map(|target| target.analysis.as_ref())
            .map(|analysis| analysis.kind())
    }

    pub(super) fn is_execution_representative(&self, owner: usize, action: usize) -> bool {
        self.action_closure.execution_representative(owner, action)
    }

    pub(super) fn execution_prerequisite_action(
        &self,
        owner: usize,
        action: usize,
    ) -> Result<&slug_analysis_v2::ConfiguredAction, Arc<str>> {
        let (owner, action) = super::action_prerequisites::execution_prerequisite_coordinate(
            &self.action_closure,
            (owner, action),
        )?;
        Ok(&self.action_closure.owners()[owner].actions()[action])
    }

    pub fn declared_action_count(&self) -> usize {
        self.analyses()
            .map(|analysis| analysis.actions().len())
            .sum()
    }

    pub fn analyses(&self) -> impl Iterator<Item = &ConfiguredNodeResult> {
        self.action_closure.owners().iter().map(Arc::as_ref)
    }

    pub(crate) fn sole_requested_analysis(&self) -> Result<&ConfiguredNodeResult, &'static str> {
        let [target] = self.targets.as_ref() else {
            return Err("FileWrite aquery requires exactly one requested analysis");
        };
        target
            .analysis
            .as_deref()
            .ok_or("FileWrite aquery requires exactly one requested analysis")
    }

    pub fn resolved_file_write_semantic_views(
        &self,
    ) -> Result<Vec<ResolvedFileWriteSemanticView<'_>>, &'static str> {
        let owner = self.sole_requested_analysis()?;
        self.resolved_file_write_semantic_views_for_owners(std::iter::once(owner))
    }

    pub fn resolved_file_write_semantic_views_in_closure(
        &self,
    ) -> Result<Vec<ResolvedFileWriteSemanticView<'_>>, &'static str> {
        self.resolved_file_write_semantic_views_for_owners(self.analyses())
    }

    /// The producer-validated execution projection; semantic/aquery views stay
    /// owner-complete even when equal scalar writes share execution.
    pub fn resolved_file_write_execution_views_in_closure(
        &self,
    ) -> Result<Vec<ResolvedFileWriteSemanticView<'_>>, &'static str> {
        let mut views = Vec::new();
        for (owner_index, owner) in self.action_closure.owners().iter().enumerate() {
            for (action_index, action) in owner.configured_file_write_actions()?.enumerate() {
                if self
                    .action_closure
                    .execution_representative(owner_index, action_index)
                {
                    views.push(ResolvedFileWriteSemanticView::from_configured_action(
                        action,
                    ));
                }
            }
        }
        Ok(views)
    }

    fn resolved_file_write_semantic_views_for_owners<'a>(
        &'a self,
        owners: impl IntoIterator<Item = &'a ConfiguredNodeResult>,
    ) -> Result<Vec<ResolvedFileWriteSemanticView<'a>>, &'static str> {
        let mut views = Vec::new();
        for owner in owners {
            for action in owner.configured_file_write_actions()? {
                views.push(ResolvedFileWriteSemanticView::from_configured_action(
                    action,
                ));
            }
        }
        Ok(views)
    }

    pub fn resolved_run_semantic_view(&self) -> Result<ResolvedRunSemanticView<'_>, &'static str> {
        let owner = self.sole_requested_analysis()?;
        if owner.kind() != &ConfiguredNodeKind::Rule {
            return Err("run requires one configured rule");
        }
        let capability = owner
            .rule_capability()
            .ok_or("run target has no executable rule capability")?;
        if !capability.executable || capability.test_kind.is_some() {
            return Err("run requires an executable non-test rule");
        }
        if !owner.diagnostics().is_empty() {
            return Err("run target analysis has diagnostics");
        }
        if owner.providers().len() != 1 {
            return Err("run target requires only built-in DefaultInfo");
        }
        let default_info = owner
            .providers()
            .default_info()
            .ok_or("run target has no built-in DefaultInfo")?;
        let executable_artifact = default_info
            .executable()
            .ok_or("run DefaultInfo has no executable")?;
        let executable = match executable_artifact {
            slug_build_api_v2::AnalysisArtifact::Derived { output, .. } => output.path(),
            slug_build_api_v2::AnalysisArtifact::Source(_)
            | slug_build_api_v2::AnalysisArtifact::WorkspaceStatus(_) => {
                return Err("run DefaultInfo executable must be a generated File");
            }
        };
        if executable.is_empty() {
            return Err("run DefaultInfo executable relation is inconsistent");
        }
        if default_info.files_to_run().runfiles_manifest().is_some()
            || default_info
                .files_to_run()
                .repo_mapping_manifest()
                .is_some()
        {
            return Err("run manifests are unsupported");
        }
        let default_files = default_info.file_artifacts();
        let default_singleton =
            matches!(default_files.as_slice(), [only] if only.path().as_ref() == executable);
        let runfiles_singleton = |files: &slug_build_api_v2::AnalysisDepset| {
            matches!(
                files.to_list().as_slice(),
                [only]
                    if matches!(
                        only.kind(),
                        slug_build_api_v2::AnalysisValueKind::Artifact(artifact)
                            if artifact.path().as_ref() == executable
                    )
            )
        };
        if !default_singleton
            || !runfiles_singleton(&default_info.default_runfiles().files)
            || !runfiles_singleton(&default_info.data_runfiles().files)
        {
            return Err("run files and runfiles must contain only the executable");
        }
        for runfiles in [
            default_info.default_runfiles(),
            default_info.data_runfiles(),
        ] {
            if !runfiles.symlinks.is_empty()
                || !runfiles.root_symlinks.is_empty()
                || !runfiles.empty_filenames.is_empty()
            {
                return Err("run symlinks and empty files are unsupported");
            }
        }
        if self
            .action_closure
            .owners()
            .iter()
            .map(|node| node.actions().len())
            .sum::<usize>()
            != 1
        {
            return Err("run requires exactly one action in the configured closure");
        }
        let [file_write] = self
            .resolved_file_write_semantic_views_in_closure()?
            .try_into()
            .map_err(|_| "run requires exactly one resolved FileWrite action")?;
        if file_write.action().owner() != owner.configured_target_key().unwrap()
            || file_write.action().output().path() != executable
            || !matches!(
                file_write.action().spec().kind(),
                slug_build_api_v2::ActionKind::Write {
                    is_executable: true,
                    ..
                }
            )
        {
            return Err("run executable is not the sole executable FileWrite output");
        }
        Ok(ResolvedRunSemanticView {
            owner,
            default_info,
            file_write,
            executable,
        })
    }

    fn source_certificate(&self) -> Option<&SourceCertificate> {
        let [target] = self.targets.as_ref() else {
            return None;
        };
        target.source_certificate.as_ref()
    }

    pub fn is_observed_exported_source(&self) -> bool {
        matches!(
            self.targets.as_ref(),
            [BuildRequestedTarget {
                completion: BuildTargetCompletion::ObservedExportedSource,
                ..
            }]
        )
    }
}

impl CqueryCommandEvaluation {
    pub fn label_stdout(&self) -> String {
        self.targets
            .iter()
            .map(|target| match &target.projection {
                Some(projection) => format!("{} ({projection})\n", target.display_label),
                None => format!("{} (null)\n", target.display_label),
            })
            .collect()
    }

    pub fn label_kind_stdout(&self) -> Result<String, CqueryCommandError> {
        self.targets
            .iter()
            .map(|target| {
                Ok(format!(
                    "{} {}\n",
                    cquery_target_kind(target.analysis.kind(), target.analysis.rule_capability())?,
                    cquery_graph_label(target)
                ))
            })
            .collect()
    }

    pub fn starlark_label_stdout(&self) -> String {
        self.targets
            .iter()
            .map(|target| format!("{}\n", target.analysis.key().label()))
            .collect()
    }

    /// Render the selected configured graph with one scan of each raw edge row.
    pub fn graph_stdout(&self) -> String {
        let mut ordered = self
            .targets
            .iter()
            .map(|target| (target, cquery_graph_label(target)))
            .collect::<Vec<_>>();
        ordered.sort_unstable_by(|(left_target, left_label), (right_target, right_label)| {
            left_label
                .cmp(right_label)
                .then_with(|| left_target.key.cmp(&right_target.key))
        });

        let mut node_indices = SmallMap::with_capacity(ordered.len());
        let mut targets = Vec::with_capacity(ordered.len());
        let mut labels = Vec::with_capacity(ordered.len());
        for (index, (target, label)) in ordered.into_iter().enumerate() {
            node_indices.insert(
                target.key.clone(),
                u32::try_from(index).expect("cquery graph exceeds u32 node capacity"),
            );
            targets.push(target);
            labels.push(label);
        }
        let node_indices = &node_indices;
        render_sorted_unfactored_dot(&labels, |node| {
            let target = targets[node as usize];
            cquery_graph_occurrences(
                &target.key,
                target.analysis.edges(),
                self.include_tool,
                move |key| node_indices.get(key).copied(),
            )
            .map(|(_, _, index)| index)
        })
    }

    pub fn analyses(
        &self,
    ) -> impl DoubleEndedIterator<Item = &ConfiguredNodeResult> + ExactSizeIterator {
        self.targets.iter().map(|target| target.analysis.as_ref())
    }

    /// Direct lookup at an exact coordinate in analyses().
    pub(super) fn analysis_at(&self, index: usize) -> Option<&ConfiguredNodeResult> {
        self.targets.get_index(index).map(|target| target.analysis.as_ref())
    }

    /// Exact configured-node coordinate in analyses(), including configuration.
    pub(super) fn selected_node_index(&self, key: &ConfiguredNodeKey) -> Option<usize> {
        self.targets.get_index_of(key)
    }

    /// Every visible occurrence as its raw edge ordinal, edge, and selected node ordinal.
    pub(super) fn graph_occurrences<'a>(
        &'a self,
        analysis: &'a ConfiguredNodeResult,
    ) -> impl Iterator<Item = (usize, &'a ConfiguredEdge, usize)> + 'a {
        cquery_graph_occurrences(
            analysis.key(),
            analysis.edges(),
            self.include_tool,
            move |key| self.selected_node_index(key),
        )
    }

    pub(super) fn formatter_rows(&self) -> impl Iterator<Item = (&ConfiguredNodeResult, &str)> {
        self.targets
            .iter()
            .map(|target| (target.analysis.as_ref(), target.display_label.as_ref()))
    }
}

fn cquery_target_kind(
    kind: &ConfiguredNodeKind,
    capability: Option<&slug_loading_v2::RuleCapability>,
) -> Result<String, CqueryCommandError> {
    match capability {
        Some(capability) => Ok(format!("{} rule", capability.rule_class)),
        None => match kind {
            ConfiguredNodeKind::SourceFile => Ok("source file".to_owned()),
            ConfiguredNodeKind::GeneratedFile => Ok("generated file".to_owned()),
            ConfiguredNodeKind::PackageGroup => Ok("package group".to_owned()),
            kind => Err(CqueryCommandError::infrastructure(format!(
                "cquery label_kind has no target kind for {kind:?} without a rule capability"
            ))),
        },
    }
}

fn cquery_target_kind_for_query(
    kind: &ConfiguredNodeKind,
    capability: Option<&slug_loading_v2::RuleCapability>,
) -> Result<String, QueryError> {
    cquery_target_kind(kind, capability).map_err(|error| QueryError::syntax(error.to_string()))
}

fn cquery_graph_label(target: &CqueryResultTarget) -> String {
    match &target.projection {
        Some(projection) => format!("{} ({projection})", target.display_label),
        None => format!("{} (null)", target.display_label),
    }
}

fn cquery_graph_occurrences<'a, T: 'a>(
    parent: &'a ConfiguredNodeKey,
    edges: &'a [ConfiguredEdge],
    include_tool: bool,
    mut member_index: impl FnMut(&ConfiguredNodeKey) -> Option<T> + 'a,
) -> impl Iterator<Item = (usize, &'a ConfiguredEdge, T)> + 'a {
    edges
        .iter()
        .enumerate()
        .filter(move |(_, edge)| cquery_edge_visible(parent, edge, include_tool))
        .filter_map(move |(ordinal, edge)| Some((ordinal, edge, member_index(edge.target())?)))
}

impl CqueryCommandError {
    fn request(message: impl Into<String>) -> Self {
        Self::Request(Arc::from(message.into()))
    }

    pub fn infrastructure(error: impl fmt::Display) -> Self {
        Self::Infrastructure(Arc::from(error.to_string()))
    }

    fn from_evaluator_error(error: QueryError) -> Self {
        if error.is_evaluation_failure() {
            Self::Evaluation(error.message)
        } else {
            Self::Request(error.message)
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self {
            Self::MissingTarget { .. }
            | Self::Evaluation(_)
            | Self::ExecutableRuleMissingExecutable(_) => 1,
            Self::Request(_) | Self::Analysis(_) | Self::Infrastructure(_) => 2,
        }
    }

    pub fn missing_stderr(&self) -> Option<String> {
        let Self::MissingTarget {
            requested,
            label,
            build_file,
        } = self
        else {
            return None;
        };
        let message = format!(
            "no such target '{requested}': target '{}' not declared in package '{}' defined by {}",
            label.target().as_str(),
            label.package().package(),
            build_file.display(),
        );
        Some(format!(
            "ERROR: Skipping '{requested}': {message}\nERROR: {message}\nERROR: Build did NOT complete successfully\n"
        ))
    }
}

impl fmt::Display for CqueryCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingTarget {
                label, build_file, ..
            } => {
                write!(
                    f,
                    "target `{label}` was not found in {}",
                    build_file.display()
                )
            }
            Self::ExecutableRuleMissingExecutable(error) | Self::Analysis(error) => error.fmt(f),
            Self::Evaluation(message) | Self::Request(message) | Self::Infrastructure(message) => {
                f.write_str(message)
            }
        }
    }
}

impl fmt::Debug for BuildCommandEvaluation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BuildCommandEvaluation")
            .field("loaded_package_count", &self.loaded_package_count())
            .field("analyzed_target_count", &self.analyzed_target_count())
            .field("declared_action_count", &self.declared_action_count())
            .finish()
    }
}

impl BuildCommandError {
    fn new(kind: BuildCommandErrorKind) -> Self {
        Self { kind }
    }

    fn target_not_found(
        pattern: Arc<str>,
        package: PackagePath,
        target: TargetName,
        build_file: PathBuf,
    ) -> Self {
        Self {
            kind: BuildCommandErrorKind::TargetNotFound {
                pattern,
                package,
                target,
                build_file,
            },
        }
    }

    fn request(error: BuildCommandRequestError) -> Self {
        let kind = match error {
            BuildCommandRequestError::ExternalRepository { pattern } => {
                BuildCommandErrorKind::ExternalRepository { pattern }
            }
            BuildCommandRequestError::RecursivePattern { pattern } => {
                BuildCommandErrorKind::RecursivePattern { pattern }
            }
            BuildCommandRequestError::AllTargetsPattern { pattern } => {
                BuildCommandErrorKind::AllTargetsPattern { pattern }
            }
        };
        Self { kind }
    }

    fn source_certificate(&self) -> Option<&SourceCertificate> {
        match &self.kind {
            BuildCommandErrorKind::RootSource {
                source_certificate, ..
            }
            | BuildCommandErrorKind::SourceCertified {
                source_certificate, ..
            }
            | BuildCommandErrorKind::RepositorySource(_, source_certificate)
            | BuildCommandErrorKind::RepositorySourceObservation(_, source_certificate)
            | BuildCommandErrorKind::SourceMissing(_, source_certificate) => {
                source_certificate.as_deref()
            }
            _ => None,
        }
    }

    fn take_source_certificate(&mut self) -> Option<SourceCertificate> {
        match &mut self.kind {
            BuildCommandErrorKind::RootSource {
                source_certificate, ..
            }
            | BuildCommandErrorKind::SourceCertified {
                source_certificate, ..
            }
            | BuildCommandErrorKind::RepositorySource(_, source_certificate)
            | BuildCommandErrorKind::RepositorySourceObservation(_, source_certificate)
            | BuildCommandErrorKind::SourceMissing(_, source_certificate) => {
                source_certificate.take().map(|certificate| *certificate)
            }
            _ => None,
        }
    }

    fn is_analysis_error(&self) -> bool {
        match &self.kind {
            BuildCommandErrorKind::Analysis(_) => true,
            BuildCommandErrorKind::SourceCertified { error, .. } => error.is_analysis_error(),
            _ => false,
        }
    }

    fn explicit_fail_prefix(&self) -> Option<&EventBatch> {
        match &self.kind {
            BuildCommandErrorKind::Analysis(error) => match error.kind() {
                AnalysisErrorKind::StarlarkFail { prefix, .. } => Some(prefix),
                _ => None,
            },
            BuildCommandErrorKind::SourceCertified { error, .. } => error.explicit_fail_prefix(),
            _ => None,
        }
    }

    pub(super) fn infrastructure(error: impl fmt::Display) -> Self {
        Self {
            kind: BuildCommandErrorKind::Infrastructure(Arc::from(error.to_string())),
        }
    }

    fn action_failed(owner: CanonicalLabel, index: usize, failure: CompletedActionFailure) -> Self {
        Self::new(BuildCommandErrorKind::ActionFailed {
            owner,
            index,
            failure: Arc::new(failure),
        })
    }

    fn action_failure_stderr(&self) -> Option<&[u8]> {
        match &self.kind {
            BuildCommandErrorKind::ActionFailed { failure, .. } => Some(failure.stderr()),
            _ => None,
        }
    }

    pub fn terminal_error(&self) -> (&'static str, i32) {
        match &self.kind {
            BuildCommandErrorKind::RepositoryPackage(error) if error.is_unsupported_feature() => {
                ("unsupported_feature", 7)
            }
            BuildCommandErrorKind::CanonicalRepositoryRoute(
                CanonicalBuildRouteError::DirectLocalIncludeCycle(_),
            ) => ("unsupported_feature", 7),
            BuildCommandErrorKind::ActionClosure(
                ConfiguredActionClosureError::UnsupportedEquivalence { .. },
            ) => ("unsupported_action_equivalence", 2),
            BuildCommandErrorKind::ActionClosure(_) => ("configured_action_conflict", 2),
            BuildCommandErrorKind::ActionFailed { .. } => ("action_failed", 1),
            _ => ("build_runtime_error", 2),
        }
    }

    /// Project an accepted Build failure in the caller's terminal format.
    pub fn project_build_error(&self, render: impl FnOnce(&str, &str) -> String) -> TerminalOutput {
        let prefix = self.explicit_fail_prefix();
        let (kind, code) = if prefix.is_some() {
            ("build_analysis_failure", 1)
        } else {
            self.terminal_error()
        };
        let diagnostic = render(kind, &self.to_string());
        if let Some(process_stderr) = self.action_failure_stderr() {
            let mut stderr = diagnostic.into_bytes();
            stderr.extend_from_slice(process_stderr);
            return TerminalOutput::from_bytes(code, String::new(), stderr);
        }
        TerminalOutput::new(code, String::new(), diagnostic).with_event_prefix(prefix)
    }
}

impl fmt::Display for BuildCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            BuildCommandErrorKind::RootAnchor(error) => error.fmt(f),
            BuildCommandErrorKind::Package(error) => error.fmt(f),
            BuildCommandErrorKind::RepositoryRoute(error) => error.fmt(f),
            BuildCommandErrorKind::CanonicalRepositoryRoute(error) => match error {
                CanonicalBuildRouteError::Route(error) => error.fmt(f),
                CanonicalBuildRouteError::DirectLocalIncludeCycle(error) => error.fmt(f),
            },
            BuildCommandErrorKind::CanonicalRepositoryRouteObservation(error) => write!(
                f,
                "canonical repository package route observation failed: {error:?}"
            ),
            BuildCommandErrorKind::GeneratedRouteObservation {
                apparent_repo,
                error,
            } => write!(
                f,
                "generated repository route @{}: {error}",
                apparent_repo.as_str()
            ),
            BuildCommandErrorKind::RepositoryPackage(error) => error.fmt(f),
            BuildCommandErrorKind::RepositorySource(error, _) => write!(f, "{error:?}"),
            BuildCommandErrorKind::RepositorySourceObservation(error, _) => error.fmt(f),
            BuildCommandErrorKind::SourceMissing(label, _) => {
                write!(f, "{label}: missing input file '{label}'")
            }
            BuildCommandErrorKind::RootSource { observation, .. } => {
                write!(f, "source observation failed: {observation:?}")
            }
            BuildCommandErrorKind::ExternalTargetKind => {
                f.write_str("external build target is not an exported source file")
            }
            BuildCommandErrorKind::TargetNotFound {
                pattern,
                build_file,
                ..
            } => {
                write!(
                    f,
                    "target `{pattern}` was not found in {}",
                    build_file.display()
                )
            }
            BuildCommandErrorKind::Analysis(error) => error.fmt(f),
            BuildCommandErrorKind::SourceCertified { error, .. } => error.fmt(f),
            BuildCommandErrorKind::SourceArtifactInput(error) => {
                write!(f, "requested source input observation failed: {error:?}")
            }
            BuildCommandErrorKind::ExternalRepository { pattern } => write!(
                f,
                "external repository target patterns are not supported before Stage 5 repository mapping: {pattern}"
            ),
            BuildCommandErrorKind::RecursivePattern { pattern } => write!(
                f,
                "recursive target patterns are not supported before Stage 6 analysis: {pattern}"
            ),
            BuildCommandErrorKind::AllTargetsPattern { pattern } => write!(
                f,
                "all-target package patterns are not supported before shared expansion: {pattern}"
            ),
            BuildCommandErrorKind::ActionClosure(error) => match error {
                ConfiguredActionClosureError::OutputConflict {
                    path,
                    first_owner,
                    second_owner,
                } => write!(
                    f,
                    "configured action output conflict at {path}: {} versus {}",
                    action_conflict_owner(first_owner),
                    action_conflict_owner(second_owner),
                ),
                ConfiguredActionClosureError::OutputPrefixConflict {
                    path,
                    first_owner,
                    second_owner,
                } => write!(
                    f,
                    "configured action output prefix conflict at {path}: {} versus {}",
                    action_conflict_owner(first_owner),
                    action_conflict_owner(second_owner),
                ),
                ConfiguredActionClosureError::UnsupportedEquivalence {
                    path,
                    first_owner,
                    second_owner,
                } => write!(
                    f,
                    "configured action output requires unsupported equivalence at {path}: {} versus {}",
                    action_conflict_owner(first_owner),
                    action_conflict_owner(second_owner),
                ),
                ConfiguredActionClosureError::InvalidOutputRoot => {
                    f.write_str("configured action output has an invalid structural root")
                }
            },
            BuildCommandErrorKind::Infrastructure(error) => f.write_str(error),
            BuildCommandErrorKind::ActionFailed {
                owner,
                index,
                failure,
            } => write!(
                f,
                "Action {} for {owner} failed (exit code {})",
                index + 1,
                failure.exit_code(),
            ),
        }
    }
}

fn action_conflict_owner(owner: &ConfiguredTargetKey) -> String {
    let mut display = owner.stable_serialize();
    if let Some(preference) = owner.toolchain_execution_platform() {
        display.push_str(" {toolchain_execution_platform=");
        display.push_str(&preference.to_string());
        display.push('}');
    }
    display
}

impl fmt::Debug for BuildCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("BuildCommandError")
            .field(&self.to_string())
            .finish()
    }
}

impl std::error::Error for BuildCommandError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.kind {
            BuildCommandErrorKind::RootAnchor(error) => Some(error),
            BuildCommandErrorKind::Package(error) => Some(error),
            BuildCommandErrorKind::RepositoryRoute(error) => Some(error),
            BuildCommandErrorKind::CanonicalRepositoryRoute(error) => match error {
                CanonicalBuildRouteError::Route(error) => Some(error),
                CanonicalBuildRouteError::DirectLocalIncludeCycle(error) => Some(error),
            },
            BuildCommandErrorKind::GeneratedRouteObservation { error, .. } => Some(error),
            BuildCommandErrorKind::RepositoryPackage(error) => Some(error),
            BuildCommandErrorKind::RepositorySourceObservation(error, _) => Some(error),
            BuildCommandErrorKind::Analysis(error) => Some(error),
            BuildCommandErrorKind::SourceCertified { error, .. } => Some(error.as_ref()),
            _ => None,
        }
    }
}

impl fmt::Display for BuildCommandRootKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "build-command-root:{}:{}",
            self.workspace,
            self.targets
                .iter()
                .map(|target| target.as_ref())
                .collect::<Vec<_>>()
                .join(",")
        )
    }
}

impl fmt::Display for BuildCommandRootObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

impl fmt::Display for SingletonRootSingleBuildCommandKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "neutral-{}", self.0)
    }
}

type ObservedBuildOutcome<T> =
    slug_bzlmod_v2::SourcePreparationOutcome<Result<T, ObservedPathFrontierError>>;
type ObservedBuildConfigurationOutcome = ObservedBuildOutcome<(
    Result<ConfigurationKey, BuildCommandError>,
    PathObservationEpoch,
)>;
type SingletonPackageAllDriverOutcome = ObservedBuildOutcome<(
    Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
    PathObservationEpoch,
)>;

fn singleton_package_all_complete(
    result: Result<BuildCommandEvaluation, BuildCommandError>,
    observations: PathObservationEpoch,
) -> SingletonPackageAllDriverOutcome {
    slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok((Arc::new(result), observations)))
}

fn union_build_observations(
    left: &PathObservationEpoch,
    right: &PathObservationEpoch,
) -> Result<PathObservationEpoch, ObservedPathFrontierError> {
    left.try_union(right).map_err(Into::into)
}

fn command_configuration_preparation_key(
    key: &BuildCommandRootKey,
) -> Result<CommandConfigurationPreparationKey, BuildCommandError> {
    CommandConfigurationPreparationKey::new(
        key.workspace.dupe(),
        key.base_configuration.clone(),
        key.configuration_overlay.clone(),
    )
    .map_err(|error| BuildCommandError::new(BuildCommandErrorKind::Analysis(error)))
}

async fn prepare_build_configuration_legacy(
    key: &BuildCommandRootKey,
    ctx: &mut DiceComputations<'_>,
) -> PreparationOutcome<Result<ConfigurationKey, BuildCommandError>> {
    if key.configuration_overlay.is_empty() {
        return PreparationOutcome::Complete(Ok(key.base_configuration.clone()));
    }
    let preparation = match command_configuration_preparation_key(key) {
        Ok(preparation) => preparation,
        Err(error) => return PreparationOutcome::Complete(Err(error)),
    };
    match ctx.compute(&preparation).await {
        Err(error) => PreparationOutcome::Complete(Err(BuildCommandError::infrastructure(error))),
        Ok(PreparationOutcome::Need(need)) => PreparationOutcome::Need(need),
        Ok(PreparationOutcome::Complete(result)) => PreparationOutcome::Complete(
            result
                .as_ref()
                .clone()
                .map_err(|error| BuildCommandError::new(BuildCommandErrorKind::Analysis(error))),
        ),
    }
}

async fn prepare_build_configuration_observed(
    key: &BuildCommandRootKey,
    ctx: &mut DiceComputations<'_>,
) -> ObservedBuildConfigurationOutcome {
    if key.configuration_overlay.is_empty() {
        return PreparationOutcome::Complete(Ok((
            Ok(key.base_configuration.clone()),
            PathObservationEpoch::empty(),
        )));
    }
    let preparation = match command_configuration_preparation_key(key) {
        Ok(preparation) => preparation,
        Err(error) => {
            return PreparationOutcome::Complete(Ok((Err(error), PathObservationEpoch::empty())));
        }
    };
    match ctx
        .compute(&CommandConfigurationPreparationObservationKey::new(
            preparation,
        ))
        .await
    {
        Err(error) => PreparationOutcome::Complete(Ok((
            Err(BuildCommandError::infrastructure(error)),
            PathObservationEpoch::empty(),
        ))),
        Ok(PreparationOutcome::Need(need)) => PreparationOutcome::Need(need),
        Ok(PreparationOutcome::Complete(Err(CommandConfigurationPreparationOuterError::Path(
            error,
        )))) => PreparationOutcome::Complete(Err(error)),
        Ok(PreparationOutcome::Complete(Err(
            CommandConfigurationPreparationOuterError::RootMapping(error),
        ))) => PreparationOutcome::Complete(Ok((
            Err(BuildCommandError::infrastructure(format!("{error:?}"))),
            PathObservationEpoch::empty(),
        ))),
        Ok(PreparationOutcome::Complete(Ok(observed))) => PreparationOutcome::Complete(Ok((
            observed
                .result()
                .clone()
                .map_err(|error| BuildCommandError::new(BuildCommandErrorKind::Analysis(error))),
            observed.observations().dupe(),
        ))),
    }
}

fn merge_preparation_into_observed_build(
    outcome: ObservedBuildOutcome<ObservedBuildCommandRoot>,
    preparation_observations: &PathObservationEpoch,
) -> ObservedBuildOutcome<ObservedBuildCommandRoot> {
    match outcome {
        PreparationOutcome::Need(need) => PreparationOutcome::Need(need),
        PreparationOutcome::Complete(Err(error)) => PreparationOutcome::Complete(Err(error)),
        PreparationOutcome::Complete(Ok(mut terminal)) => {
            terminal.observations =
                match union_build_observations(preparation_observations, &terminal.observations) {
                    Ok(observations) => observations,
                    Err(error) => return PreparationOutcome::Complete(Err(error)),
                };
            PreparationOutcome::Complete(Ok(terminal))
        }
    }
}

fn merge_preparation_into_singleton_build(
    outcome: SingletonRootSingleDriverOutcome,
    preparation_observations: &PathObservationEpoch,
) -> SingletonRootSingleDriverOutcome {
    match outcome {
        PreparationOutcome::Need(need) => PreparationOutcome::Need(need),
        PreparationOutcome::Complete(Err(error)) => PreparationOutcome::Complete(Err(error)),
        PreparationOutcome::Complete(Ok(mut terminal)) => {
            terminal.observations = match &terminal.observations {
                Some(observations) => {
                    match union_build_observations(preparation_observations, observations) {
                        Ok(observations) => Some(observations),
                        Err(error) => return PreparationOutcome::Complete(Err(error)),
                    }
                }
                None if preparation_observations.observations().is_empty() => None,
                None => Some(preparation_observations.dupe()),
            };
            PreparationOutcome::Complete(Ok(terminal))
        }
    }
}

async fn compute_singleton_package_all(
    key: &BuildCommandRootKey,
    ctx: &mut DiceComputations<'_>,
    mode: BuildAnalysisMode,
) -> SingletonPackageAllDriverOutcome {
    let package = key
        .singleton_root_package_all()
        .expect("singleton package-all driver requires its restricted identity");
    match compute_singleton_build_inputs(key, ctx, mode, package).await {
        slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
            slug_bzlmod_v2::SourcePreparationOutcome::Need(need)
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error))
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok((Err(error), observations))) => {
            singleton_package_all_complete(Err(error), observations)
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok((
            Ok((anchor, loaded)),
            observations,
        ))) => singleton_package_all_complete(
            Ok(BuildCommandEvaluation {
                workspace: key.workspace.dupe(),
                anchor,
                targets: Arc::from([BuildRequestedTarget {
                    pattern: key.targets[0].dupe(),
                    package: loaded,
                    analysis: None,
                    completion: BuildTargetCompletion::LoadedOnly,
                    source_certificate: None,
                }]),
                action_closure: ValidatedActionClosure::empty(),
            }),
            observations,
        ),
    }
}

type SingletonBuildInputsOutcome = ObservedBuildOutcome<(
    Result<(RootModuleLoadingAnchor, LoadedPackage), BuildCommandError>,
    PathObservationEpoch,
)>;

type BuildAnchorInputOutcome = Result<
    ObservedBuildOutcome<(
        Result<RootModuleLoadingAnchor, RootModuleLoadingAnchorError>,
        PathObservationEpoch,
    )>,
    Arc<str>,
>;

async fn compute_build_anchor_input(
    ctx: &mut DiceComputations<'_>,
    workspace: NormalizedAbsolutePath,
    mode: BuildAnalysisMode,
) -> BuildAnchorInputOutcome {
    match mode {
        BuildAnalysisMode::Legacy => ctx
            .compute(&RootModuleLoadingAnchorKey::new(workspace))
            .await
            .map(|outcome| {
                outcome.map(|value| Ok((value.as_ref().clone(), PathObservationEpoch::empty())))
            }),
        BuildAnalysisMode::Observed => ctx
            .compute(&RootModuleLoadingAnchorObservationKey::new(workspace))
            .await
            .map(|outcome| {
                outcome.map(|value| {
                    value
                        .map(|observed| (observed.result().clone(), observed.observations().dupe()))
                })
            }),
    }
    .map_err(|error| Arc::from(error.to_string()))
}

async fn compute_singleton_build_inputs(
    key: &BuildCommandRootKey,
    ctx: &mut DiceComputations<'_>,
    mode: BuildAnalysisMode,
    package: PackagePath,
) -> SingletonBuildInputsOutcome {
    let anchor = compute_build_anchor_input(ctx, key.workspace.dupe(), mode)
        .await
        .expect("build root-module anchor DICE invariant");
    let (anchor, mut observations) = match anchor {
        slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Need(need);
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error));
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    let anchor = match anchor {
        Ok(anchor) => anchor,
        Err(error) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok((
                Err(BuildCommandError::new(BuildCommandErrorKind::RootAnchor(
                    error,
                ))),
                observations,
            )));
        }
    };

    let loaded = match mode {
        BuildAnalysisMode::Legacy => ctx
            .compute(&RootPackageLoadKey::new(
                key.workspace.dupe(),
                package.clone(),
            ))
            .await
            .expect("build root-package DICE invariant")
            .map(|value| Ok((value.as_ref().clone(), PathObservationEpoch::empty()))),
        BuildAnalysisMode::Observed => ctx
            .compute(&RootPackageLoadObservationKey::new(
                key.workspace.dupe(),
                package.clone(),
            ))
            .await
            .expect("observed build root-package DICE invariant")
            .map(|value| {
                value.map(|observed: ObservedRootPackageLoad| {
                    (
                        observed.result().as_ref().clone(),
                        observed.observations().dupe(),
                    )
                })
            }),
    };
    let (loaded, incoming) = match loaded {
        slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Need(need);
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error));
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    observations = match mode {
        BuildAnalysisMode::Legacy => observations,
        BuildAnalysisMode::Observed => match union_build_observations(&observations, &incoming) {
            Ok(observations) => observations,
            Err(error) => {
                return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error));
            }
        },
    };
    #[cfg(test)]
    if matches!(mode, BuildAnalysisMode::Observed) {
        if let Ok(forced) = ctx
            .per_transaction_data()
            .data
            .get::<ForceBuildCommandRootObservationOuter>()
        {
            return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(forced.0.clone()));
        }
    }
    let loaded = match loaded {
        Ok(loaded) => loaded,
        Err(error) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok((
                Err(BuildCommandError::new(BuildCommandErrorKind::Package(
                    error,
                ))),
                observations,
            )));
        }
    };
    slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok((Ok((anchor, loaded)), observations)))
}

fn build_complete(
    result: Result<BuildCommandEvaluation, BuildCommandError>,
) -> BuildCommandOutcome {
    slug_bzlmod_v2::SourcePreparationOutcome::Complete(Arc::new(result))
}

fn collect_build_branches(
    branches: Vec<BuildBranchResult>,
) -> Result<
    slug_bzlmod_v2::SourcePreparationOutcome<
        Result<Arc<[BuildRequestedTarget]>, BuildCommandError>,
    >,
    Arc<str>,
> {
    let mut needs: Option<slug_bzlmod_v2::SourcePreparationNeeds> = None;
    let mut first_error = None;
    let mut targets = Vec::with_capacity(branches.len());
    for branch in branches {
        match branch {
            BuildBranchResult::Infrastructure(error) => return Err(error),
            BuildBranchResult::ObservedOuter(error) => {
                panic!("legacy build branch produced an observed outer error: {error}")
            }
            BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Need(need)) => {
                needs = Some(match needs {
                    Some(current) => current
                        .try_union(&need)
                        .map_err(|error| Arc::from(format!("{error:?}")))?,
                    None => need,
                });
            }
            BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(
                target,
            ))) => targets.push(target),
            BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Complete(
                Err(error),
            )) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    if let Some(need) = needs {
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need))
    } else if let Some(error) = first_error {
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(
            error,
        )))
    } else {
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(
            targets.into(),
        )))
    }
}

fn collect_build_action_frontier(
    outcomes: Vec<(ConfiguredTargetKey, BuildActionAnalysisOutcome)>,
) -> Result<BuildActionFrontierOutcome, Arc<str>> {
    let mut needs: Option<slug_bzlmod_v2::SourcePreparationNeeds> = None;
    let mut first_error = None;
    let mut layer = Vec::with_capacity(outcomes.len());
    for (configured_target, outcome) in outcomes {
        match outcome {
            slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
                needs = Some(match needs {
                    Some(current) => current
                        .try_union(&need)
                        .map_err(|error| Arc::from(format!("{error:?}")))?,
                    None => need,
                });
            }
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(value) => match value.as_ref() {
                Ok(analysis) => {
                    assert_eq!(
                        analysis.configured_target_key(),
                        Some(&configured_target),
                        "root analysis returned a mismatched configured target"
                    );
                    layer.push(analysis.dupe());
                }
                Err(error) if first_error.is_none() => {
                    first_error = Some(error.clone());
                }
                Err(_) => {}
            },
        }
    }
    if let Some(need) = needs {
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need))
    } else if let Some(error) = first_error {
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(
            error,
        )))
    } else {
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(
            layer,
        )))
    }
}

async fn compute_build_action_closure(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    targets: &[BuildRequestedTarget],
    mode: BuildAnalysisMode,
) -> Result<BuildActionClosureOutcome, BuildActionClosureFailure> {
    let mut seen = SmallSet::new();
    let mut closure = Vec::new();
    let mut frontier = Vec::new();

    for analysis in targets.iter().filter_map(|target| target.analysis.as_ref()) {
        let Some(configured_key) = analysis.configured_target_key() else {
            // Requested source nodes retain providers but cannot own actions.
            continue;
        };
        if !seen.insert(configured_key.clone()) {
            continue;
        }
        closure.push(analysis.dupe());
    }
    for analysis in &closure {
        for dependency in analysis.configured_dependencies() {
            if seen.insert(dependency.clone()) {
                frontier.push(dependency.clone());
            }
        }
    }

    while !frontier.is_empty() {
        let outcomes = ctx
            .compute_join(frontier, |ctx, configured_target| {
                Box::pin(async move {
                    match mode {
                        BuildAnalysisMode::Legacy => match ctx
                            .compute(
                                &ConfiguredNodeAnalysisKey::new(
                                    workspace.dupe(),
                                    configured_target.clone(),
                                )
                                .expect(
                                    "build closure inherits a prepared structural configuration",
                                ),
                            )
                            .await
                        {
                            Ok(outcome) => {
                                BuildActionChildResult::Outcome(configured_target, outcome)
                            }
                            Err(error) => BuildActionChildResult::Infrastructure(Arc::from(
                                error.to_string(),
                            )),
                        },
                        BuildAnalysisMode::Observed => match ctx
                            .compute(
                                &ConfiguredNodeAnalysisObservationKey::new(
                                    workspace.dupe(),
                                    configured_target.clone(),
                                )
                                .expect(
                                    "observed build closure inherits a prepared structural configuration",
                                ),
                            )
                            .await
                        {
                            Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need)) => {
                                BuildActionChildResult::Outcome(
                                    configured_target,
                                    slug_bzlmod_v2::SourcePreparationOutcome::Need(need),
                                )
                            }
                            Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value))) => {
                                BuildActionChildResult::Outcome(
                                    configured_target,
                                    slug_bzlmod_v2::SourcePreparationOutcome::Complete(value),
                                )
                            }
                            Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error))) => {
                                BuildActionChildResult::ObservedOuter(error)
                            }
                            Err(error) => BuildActionChildResult::Infrastructure(Arc::from(
                                error.to_string(),
                            )),
                        },
                    }
                })
            })
            .await;
        let mut completed = Vec::with_capacity(outcomes.len());
        let mut first_outer = None;
        for outcome in outcomes {
            match outcome {
                BuildActionChildResult::Outcome(configured_target, outcome) => {
                    completed.push((configured_target, outcome));
                }
                BuildActionChildResult::Infrastructure(error) => {
                    return Err(BuildActionClosureFailure::Infrastructure(error));
                }
                BuildActionChildResult::ObservedOuter(error) if first_outer.is_none() => {
                    first_outer = Some(error);
                }
                BuildActionChildResult::ObservedOuter(_) => {}
            }
        }
        if let Some(error) = first_outer {
            return Err(BuildActionClosureFailure::ObservedOuter(error));
        }
        let layer = match collect_build_action_frontier(completed)
            .map_err(BuildActionClosureFailure::Infrastructure)?
        {
            slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
                return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need));
            }
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
                return Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(
                    BuildCommandError::new(BuildCommandErrorKind::Analysis(error)),
                )));
            }
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(layer)) => layer,
        };

        let mut next = Vec::new();
        for analysis in layer {
            for dependency in analysis.configured_dependencies() {
                if seen.insert(dependency.clone()) {
                    next.push(dependency.clone());
                }
            }
            closure.push(analysis);
        }
        frontier = next;
    }

    let closure = ValidatedActionClosure::new(closure.into())
        .map_err(|error| BuildCommandError::new(BuildCommandErrorKind::ActionClosure(error)));
    Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(closure))
}

async fn compute_build_branch(
    ctx: &mut DiceComputations<'_>,
    key: &BuildCommandRootKey,
    configuration: &ConfigurationKey,
    pattern: Arc<str>,
) -> BuildBranchResult {
    let parsed = TargetPattern::parse(&pattern)
        .expect("BuildCommandRootKey stores validated canonical target patterns");
    if let TargetPattern::Single(label) = &parsed {
        if !label.repo().is_root() {
            return match drive_external_exported_source_build_branch(
                ctx,
                key.workspace.dupe(),
                pattern,
                label,
                BuildAnalysisMode::Legacy,
                PathObservationEpoch::empty(),
            )
            .await
            {
                Err(error) => BuildBranchResult::Infrastructure(error),
                Ok(PreparationOutcome::Need(need)) => build_branch_need(need),
                Ok(PreparationOutcome::Complete(Err(error))) => {
                    BuildBranchResult::ObservedOuter(error)
                }
                Ok(PreparationOutcome::Complete(Ok((result, observations)))) => {
                    debug_assert_eq!(observations, PathObservationEpoch::empty());
                    build_branch_complete(result)
                }
            };
        }
    }
    let package = match &parsed {
        TargetPattern::Single(label) => label.package().clone(),
        TargetPattern::PackageWildcard { package, .. } => package.clone(),
        TargetPattern::Recursive { .. } => {
            unreachable!("BuildCommandRootKey rejects recursive patterns")
        }
    };
    let package_value = match ctx
        .compute(&RootPackageLoadKey::new(
            key.workspace.dupe(),
            package.clone(),
        ))
        .await
    {
        Err(error) => return BuildBranchResult::Infrastructure(Arc::from(error.to_string())),
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need)) => {
            return build_branch_need(need);
        }
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(value)) => match value.as_ref() {
            Ok(package) => package.clone(),
            Err(error) => {
                return build_branch_complete(Err(BuildCommandError::new(
                    BuildCommandErrorKind::Package(error.clone()),
                )));
            }
        },
    };
    compute_loaded_build_branch(
        ctx,
        key,
        pattern,
        parsed,
        package,
        package_value,
        configuration,
        BuildAnalysisMode::Legacy,
    )
    .await
}

fn observed_multi_branch_complete(
    mut result: Result<BuildRequestedTarget, BuildCommandError>,
    mut observations: PathObservationEpoch,
) -> ObservedMultiBuildBranchOutcome {
    let source_certificate = match &mut result {
        Ok(target) => target.source_certificate.take(),
        Err(error) => error.take_source_certificate(),
    };
    if let Some(certificate) = &source_certificate {
        observations = match union_build_observations(&observations, certificate.observations()) {
            Ok(observations) => observations,
            Err(error) => return PreparationOutcome::Complete(Err(error)),
        };
    }
    PreparationOutcome::Complete(Ok(ObservedMultiBuildBranch {
        result,
        observations,
        source_certificate,
    }))
}

async fn compute_observed_multi_build_branch(
    ctx: &mut DiceComputations<'_>,
    key: &BuildCommandRootKey,
    configuration: &ConfigurationKey,
    pattern: Arc<str>,
) -> ObservedMultiBuildBranchOutcome {
    let parsed = TargetPattern::parse(&pattern)
        .expect("BuildCommandRootKey stores validated canonical target patterns");
    let package = match &parsed {
        TargetPattern::Single(label) => label.package().clone(),
        TargetPattern::PackageWildcard { package, .. } => package.clone(),
        TargetPattern::Recursive { .. } => {
            unreachable!("BuildCommandRootKey rejects recursive patterns")
        }
    };
    let observed = match ctx
        .compute(&RootPackageLoadObservationKey::new(
            key.workspace.dupe(),
            package.clone(),
        ))
        .await
    {
        Err(error) => {
            return observed_multi_branch_complete(
                Err(BuildCommandError::infrastructure(error)),
                PathObservationEpoch::empty(),
            );
        }
        Ok(PreparationOutcome::Need(need)) => return PreparationOutcome::Need(need),
        Ok(PreparationOutcome::Complete(Err(error))) => {
            return PreparationOutcome::Complete(Err(error));
        }
        Ok(PreparationOutcome::Complete(Ok(observed))) => observed,
    };
    let observations = observed.observations().dupe();
    let package_value = match observed.result().as_ref() {
        Ok(package) => package.clone(),
        Err(error) => {
            return observed_multi_branch_complete(
                Err(BuildCommandError::new(BuildCommandErrorKind::Package(
                    error.clone(),
                ))),
                observations,
            );
        }
    };
    match compute_loaded_build_branch(
        ctx,
        key,
        pattern,
        parsed,
        package,
        package_value,
        configuration,
        BuildAnalysisMode::Observed,
    )
    .await
    {
        BuildBranchResult::Infrastructure(error) => observed_multi_branch_complete(
            Err(BuildCommandError::infrastructure(error)),
            observations,
        ),
        BuildBranchResult::ObservedOuter(error) => PreparationOutcome::Complete(Err(error)),
        BuildBranchResult::Outcome(PreparationOutcome::Need(need)) => {
            PreparationOutcome::Need(need)
        }
        BuildBranchResult::Outcome(PreparationOutcome::Complete(result)) => {
            observed_multi_branch_complete(result, observations)
        }
    }
}

type ObservedMultiBuildBranchesOutcome = ObservedBuildOutcome<(
    Result<Arc<[BuildRequestedTarget]>, BuildCommandError>,
    PathObservationEpoch,
    Option<SourceCertificate>,
)>;

fn finish_observed_multi_build_branches(
    mut observations: PathObservationEpoch,
    branches: Vec<ObservedMultiBuildBranchOutcome>,
) -> ObservedMultiBuildBranchesOutcome {
    let mut needs: Option<slug_bzlmod_v2::SourcePreparationNeeds> = None;
    let mut need_error = None;
    let mut first_outer = None;
    let mut first_semantic = None;
    let mut targets = Vec::with_capacity(branches.len());
    let mut certificate_observations: Option<PathObservationEpoch> = None;
    for branch in branches {
        match branch {
            PreparationOutcome::Need(need) => {
                needs = Some(match needs {
                    Some(current) => match current.try_union(&need) {
                        Ok(combined) => combined,
                        Err(error) => {
                            need_error.get_or_insert_with(|| {
                                BuildCommandError::infrastructure(format!("{error:?}"))
                            });
                            current
                        }
                    },
                    None => need,
                });
            }
            PreparationOutcome::Complete(Err(error)) => {
                if first_outer.is_none() {
                    first_outer = Some(error);
                }
            }
            PreparationOutcome::Complete(Ok(branch)) => {
                match union_build_observations(&observations, &branch.observations) {
                    Ok(merged) => observations = merged,
                    Err(error) if first_outer.is_none() => first_outer = Some(error),
                    Err(_) => {}
                }
                if let Some(certificate) = branch.source_certificate {
                    certificate_observations = match certificate_observations {
                        Some(current) => {
                            match union_build_observations(&current, certificate.observations()) {
                                Ok(merged) => Some(merged),
                                Err(error) if first_outer.is_none() => {
                                    first_outer = Some(error);
                                    Some(current)
                                }
                                Err(_) => Some(current),
                            }
                        }
                        None => Some(certificate.observations().dupe()),
                    };
                }
                match branch.result {
                    Ok(target) => targets.push(target),
                    Err(error) if first_semantic.is_none() => first_semantic = Some(error),
                    Err(_) => {}
                }
            }
        }
    }
    if let Some(error) = first_outer {
        return PreparationOutcome::Complete(Err(error));
    }
    let source_certificate = certificate_observations.map(|observations| {
        SourceCertificate::from_epoch(observations)
            .expect("completed source branches produce a nonempty certificate")
    });
    if let Some(error) = need_error {
        PreparationOutcome::Complete(Ok((Err(error), observations, source_certificate)))
    } else if let Some(need) = needs {
        PreparationOutcome::Need(need)
    } else if let Some(error) = first_semantic {
        PreparationOutcome::Complete(Ok((Err(error), observations, source_certificate)))
    } else {
        PreparationOutcome::Complete(Ok((Ok(targets.into()), observations, source_certificate)))
    }
}

macro_rules! compute_external_build_child {
    ($ctx:expr, $mode:expr, $prefix:expr, $legacy:expr, $legacy_project:expr,
        $observed:expr, $observed_outer:expr, $observed_project:expr) => {{
        let outcome = match $mode {
            BuildAnalysisMode::Legacy => match $ctx.compute(&$legacy).await {
                Ok(outcome) => outcome
                    .map(|value| Ok((($legacy_project)(value), PathObservationEpoch::empty()))),
                Err(error) => return external_build_compute_error($mode, error, $prefix.dupe()),
            },
            BuildAnalysisMode::Observed => match $ctx.compute(&$observed).await {
                Ok(outcome) => {
                    outcome.map(|value| value.map_err($observed_outer).map($observed_project))
                }
                Err(error) => return external_build_compute_error($mode, error, $prefix.dupe()),
            },
        };
        let (result, incoming) = match outcome {
            PreparationOutcome::Need(need) => {
                return Ok(PreparationOutcome::Need(need));
            }
            PreparationOutcome::Complete(Err(error)) => {
                return Ok(PreparationOutcome::Complete(Err(error)));
            }
            PreparationOutcome::Complete(Ok(value)) => value,
        };
        let merged = match union_build_observations($prefix, &incoming) {
            Ok(merged) => merged,
            Err(error) => {
                return Ok(PreparationOutcome::Complete(Err(error)));
            }
        };
        (result, merged, incoming)
    }};
}

async fn drive_external_exported_source_build_branch(
    ctx: &mut DiceComputations<'_>,
    workspace: NormalizedAbsolutePath,
    pattern: Arc<str>,
    label: &slug_identity_v2::ApparentLabel,
    mode: BuildAnalysisMode,
    observations: PathObservationEpoch,
) -> ExternalBuildBranchResult {
    let route_key = HostRootRepositoryLoadRouteKey::new(workspace.dupe(), label.repo().clone())
        .expect("external single target has a nonroot repository route");
    let observed_route_key =
        HostRootRepositoryLoadRouteObservationKey::new(workspace.dupe(), label.repo().clone())
            .expect("external single target has a nonroot repository route");
    let (route, incoming) = match mode {
        BuildAnalysisMode::Legacy => match ctx.compute(&route_key).await {
            Ok(PreparationOutcome::Need(need)) => return Ok(PreparationOutcome::Need(need)),
            Ok(PreparationOutcome::Complete(result)) => {
                (result.as_ref().clone(), PathObservationEpoch::empty())
            }
            Err(error) => return external_build_compute_error(mode, error, observations),
        },
        BuildAnalysisMode::Observed => match ctx.compute(&observed_route_key).await {
            Ok(PreparationOutcome::Need(need)) => return Ok(PreparationOutcome::Need(need)),
            Ok(PreparationOutcome::Complete(Err(error))) => {
                if let HostRootRepositoryLoadRouteObservationError::Root(root) = &error {
                    match root.clone().selected_frontier() {
                        slug_bzlmod_v2::HostSelectedObservationFrontier::Path(error) => {
                            return Ok(PreparationOutcome::Complete(Err(error)));
                        }
                        slug_bzlmod_v2::HostSelectedObservationFrontier::Infrastructure(_) => {}
                    }
                }
                return external_build_generated_route_outer(
                    label.repo().clone(),
                    error,
                    observations,
                );
            }
            Ok(PreparationOutcome::Complete(Ok(observed))) => (
                observed.result().as_ref().clone(),
                observed.observations().dupe(),
            ),
            Err(error) => return external_build_compute_error(mode, error, observations),
        },
    };
    let observations = match union_build_observations(&observations, &incoming) {
        Ok(observations) => observations,
        Err(error) => return Ok(PreparationOutcome::Complete(Err(error))),
    };
    let route = match route {
        Ok(route) => route,
        Err(error) => {
            return external_build_complete(
                Err(BuildCommandError::new(
                    BuildCommandErrorKind::RepositoryRoute(error),
                )),
                observations,
            );
        }
    };
    let source_route = route.source().clone();
    let (package_input, package_route_observations) =
        match build_requested_target::canonical_package_input(ctx, &workspace, &source_route, mode)
            .await
        {
            Ok(input) => input,
            Err(failure) => {
                return match failure {
                    BuildBranchResult::Outcome(PreparationOutcome::Need(need)) => {
                        Ok(PreparationOutcome::Need(need))
                    }
                    BuildBranchResult::Outcome(PreparationOutcome::Complete(result)) => {
                        external_build_complete(result, observations)
                    }
                    BuildBranchResult::Infrastructure(error) => {
                        external_build_compute_error(mode, error, observations)
                    }
                    BuildBranchResult::ObservedOuter(error) => {
                        Ok(PreparationOutcome::Complete(Err(error)))
                    }
                };
            }
        };
    let observations = match union_build_observations(&observations, &package_route_observations) {
        Ok(observations) => observations,
        Err(error) => return Ok(PreparationOutcome::Complete(Err(error))),
    };
    let package_input = match package_input {
        Ok(input) => input,
        Err(error) => return external_build_complete(Err(error), observations),
    };
    let package_key =
        RepositoryPackageLoadKey::new_canonical(package_input.clone(), label.package().clone());
    let observed_package_key =
        RepositoryPackageLoadObservationKey::new_canonical(package_input, label.package().clone());
    let (package, observations, _) = compute_external_build_child!(
        ctx,
        mode,
        &observations,
        package_key,
        |result: Arc<Result<LoadedPackage, RepositoryPackageLoadError>>| result.as_ref().clone(),
        observed_package_key,
        |error| error,
        |observed: slug_loading_v2::ObservedRepositoryPackageLoad| (
            observed.result().as_ref().clone(),
            observed.observations().dupe()
        )
    );
    let package = match package {
        Ok(package) => package,
        Err(error) => {
            return external_build_complete(
                Err(BuildCommandError::new(
                    BuildCommandErrorKind::RepositoryPackage(error),
                )),
                observations,
            );
        }
    };
    let Some(target) = package
        .targets
        .iter()
        .find(|candidate| candidate.name == label.target().as_str())
    else {
        return external_build_complete(
            Err(BuildCommandError::target_not_found(
                pattern,
                label.package().clone(),
                label.target().clone(),
                package.build_file.clone(),
            )),
            observations,
        );
    };
    if !matches!(
        target.kind,
        slug_loading_v2::PackageTargetKind::ExportedFile
    ) {
        return external_build_complete(
            Err(BuildCommandError::new(
                BuildCommandErrorKind::ExternalTargetKind,
            )),
            observations,
        );
    }
    if matches!(mode, BuildAnalysisMode::Observed) {
        if let Err(error) = ctx
            .compute(&RequestRevisionKey::new(workspace.dupe()))
            .await
        {
            return external_build_compute_error(mode, error, observations);
        }
    }
    let source_label = CanonicalLabel::parse(&format!(
        "{}//{}:{}",
        route.canonical_repo(),
        label.package(),
        label.target()
    ))
    .expect("validated routed external label has a canonical projection");
    let source = PathBuf::from(label.package().as_str()).join(label.target().as_str());
    enum ExternalSourceState {
        Present,
        Directory,
        Absent,
        RootError(RepositorySourceFileError),
        ObservationError(HostRepositorySourceObservationError),
    }
    let (source_state, observations, source_observations) = match &source_route {
        HostRepositorySourceRoute::Root(root) => {
            let (result, observations, incoming) = compute_external_build_child!(
                ctx,
                mode,
                &observations,
                HostRepositorySourceFileKey::new(root.clone(), source.clone()),
                |result: Result<HostRepositorySourceFileValue, RepositorySourceFileError>| result,
                HostRepositorySourceFileObservationKey::new(root.clone(), source.clone()),
                |error| error,
                |observed: slug_bzlmod_v2::ObservedHostRepositorySourceFile| (
                    observed.result().as_ref().clone(),
                    observed.observations().dupe()
                )
            );
            let state = match result {
                Ok(HostRepositorySourceFileValue::Present { .. }) => ExternalSourceState::Present,
                Err(RepositorySourceFileError::WrongKind {
                    actual: PathNodeKind::Directory,
                    ..
                }) => ExternalSourceState::Directory,
                Ok(HostRepositorySourceFileValue::Absent) => ExternalSourceState::Absent,
                Err(error) => ExternalSourceState::RootError(error),
            };
            (state, observations, incoming)
        }
        HostRepositorySourceRoute::Canonical(input) => {
            let relative = host_repository_relative_path(source.clone())
                .expect("validated package and target form a repository-relative source path");
            let (result, observations, incoming) = compute_external_build_child!(
                ctx,
                mode,
                &observations,
                HostRepositorySourceObservationKey::new_canonical(input.clone(), relative.clone(),),
                |result: Arc<
                    Result<HostRepositorySourceObservation, HostRepositorySourceObservationError>,
                >| result.as_ref().clone(),
                HostRepositorySourceObservationEpochKey::new_canonical(input.clone(), relative),
                |error| error,
                |observed: slug_bzlmod_v2::ObservedHostRepositorySourceObservation| (
                    observed.result().as_ref().clone(),
                    observed.observations().dupe()
                )
            );
            let state = match result {
                Ok(HostRepositorySourceObservation::Builtin(_))
                | Ok(HostRepositorySourceObservation::Request(
                    HostRepositorySourceFileValue::Present { .. },
                )) => ExternalSourceState::Present,
                Ok(HostRepositorySourceObservation::Request(
                    HostRepositorySourceFileValue::Absent,
                )) => ExternalSourceState::Absent,
                Err(error)
                    if matches!(
                        error.request_error(),
                        Some(RepositorySourceFileError::WrongKind {
                            actual: PathNodeKind::Directory,
                            ..
                        })
                    ) =>
                {
                    ExternalSourceState::Directory
                }
                Err(error) => ExternalSourceState::ObservationError(error),
            };
            (state, observations, incoming)
        }
    };
    let source_certificate = match mode {
        BuildAnalysisMode::Legacy => None,
        BuildAnalysisMode::Observed => Some(
            SourceCertificate::from_epoch(source_observations)
                .expect("observed repository source has a nonempty epoch"),
        ),
    };
    match source_state {
        ExternalSourceState::Present | ExternalSourceState::Directory => {
            let analysis = if matches!(source_state, ExternalSourceState::Present) {
                match build_requested_target::compute_node(
                    ctx,
                    &workspace,
                    ConfiguredNodeKey::null(source_label),
                    mode,
                )
                .await
                {
                    Ok(analysis) => Some(analysis),
                    Err(failure) => {
                        return match build_requested_target::with_source_certificate(
                            failure,
                            source_certificate,
                        ) {
                            BuildBranchResult::Outcome(PreparationOutcome::Need(need)) => {
                                Ok(PreparationOutcome::Need(need))
                            }
                            BuildBranchResult::Outcome(PreparationOutcome::Complete(result)) => {
                                external_build_complete(result, observations)
                            }
                            BuildBranchResult::Infrastructure(error) => {
                                external_build_compute_error(mode, error, observations)
                            }
                            BuildBranchResult::ObservedOuter(error) => {
                                Ok(PreparationOutcome::Complete(Err(error)))
                            }
                        };
                    }
                }
            } else {
                // Preserve the existing observation-only directory result. Requested
                // artifact selection rejects it without inventing source providers.
                None
            };
            external_build_complete(
                Ok(BuildRequestedTarget {
                    pattern,
                    package,
                    analysis,
                    completion: BuildTargetCompletion::ObservedExportedSource,
                    source_certificate,
                }),
                observations,
            )
        }
        ExternalSourceState::Absent => external_build_complete(
            Err(BuildCommandError::new(
                BuildCommandErrorKind::SourceMissing(
                    source_label,
                    source_certificate.map(Box::new),
                ),
            )),
            observations,
        ),
        ExternalSourceState::RootError(error) => external_build_complete(
            Err(BuildCommandError::new(
                BuildCommandErrorKind::RepositorySource(error, source_certificate.map(Box::new)),
            )),
            observations,
        ),
        ExternalSourceState::ObservationError(error) => external_build_complete(
            Err(BuildCommandError::new(
                BuildCommandErrorKind::RepositorySourceObservation(
                    error,
                    source_certificate.map(Box::new),
                ),
            )),
            observations,
        ),
    }
}

type SingletonRootSingleDriverOutcome =
    ObservedBuildOutcome<SingletonRootSingleBuildCommandTerminal>;

fn singleton_root_single_complete(
    result: Result<BuildCommandEvaluation, BuildCommandError>,
    input_observations: &PathObservationEpoch,
) -> SingletonRootSingleDriverOutcome {
    let observations = match result
        .as_ref()
        .map_or_else(BuildCommandError::source_certificate, |evaluation| {
            evaluation.source_certificate()
        }) {
        None => None,
        Some(certificate) => match certificate.observations().try_union(input_observations) {
            Ok(observations) => Some(observations),
            Err(error) => {
                return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error.into()));
            }
        },
    };
    slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(
        SingletonRootSingleBuildCommandTerminal {
            result: Arc::new(result),
            observations,
        },
    ))
}

async fn compute_singleton_root_single(
    key: &BuildCommandRootKey,
    configuration: &ConfigurationKey,
    ctx: &mut DiceComputations<'_>,
) -> SingletonRootSingleDriverOutcome {
    let TargetPattern::Single(label) =
        TargetPattern::parse(key.targets[0].as_ref()).expect("build target is validated")
    else {
        unreachable!("neutral build root requires a single target")
    };
    let package = label.package().clone();
    let (inputs, input_observations) = match compute_singleton_build_inputs(
        key,
        ctx,
        BuildAnalysisMode::Observed,
        package.clone(),
    )
    .await
    {
        slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Need(need);
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error));
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(inputs)) => inputs,
    };
    let (anchor, loaded) = match inputs {
        Ok(inputs) => inputs,
        Err(error) => {
            return singleton_root_single_complete(Err(error), &input_observations);
        }
    };
    let branch = compute_loaded_build_branch(
        ctx,
        key,
        key.targets[0].dupe(),
        TargetPattern::Single(label),
        package,
        loaded,
        configuration,
        BuildAnalysisMode::Observed,
    )
    .await;
    let target = match branch {
        BuildBranchResult::Infrastructure(error) => {
            panic!("neutral build branch infrastructure invariant failed: {error}")
        }
        BuildBranchResult::ObservedOuter(error) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error));
        }
        BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Need(need)) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Need(need);
        }
        BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(
            error,
        ))) => {
            return singleton_root_single_complete(Err(error), &input_observations);
        }
        BuildBranchResult::Outcome(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(
            target,
        ))) => target,
    };
    let targets: Arc<[BuildRequestedTarget]> = Arc::from([target]);
    let action_closure = match compute_build_action_closure(
        ctx,
        &key.workspace,
        &targets,
        BuildAnalysisMode::Observed,
    )
    .await
    {
        Err(BuildActionClosureFailure::Infrastructure(error)) => {
            panic!("neutral build closure infrastructure invariant failed: {error}")
        }
        Err(BuildActionClosureFailure::ObservedOuter(error)) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error));
        }
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need)) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Need(need);
        }
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error))) => {
            return singleton_root_single_complete(Err(error), &input_observations);
        }
        Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(closure))) => closure,
    };
    singleton_root_single_complete(
        Ok(BuildCommandEvaluation {
            workspace: key.workspace.dupe(),
            anchor,
            targets,
            action_closure,
        }),
        &input_observations,
    )
}

#[async_trait]
impl Key for SingletonRootSingleBuildCommandKey {
    type Value = SingletonRootSingleDriverOutcome;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let (configuration, observations) =
            match prepare_build_configuration_observed(&self.0, ctx).await {
                PreparationOutcome::Need(need) => return PreparationOutcome::Need(need),
                PreparationOutcome::Complete(Err(error)) => {
                    return PreparationOutcome::Complete(Err(error));
                }
                PreparationOutcome::Complete(Ok(value)) => value,
            };
        let configuration = match configuration {
            Ok(configuration) => configuration,
            Err(error) => {
                return merge_preparation_into_singleton_build(
                    singleton_root_single_complete(Err(error), &observations),
                    &observations,
                );
            }
        };
        merge_preparation_into_singleton_build(
            compute_singleton_root_single(&self.0, &configuration, ctx).await,
            &observations,
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

#[async_trait]
impl Key for BuildCommandRootKey {
    type Value = BuildCommandOutcome;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let configuration = match prepare_build_configuration_legacy(self, ctx).await {
            PreparationOutcome::Need(need) => return PreparationOutcome::Need(need),
            PreparationOutcome::Complete(Err(error)) => return build_complete(Err(error)),
            PreparationOutcome::Complete(Ok(configuration)) => configuration,
        };
        if self.singleton_root_package_all().is_some() {
            return match compute_singleton_package_all(self, ctx, BuildAnalysisMode::Legacy).await {
                slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
                    slug_bzlmod_v2::SourcePreparationOutcome::Need(need)
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                    debug_assert_eq!(observations, PathObservationEpoch::empty());
                    slug_bzlmod_v2::SourcePreparationOutcome::Complete(result)
                }
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
                    panic!("legacy singleton package-all produced an observed outer error: {error}")
                }
            };
        }
        let anchor = match ctx
            .compute(&RootModuleLoadingAnchorKey::new(self.workspace.clone()))
            .await
            .expect("build root-module anchor DICE invariant")
        {
            slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
                return slug_bzlmod_v2::SourcePreparationOutcome::Need(need);
            }
            slug_bzlmod_v2::SourcePreparationOutcome::Complete(value) => match value.as_ref() {
                Ok(anchor) => anchor.clone(),
                Err(error) => {
                    return build_complete(Err(BuildCommandError::new(
                        BuildCommandErrorKind::RootAnchor(error.clone()),
                    )));
                }
            },
        };
        let branches = ctx
            .compute_join(self.targets.iter().cloned(), |ctx, pattern| {
                Box::pin(compute_build_branch(ctx, self, &configuration, pattern))
            })
            .await;
        match collect_build_branches(branches) {
            Err(error) => panic!("build command-root infrastructure invariant failed: {error}"),
            Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need)) => {
                slug_bzlmod_v2::SourcePreparationOutcome::Need(need)
            }
            Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error))) => {
                build_complete(Err(error))
            }
            Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(targets))) => {
                match compute_build_action_closure(
                    ctx,
                    &self.workspace,
                    &targets,
                    BuildAnalysisMode::Legacy,
                )
                .await
                {
                    Err(BuildActionClosureFailure::Infrastructure(error)) => {
                        panic!("build action-closure infrastructure invariant failed: {error}")
                    }
                    Err(BuildActionClosureFailure::ObservedOuter(error)) => {
                        panic!("legacy build action closure produced observed outer error: {error}")
                    }
                    Ok(slug_bzlmod_v2::SourcePreparationOutcome::Need(need)) => {
                        slug_bzlmod_v2::SourcePreparationOutcome::Need(need)
                    }
                    Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error))) => {
                        build_complete(Err(error))
                    }
                    Ok(slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(action_closure))) => {
                        build_complete(Ok(BuildCommandEvaluation {
                            workspace: self.workspace.dupe(),
                            anchor,
                            targets,
                            action_closure,
                        }))
                    }
                }
            }
        }
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

async fn compute_external_single_observed(
    key: &BuildCommandRootKey,
    label: &slug_identity_v2::ApparentLabel,
    ctx: &mut DiceComputations<'_>,
) -> ObservedBuildOutcome<ObservedBuildCommandRoot> {
    let anchor_outcome =
        match compute_build_anchor_input(ctx, key.workspace.dupe(), BuildAnalysisMode::Observed)
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                return observed_build_root_complete(
                    Err(BuildCommandError::infrastructure(error)),
                    PathObservationEpoch::empty(),
                );
            }
        };
    let (anchor, observations) = match anchor_outcome {
        slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Need(need);
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error)) => {
            return slug_bzlmod_v2::SourcePreparationOutcome::Complete(Err(error));
        }
        slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    let anchor = match anchor {
        Ok(anchor) => anchor,
        Err(error) => {
            return observed_build_root_complete(
                Err(BuildCommandError::new(BuildCommandErrorKind::RootAnchor(
                    error,
                ))),
                observations,
            );
        }
    };
    drive_external_exported_source_build_branch(
        ctx,
        key.workspace.dupe(),
        key.targets[0].dupe(),
        label,
        BuildAnalysisMode::Observed,
        observations,
    )
    .await
    .expect("observed external build child DICE failures are semantic")
    .map(|value| {
        value.map(|(result, observations)| ObservedBuildCommandRoot {
            result: Arc::new(result.map(|target| BuildCommandEvaluation {
                workspace: key.workspace.dupe(),
                anchor,
                targets: Arc::from([target]),
                action_closure: ValidatedActionClosure::empty(),
            })),
            observations,
            aggregate_source_certificate: None,
        })
    })
}

fn observed_build_root_complete(
    result: Result<BuildCommandEvaluation, BuildCommandError>,
    observations: PathObservationEpoch,
) -> ObservedBuildOutcome<ObservedBuildCommandRoot> {
    observed_build_root_complete_with_certificate(result, observations, None)
}

fn observed_build_root_complete_with_certificate(
    result: Result<BuildCommandEvaluation, BuildCommandError>,
    observations: PathObservationEpoch,
    aggregate_source_certificate: Option<SourceCertificate>,
) -> ObservedBuildOutcome<ObservedBuildCommandRoot> {
    slug_bzlmod_v2::SourcePreparationOutcome::Complete(Ok(ObservedBuildCommandRoot {
        result: Arc::new(result),
        observations,
        aggregate_source_certificate,
    }))
}

async fn compute_observed_multi_build_root(
    key: &BuildCommandRootKey,
    configuration: &ConfigurationKey,
    ctx: &mut DiceComputations<'_>,
) -> ObservedBuildOutcome<ObservedBuildCommandRoot> {
    let anchor_outcome =
        match compute_build_anchor_input(ctx, key.workspace.dupe(), BuildAnalysisMode::Observed)
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                return observed_build_root_complete(
                    Err(BuildCommandError::infrastructure(error)),
                    PathObservationEpoch::empty(),
                );
            }
        };
    let (anchor, anchor_observations) = match anchor_outcome {
        PreparationOutcome::Need(need) => return PreparationOutcome::Need(need),
        PreparationOutcome::Complete(Err(error)) => {
            return PreparationOutcome::Complete(Err(error));
        }
        PreparationOutcome::Complete(Ok(value)) => value,
    };
    let anchor = match anchor {
        Ok(anchor) => anchor,
        Err(error) => {
            return observed_build_root_complete(
                Err(BuildCommandError::new(BuildCommandErrorKind::RootAnchor(
                    error,
                ))),
                anchor_observations,
            );
        }
    };
    let branches = ctx
        .compute_join(key.targets.iter().cloned(), |ctx, pattern| {
            Box::pin(compute_observed_multi_build_branch(
                ctx,
                key,
                configuration,
                pattern,
            ))
        })
        .await;
    let (targets, observations, aggregate_source_certificate) =
        match finish_observed_multi_build_branches(anchor_observations, branches) {
            PreparationOutcome::Need(need) => return PreparationOutcome::Need(need),
            PreparationOutcome::Complete(Err(error)) => {
                return PreparationOutcome::Complete(Err(error));
            }
            PreparationOutcome::Complete(Ok(value)) => value,
        };
    let targets = match targets {
        Ok(targets) => targets,
        Err(error) => {
            return observed_build_root_complete_with_certificate(
                Err(error),
                observations,
                aggregate_source_certificate,
            );
        }
    };
    let action_closure = match compute_build_action_closure(
        ctx,
        &key.workspace,
        &targets,
        BuildAnalysisMode::Observed,
    )
    .await
    {
        Err(BuildActionClosureFailure::Infrastructure(error)) => {
            return observed_build_root_complete_with_certificate(
                Err(BuildCommandError::infrastructure(error)),
                observations,
                aggregate_source_certificate,
            );
        }
        Err(BuildActionClosureFailure::ObservedOuter(error)) => {
            return PreparationOutcome::Complete(Err(error));
        }
        Ok(PreparationOutcome::Need(need)) => return PreparationOutcome::Need(need),
        Ok(PreparationOutcome::Complete(Err(error))) => {
            return observed_build_root_complete_with_certificate(
                Err(error),
                observations,
                aggregate_source_certificate,
            );
        }
        Ok(PreparationOutcome::Complete(Ok(closure))) => closure,
    };
    observed_build_root_complete_with_certificate(
        Ok(BuildCommandEvaluation {
            workspace: key.workspace.dupe(),
            anchor,
            targets,
            action_closure,
        }),
        observations,
        aggregate_source_certificate,
    )
}

#[async_trait]
impl Key for BuildCommandRootObservationKey {
    type Value = slug_bzlmod_v2::SourcePreparationOutcome<
        Result<ObservedBuildCommandRoot, ObservedPathFrontierError>,
    >;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let (configuration, preparation_observations) =
            match prepare_build_configuration_observed(&self.0, ctx).await {
                PreparationOutcome::Need(need) => return PreparationOutcome::Need(need),
                PreparationOutcome::Complete(Err(error)) => {
                    return PreparationOutcome::Complete(Err(error));
                }
                PreparationOutcome::Complete(Ok(value)) => value,
            };
        let configuration = match configuration {
            Ok(configuration) => configuration,
            Err(error) => {
                return observed_build_root_complete(Err(error), preparation_observations);
            }
        };
        let outcome = if let Some(label) = self.0.singleton_external_single() {
            compute_external_single_observed(&self.0, &label, ctx).await
        } else if self.0.observed_multi_root()
            || self.0.initializes_request_revision()
            || self.0.targets.is_empty()
        {
            compute_observed_multi_build_root(&self.0, &configuration, ctx).await
        } else {
            compute_singleton_package_all(&self.0, ctx, BuildAnalysisMode::Observed)
                .await
                .map(|value| {
                    value.map(|(result, observations)| ObservedBuildCommandRoot {
                        result,
                        observations,
                        aggregate_source_certificate: None,
                    })
                })
        };
        merge_preparation_into_observed_build(outcome, &preparation_observations)
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct EvaluatedFile {
    pub path: String,
    pub error: Option<String>,
}

impl EvaluatedFile {
    fn success(path: &Path) -> Self {
        Self {
            path: path.display().to_string(),
            error: None,
        }
    }

    fn failure(path: &Path, error: impl fmt::Display) -> Self {
        Self {
            path: path.display().to_string(),
            error: Some(error.to_string()),
        }
    }
}

impl WorkspaceEvaluation {
    fn into_result(self) -> anyhow::Result<Self> {
        for file in [&self.module, &self.build] {
            if let Some(error) = &file.error {
                anyhow::bail!("failed to evaluate {}: {error}", file.path);
            }
        }
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct WorkspaceEvaluationKey {
    workspace: PathBuf,
}

impl fmt::Display for WorkspaceEvaluationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "workspace-evaluation:{}", self.workspace.display())
    }
}

#[async_trait]
impl Key for WorkspaceEvaluationKey {
    type Value = Arc<WorkspaceEvaluation>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        Arc::new(evaluate_workspace_files(ctx, &self.workspace).await)
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }
}

async fn evaluate_workspace_files(
    ctx: &mut DiceComputations<'_>,
    workspace: &Path,
) -> WorkspaceEvaluation {
    WorkspaceEvaluation {
        module: evaluate_root_module_graph(ctx, workspace).await,
        build: evaluate_workspace_build_file(ctx, workspace).await,
        revision: WorkspaceRevision(0),
    }
}

async fn evaluate_root_module_graph(
    ctx: &mut DiceComputations<'_>,
    workspace: &Path,
) -> EvaluatedFile {
    let module_path = workspace.join("MODULE.bazel");
    match ctx
        .compute(&RootModuleGraphKey {
            workspace: workspace.to_path_buf(),
        })
        .await
    {
        Ok(graph) => match graph.as_ref() {
            Ok(_) => EvaluatedFile::success(&module_path),
            Err(error) => EvaluatedFile::failure(&module_path, error),
        },
        Err(error) => EvaluatedFile::failure(&module_path, error),
    }
}

async fn evaluate_workspace_build_file(
    ctx: &mut DiceComputations<'_>,
    workspace: &Path,
) -> EvaluatedFile {
    let primary = workspace.join("BUILD.bazel");
    let observed = match ctx
        .compute(&WorkspaceFileKey {
            workspace: workspace.to_path_buf(),
            path: primary.clone(),
        })
        .await
    {
        Ok(observed) => observed,
        Err(error) => return EvaluatedFile::failure(&primary, error),
    };
    match observed {
        WorkspaceFileValue::Present(source) => evaluate_workspace_source(&primary, &source, false),
        WorkspaceFileValue::Absent => {
            let fallback = workspace.join("BUILD");
            evaluate_workspace_file(ctx, workspace, &fallback, false).await
        }
        WorkspaceFileValue::ReadError(error) => EvaluatedFile::failure(&primary, error),
    }
}

async fn evaluate_workspace_file(
    ctx: &mut DiceComputations<'_>,
    workspace: &Path,
    path: &Path,
    is_module: bool,
) -> EvaluatedFile {
    let observed = match ctx
        .compute(&WorkspaceFileKey {
            workspace: workspace.to_path_buf(),
            path: path.to_path_buf(),
        })
        .await
    {
        Ok(observed) => observed,
        Err(error) => return EvaluatedFile::failure(path, error),
    };
    let source = match observed {
        WorkspaceFileValue::Present(source) => source,
        WorkspaceFileValue::Absent => {
            return EvaluatedFile::failure(path, "workspace file is absent");
        }
        WorkspaceFileValue::ReadError(error) => return EvaluatedFile::failure(path, error),
    };
    evaluate_workspace_source(path, &source, is_module)
}

fn evaluate_workspace_source(path: &Path, source: &str, is_module: bool) -> EvaluatedFile {
    match evaluate_file(path, source, is_module) {
        Ok(()) => EvaluatedFile::success(path),
        Err(error) => EvaluatedFile::failure(path, error),
    }
}

fn repository_workspace_retention_limits() -> Result<
    slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits,
    slug_bzlmod_v2::RepositoryWorkspaceError,
> {
    slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(
        128,
        16 * 1024 * 1024,
        1024 * 1024 * 1024,
    )
}

impl WorkspaceRuntime {
    pub fn new(
        workspace: impl Into<PathBuf>,
        process_host: Arc<super::ProcessHostOwner>,
    ) -> anyhow::Result<Self> {
        Self::new_with_source_services(
            workspace,
            process_host,
            source_service::WorkspaceSourceServices::Native,
        )
    }

    /// Construct a Native runtime for the protected Slug CLI installation.
    /// The helper executable must be embedded from the same Core release.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub fn new_with_installed_repository_launcher(
        workspace: impl Into<PathBuf>,
        helper: &'static [u8],
    ) -> anyhow::Result<Self> {
        Self::new_installed(workspace, helper, None, false)
    }

    /// Construct the installed one-shot runtime with embedded cquery admission.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub fn new_with_installed_repository_launcher_and_cquery_admission(
        workspace: impl Into<PathBuf>,
        helper: &'static [u8],
        admission: &'static [u8],
    ) -> anyhow::Result<Self> {
        Self::new_installed(workspace, helper, Some(admission), false)
    }

    /// Construct the retained runtime for a protected managed daemon.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub fn new_for_installed_daemon(
        workspace: impl Into<PathBuf>,
        helper: &'static [u8],
    ) -> anyhow::Result<Self> {
        Self::new_installed(workspace, helper, None, true)
    }

    /// Construct the installed daemon runtime with embedded cquery admission.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub fn new_for_installed_daemon_with_cquery_admission(
        workspace: impl Into<PathBuf>,
        helper: &'static [u8],
        admission: &'static [u8],
    ) -> anyhow::Result<Self> {
        Self::new_installed(workspace, helper, Some(admission), true)
    }

    /// Attach the authenticated private observer to an unpublished installed daemon.
    #[doc(hidden)]
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub fn attach_installed_qualification_custody(
        &mut self,
        fd: std::os::fd::OwnedFd,
        deadline: std::time::Instant,
    ) -> anyhow::Result<super::InstalledStageCustody> {
        self.general_workspaces
            .as_mut()
            .context("expected protected repository launcher")?
            .attach_stage_custody(fd, deadline)
    }

    /// Install the embedded bootstrap authority for the one-shot Build command.
    #[doc(hidden)]
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub fn new_for_installed_bootstrap(
        workspace: impl Into<PathBuf>,
        helper: &'static [u8],
        admission: &'static [u8],
    ) -> anyhow::Result<Self> {
        Self::new_installed_bootstrap(workspace, helper, admission, false)
    }

    /// Install the embedded bootstrap authority for the managed Build daemon.
    #[doc(hidden)]
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub fn new_for_installed_bootstrap_daemon(
        workspace: impl Into<PathBuf>,
        helper: &'static [u8],
        admission: &'static [u8],
    ) -> anyhow::Result<Self> {
        Self::new_installed_bootstrap(workspace, helper, admission, true)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn new_installed_bootstrap(
        workspace: impl Into<PathBuf>,
        helper: &'static [u8],
        admission: &'static [u8],
        retain_decoded_archives: bool,
    ) -> anyhow::Result<Self> {
        let mut runtime =
            Self::new_installed(workspace, helper, Some(admission), retain_decoded_archives)?;
        runtime.installed_bootstrap_build = true;
        Ok(runtime)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn new_installed(
        workspace: impl Into<PathBuf>,
        helper: &'static [u8],
        admission: Option<&'static [u8]>,
        retain_decoded_archives: bool,
    ) -> anyhow::Result<Self> {
        let admission = admission
            .map(super::installed_cquery_admission::InstalledCqueryAdmission::parse)
            .transpose()
            .context("reading installed cquery admission")?;
        let installed = if admission.is_some() {
            repository_workspace_driver::GeneralWorkspaceRuntime::installed_with_cquery_staging(
                helper,
                retain_decoded_archives,
            )
        } else {
            repository_workspace_driver::GeneralWorkspaceRuntime::installed(
                helper,
                retain_decoded_archives,
            )
        }
        .context("acquiring the installed repository launcher")?;
        let mut runtime = Self::initialize(
            workspace,
            super::ProcessHostOwner::native(),
            source_service::WorkspaceSourceServices::Native,
            Some(installed),
        )?;
        runtime.installed_cquery_admission = admission;
        Ok(runtime)
    }

    fn new_with_source_services(
        workspace: impl Into<PathBuf>,
        process_host: Arc<super::ProcessHostOwner>,
        services: source_service::WorkspaceSourceServices,
    ) -> anyhow::Result<Self> {
        Self::initialize(
            workspace,
            process_host,
            services,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            None,
        )
    }

    fn initialize(
        workspace: impl Into<PathBuf>,
        process_host: Arc<super::ProcessHostOwner>,
        services: source_service::WorkspaceSourceServices,
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        general_workspaces: Option<repository_workspace_driver::GeneralWorkspaceRuntime>,
    ) -> anyhow::Result<Self> {
        let source_scope = match services {
            source_service::WorkspaceSourceServices::Native => None,
            source_service::WorkspaceSourceServices::Diagnostic(scope) => {
                scope.check()?;
                Some(scope)
            }
        };
        let workspace = workspace.into();
        let workspace = workspace
            .canonicalize()
            .with_context(|| format!("canonicalizing workspace {}", workspace.display()))?;
        let normalized_workspace = NormalizedAbsolutePath::new(workspace.clone())
            .context("normalizing retained workspace")?;
        if let Some(scope) = &source_scope {
            scope.check()?;
            if scope.workspace() != &normalized_workspace {
                return Err(source_service::SourceServiceError::ForeignScope.into());
            }
        }
        let repository_materializer = Arc::new(match &source_scope {
            Some(scope) => super::repository_io::RepositoryMaterializer::new_scoped(
                normalized_workspace.clone(),
                scope.clone(),
            )?,
            None => super::repository_io::RepositoryMaterializer::new(normalized_workspace.clone()),
        });
        let configured_output = Arc::new(super::configured_output::ConfiguredOutputOwner::new(
            workspace.clone(),
        ));
        let loader = BzlModuleEvaluator::new(&workspace)?;
        let workers = None;
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let workers = general_workspaces
            .as_ref()
            .filter(|workspace| workspace.has_installed_cquery_staging())
            .map(|_| std::thread::available_parallelism().map_or(1, |count| count.get().min(8)))
            .or(workers);
        #[cfg(all(test, target_os = "linux", feature = "native-probe-observer"))]
        let workers = if workers.is_none()
            && let Some(test_workers) = std::env::var_os("SLUG_TEST_NATIVE_DICE_WORKERS")
        {
            Some(
                test_workers
                    .to_str()
                    .and_then(|value| value.parse::<usize>().ok())
                    .filter(|count| (2..=16).contains(count))
                    .context("expected 2 to 16 test DICE workers")?,
            )
        } else {
            workers
        };
        let mut runtime_builder = match workers {
            Some(workers) if workers > 1 => {
                let mut builder = tokio::runtime::Builder::new_multi_thread();
                builder.worker_threads(workers);
                builder
            }
            _ => tokio::runtime::Builder::new_current_thread(),
        };
        runtime_builder.enable_all();
        // Only the explicit Linux test diagnostic bounds the shared blocking
        // pool. Queueing may select a deadline; running OS DNS remains join-owned.
        #[cfg(all(test, target_os = "linux"))]
        if let Some(threads) = source_scope
            .as_ref()
            .and_then(|scope| scope.limits().blocking_threads)
        {
            runtime_builder.max_blocking_threads(threads);
        }
        let runtime = runtime_builder
            .build()
            .context("creating workspace DICE runtime")?;
        let source_readers = super::native_source_access::new_reader_resources()
            .context("creating native source reader work bank")?;
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let local_registry_jobs = if source_scope.is_none() {
            Some(
                super::registry_io::LocalRegistryJobs::new(&source_readers)
                    .context("creating native local registry job owner")?,
            )
        } else {
            None
        };
        let mut dice_builder = Dice::builder();
        dice_builder.set(slug_build_api_v2::SourceArtifactOrdinals::default());
        dice_builder.set(Arc::new(
            slug_build_api_v2::published_value::PackedEdgeStorage::default(),
        ));
        dice_builder.set(slug_identity_v2::SourceTargetNames::new(
            slug_build_api_v2::published_value::NODE_LIMIT,
            slug_build_api_v2::published_value::BYTE_LIMIT,
        ));
        let _registry_tls = match &source_scope {
            Some(scope) => {
                super::registry_io::install_scoped(&mut dice_builder, scope.clone());
                None
            }
            None => Some(super::registry_io::install(
                &mut dice_builder,
                #[cfg(all(
                    target_os = "linux",
                    target_arch = "x86_64",
                    target_pointer_width = "64"
                ))]
                local_registry_jobs.clone(),
            )),
        };
        super::repository_io::install(&mut dice_builder);
        #[cfg(target_os = "linux")]
        if source_scope.is_none() {
            // Historical diagnostic fixtures authorize exact recorded Lstat rows.
            dice_builder.set(slug_workspace_v2::DirectoryTraversalCapability::new());
        }
        let dice = dice_builder.build(DetectCycles::Enabled);
        let native_demand_sessions = NativeDemandSessionOwner::new(normalized_workspace.clone());
        let demand_owner = WorkspaceDemandOwner::new(&dice, normalized_workspace);
        let request_revision = super::request_revision::RequestRevisionRuntime::new(
            dice.dupe(),
            NormalizedAbsolutePath::new(workspace.clone())
                .expect("canonical workspace remains normalized"),
            runtime.handle().clone(),
        );
        let image_resources = super::input_image::WorkspaceImageResources::new(
            slug_workspace_v2::ImageDescriptorBudget::new(64 * 1024 * 1024),
            2 * 1024 * 1024 * 1024,
        );
        let scratch_resources = slug_bzlmod_v2::SelectedScratchResources::new(
            slug_bzlmod_v2::SelectedScratchPayloadBudget::new(256 * 1024 * 1024),
            image_resources.descriptor_budget().clone(),
        );
        if let Some(scope) = &source_scope {
            scope.check()?;
        }
        Ok(Self {
            source_scope,
            image_resources,
            source_readers,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            local_registry_jobs,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            registry_tls: _registry_tls,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            general_workspaces,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            installed_cquery_admission: None,
            #[cfg(all(
                test,
                feature = "installed-cquery-diagnostic",
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            blocked_query_comparison: None,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            installed_bootstrap_build: false,
            scratch_resources,
            workspace,
            process_host,
            configured_output,
            dice,
            demand_owner,
            loader,
            runtime,
            next_revision: AtomicU64::new(1),
            next_registry_generation: AtomicU64::new(1),
            next_repository_materialization_generation: AtomicU64::new(1),
            repository_materializer,
            native_demand_sessions,
            request_revision,
            #[cfg(test)]
            activation_audit: None,
            #[cfg(feature = "native-probe-observer")]
            probe_observer: None,
        })
    }

    #[cfg(feature = "native-probe-observer")]
    pub(crate) fn attach_probe_observer(&mut self, observer: Arc<super::probe_observer::Observer>) {
        assert!(
            self.probe_observer.is_none(),
            "probe observer attached once"
        );
        self.probe_observer = Some(observer);
    }

    #[cfg(feature = "native-probe-observer")]
    fn probe_phase(
        &self,
        phase: super::probe_observer::Phase,
    ) -> Option<super::probe_observer::PhaseGuard> {
        self.probe_observer
            .as_ref()
            .map(|observer| observer.phase(phase))
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    #[cfg(test)]
    pub(crate) fn process_host(&self) -> &Arc<super::ProcessHostOwner> {
        &self.process_host
    }

    fn user_computation_data(
        &self,
        effects: Option<Arc<AttemptEffectTracker>>,
    ) -> Result<UserComputationData, CommandEffectError> {
        let mut data = UserComputationData::default();
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if self.source_scope.is_none() && self.general_workspaces.is_some() {
            slug_bzlmod_v2::install_transaction_remote_registry_io(&mut data, None);
        }
        self.request_revision.install_cycle_detector(&mut data);
        data.data
            .set(self.image_resources.descriptor_budget().clone());
        data.data.set(self.scratch_resources.clone());
        #[cfg(feature = "native-probe-observer")]
        if let Some(observer) = self.probe_observer.as_ref() {
            data.tracker = observer.clone();
        }
        self.demand_owner.install(&self.dice, &mut data, effects)?;
        super::repository_host_input::install_repository_host_input_transaction(
            &mut data,
            slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
            slug_bzlmod_v2::RepositoryEnvironmentNameFrontier::empty(),
        );
        #[cfg(test)]
        if let Some(audit) = &self.activation_audit {
            let runtime = data
                .activation_tracker
                .take()
                .expect("the runtime demand owner installed its tracker");
            data.activation_tracker = Some(Arc::new(AuditedRuntimeActivationTracker {
                runtime,
                audit: audit.dupe(),
            }));
        }
        Ok(data)
    }

    fn user_computation_data_with_repository_host_inputs(
        &self,
        effects: Option<Arc<AttemptEffectTracker>>,
        snapshot: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        frontier: slug_bzlmod_v2::RepositoryEnvironmentNameFrontier,
    ) -> Result<UserComputationData, CommandEffectError> {
        let mut data = self.user_computation_data(effects)?;
        super::repository_host_input::install_repository_host_input_transaction(
            &mut data, snapshot, frontier,
        );
        Ok(data)
    }

    #[cfg(test)]
    fn with_activation_audit(mut self, audit: Arc<ExternalQueryActivationAudit>) -> Self {
        self.activation_audit = Some(audit);
        self
    }

    #[allow(dead_code)]
    fn begin_native_demand_command(
        &self,
    ) -> Result<NativeDemandPreflight<'_>, NativeDemandSessionError> {
        self.begin_native_demand_command_with_inputs(
            NativeDemandRequestInputBundle::normalized_initial(),
        )
    }

    #[allow(dead_code)]
    fn begin_native_demand_command_with_inputs(
        &self,
        request: NativeDemandRequestInputBundle,
    ) -> Result<NativeDemandPreflight<'_>, NativeDemandSessionError> {
        self.begin_native_demand_command_with_scope(request, None)
    }

    fn begin_native_demand_command_with_scope(
        &self,
        request: NativeDemandRequestInputBundle,
        shared_scope: Option<&Arc<source_service::SourceServiceScope>>,
    ) -> Result<NativeDemandPreflight<'_>, NativeDemandSessionError> {
        let source = shared_scope.map_or(
            NativeDemandSourceScope::Default,
            NativeDemandSourceScope::Shared,
        );
        self.begin_native_demand_command_with_source(request, source)
    }

    fn begin_native_demand_command_with_source(
        &self,
        request: NativeDemandRequestInputBundle,
        source: NativeDemandSourceScope<'_>,
    ) -> Result<NativeDemandPreflight<'_>, NativeDemandSessionError> {
        let shares_scope = matches!(source, NativeDemandSourceScope::Shared(_));
        if let NativeDemandSourceScope::Shared(scope) = source {
            self.validate_selected_command_scope(scope)?;
        }
        let (lease, prior) = self.native_demand_sessions.acquire()?;
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let xz_archive_opening = (|| {
            let NativeDemandSourceScope::Installed(clock) = &source else {
                return None;
            };
            if !clock.reports_archive_retained_bank() {
                return None;
            }
            let bank = self.general_workspaces.as_ref()?.archive_retained_bank();
            let (accepted_roots, accepted_table_bytes) =
                self.repository_materializer.accepted_archive_bank_holders(bank)?;
            super::repository_physical_root::XzArchiveRetainedOpening::capture(
                bank,
                prior._command_paths_credit.as_deref(),
                accepted_roots,
                accepted_table_bytes,
            )
        })();
        let scope = match source {
            NativeDemandSourceScope::Shared(scope) => Ok((Some(scope.clone()), false)),
            NativeDemandSourceScope::Default => self.new_command_source_scope(Default::default()),
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            NativeDemandSourceScope::Offline => {
                self.new_command_source_scope(source_service::SourceServiceLimits {
                    allow_network: false,
                    ..Default::default()
                })
            }
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            NativeDemandSourceScope::Installed(clock) => self.new_installed_source_scope(clock),
        };
        let (command_scope, owns_command_scope) = match scope {
            Ok(scope) => scope,
            Err(error) => {
                self.native_demand_sessions.close(lease)?;
                return Err(error);
            }
        };
        // Busy is decided before any member of this fixed command bundle is
        // allocated.
        let inputs = NativeDemandInputBundle {
            request,
            generations: NativeDemandGenerationBundle {
                workspace_revision: WorkspaceRevision(
                    self.next_revision.fetch_add(1, Ordering::Relaxed),
                ),
                registry: RegistryRequestGeneration(
                    self.next_registry_generation
                        .fetch_add(1, Ordering::Relaxed),
                ),
                repository: RepositoryMaterializationGeneration(
                    self.next_repository_materialization_generation
                        .fetch_add(1, Ordering::Relaxed),
                ),
            },
        };
        let repository_session = match if owns_command_scope || shares_scope {
            self.repository_materializer
                .begin_with_command_scope(command_scope.clone())
        } else {
            self.repository_materializer.begin()
        } {
            Ok(token) => token,
            Err(error @ super::repository_io::RepositorySessionError::SourceService(_)) => {
                // The materializer refused the scope before opening a session.
                self.native_demand_sessions.close(lease)?;
                return Err(NativeDemandSessionError::Repository(error));
            }
            Err(error) => {
                // Once the workspace lease is Open, an unexpected materializer
                // owner is evidence of incoherent state. Fail closed rather
                // than exposing Idle beside that active owner.
                return Err(NativeDemandSessionError::Repository(error));
            }
        };
        self.native_demand_sessions
            .attach_repository(lease, repository_session)?;
        let workspace_lease = self
            .repository_materializer
            .workspace_lease(repository_session)
            .map_err(NativeDemandSessionError::Repository)?;
        let workspace_epoch = slug_bzlmod_v2::RepositoryWorkspaceEpoch::fresh(
            self.repository_materializer.workspace().clone(),
            workspace_lease,
            repository_workspace_retention_limits().map_err(|error| {
                NativeDemandSessionError::Computation(anyhow::anyhow!(
                    "workspace policy: {error:?}"
                ))
            })?,
        )
        .map_err(|error| {
            NativeDemandSessionError::Computation(anyhow::anyhow!(
                "fresh workspace epoch: {error:?}"
            ))
        })?;
        #[cfg(test)]
        self.native_demand_sessions
            .mark_workspace_stage("preflight");
        let preflight = match self.repository_materializer.preflight_native(
            repository_session,
            prior.selected.unscoped_paths().iter().cloned(),
        ) {
            Ok(preflight) => preflight,
            Err(error) => {
                if let Err(discard) = self.repository_materializer.discard(repository_session) {
                    // Keep the lease open when cleanup cannot restore a
                    // coherent owner/materializer pair.
                    return Err(NativeDemandSessionError::Repository(discard));
                }
                self.native_demand_sessions.close(lease)?;
                return Err(NativeDemandSessionError::Repository(error));
            }
        };
        let path_observations = preserve_equal_observation_arcs(
            &prior.path_observations,
            preflight.path_observations(),
        );
        let repository_environment_frontier =
            super::repository_host_input::initial_repository_environment_frontier(
                &inputs.request.repository_environment,
                &prior.repository_environment_frontier,
            );
        let download_results = prior.download_results.clone();
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let workspace_progress = match repository_workspace_driver::NativeWorkspaceProgress::new(
            self,
            repository_session,
            command_scope.as_ref(),
            None,
            None,
            None,
        ) {
            Ok(progress) => progress,
            Err(error) => {
                self.repository_materializer
                    .discard(repository_session)
                    .map_err(NativeDemandSessionError::Repository)?;
                self.native_demand_sessions.close(lease)?;
                return Err(error);
            }
        };
        #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
        let query_path_census = command_scope
            .as_ref()
            .is_some_and(|scope| scope.reports_loading_query_work())
            .then(Box::default);
        Ok(NativeDemandPreflight {
            command: NativeDemandCommand {
                runtime: self,
                command_scope,
                owns_command_scope,
                #[cfg(all(
                    target_os = "linux",
                    target_arch = "x86_64",
                    target_pointer_width = "64"
                ))]
                xz_archive_opening,
                #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
                query_path_census,
                #[cfg(all(
                    target_os = "linux",
                    target_arch = "x86_64",
                    target_pointer_width = "64"
                ))]
                registry_epoch: Mutex::new(None),
                lease,
                repository_session,
                inputs,
                workspace_status: None,
                effects: CommandEffectOwner::new(),
                path_input_ledger: path_inputs::NativePathInputLedger::new(
                    &prior.path_observations,
                ),
                materialization_input_ledger:
                    materialization_inputs::NativeMaterializationInputLedger::new(
                        &prior.repository_results,
                    ),
                workspace_input_ledger: Default::default(),
                prior,
                reusable_requests: preflight
                    .reusable_requests()
                    .iter()
                    .map(|request| (request.id.clone(), request.clone()))
                    .collect(),
                issued_requests: SmallMap::new(),
                image_request: None,
                scratch_metadata: None,
                selected_extension_process: None,
                extension_stage_parent: None,
                extension_replay_memo: None,
                repository_results: preflight.repository_results().clone(),
                workspace_epoch,
                #[cfg(all(
                    target_os = "linux",
                    target_arch = "x86_64",
                    target_pointer_width = "64"
                ))]
                workspace_progress,
                execute_transcript: RepositoryExecuteTranscript::empty(),
                filesystem_transcript: RepositoryFilesystemTranscript::empty(),
                filesystem_progress: Default::default(),
                path_observations,
                repository_environment_frontier,
                repository_environment_cells_committed: false,
                download_results,
                issued_downloads: SmallMap::new(),
                #[cfg(test)]
                restoration_host_inputs: None,
            },
        })
    }

    #[allow(dead_code)]
    fn drive_command<R>(
        &self,
        request: NativeDemandRequestInputBundle,
        root: R,
    ) -> Result<DrivenCommand<R::Terminal>, NativeDemandSessionError>
    where
        R: NativeCommandRoot,
    {
        self.drive_command_inner(request, root, None, None)
    }

    /// Callback-capable consumers supply their current fallible output sink.
    /// This uses the same attempt, source validation and publication machinery.
    fn drive_command_with_callback_output<R>(
        &self,
        request: NativeDemandRequestInputBundle,
        root: R,
        output: &NativeCallbackOutput<'_>,
    ) -> Result<DrivenCommand<R::Terminal>, NativeDemandSessionError>
    where
        R: NativeCommandRoot,
    {
        self.drive_command_inner(request, root, None, Some(output))
    }

    fn drive_command_inner<R>(
        &self,
        request: NativeDemandRequestInputBundle,
        root: R,
        selected_process: Option<(
            slug_loading_v2::SelectedExtensionProcessInput,
            &Arc<source_service::SourceServiceScope>,
        )>,
        callback_output: Option<&NativeCallbackOutput<'_>>,
    ) -> Result<DrivenCommand<R::Terminal>, NativeDemandSessionError>
    where
        R: NativeCommandRoot,
    {
        match self.drive_command_attempts(request, root, selected_process, None, callback_output)? {
            NativeCommandOutcome::Complete(command) => Ok(command),
            NativeCommandOutcome::Prepared(_) | NativeCommandOutcome::Claimed(_) => {
                unreachable!("command did not request a checkpoint handoff")
            }
        }
    }

    fn drive_command_attempts<'a, R>(
        &'a self,
        request: NativeDemandRequestInputBundle,
        root: R,
        selected_process: Option<(
            slug_loading_v2::SelectedExtensionProcessInput,
            &Arc<source_service::SourceServiceScope>,
        )>,
        first_preparation: Option<&mut guest_namespace::SelectedExtensionPreparation>,
        callback_output: Option<&NativeCallbackOutput<'_>>,
    ) -> Result<NativeCommandOutcome<'a, R::Terminal>, NativeDemandSessionError>
    where
        R: NativeCommandRoot,
    {
        begin_probe_phase!(preflight_phase, self, CommandPreflight);
        let preflight = self.begin_native_demand_command_with_scope(
            request,
            selected_process.as_ref().map(|(_, scope)| *scope),
        )?;
        finish_probe_phase!(preflight_phase);
        let mut guard = NativeDemandAbortGuard::new(preflight.into_command());
        if let Some((input, scope)) = &selected_process {
            if let Err(error) = scope.check() {
                return guard.abort(NativeDemandSessionError::Computation(anyhow::Error::new(
                    error,
                )));
            }
            guard.command.as_mut().unwrap().selected_extension_process = Some(input.dupe());
        }
        self.drive_guarded_command_attempts(
            root,
            guard,
            selected_process.as_ref().map(|(_, scope)| *scope),
            first_preparation,
            callback_output,
        )
    }

    fn drive_guarded_command_attempts<'a, R: NativeCommandRoot>(
        &'a self,
        root: R,
        guard: NativeDemandAbortGuard<'a>,
        selected_scope: Option<&Arc<source_service::SourceServiceScope>>,
        mut first_preparation: Option<&mut guest_namespace::SelectedExtensionPreparation>,
        callback_output: Option<&NativeCallbackOutput<'_>>,
    ) -> Result<NativeCommandOutcome<'a, R::Terminal>, NativeDemandSessionError> {
        // A selected revision can commit before publication fails or unwinds.
        // Declare its path credit first so the local guard restores before refund.
        #[cfg(target_os = "linux")]
        let mut publishing_path_credit = None;
        let mut guard = guard;
        if root.requires_workspace_status_inputs() {
            let raw = match self.process_host.workspace_status_inputs() {
                Ok(raw) => raw,
                Err(error) => {
                    return guard.abort(NativeDemandSessionError::Computation(anyhow::anyhow!(
                        error
                    )));
                }
            };
            let workspace = NormalizedAbsolutePath::new(self.workspace.clone())
                .expect("runtime workspace is normalized");
            let request = guard.command().lease.0;
            guard.command.as_mut().unwrap().workspace_status = Some(Arc::new(
                super::workspace_status_inputs::WorkspaceStatusCapture {
                    workspace,
                    request,
                    raw,
                },
            ));
        }
        let allows_empty_terminal = root.allows_empty_terminal();
        #[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
        let mut recorded_query_path_retry = false;
        let mut attempts = 0usize;
        let mut revision_retries = 0usize;
        let mut revision_events = None;
        let prepares_first = first_preparation.is_some();
        let discovery = guard.command().selected_extension_process.as_ref();
        let pair = discovery.is_some_and(|input| input.is_scratch_child_pair());
        let prepares_child = pair || discovery.is_some_and(|input| input.prepares_scratch_child());
        let ordinary = guard.command().is_ordinary_extension_command();
        let refreshes_replayed_sources =
            ordinary && discovery.is_some_and(|input| input.has_ordinary_replay());
        let keeps_writer_scope = prepares_first
            || selected_scope.is_some() && ordinary
            || pair && refreshes_replayed_sources;
        loop {
            attempts += 1;
            if let Some(graph) = &mut guard.qualification_graph {
                graph.set_phase(QualificationGraphPhase::Setup);
            }
            if let Some(scope) = selected_scope {
                if let Err(error) = scope.check() {
                    return guard.abort(NativeDemandSessionError::Computation(anyhow::Error::new(
                        error,
                    )));
                }
            }
            if let Err(error) = guard.begin_attempt() {
                return guard.abort(error);
            }
            let attempt_root = root.clone();
            // Fixed Diagnostic acquisition owns its own scoped waits. Use the
            // command clock for fresh and shared native scopes across retries.
            let command = guard.command();
            let command_scope = (command.owns_command_scope
                || selected_scope.is_some()
                || command.is_ordinary_extension_command())
            .then(|| command.command_scope.clone())
            .flatten();
            let terminal_handoff = repository_workspace_driver::TerminalSourceHandoff::default();
            let attempt = async {
                begin_probe_phase!(attempt_phase, self, AttemptInjectionRevision);
                #[allow(unused_mut)]
                let mut data = guard.attempt_user_computation_data()?;
                #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
                let query_paths = guard.query_path_attempt(attempts);
                #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
                if let Some(query_paths) = &query_paths {
                    data.data.set(query_paths.clone());
                }
                let mut updater = self.dice.updater_with_data(data);
                guard.inject_attempt(&mut updater)?;
                let mut transaction = if attempt_root.initializes_request_revision() {
                    self.request_revision
                        .commit_native_attempt(updater)
                        .await
                        .map_err(NativeDemandSessionError::Revision)?
                } else {
                    self.request_revision.commit(updater).await
                };
                guard.command.as_mut().unwrap().confirm_attempt_inputs();
                finish_probe_phase!(attempt_phase);
                begin_probe_phase!(root_phase, self, RootCompute);
                #[cfg(test)]
                self.native_demand_sessions.mark_workspace_stage("graph");
                if let Some(graph) = &mut guard.qualification_graph {
                    graph.start_root();
                }
                #[cfg(all(
                    target_os = "linux",
                    target_arch = "x86_64",
                    target_pointer_width = "64"
                ))]
                let root_outcome = if let Some(attempt) = query_paths {
                    match transaction.compute(&ProvisionalQueryPaths).await {
                        Ok(Some((id, Ok(needs)))) if id == attempt.id => {
                            Ok(PreparationOutcome::Need(needs))
                        }
                        result => {
                            let query_budget = match result {
                                Ok(Some((id, Err(bytes)))) if id == attempt.id => Some(bytes),
                                _ => None,
                            };
                            finish_probe_phase!(root_phase);
                            guard.seal_retry()?;
                            drop(transaction);
                            return Ok(CommandAttemptResult::RetryWhole { query_budget });
                        }
                    }
                } else {
                    use action_chain_staging::ActionSourceLookaheadOutcome;
                    let lookahead = match guard.action_source_lookahead_frame() {
                        Some(frame) => attempt_root.provisional_source_needs(&mut transaction, &frame).await,
                        None => ActionSourceLookaheadOutcome::Inactive,
                    };
                    match lookahead {
                        ActionSourceLookaheadOutcome::Inactive => attempt_root.compute(&mut transaction).await,
                        ActionSourceLookaheadOutcome::Needs(needs) => {
                            guard.used_action_source_lookahead = true;
                            #[cfg(feature = "installed-cquery-diagnostic")]
                            if let Some(graph) = &mut guard.qualification_graph {
                                graph.action_source_rounds = graph.action_source_rounds.saturating_add(1);
                            }
                            Ok(PreparationOutcome::Need(needs))
                        }
                        ActionSourceLookaheadOutcome::Replan => {
                            finish_probe_phase!(root_phase);
                            guard.seal_retry()?;
                            drop(transaction);
                            return Ok(CommandAttemptResult::RetryWhole { query_budget: None });
                        }
                    }
                };
                #[cfg(not(all(
                    target_os = "linux",
                    target_arch = "x86_64",
                    target_pointer_width = "64"
                )))]
                let root_outcome = attempt_root.compute(&mut transaction).await;
                if let Some(graph) = &mut guard.qualification_graph {
                    graph.finish_root(&root_outcome);
                }
                let root_outcome = root_outcome?;
                #[cfg(all(test, feature = "native-probe-observer"))]
                if let Some(phase) = root_phase {
                    if attempt_root.profile_root_frontiers() {
                        let needs = match &root_outcome {
                            slug_bzlmod_v2::SourcePreparationOutcome::Need(needs) => Some(needs),
                            slug_bzlmod_v2::SourcePreparationOutcome::Complete(_) => None,
                        };
                        phase.finish_root_frontier(needs);
                    } else {
                        phase.finish();
                    }
                }
                #[cfg(not(all(test, feature = "native-probe-observer")))]
                finish_probe_phase!(root_phase);
                match &root_outcome {
                    slug_bzlmod_v2::SourcePreparationOutcome::Need(needs) => {
                        if let Some(prefix) = needs.selected_extension_process_request() {
                            if !needs.repository_executes().is_empty() {
                                return Err(NativeDemandSessionError::LegacyRepositoryExecuteUnsupported);
                            }
                            let mixed = needs.only_selected_extension_process_request().is_none();
                            if mixed
                                && (prepares_child
                                    || !ordinary
                                    || !needs.allows_checkpoint_observation_retry())
                            {
                                let companions = [
                                    needs
                                        .scratch_elf_metadata_requests()
                                        .map_or(0, |need| need.len()),
                                    usize::from(needs.root_module_bootstrap_request().is_some()),
                                    needs
                                        .repository_environment()
                                        .map_or(0, |need| need.names().len()),
                                    needs
                                        .path_observations()
                                        .map_or(0, |need| need.demands().len()),
                                    needs.repository_materializations().len(),
                                    needs.selected_extension_downloads().len(),
                                    needs.repository_filesystem_operations().len(),
                                    needs.source_snapshots().len(),
                                    needs.workspace_reservations().len(),
                                    needs.workspace_operations().len(),
                                ].map(|count| u32::try_from(count).unwrap_or(u32::MAX));
                                return Err(NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                                    ordinal: prefix.process_index(),
                                    stage: "dispatch",
                                    reason: format!(
                                        "mixed_frontier counts(elf,module,env,paths,materialize,download,filesystem,snapshots,reserve,workspace)={companions:?}"
                                    ),
                                });
                            }
                            let observed = guard
                                .command()
                                .observe_selected_extension_handoff(&mut transaction, prefix)
                                .await?;
                            if !mixed {
                                if ordinary {
                                    guard.seal_retry()?;
                                    return Ok(CommandAttemptResult::ClaimExtension(observed));
                                }
                                if prepares_first {
                                    guard.seal_retry()?;
                                    return Ok(CommandAttemptResult::PrepareSelected(observed));
                                }
                                return Err(
                                    NativeDemandSessionError::SelectedExtensionProcessPending(
                                        observed,
                                    ),
                                );
                            }
                            // The current checkpoint was verified against its exact
                            // live transaction. Drop it before sealing a fact retry.
                            drop(observed);
                        }
                        let needs = needs.clone();
                        guard.seal_retry()?;
                        drop(root_outcome);
                        drop(attempt_root);
                        drop(transaction);
                        Ok(CommandAttemptResult::Retry(needs))
                    }
                    slug_bzlmod_v2::SourcePreparationOutcome::Complete(terminal) => {
                        if prepares_first || prepares_child {
                            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
                        }
                        #[cfg(all(
                            target_os = "linux",
                            target_arch = "x86_64",
                            target_pointer_width = "64"
                        ))]
                        guard.command().retire_registry_for_terminal().await?;
                        let mut terminal = terminal.clone();
                        let source_certificate =
                            attempt_root.source_certificate(&terminal).cloned();
                        let terminal_demands = matches!(
                            attempt_root.terminal_demand_association(&terminal),
                            TerminalDemandAssociation::TransientTerminalLocal
                        )
                        .then(|| {
                            attempt_root
                                .observations(&terminal)
                                .expect("terminal-local demand association requires an epoch")
                                .dupe()
                        });
                        let event_reconciliation_policy =
                            attempt_root.event_reconciliation_policy(&terminal);
                        if let Some(observations) = attempt_root.observations(&terminal) {
                            guard.associate_terminal_observations(observations)?;
                        }
                        // A resumed command can publish only with evidence for
                        // its replayed inputs, including on semantic terminals.
                        let replaying_ordinary_extension = guard.command()
                            .selected_extension_process
                            .as_ref()
                            .is_some_and(
                                slug_loading_v2::SelectedExtensionProcessInput::has_ordinary_replay,
                            );
                        let allows_unavailable_roots = !replaying_ordinary_extension
                            && attempt_root.allows_unavailable_terminal_roots(&terminal);
                        let sealed = if allows_unavailable_roots {
                            guard.seal_terminal_allowing_unavailable_roots()?
                        } else if allows_empty_terminal {
                            guard.seal_terminal_allowing_empty_roots()?
                        } else {
                            guard.seal_terminal()?
                        };
                        let terminal_root_count = sealed.root_count();
                        let ordinary = guard.command().is_ordinary_extension_command();
                        begin_probe_phase!(selection_phase, self, TerminalSelection);
                        let (selection, root_mode) = if attempt_root.requires_completed_transient_root(&terminal)
                            || ordinary && sealed.sealed.has_single_transient_root()
                        {
                            (
                                sealed
                                    .select_with_transient_root(
                                        &transaction,
                                        Some(transaction.live_context_id()),
                                    )
                                    .await,
                                "single transient root",
                            )
                        } else if ordinary
                            && !allows_unavailable_roots
                            && (replaying_ordinary_extension
                                || sealed.sealed.has_transient_completions())
                        {
                            let selected = sealed
                                .select_with_completed_roots(
                                    &transaction,
                                    transaction.live_context_id(),
                                )
                                .await;
                            #[cfg(test)]
                            if selected.is_ok() {
                                self.native_demand_sessions
                                    .record_trace(NativeDemandTestTrace::CompletedRootClosureSelected);
                            }
                            (selected, "completed root batch")
                        } else {
                            (sealed.select(&transaction).await, "persistent roots")
                        };
                        let selected = selection.map_err(|error| {
                            if guard.qualification_graph.is_some()
                                && let Some(outcome) = attempt_root.qualification_terminal_diagnostic(&terminal)
                            {
                                let mut message = format!(
                                    "{error} ({root_mode}, {terminal_root_count} roots), {outcome}"
                                );
                                if let NativeDemandSessionError::Effect(CommandEffectError::Closure(
                                    dice::ActivationClosureError::NotVerified { node, .. },
                                )) = &error
                                    && let Some((key, status)) = transaction.activation_node_diagnostic(*node)
                                {
                                    use fmt::Write as _;
                                    let _ = write!(message, " (DICE key {key:.128}, live value {status})");
                                }
                                return NativeDemandSessionError::Computation(
                                    anyhow::Error::new(error).context(message),
                                );
                            }
                            error
                        })?;
                        finish_probe_phase!(selection_phase);
                        begin_probe_phase!(preparation_phase, self, AcceptancePreparation);
                        let mut prepared = match guard
                            .prepare_accept_with_revision_events(
                                selected,
                                &transaction,
                                revision_events.as_ref(),
                                event_reconciliation_policy,
                                terminal_demands.as_ref(),
                            )
                            .await
                        {
                            Ok(prepared) => {
                                finish_probe_phase!(preparation_phase);
                                prepared
                            }
                            Err(error) => {
                                drop(root_outcome);
                                drop(attempt_root);
                                drop(transaction);
                                #[cfg(test)]
                                self.native_demand_sessions.record_trace(
                                    NativeDemandTestTrace::TerminalTransactionDropped,
                                );
                                return Err(error);
                            }
                        };
                        #[cfg(target_os = "linux")]
                        {
                            publishing_path_credit =
                                prepared.snapshot._command_paths_credit.clone();
                        }
                        if let Some(observations) = attempt_root.observations(&terminal) {
                            validate_observed_terminal_with_association(
                                observations,
                                &prepared.snapshot,
                                attempt_root.terminal_observed_selection_association(&terminal),
                            )?;
                        }
                        let source_certificate = if replaying_ordinary_extension
                            && source_certificate.is_none()
                            && !prepared.snapshot.path_observations.observations().is_empty()
                        {
                            // Cquery has no source certificate of its own. Use
                            // the exact closure-selected rows for publication.
                            Some(
                                SourceCertificate::from_epoch(
                                    prepared.snapshot.path_observations.dupe(),
                                )
                                .map_err(NativeDemandSessionError::Revision)?,
                            )
                        } else {
                            source_certificate
                        };
                        let completion = NativeCommandCompletionContext {
                            callback_output,
                            command: guard.command(),
                            transaction: &transaction,
                            selected_repository_requests: prepared
                                .snapshot
                                .selected
                                .repository_requests(),
                            selected_repository_results: &prepared.snapshot.repository_results,
                            terminal_handoff: &terminal_handoff,
                            #[cfg(all(
                                target_os = "linux",
                                target_arch = "x86_64",
                                target_pointer_width = "64"
                            ))]
                            used_action_source_lookahead: guard.used_action_source_lookahead,
                        };
                        #[cfg(all(
                            target_os = "linux",
                            target_arch = "x86_64",
                            target_pointer_width = "64"
                        ))]
                        let terminal_actions = if attempt_root.uses_protected_terminal_clock() {
                            attempt_root.pin_terminal_sources(&mut terminal, &completion)?
                        } else {
                            None
                        };
                        #[cfg(all(
                            target_os = "linux",
                            target_arch = "x86_64",
                            target_pointer_width = "64"
                        ))]
                        let _terminal_jobs = if let Some(actions) = terminal_actions {
                            let scope = command_scope.as_ref()
                                .filter(|_| completion.command.owns_command_scope)
                                .ok_or(NativeDemandSessionError::SourceService(
                                    source_service::SourceServiceError::AcquisitionClosed,
                                ))?;
                            let jobs = guard.command().close_general_jobs().await?
                                .ok_or(NativeDemandSessionError::SourceService(
                                    source_service::SourceServiceError::AcquisitionClosed,
                                ))?;
                            let certificate = source_certificate.as_ref().ok_or_else(|| {
                                NativeDemandSessionError::Computation(anyhow::anyhow!(
                                    "protected Build lacks its terminal source certificate"
                                ))
                            })?;
                            completion.validate_sources(certificate).await?;
                            let permit = scope.admit_terminal(actions)
                                .map_err(NativeDemandSessionError::SourceService)?;
                            terminal_handoff.start_progress(actions);
                            terminal_handoff.enter(permit).await?;
                            #[cfg(feature = "installed-cquery-diagnostic")]
                            eprintln!("INSTALLED_SLUG_TERMINAL_PLAN actions={actions}");
                            Some(jobs)
                        } else {
                            None
                        };
                        attempt_root.complete(&mut terminal, completion).await?;
                        if let Some(scope) = selected_scope {
                            scope.check().map_err(|error|
                                NativeDemandSessionError::Computation(anyhow::Error::new(error)))?;
                        }
                        terminal_handoff.set_phase(
                            repository_workspace_driver::TerminalBuildPhase::FinalRevision,
                        );
                        begin_probe_phase!(revision_phase, self, RevisionFinalization);
                        let revision_retry = if let Some(source_certificate) = source_certificate {
                            let selected_updater = prepared
                                .selected_updater
                                .take()
                                .expect("prepared native terminal owns its selected updater");
                            let full_epoch = guard.command().path_observations.clone();
                            let repository_session = guard.command().repository_session;
                            match self
                                .request_revision
                                .finalize_native_with_publication(
                                    &transaction,
                                    &source_certificate,
                                    selected_updater,
                                    &full_epoch,
                                    |certificate| {
                                        terminal_handoff.set_phase(
                                            repository_workspace_driver::TerminalBuildPhase::FinalCertificate,
                                        );
                                        #[cfg(all(test, target_os = "linux"))]
                                        let context = super::source_attempt_context::SourceAttemptContext::certificate_finalize(
                                            self.repository_materializer.workspace(), Some(&prepared.snapshot.repository_results),
                                        );
                                        if terminal_handoff.permit().is_some() {
                                            return match self.repository_materializer.compare_native_certificate(
                                                repository_session,
                                                certificate,
                                                #[cfg(all(test, target_os = "linux"))]
                                                &mut |demand| context.report(demand),
                                                #[cfg(all(test, target_os = "linux"))]
                                                &mut |scope, demand, record| context.report_charge(scope, demand, record),
                                            ).map_err(|error| RequestRevisionError::Observation(format!("{error:?}")))? {
                                                Some(true) => Ok(certificate.dupe()),
                                                Some(false) => Err(RequestRevisionError::StaleTerminalSource),
                                                None => Err(RequestRevisionError::Observation(
                                                    "kernel returned a different certificate demand set".to_owned(),
                                                )),
                                            };
                                        }
                                        self.repository_materializer
                                            .reobserve_native_certificate(
                                                repository_session,
                                                certificate,
                                                #[cfg(all(test, target_os = "linux"))]
                                                &mut |demand| context.report(demand),
                                                #[cfg(all(test, target_os = "linux"))]
                                                &mut |scope, demand, record| context.report_charge(scope, demand, record),
                                            )
                                            .map_err(|error| {
                                                RequestRevisionError::Observation(format!(
                                                    "{error:?}"
                                                ))
                                            })
                                    },
                                    || {
                                        terminal_handoff.set_phase(
                                            repository_workspace_driver::TerminalBuildPhase::Publish,
                                        );
                                        if terminal_handoff.permit().is_some() {
                                            command_scope.as_ref()
                                                .expect("terminal has an owned Source scope")
                                                .check()
                                                .map_err(std::io::Error::other)?;
                                        }
                                        attempt_root.publish(&mut terminal)
                                    },
                                )
                                .await
                                .map_err(NativeDemandSessionError::Revision)?
                            {
                                NativeFinalization::Accepted { revision } => {
                                    std::hint::black_box(revision);
                                    #[cfg(test)]
                                    self.native_demand_sessions.record_trace(
                                        NativeDemandTestTrace::SelectedInjectionCommitted,
                                    );
                                    None
                                }
                                NativeFinalization::RetryVersionAdvanced => Some(None),
                                NativeFinalization::RetrySourceChanged { merged_epoch } => {
                                    Some(Some(Box::new(merged_epoch)))
                                }
                            }
                        } else {
                            commit_prepared_native_demand_snapshot(guard.command(), &mut prepared)
                                .await?;
                            None
                        };
                        finish_probe_phase!(revision_phase);
                        begin_probe_phase!(cleanup_phase, self, TransactionCleanup);
                        drop(root_outcome);
                        drop(attempt_root);
                        drop(transaction);
                        #[cfg(test)]
                        self.native_demand_sessions
                            .record_trace(NativeDemandTestTrace::TerminalTransactionDropped);
                        finish_probe_phase!(cleanup_phase);
                        if let Some(epoch) = revision_retry {
                            if terminal_handoff.permit().is_some() {
                                return Err(NativeDemandSessionError::Revision(
                                    RequestRevisionError::StaleTerminalSource,
                                ));
                            }
                            prepared
                                .terminal_token
                                .reset_to_idle()
                                .map_err(NativeDemandSessionError::Effect)?;
                            Ok(CommandAttemptResult::RevisionRetry {
                                epoch,
                                events: prepared.provisional_events.dupe(),
                            })
                        } else {
                            Ok(CommandAttemptResult::Terminal(
                                terminal,
                                prepared,
                                terminal_root_count,
                            ))
                        }
                    }
                }
            };
            let attempt = self.runtime.block_on(async {
                if root.uses_protected_terminal_clock() {
                    repository_workspace_driver::command_attempt_source_work(
                        command_scope.as_ref(),
                        &terminal_handoff,
                        attempt,
                    ).await
                } else {
                    repository_workspace_driver::command_source_work(
                        command_scope.as_ref(),
                        attempt,
                    ).await
                }
            });
            // The block_on future has dropped every attempt transaction on
            // success or error. Retire cancellation workers before progressing,
            // restoring, accepting, or opening the next attempt.
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            if attempt.is_err() {
                let _ = guard.command().close_registry_epoch();
            }
            if attempt.is_ok()
                && let Some(graph) = &mut guard.qualification_graph
            {
                graph.set_phase(QualificationGraphPhase::Drain);
            }
            begin_probe_phase!(idle_phase, self, IdleDrain);
            let permit = terminal_handoff.permit();
            if attempt.is_ok() {
                terminal_handoff.set_phase(
                    repository_workspace_driver::TerminalBuildPhase::Drain,
                );
            }
            let drained = guard.command().wait_command_idle_with_terminal(permit);
            finish_probe_phase!(idle_phase);
            let attempt = match attempt {
                Ok(attempt) => attempt,
                Err(error) => {
                    #[cfg(test)]
                    self.native_demand_sessions
                        .record_trace(NativeDemandTestTrace::AttemptTransactionDroppedBeforeAbort);
                    let aborted = with_terminal_source_permit(permit, || guard.abort(error));
                    return terminal_handoff.report_failure(aborted);
                }
            };
            if let Err(error) = drained {
                let error = if matches!(
                    &attempt,
                    CommandAttemptResult::Terminal(terminal, _, _)
                        if root.publication_completed(terminal)
                ) {
                    NativeDemandSessionError::AfterOutputPublication(Box::new(error))
                } else {
                    error
                };
                let aborted = with_terminal_source_permit(permit, || guard.abort(error));
                return terminal_handoff.report_failure(aborted);
            }
            if !matches!(&attempt, CommandAttemptResult::Retry(_))
                && let Some(work) = guard
                    .qualification_graph
                    .as_ref()
                    .and_then(|graph| graph.loading_query_work.as_ref())
            {
                work.finish_fifo_lookup_retry(false);
            }
            match attempt {
                CommandAttemptResult::ClaimExtension(observed) => {
                    #[cfg(all(
                        target_os = "linux",
                        target_arch = "x86_64",
                        target_pointer_width = "64"
                    ))]
                    {
                        guard.clear_action_source_lookahead();
                        guard.query_paths = QueryPathProgress::Spent;
                        guard.query_path_budget = None;
                    }
                    if let Some(graph) = &mut guard.qualification_graph {
                        graph.set_phase(QualificationGraphPhase::Claim);
                    }
                    let deadline = match guard.command().extension_discovery_scope() {
                        Ok(scope) => scope.work_deadline(),
                        Err(error) => return guard.abort(error),
                    };
                    if refreshes_replayed_sources {
                        // The drained graph can reuse its raw epoch between
                        // retries. A new launch needs a fresh claim, including
                        // the parent graph that reached this checkpoint.
                        let command = guard.command.as_mut().expect("live discovery command");
                        let prior = command.path_observations.dupe();
                        let result = selected_scratch_source::refresh_after_progress(
                            command,
                            deadline,
                            #[cfg(test)]
                            None,
                        );
                        if let Err(error) = result {
                            return guard.abort(error);
                        }
                        if !prior.shares_observations(&command.path_observations) {
                            command.forget_attempt_inputs();
                            revision_retries += 1;
                            if revision_retries >= MAX_NATIVE_REVISION_RETRIES {
                                return guard.abort(
                                    NativeDemandSessionError::RevisionInternalNonProgress,
                                );
                            }
                            continue;
                        }
                    }
                    return Ok(NativeCommandOutcome::Claimed(
                        guest_namespace::ClaimedExtensionCheckpoint {
                            guard,
                            observed,
                            previous_images: [None, None, None],
                        },
                    ));
                }
                CommandAttemptResult::PrepareSelected(observed) => {
                    let preparation = first_preparation
                        .take()
                        .expect("selected process requested with an admitted preparation plan");
                    return preparation
                        .finish(self, guard, &observed)
                        .map(NativeCommandOutcome::Prepared);
                }
                CommandAttemptResult::Retry(needs) => {
                    if let Some(graph) = &mut guard.qualification_graph {
                        graph.set_phase(QualificationGraphPhase::Progress);
                    }
                    if let Some(scope) = selected_scope {
                        if let Err(error) = scope.check() {
                            return guard.abort(NativeDemandSessionError::Computation(
                                anyhow::Error::new(error),
                            ));
                        }
                    }
                    #[cfg(all(test, target_os = "linux"))]
                    root.progress_observed(&needs, guard.command(), attempts, None);
                    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
                    let previous_query_scope = guard
                        .command()
                        .command_scope
                        .as_ref()
                        .map(Arc::downgrade);
                    let progress = if needs.selected_extension_process_request().is_some() {
                        guard
                            .command
                            .as_mut()
                            .unwrap()
                            .progress_checkpoint_observations(&needs)
                    } else if keeps_writer_scope {
                        guard.progress(&needs)
                    } else {
                        guard.progress_graph_retry(&needs)
                    };
                    let progress = progress.and_then(|progress| {
                        if keeps_writer_scope && !refreshes_replayed_sources {
                            let deadline = match selected_scope {
                                Some(scope) => scope.work_deadline(),
                                None => guard.command().extension_discovery_scope()?.work_deadline(),
                            };
                            selected_tool_source::refresh_baseline_after_progress(
                                &mut guard, progress, deadline,
                            )?;
                        }
                        Ok(progress)
                    });
                    let appended = (!keeps_writer_scope || refreshes_replayed_sources)
                        && needs.only_path_observations().is_some()
                        && matches!(&progress, Ok(NativeDemandProgress::Paths))
                        && guard.command().path_input_ledger.has_exact_append(
                            &guard.command().path_observations,
                        );
                    if let Some(work) = guard
                        .qualification_graph
                        .as_ref()
                        .and_then(|graph| graph.loading_query_work.as_ref())
                    {
                        work.finish_fifo_lookup_retry(appended);
                        #[cfg(all(
                            target_os = "linux",
                            target_arch = "x86_64",
                            target_pointer_width = "64"
                        ))]
                        if appended && matches!(&guard.query_paths, QueryPathProgress::Active(_)) {
                            slug_loading_v2::LoadingQueryWork::cursor_disposition(
                                Some(work),
                                slug_loading_v2::LoadingQueryCursorDisposition::ExactAppend,
                            );
                        }
                    }
                    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
                    if let Ok(progress) = &progress {
                        let writer_advanced = previous_query_scope
                            .as_ref()
                            .zip(guard.command().command_scope.as_ref())
                            .is_some_and(|(previous, current)| {
                                !std::sync::Weak::ptr_eq(previous, &Arc::downgrade(current))
                            });
                        guard.progress_query_paths(&root, *progress, appended, writer_advanced);
                    }
                    #[cfg(all(test, target_os = "linux"))]
                    root.progress_observed(&needs, guard.command(), attempts, Some(&progress));
                    #[cfg(all(
                        target_os = "linux",
                        target_arch = "x86_64",
                        target_pointer_width = "64"
                    ))]
                    if needs.only_path_observations().is_none()
                        || !matches!(&progress, Ok(NativeDemandProgress::Paths))
                    {
                        guard.clear_action_source_lookahead();
                    }
                    if let Err(error) = progress {
                        #[cfg(all(test, target_os = "linux"))]
                        root.progress_refused(&needs, guard.command(), attempts, &error);
                        return guard.abort(error);
                    }
                }
                #[cfg(all(
                    target_os = "linux",
                    target_arch = "x86_64",
                    target_pointer_width = "64"
                ))]
                CommandAttemptResult::RetryWhole { query_budget } => {
                    guard.clear_action_source_lookahead();
                    if let QueryPathProgress::Active(frame) = &guard.query_paths {
                        guard.query_path_budget = query_budget.map(|required| QueryPathBudgetRefusal {
                            scope: frame.scope.clone(),
                            required,
                        });
                        guard.query_paths = QueryPathProgress::Spent;
                        #[cfg(test)]
                        if !recorded_query_path_retry {
                            self.native_demand_sessions
                                .record_trace(NativeDemandTestTrace::QueryPathRetryWhole);
                            recorded_query_path_retry = true;
                        }
                    }
                }
                CommandAttemptResult::RevisionRetry { epoch, events } => {
                    #[cfg(all(
                        target_os = "linux",
                        target_arch = "x86_64",
                        target_pointer_width = "64"
                    ))]
                    {
                        guard.clear_action_source_lookahead();
                        guard.query_paths = QueryPathProgress::Spent;
                        guard.query_path_budget = None;
                    }
                    let command = guard.command.as_mut().unwrap();
                    command.forget_attempt_inputs();
                    if let Some(epoch) = epoch {
                        command.path_observations = *epoch;
                    }
                    revision_events = Some(events);
                    revision_retries += 1;
                    if revision_retries >= MAX_NATIVE_REVISION_RETRIES {
                        return guard.abort(NativeDemandSessionError::RevisionInternalNonProgress);
                    }
                    // Both revision retries discarded the selected updater.
                    // Its transaction and cancelled work have now drained.
                    #[cfg(target_os = "linux")]
                    drop(publishing_path_credit.take());
                }
                CommandAttemptResult::Terminal(terminal, prepared, terminal_root_count) => {
                    begin_probe_phase!(acceptance_phase, self, FinalAcceptance);
                    let publication_completed = root.publication_completed(&terminal);
                    // Repository acceptance, snapshot replacement, effect disarm
                    // and lease close remain fallible after filesystem commit.
                    terminal_handoff.set_phase(
                        repository_workspace_driver::TerminalBuildPhase::Accept,
                    );
                    let accepted = with_terminal_source_permit(permit, || {
                        guard.accept_prepared(prepared, terminal)
                    }).map_err(|error| {
                        if publication_completed {
                            NativeDemandSessionError::AfterOutputPublication(Box::new(error))
                        } else {
                            error
                        }
                    });
                    let accepted = terminal_handoff.report_failure(accepted)?;
                    finish_probe_phase!(acceptance_phase);
                    return Ok(NativeCommandOutcome::Complete(DrivenCommand {
                        accepted,
                        attempts,
                        terminal_root_count,
                    }));
                }
            }
        }
    }

    #[allow(dead_code)]
    fn drive_synthetic_command(
        &self,
        request: NativeDemandRequestInputBundle,
        root: SyntheticCommandRoot,
    ) -> Result<SyntheticCommandResult, NativeDemandSessionError> {
        self.drive_command(request, root)
    }

    fn inject_bzlmod_request_inputs(
        &self,
        updater: &mut DiceTransactionUpdater,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: RegistryUrls,
    ) -> anyhow::Result<()> {
        inject_root_module_request_inputs(
            updater,
            &self.workspace,
            command_policy,
            environment_policy,
            lockfile_mode,
        )
        .context("injecting normalized root module request inputs")?;
        inject_registry_request_inputs(
            updater,
            &self.workspace,
            registry_urls,
            RegistryRequestGeneration(
                self.next_registry_generation
                    .fetch_add(1, Ordering::Relaxed),
            ),
        )
        .context("injecting registry request inputs")?;
        updater
            .changed_to(vec![(
                RepositoryMaterializationGenerationKey {
                    workspace: self.workspace.clone(),
                },
                RepositoryMaterializationGeneration(
                    self.next_repository_materialization_generation
                        .fetch_add(1, Ordering::Relaxed),
                ),
            )])
            .context("injecting repository materialization generation")
    }

    /// Evaluate one typed loading/analysis build command through the retained
    /// native demand, terminal-selection, and publication owner.
    pub fn build_command_with_bzlmod_inputs(
        &self,
        targets: &[TargetPattern],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<
        AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>,
        BuildCommandError,
    > {
        self.build_command_with_repository_environment(
            targets,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
            configuration_overlay,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_build_request(
        &self,
        targets: &[TargetPattern],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<(BuildCommandRootKey, NativeDemandRequestInputBundle), BuildCommandError> {
        let registry_urls = RegistryUrls::from_request(&self.workspace, registry_urls)
            .map_err(BuildCommandError::infrastructure)?;
        let host = self
            .process_host
            .default_configuration_inputs()
            .map_err(BuildCommandError::infrastructure)?;
        let base_configuration =
            SlugConfiguration::default_target(&host).map_err(BuildCommandError::infrastructure)?;
        let root = BuildCommandRootKey::new_with_overlay(
            NormalizedAbsolutePath::new(self.workspace.clone())
                .map_err(BuildCommandError::infrastructure)?,
            targets,
            ConfigurationKey::from_slug(base_configuration),
            configuration_overlay,
        )
        .map_err(BuildCommandError::request)?;
        let request = NativeDemandRequestInputBundle {
            archive_distdirs: crate::runtime::ArchiveDistdirPolicy::default(),
            runtime_sources: None,
            guest_namespace: None,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
        };
        Ok((root, request))
    }

    pub fn build_command_with_repository_environment(
        &self,
        targets: &[TargetPattern],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<
        AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>,
        BuildCommandError,
    > {
        self.build_command_with_repository_environment_and_distdirs(
            targets,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
            crate::runtime::ArchiveDistdirPolicy::default(),
        )
    }

    /// Evaluate the same analysis terminal with ordered archive acquisition hints.
    pub fn build_command_with_repository_environment_and_distdirs(
        &self,
        targets: &[TargetPattern],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        archive_distdirs: crate::runtime::ArchiveDistdirPolicy,
    ) -> Result<
        AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>,
        BuildCommandError,
    > {
        begin_probe_phase!(request_phase, self, RequestConfiguration);
        let (root, request) = self.prepare_build_request(
            targets,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
        )?;
        let request = NativeDemandRequestInputBundle {
            archive_distdirs,
            ..request
        };
        finish_probe_phase!(request_phase);
        let accepted = if let Some(observed) = BuildCommandRootObservationKey::new(root.clone()) {
            self.drive_command(request, observed)
                .map_err(|error| {
                    BuildCommandError::infrastructure(format!(
                        "typed build command failed: {error}"
                    ))
                })?
                .accepted
                .map_terminal(|terminal| terminal.result)
        } else if let Some(neutral) = SingletonRootSingleBuildCommandKey::new(root.clone()) {
            self.drive_command(request, neutral)
                .map_err(|error| {
                    BuildCommandError::infrastructure(format!(
                        "typed build command failed: {error}"
                    ))
                })?
                .accepted
                .map_terminal(|terminal| terminal.result)
        } else {
            self.drive_command(request, root)
                .map_err(|error| {
                    BuildCommandError::infrastructure(format!(
                        "typed build command failed: {error}"
                    ))
                })?
                .accepted
        };
        if let Ok(evaluation) = accepted.terminal().as_ref().as_ref() {
            self.claim_configured_output_roots(evaluation)?;
        }
        Ok(accepted)
    }

    fn claim_configured_output_roots(
        &self,
        evaluation: &BuildCommandEvaluation,
    ) -> Result<(), BuildCommandError> {
        for analysis in evaluation.analyses() {
            let configuration = analysis
                .configured_target_key()
                .expect("production analysis only contains configured nodes")
                .configuration()
                .slug_configuration()
                .ok_or_else(|| {
                    BuildCommandError::infrastructure(
                        "production analysis returned an opaque configuration",
                    )
                })?;
            self.configured_output
                .claim(configuration)
                .map_err(BuildCommandError::infrastructure)?;
        }
        Ok(())
    }

    pub fn cquery_command_with_bzlmod_inputs(
        &self,
        expression: &str,
        include_implicit: bool,
        include_tool: bool,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<
        AcceptedCommand<Arc<Result<CqueryCommandEvaluation, CqueryCommandError>>>,
        CqueryCommandError,
    > {
        self.cquery_command_with_repository_environment(
            expression,
            include_implicit,
            include_tool,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
            configuration_overlay,
        )
    }

    pub fn cquery_command_with_repository_environment(
        &self,
        expression: &str,
        include_implicit: bool,
        include_tool: bool,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<
        AcceptedCommand<Arc<Result<CqueryCommandEvaluation, CqueryCommandError>>>,
        CqueryCommandError,
    > {
        self.cquery_command_with_repository_environment_and_distdirs(
            expression,
            include_implicit,
            include_tool,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
            crate::runtime::ArchiveDistdirPolicy::default(),
        )
    }

    /// Admit the bounded receipt before driving the ordinary configured query.
    pub fn require_cquery_bootstrap_graph_receipt(
        &self,
        expression: &str,
        include_implicit: bool,
        include_tool: bool,
    ) -> Result<(), CqueryCommandError> {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let admitted = self.installed_bootstrap_build && self.installed_cquery_admission.is_some();
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        let admitted = false;
        if !admitted {
            return Err(CqueryCommandError::request(
                "--slug_graph_receipt requires the installed bootstrap profile",
            ));
        }
        if !QueryExpression::parse(expression).is_ok_and(|expression| {
            guest_namespace::is_full_bootstrap_cquery(&expression, include_implicit, include_tool)
        }) {
            return Err(CqueryCommandError::request(
                "--slug_graph_receipt requires depthless deps(//app/slug_cli_v2:slug), --noimplicit_deps and tool dependencies",
            ));
        }
        Ok(())
    }

    pub fn cquery_command_with_repository_environment_and_distdirs(
        &self,
        expression: &str,
        include_implicit: bool,
        include_tool: bool,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        archive_distdirs: crate::runtime::ArchiveDistdirPolicy,
    ) -> Result<
        AcceptedCommand<Arc<Result<CqueryCommandEvaluation, CqueryCommandError>>>,
        CqueryCommandError,
    > {
        self.cquery_command_with_preparation_diagnostic(
            expression,
            include_implicit,
            include_tool,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
            archive_distdirs,
            |_| {},
        )
    }

    fn cquery_command_inputs(
        &self,
        expression: &str,
        include_implicit: bool,
        include_tool: bool,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        archive_distdirs: crate::runtime::ArchiveDistdirPolicy,
    ) -> Result<(NativeDemandRequestInputBundle, CqueryCommandRoot), CqueryCommandError> {
        let expression = QueryExpression::parse(expression)
            .map_err(|error| CqueryCommandError::request(error.to_string()))?;
        validate_cquery_query(&expression)
            .map_err(|error| CqueryCommandError::request(error.to_string()))?;
        if expression.cquery_preactivation_deps_spec().is_some() && include_implicit {
            return Err(CqueryCommandError::request(
                "cquery deps() currently requires --noimplicit_deps",
            ));
        }
        let registry_urls = RegistryUrls::from_request(&self.workspace, registry_urls)
            .map_err(CqueryCommandError::infrastructure)?;
        let host = self
            .process_host
            .default_configuration_inputs()
            .map_err(CqueryCommandError::infrastructure)?;
        let base_configuration =
            SlugConfiguration::default_target(&host).map_err(CqueryCommandError::infrastructure)?;
        let workspace = NormalizedAbsolutePath::new(self.workspace.clone())
            .map_err(CqueryCommandError::infrastructure)?;
        let base_configuration = ConfigurationKey::from_slug(base_configuration);
        let mut roots = Vec::new();
        let mut root_indices = SmallMap::new();
        let mut literal_roots = Vec::new();
        for literal in cquery_literals(&expression) {
            let target = TargetPattern::parse(literal)
                .map_err(|error| CqueryCommandError::request(error))?;
            let TargetPattern::Single(ref label) = target else {
                return Err(CqueryCommandError::request(
                    "target patterns are not supported by this cquery",
                ));
            };
            if !label.repo().is_root() {
                return Err(CqueryCommandError::request(
                    "external repository labels are not supported by this cquery",
                ));
            }
            let canonical =
                CanonicalLabel::parse(&format!("@@//{}:{}", label.package(), label.target()))
                    .map_err(CqueryCommandError::infrastructure)?;
            let requested: Arc<str> = Arc::from(target.to_string());
            let index = match root_indices.get(&canonical) {
                Some(index) => *index,
                None => {
                    let index = roots.len();
                    roots.push(CqueryRootTarget {
                        requested,
                        canonical: canonical.clone(),
                    });
                    root_indices.insert(canonical, index);
                    index
                }
            };
            literal_roots.push((Arc::from(literal), index));
        }
        let root = CqueryCommandRoot {
            expression,
            workspace,
            base_configuration,
            configuration_overlay,
            roots: roots.into(),
            literal_roots: literal_roots.into(),
            include_implicit,
            include_tool,
        };
        let request = NativeDemandRequestInputBundle {
            archive_distdirs,
            runtime_sources: None,
            guest_namespace: None,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
        };
        Ok((request, root))
    }

    // Observe only the native preparation error before lowering its type into
    // CqueryCommandError. Configuration and output-owner failures stay outside
    // this diagnostic boundary.
    pub(in crate::runtime) fn cquery_command_with_preparation_diagnostic(
        &self,
        expression: &str,
        include_implicit: bool,
        include_tool: bool,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
        archive_distdirs: crate::runtime::ArchiveDistdirPolicy,
        preparation_error: impl FnOnce(&NativeDemandSessionError),
    ) -> Result<
        AcceptedCommand<Arc<Result<CqueryCommandEvaluation, CqueryCommandError>>>,
        CqueryCommandError,
    > {
        let (request, root) = self.cquery_command_inputs(
            expression,
            include_implicit,
            include_tool,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
            archive_distdirs,
        )?;
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let driven = match &self.installed_cquery_admission {
            Some(admission) => self.drive_installed_configured_replay(request, root, admission),
            None if self
                .general_workspaces
                .as_ref()
                .is_some_and(|runtime| runtime.has_unstaged_installed_launcher()) =>
            {
                self.drive_installed_cquery_without_admission(request, root)
            }
            None => self.drive_command(request, root),
        };
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        let driven = self.drive_command(request, root);
        let driven = driven.map_err(|error| {
            preparation_error(&error);
            CqueryCommandError::infrastructure(format!("typed cquery command failed: {error}"))
        })?;
        if let Ok(evaluation) = driven.accepted.terminal().result.as_ref() {
            for analysis in evaluation.analyses() {
                let Some(configured) = analysis.configured_target_key() else {
                    continue;
                };
                let configuration =
                    configured
                        .configuration()
                        .slug_configuration()
                        .ok_or_else(|| {
                            CqueryCommandError::infrastructure(
                                "production cquery analysis returned an opaque configuration",
                            )
                        })?;
                self.configured_output
                    .claim(configuration)
                    .map_err(CqueryCommandError::infrastructure)?;
            }
        }
        Ok(driven.accepted.map_terminal(|terminal| terminal.result))
    }

    /// Evaluate one typed loading-query command through the retained native
    /// demand, terminal-selection, and publication owner.
    pub fn query_command_with_policy_and_bzlmod_inputs_and_output_completion(
        &self,
        expression: &str,
        order: QueryOrder,
        policy: QueryPolicy,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        completion: QueryOutputCompletion,
    ) -> Result<AcceptedCommand<Arc<Result<QueryOutput, QueryError>>>, QueryError> {
        self.query_command_with_repository_environment(
            expression,
            order,
            policy,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
            completion,
        )
    }

    pub fn query_command_with_repository_environment(
        &self,
        expression: &str,
        order: QueryOrder,
        policy: QueryPolicy,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        completion: QueryOutputCompletion,
    ) -> Result<AcceptedCommand<Arc<Result<QueryOutput, QueryError>>>, QueryError> {
        self.query_command_with_repository_environment_and_distdirs(
            expression,
            order,
            policy,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            completion,
            crate::runtime::ArchiveDistdirPolicy::default(),
        )
    }

    /// Evaluate loading Query with request-owned local archive candidates.
    pub fn query_command_with_repository_environment_and_distdirs(
        &self,
        expression: &str,
        order: QueryOrder,
        policy: QueryPolicy,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        completion: QueryOutputCompletion,
        archive_distdirs: crate::runtime::ArchiveDistdirPolicy,
    ) -> Result<AcceptedCommand<Arc<Result<QueryOutput, QueryError>>>, QueryError> {
        let registry_urls = RegistryUrls::from_request(&self.workspace, registry_urls)
            .map_err(|error| QueryError::evaluation(error.to_string()))?;
        let root = RootQueryCommandObservationKey::new(
            NormalizedAbsolutePath::new(self.workspace.clone())
                .map_err(|error| QueryError::evaluation(error.to_string()))?,
            expression,
            order,
            policy,
            completion,
        )?;
        if completion == QueryOutputCompletion::BootstrapDepsReceipt {
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            let admitted = self.installed_bootstrap_build && self.installed_cquery_admission.is_some();
            #[cfg(not(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            )))]
            let admitted = false;
            if !admitted {
                return Err(QueryError::syntax(
                    "--slug_graph_receipt requires the installed bootstrap profile",
                ));
            }
        }
        let request = NativeDemandRequestInputBundle {
            archive_distdirs,
            runtime_sources: None,
            guest_namespace: None,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
        };
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let driven = if self.installed_bootstrap_build
            && let Some(admission) = &self.installed_cquery_admission
            && QueryExpression::parse(expression)
                .is_ok_and(|parsed| guest_namespace::is_bootstrap_graph_expression(&parsed))
        {
            self.drive_installed_configured_replay_with_clock(
                request,
                root,
                admission,
                source_service::InstalledCommandClock::BootstrapGraph,
            )
        } else {
            self.drive_command(request, root)
        };
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        let driven = self.drive_command(request, root);
        driven
            .map(|result| {
                result
                    .accepted
                    .map_terminal(ObservedRootQueryCommand::into_result)
            })
            .map_err(|error| QueryError::evaluation(format!("typed query command failed: {error}")))
    }

    /// Evaluate one loading query in this runtime's retained DICE graph.
    ///
    /// Parsing, registry validation, literal resolution, and traversal all
    /// happen after the observation batch is committed, in the same
    /// transaction used by loading keys.
    pub fn query_observations(
        &self,
        observations: WorkspaceObservation,
        expression: &str,
        order: QueryOrder,
    ) -> Result<QueryOutput, QueryError> {
        self.query_observations_with_policy(observations, expression, order, QueryPolicy::default())
    }

    pub fn query_observations_with_policy(
        &self,
        observations: WorkspaceObservation,
        expression: &str,
        order: QueryOrder,
        policy: QueryPolicy,
    ) -> Result<QueryOutput, QueryError> {
        self.query_observations_with_policy_and_bzlmod_inputs(
            observations,
            expression,
            order,
            policy,
            BzlmodCommandPolicyKey::from_flags(None, false).expect("default bzlmod policy"),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
                .expect("default bzlmod environment policy"),
            LockfileMode::Update,
            &[],
        )
    }

    /// Evaluate a query with explicit normalized bzlmod request inputs.
    pub fn query_observations_with_policy_and_bzlmod_inputs(
        &self,
        observations: WorkspaceObservation,
        expression: &str,
        order: QueryOrder,
        policy: QueryPolicy,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
    ) -> Result<QueryOutput, QueryError> {
        self.query_observations_with_policy_and_bzlmod_inputs_and_output_completion(
            observations,
            expression,
            order,
            policy,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            QueryOutputCompletion::Standard,
        )
    }

    pub fn query_observations_with_policy_and_bzlmod_inputs_and_output_completion(
        &self,
        observations: WorkspaceObservation,
        expression: &str,
        order: QueryOrder,
        policy: QueryPolicy,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        completion: QueryOutputCompletion,
    ) -> Result<QueryOutput, QueryError> {
        let registry_urls = RegistryUrls::from_request(&self.workspace, registry_urls)
            .map_err(|error| QueryError::evaluation(error.to_string()))?;
        let files = observations
            .files
            .into_iter()
            .map(|observation| {
                self.validate_file_observation(observation)
                    .map(|observation| (observation.path, observation.value))
            })
            .collect::<anyhow::Result<_>>()
            .map_err(|error| QueryError::evaluation(error.to_string()))?;
        let raw_files = observations
            .raw_files
            .into_iter()
            .map(|observation| {
                self.validate_raw_file_observation(observation)
                    .map(|observation| (observation.path, observation.value))
            })
            .collect::<anyhow::Result<_>>()
            .map_err(|error| QueryError::evaluation(error.to_string()))?;
        let directories = observations
            .directories
            .into_iter()
            .map(|observation| {
                self.validate_directory_observation(observation)
                    .map(|observation| (observation.path, observation.value))
            })
            .collect::<anyhow::Result<Vec<_>>>()
            .map_err(|error| QueryError::evaluation(error.to_string()))?;
        let snapshot = Arc::new(WorkspaceSnapshot {
            files: Arc::new(files),
        });
        let raw_snapshot = Arc::new(WorkspaceRawSnapshot {
            files: Arc::new(raw_files),
        });
        let directory_snapshot = Arc::new(WorkspaceDirectorySnapshot {
            directories: Arc::new(directories.into_iter().collect()),
        });
        self.runtime.block_on(async {
            let data = self
                .user_computation_data(None)
                .map_err(|error| QueryError::evaluation(error.to_string()))?;
            let mut updater = self.dice.updater_with_data(data);
            updater
                .changed_to(vec![(
                    WorkspaceSnapshotKey {
                        workspace: self.workspace.clone(),
                    },
                    snapshot,
                )])
                .map_err(|error| QueryError::evaluation(error.to_string()))?;
            updater
                .changed_to(vec![(
                    (WorkspaceRawSnapshotKey {
                        workspace: self.workspace.clone(),
                    }),
                    raw_snapshot,
                )])
                .map_err(|error| QueryError::evaluation(error.to_string()))?;
            updater
                .changed_to(vec![(
                    WorkspaceDirectorySnapshotKey {
                        workspace: self.workspace.clone(),
                    },
                    directory_snapshot,
                )])
                .map_err(|error| QueryError::evaluation(error.to_string()))?;
            self.inject_bzlmod_request_inputs(
                &mut updater,
                command_policy,
                environment_policy,
                lockfile_mode,
                registry_urls,
            )
            .map_err(|error| {
                QueryError::evaluation(format!("injecting bzlmod request inputs: {error}"))
            })?;
            let mut transaction = self.request_revision.commit(updater).await;
            evaluate_loading_query_with_policy_and_output_completion(
                &mut transaction,
                self.workspace.clone(),
                expression,
                order,
                policy,
                completion,
            )
            .await
        })
    }

    /// Commit all external file observations as one DICE version, then evaluate
    /// root files and packages from that exact transaction.
    pub fn evaluate(
        &self,
        observations: impl IntoIterator<Item = WorkspaceFileObservation>,
        targets: &[TargetPattern],
    ) -> anyhow::Result<WorkspaceBuildEvaluation> {
        self.evaluate_observations(WorkspaceObservation::from_files(observations), targets)
    }

    /// Commit file and direct-directory observations together, then evaluate
    /// root files and packages from that one request revision.
    pub fn evaluate_observations(
        &self,
        observations: WorkspaceObservation,
        targets: &[TargetPattern],
    ) -> anyhow::Result<WorkspaceBuildEvaluation> {
        self.evaluate_observations_with_bzlmod_inputs(
            observations,
            targets,
            BzlmodCommandPolicyKey::from_flags(None, false).expect("default bzlmod policy"),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
                .expect("default bzlmod environment policy"),
            LockfileMode::Update,
            &[],
        )
    }

    /// Evaluate with explicit normalized bzlmod request inputs on this retained graph.
    pub fn evaluate_observations_with_bzlmod_inputs(
        &self,
        observations: WorkspaceObservation,
        targets: &[TargetPattern],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
    ) -> anyhow::Result<WorkspaceBuildEvaluation> {
        self.evaluate_observations_with_directory_probes_and_bzlmod_inputs(
            observations,
            targets,
            &[],
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
        )
        .map(|(evaluation, _)| evaluation)
    }

    /// Internal evidence hook for selected directory keys.
    ///
    /// Production requests pass no probes. Keeping this private prevents the
    /// migration observer from turning every directory into an eager semantic
    /// dependency before a real glob consumer exists.
    #[allow(dead_code)] // Retained only for legacy observation-path tests.
    fn evaluate_observations_with_directory_probes(
        &self,
        observations: WorkspaceObservation,
        targets: &[TargetPattern],
        directory_probes: &[PathBuf],
    ) -> anyhow::Result<(
        WorkspaceBuildEvaluation,
        Vec<(PathBuf, WorkspaceDirectoryValue, WorkspaceRevision)>,
    )> {
        self.evaluate_observations_with_directory_probes_and_bzlmod_inputs(
            observations,
            targets,
            directory_probes,
            BzlmodCommandPolicyKey::from_flags(None, false).expect("default bzlmod policy"),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
                .expect("default bzlmod environment policy"),
            LockfileMode::Update,
            &[],
        )
    }

    fn evaluate_observations_with_directory_probes_and_bzlmod_inputs(
        &self,
        observations: WorkspaceObservation,
        targets: &[TargetPattern],
        directory_probes: &[PathBuf],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
    ) -> anyhow::Result<(
        WorkspaceBuildEvaluation,
        Vec<(PathBuf, WorkspaceDirectoryValue, WorkspaceRevision)>,
    )> {
        let registry_urls = RegistryUrls::from_request(&self.workspace, registry_urls)
            .map_err(anyhow::Error::msg)?;
        let files = observations
            .files
            .into_iter()
            .map(|observation| {
                self.validate_file_observation(observation)
                    .map(|observation| (observation.path, observation.value))
            })
            .collect::<anyhow::Result<_>>()?;
        let raw_files = observations
            .raw_files
            .into_iter()
            .map(|observation| {
                self.validate_raw_file_observation(observation)
                    .map(|observation| (observation.path, observation.value))
            })
            .collect::<anyhow::Result<_>>()?;
        let directories = observations
            .directories
            .into_iter()
            .map(|observation| {
                self.validate_directory_observation(observation)
                    .map(|observation| (observation.path, observation.value))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let directory_probes = directory_probes
            .iter()
            .map(|path| self.validate_observation_path(path))
            .collect::<anyhow::Result<Vec<_>>>()?;
        let snapshot = Arc::new(WorkspaceSnapshot {
            files: Arc::new(files),
        });
        let raw_snapshot = Arc::new(WorkspaceRawSnapshot {
            files: Arc::new(raw_files),
        });
        let directory_snapshot = Arc::new(WorkspaceDirectorySnapshot {
            directories: Arc::new(directories.into_iter().collect()),
        });
        let host = self
            .process_host
            .default_configuration_inputs()
            .map_err(anyhow::Error::msg)?;
        let structural_configuration =
            SlugConfiguration::default_target(&host).map_err(anyhow::Error::msg)?;
        self.configured_output
            .claim(&structural_configuration)
            .map_err(anyhow::Error::msg)?;
        let configuration = ConfigurationKey::from_slug(structural_configuration);
        let revision = WorkspaceRevision(self.next_revision.fetch_add(1, Ordering::Relaxed));
        self.runtime.block_on(async {
            let data = self
                .user_computation_data(None)
                .context("installing passive workspace activation tracking")?;
            let mut updater = self.dice.updater_with_data(data);
            updater
                .changed_to(vec![(
                    (WorkspaceSnapshotKey {
                        workspace: self.workspace.clone(),
                    }),
                    snapshot,
                )])
                .context("injecting workspace-file observations")?;
            updater
                .changed_to(vec![(
                    (WorkspaceRawSnapshotKey {
                        workspace: self.workspace.clone(),
                    }),
                    raw_snapshot,
                )])
                .context("injecting raw workspace-file observations")?;
            // DICE's typed 'changed_to' batches one key type per call. Both
            // snapshots are scheduled on this single updater before its sole
            // commit, so no transaction can see one without the other.
            updater
                .changed_to(vec![(
                    (WorkspaceDirectorySnapshotKey {
                        workspace: self.workspace.clone(),
                    }),
                    directory_snapshot,
                )])
                .context("injecting workspace-directory observations")?;
            self.inject_bzlmod_request_inputs(
                &mut updater,
                command_policy,
                environment_policy,
                lockfile_mode,
                registry_urls,
            )
            .context("injecting bzlmod request inputs")?;
            let mut transaction = self.request_revision.commit(updater).await;
            let root_module_graph = transaction
                .compute(&RootModuleGraphKey {
                    workspace: self.workspace.clone(),
                })
                .await
                .context("computing root module graph through DICE")?
                .as_ref()
                .as_ref()
                .map_err(|error| anyhow::anyhow!(error.to_string()))?
                .clone();
            let mut workspace = transaction
                .compute(&WorkspaceEvaluationKey {
                    workspace: self.workspace.clone(),
                })
                .await
                .context("computing root workspace evaluation through DICE")?
                .as_ref()
                .clone()
                .into_result()?;
            workspace.revision = revision;
            let mut probed_directories = Vec::with_capacity(directory_probes.len());
            for path in directory_probes {
                let value = transaction
                    .compute(&WorkspaceDirectoryKey {
                        workspace: self.workspace.clone(),
                        directory: path.clone(),
                    })
                    .await
                    .context("computing observed workspace directory through DICE")?;
                probed_directories.push((path, value, revision));
            }
            let mut packages = Vec::with_capacity(targets.len());
            for target in targets {
                let package_path = package_path_for_target(&self.workspace, target)?;
                let package = self
                    .loader
                    .evaluate_package(&mut transaction, package_path)
                    .await?;
                let analysis = match target {
                    TargetPattern::Single(label) => {
                        let package_target = package
                            .targets
                            .iter()
                            .find(|candidate| candidate.name == label.target().as_str())
                            .ok_or_else(|| {
                                anyhow::anyhow!(
                                    "target `{target}` was not found in {}",
                                    package.build_file.display()
                                )
                            })?;
                        if matches!(
                            package_target.kind,
                            slug_loading_v2::PackageTargetKind::StarlarkRule(_)
                        ) {
                            let canonical = CanonicalLabel::parse(&format!(
                                "@@//{}:{}",
                                label.package().as_str(),
                                label.target().as_str()
                            ))
                            .map_err(anyhow::Error::msg)?;
                            let configured_target =
                                ConfiguredTargetKey::new(canonical, configuration.clone());
                            let outcome = transaction
                                .compute(
                                    &ConfiguredNodeAnalysisKey::new(
                                        NormalizedAbsolutePath::new(self.workspace.clone())
                                            .map_err(anyhow::Error::msg)?,
                                        configured_target,
                                    )
                                    .map_err(|error| anyhow::anyhow!(error.to_string()))?,
                                )
                                .await
                                .context("computing configured-target analysis through DICE")?;
                            let value = match outcome {
                                PreparationOutcome::Complete(value) => value,
                                PreparationOutcome::Need(need) => {
                                    if let Some(demand) = need
                                        .path_observations()
                                        .and_then(|paths| paths.demands().first())
                                    {
                                        anyhow::bail!(
                                            "snapshot evaluation of `{target}` requires source preparation: {:?} {}",
                                            demand.operation(),
                                            demand.path().as_path().display()
                                        );
                                    }
                                    if need.root_module_bootstrap_request().is_some() {
                                        anyhow::bail!(
                                            "snapshot evaluation of `{target}` requires source preparation: root module bootstrap"
                                        );
                                    }
                                    anyhow::bail!(
                                        "snapshot evaluation of `{target}` requires source preparation"
                                    );
                                }
                            };
                            Some(
                                value
                                    .as_ref()
                                    .as_ref()
                                    .map_err(|error| anyhow::anyhow!(error.to_string()))?
                                    .as_ref()
                                    .clone(),
                            )
                        } else {
                            None
                        }
                    }
                    TargetPattern::PackageWildcard { .. } | TargetPattern::Recursive { .. } => None,
                };
                packages.push(RequestedPackageEvaluation {
                    target_pattern: target.to_string(),
                    package,
                    analysis,
                    revision,
                });
            }
            Ok((
                WorkspaceBuildEvaluation {
                    workspace,
                    root_module_graph: Arc::new(root_module_graph),
                    packages,
                    revision,
                },
                probed_directories,
            ))
        })
    }

    #[cfg(test)]
    fn current_root_module_graph_for_test(&self) -> anyhow::Result<Arc<RootModuleGraph>> {
        self.runtime.block_on(async {
            let updater = self.dice.updater_with_data(
                self.user_computation_data(None)
                    .context("installing passive workspace activation tracking")?,
            );
            let mut transaction = updater.existing_state().await;
            self.request_revision.bind_cycle_detector(&transaction);
            let graph = transaction
                .compute(&RootModuleGraphKey {
                    workspace: self.workspace.clone(),
                })
                .await
                .context("reading retained root module graph through DICE")?;
            Ok(Arc::new(
                graph
                    .as_ref()
                    .as_ref()
                    .map_err(|error| anyhow::anyhow!(error.to_string()))?
                    .clone(),
            ))
        })
    }

    fn validate_file_observation(
        &self,
        observation: WorkspaceFileObservation,
    ) -> anyhow::Result<WorkspaceFileObservation> {
        Ok(WorkspaceFileObservation {
            path: self.validate_observation_path(&observation.path)?,
            value: observation.value,
        })
    }

    fn validate_raw_file_observation(
        &self,
        observation: WorkspaceRawFileObservation,
    ) -> anyhow::Result<WorkspaceRawFileObservation> {
        Ok(WorkspaceRawFileObservation {
            path: self.validate_observation_path(&observation.path)?,
            value: observation.value,
        })
    }

    fn validate_directory_observation(
        &self,
        observation: WorkspaceDirectoryObservation,
    ) -> anyhow::Result<WorkspaceDirectoryObservation> {
        Ok(WorkspaceDirectoryObservation {
            path: self.validate_observation_path(&observation.path)?,
            value: observation.value,
        })
    }

    fn validate_observation_path(&self, path: &Path) -> anyhow::Result<PathBuf> {
        if !path.is_absolute() {
            anyhow::bail!(
                "workspace observation path must be absolute: {}",
                path.display()
            );
        }
        if path
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
        {
            anyhow::bail!(
                "workspace observation path is not normalized: {}",
                path.display()
            );
        }
        let path = path.to_path_buf();
        if !path.starts_with(&self.workspace) {
            anyhow::bail!(
                "workspace observation is outside {}: {}",
                self.workspace.display(),
                path.display()
            );
        }
        let existing_ancestor = path
            .ancestors()
            .find(|candidate| std::fs::symlink_metadata(candidate).is_ok())
            .expect("the canonical workspace is an existing observation ancestor");
        let canonical_ancestor = existing_ancestor.canonicalize().with_context(|| {
            format!(
                "canonicalizing observation ancestor {}",
                existing_ancestor.display()
            )
        })?;
        if canonical_ancestor != existing_ancestor {
            anyhow::bail!(
                "workspace observation path aliases through {}: {}",
                existing_ancestor.display(),
                path.display()
            );
        }
        Ok(path)
    }
}

#[allow(dead_code)]
impl<'a> NativeDemandPreflight<'a> {
    fn generations(&self) -> NativeDemandGenerationBundle {
        self.command.inputs.generations
    }

    fn repository_results(&self) -> &RepositoryMaterializationResultEpoch {
        &self.command.repository_results
    }

    fn path_observations(&self) -> &PathObservationEpoch {
        &self.command.path_observations
    }

    fn into_command(self) -> NativeDemandCommand<'a> {
        self.command
    }
}

#[allow(dead_code)]
impl NativeDemandCommand<'_> {
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn replay_comparison_boundary(&self) -> Option<super::repository_io::ReplayComparisonBoundary> {
        let scope = self.command_scope.as_ref()?;
        let stage = scope.bootstrap_build_writer_stage()?;
        if !self.owns_command_scope
            || !self
                .runtime
                .general_workspaces
                .as_ref()?
                .has_installed_qualification_custody()
        {
            return None;
        }
        let (lease, phase, decoder, used) = self
            .workspace_progress
            .as_ref()?
            .replay_comparison_state(scope)?;
        Some(super::repository_io::ReplayComparisonBoundary {
            stage,
            lease,
            phase,
            decoder,
            used,
        })
    }

    fn begin_attempt(&self) -> Result<NativeDemandAttempt, NativeDemandSessionError> {
        let tracker = self
            .effects
            .begin_attempt()
            .map_err(NativeDemandSessionError::Effect)?;
        Ok(NativeDemandAttempt {
            effects: self.effects.clone(),
            tracker,
        })
    }

    fn attempt_user_computation_data(
        &self,
        attempt: &NativeDemandAttempt,
    ) -> Result<UserComputationData, NativeDemandSessionError> {
        if !Arc::ptr_eq(&self.effects, &attempt.effects) {
            return Err(NativeDemandSessionError::ForeignEffects);
        }
        let mut data = self
            .runtime
            .user_computation_data_with_repository_host_inputs(
                Some(attempt.tracker.clone()),
                self.inputs.request.repository_environment.clone(),
                self.repository_environment_frontier.clone(),
            )
            .map_err(NativeDemandSessionError::Effect)?;
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        self.install_command_registry_epoch(&mut data)?;
        install_selected_extension_download_transaction(
            &mut data,
            self.runtime.repository_materializer.workspace(),
            &self.download_results,
        )
        .map_err(NativeDemandSessionError::Injection)?;
        if let Some(state) = &self.scratch_metadata {
            state.install(&mut data)?;
        }
        if let Some(input) = &self.selected_extension_process {
            data.data.set(input.dupe());
        }
        if let Some(memo) = &self.extension_replay_memo {
            data.data.set(memo.clone());
        }
        if self.has_extension_discovery_input() {
            let scope = self.extension_discovery_scope()?;
            data.data
                .set(slug_loading_v2::SelectedScratchPreparationDeadline::new(
                    scope.work_deadline(),
                ));
        }
        runtime_sources::install_declaration_transaction(
            &mut data,
            self.runtime,
            self.inputs.request.runtime_sources.as_ref(),
        )
        .map_err(NativeDemandSessionError::Injection)?;
        guest_namespace::install_transaction(
            &mut data,
            self.runtime,
            self.inputs.request.guest_namespace,
        )
        .map_err(NativeDemandSessionError::Injection)?;
        // Loading uses this only to reject surplus prepared records on a
        // replay branch that no longer calls execute. A no-execute graph does
        // not acquire the transient DICE observation dependency.
        data.data.set(RepositoryFilesystemEpoch::active(
            self.lease.0,
            self.filesystem_transcript.dupe(),
        ));
        data.data.set(RepositoryExecuteEpoch::active(
            self.lease.0,
            self.execute_transcript.dupe(),
        ));
        data.data.set(self.current_workspace_epoch().dupe());
        data.data.set(self.current_source_snapshot_epoch());
        data.data.set(self.runtime.repository_workspace_policy());
        if let Some(capture) = &self.workspace_status {
            super::workspace_status_inputs::install(&mut data, capture);
        }
        Ok(data)
    }

    fn confirm_attempt_inputs(&mut self) {
        self.path_input_ledger
            .confirm_attempt(&self.path_observations);
        self.materialization_input_ledger
            .confirm_attempt(&self.repository_results);
        self.workspace_input_ledger
            .confirm_attempt(self.current_workspace_epoch());
        self.repository_environment_cells_committed = true;
    }

    fn forget_attempt_inputs(&mut self) {
        self.path_input_ledger.forget_attempt();
        self.materialization_input_ledger.forget_attempt();
        self.workspace_input_ledger.forget_attempt();
        self.repository_environment_cells_committed = false;
    }

    fn inject_attempt(
        &self,
        updater: &mut DiceTransactionUpdater,
    ) -> Result<(), NativeDemandSessionError> {
        let workspace = self.runtime.repository_materializer.workspace();
        // The snapshot is fixed for this leased command. Only another
        // environment Need grows the frontier between committed attempts.
        let environment_frontiers = (!self.repository_environment_cells_committed).then_some((
            &self.repository_environment_frontier,
            &self.prior.repository_environment_frontier,
        ));
        inject_native_demand_snapshot(
            updater,
            self.runtime,
            &self.inputs,
            self.workspace_status.as_ref(),
            self.repository_results.clone(),
            &self.materialization_input_ledger,
            materialization_inputs::MaterializationInputUpdate::Attempt,
            environment_frontiers,
        )
        .map_err(NativeDemandSessionError::Injection)?;
        self.path_input_ledger
            .inject_attempt(updater, &self.path_observations)
            .context("injecting exact path inputs")
            .map_err(NativeDemandSessionError::Injection)?;
        inject_selected_extension_downloads(
            updater,
            workspace,
            &self.download_results,
            &self.prior.download_results,
        )
        .map_err(NativeDemandSessionError::Injection)?;
        if let Some(state) = &self.scratch_metadata {
            state.inject(updater, false)?;
        }
        self.inject_selected_extension_process(updater, true)
            .map_err(NativeDemandSessionError::Injection)?;
        inject_repository_filesystem_epoch(
            updater,
            workspace,
            RepositoryFilesystemEpoch::active(self.lease.0, self.filesystem_transcript.dupe()),
        )
        .map_err(NativeDemandSessionError::Injection)?;
        inject_repository_execute_epoch(
            updater,
            workspace,
            RepositoryExecuteEpoch::active(self.lease.0, self.execute_transcript.dupe()),
        )
        .map_err(NativeDemandSessionError::Injection)?;
        self.workspace_input_ledger
            .inject_attempt(updater, workspace, self.current_workspace_epoch())
            .map_err(NativeDemandSessionError::Injection)?;
        inject_repository_source_snapshot_epoch(
            updater,
            workspace,
            self.current_source_snapshot_epoch(),
        )
        .map_err(NativeDemandSessionError::Injection)?;
        Ok(())
    }

    fn inject_selected_extension_process(
        &self,
        updater: &mut DiceTransactionUpdater,
        active: bool,
    ) -> anyhow::Result<()> {
        if let Some(input) = &self.selected_extension_process {
            updater.changed_to([(
                slug_loading_v2::SelectedExtensionProcessInputKey::new(
                    self.runtime.repository_materializer.workspace().dupe(),
                ),
                active.then(|| input.dupe()),
            )])?;
        }
        Ok(())
    }

    fn progress(
        &mut self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
    ) -> Result<NativeDemandProgress, NativeDemandSessionError> {
        self.progress_inner(needs, false)
    }

    fn progress_inner(
        &mut self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
        allow_workspace_stage_handoff: bool,
    ) -> Result<NativeDemandProgress, NativeDemandSessionError> {
        // Reject the complete legacy frontier before any source observation,
        // archive acquisition, root reservation or other progress I/O. The
        // generic Workspace Execute protocol is the only execution owner.
        if !needs.repository_executes().is_empty() {
            return Err(NativeDemandSessionError::LegacyRepositoryExecuteUnsupported);
        }
        if needs.selected_extension_process_request().is_some() {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        // Between the two calls only an issued path observation may cause
        // another graph attempt. Never acquire or mutate a new workspace.
        if self
            .selected_extension_process
            .as_ref()
            .is_some_and(|input| input.is_scratch_child_pair() && input.has_ordinary_replay())
            && needs.only_path_observations().is_none()
        {
            return Err(
                NativeDemandSessionError::SelectedExtensionCheckpointRefused {
                    ordinal: 1,
                    stage: "handoff",
                    reason: "unexpected_successor_need".into(),
                },
            );
        }
        self.progress_admitted_needs(needs, allow_workspace_stage_handoff)
    }

    // The installed hub check admits only a verified singleton. It must use
    // the same progress, issuance and input refresh as the ordinary command.
    fn progress_admitted_needs(
        &mut self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
        allow_workspace_stage_handoff: bool,
    ) -> Result<NativeDemandProgress, NativeDemandSessionError> {
        self.validate_source_progress(needs)?;
        // Bind every archive in the locked command, including those reached
        // while discovering the first process. Other installed commands can
        // own an offline scope too, with different repository policies.
        let locked = self
            .selected_extension_process
            .as_ref()
            .is_some_and(|input| input.prepares_scratch_child() || input.is_scratch_child_pair());
        if locked
            && (!needs.repository_filesystem_operations().is_empty()
                || needs.repository_materializations().values().any(|request| {
                    matches!(
                        request.kind,
                        RepositoryMaterializationKind::GeneratedFilesystemEffects(_)
                    )
                }))
        {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        if allow_workspace_stage_handoff {
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            if self.advance_workspace_stage_on_retry(needs)? {
                return Ok(NativeDemandProgress::Workspaces);
            }
        }
        if let Some(progress) =
            self.progress_general_workspace(needs, allow_workspace_stage_handoff)?
        {
            return Ok(progress);
        }
        // Validate every archive descriptor before any mixed-frontier I/O.
        self.check_source_scope()?;
        for request in needs.repository_filesystem_operations().values() {
            if let Some(known) = self.filesystem_transcript.find(request.id()) {
                if known.request() != request.as_ref() {
                    return Err(NativeDemandSessionError::ArchiveInternalNonProgress);
                }
            } else if request.id().call_index()
                != self
                    .filesystem_transcript
                    .records_for(request.id().owner(), request.id().ordinal())
                    .count()
                || self.filesystem_transcript.records().len()
                    + needs.repository_filesystem_operations().len()
                    > slug_bzlmod_v2::REPOSITORY_FILESYSTEM_MAX_CALLS
            {
                return Err(NativeDemandSessionError::ArchiveInternalNonProgress);
            }
        }
        let mut repository_needs = needs
            .repository_materializations()
            .values()
            .cloned()
            .collect::<Vec<_>>();
        repository_needs.sort_by(|left, right| {
            left.id
                .workspace
                .cmp(&right.id.workspace)
                .then_with(|| left.id.canonical_repo.cmp(&right.id.canonical_repo))
        });
        if !repository_needs.is_empty() {
            begin_probe_phase!(need_phase, self.runtime, NeedRepository);
            let mut new_requests = Vec::new();
            for request in repository_needs {
                match self.issued_requests.get(&request.id) {
                    Some(known) if !self.repository_requests_equal(known, &request)? => {
                        return Err(NativeDemandSessionError::ConflictingRepository(
                            request.id.canonical_repo.clone(),
                        ));
                    }
                    Some(_) => {}
                    None => match self.reusable_requests.get(&request.id) {
                        // An equal inherited result is already known. A
                        // changed exact request is permitted to replace it
                        // once; after issuance, another changed request above
                        // is a strict conflict.
                        Some(known) if self.repository_requests_equal(known, &request)? => {}
                        Some(_) | None => new_requests.push(request),
                    },
                }
            }
            if new_requests.is_empty() {
                return Err(NativeDemandSessionError::RepositoryInternalNonProgress);
            }
            for request in new_requests {
                self.repository_results =
                    if let RepositoryMaterializationKind::GeneralWorkspace(_) = &request.kind {
                        self.finish_general_workspace(request.clone())?
                    } else if let RepositoryMaterializationKind::GeneratedFilesystemEffects(
                        realization,
                    ) = &request.kind
                    {
                        let materializer = &self.runtime.repository_materializer;
                        let session = self.repository_session;
                        let materialized = self
                            .filesystem_progress
                            .finish(
                                realization,
                                self.lease.0,
                                &|| materializer.session_is_active(session),
                                self.runtime.source_scope(),
                            )
                            .map_err(NativeDemandSessionError::RepositoryFilesystem)?;
                        materializer
                            .materialize_completed_archive(
                                session,
                                request.clone(),
                                self.inputs.generations.repository,
                                self.runtime.source_scope(),
                                materialized,
                            )
                            .map_err(NativeDemandSessionError::Repository)?
                    } else if locked
                        && matches!(request.kind, RepositoryMaterializationKind::Immutable)
                    {
                        if !self.owns_command_scope {
                            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
                        }
                        self.runtime
                            .repository_materializer
                            .materialize_native_offline_with_distdirs(
                                self.repository_session,
                                request.clone(),
                                self.inputs.generations.repository,
                                &self.runtime.runtime,
                                self.extension_discovery_scope()?,
                                &self.inputs.request.archive_distdirs,
                            )
                            .map_err(NativeDemandSessionError::Repository)?
                    } else {
                        self.runtime
                            .repository_materializer
                            .materialize_native_with_runtime_and_distdirs(
                                self.repository_session,
                                request.clone(),
                                self.inputs.generations.repository,
                                &self.runtime.runtime,
                                self.runtime.source_scope(),
                                &self.inputs.request.archive_distdirs,
                            )
                            .map_err(NativeDemandSessionError::Repository)?
                    };
                self.check_source_scope()?;
                self.reusable_requests.shift_remove(&request.id);
                self.issued_requests.insert(request.id.clone(), request);
            }
            finish_probe_phase!(need_phase);
            return Ok(NativeDemandProgress::Repositories);
        }

        if let Some(progress) = self.progress_repository_environment(needs)? {
            return Ok(progress);
        }

        if !needs.selected_extension_downloads().is_empty() {
            let expected =
                NormalizedAbsolutePath::new(self.runtime.workspace.clone()).map_err(|error| {
                    NativeDemandSessionError::Injection(anyhow::anyhow!(error.to_string()))
                })?;
            let mut requests = needs
                .selected_extension_downloads()
                .values()
                .cloned()
                .collect::<Vec<_>>();
            requests
                .sort_by(|left, right| left.owner().unique_name().cmp(right.owner().unique_name()));
            let mut advanced = false;
            for request in requests {
                if request.workspace() != &expected {
                    return Err(NativeDemandSessionError::ForeignDownloadWorkspace {
                        expected,
                        actual: request.workspace().clone(),
                    });
                }
                let owner = request.owner();
                match self.issued_downloads.get(owner) {
                    Some(issued) if issued != &request => {
                        return Err(NativeDemandSessionError::DownloadRequestConflict(
                            owner.unique_name().clone(),
                        ));
                    }
                    Some(_) => continue,
                    None => {}
                }
                if self
                    .download_results
                    .get(owner)
                    .is_some_and(|known| known.request() == &request)
                {
                    continue;
                }
                let verified = super::repository_archive_http::capture_selected_extension_artifact(
                    request.clone(),
                    &self.runtime.scratch_resources,
                    &self.runtime.runtime,
                    &|| {
                        self.runtime
                            .repository_materializer
                            .session_is_active(self.repository_session)
                    },
                    self.command_source_scope(),
                    &self.inputs.request.archive_distdirs,
                )
                .map_err(NativeDemandSessionError::DownloadCapture)?;
                self.check_source_scope()?;
                self.download_results
                    .insert(owner.clone(), verified);
                self.issued_downloads.insert(owner.clone(), request);
                advanced = true;
            }
            return if advanced {
                Ok(NativeDemandProgress::Downloads)
            } else {
                Err(NativeDemandSessionError::DownloadInternalNonProgress)
            };
        }

        if let Some(progress) =
            self.progress_path_observations(needs, PathObservationRound::Ordinary)?
        {
            return Ok(progress);
        }

        if !needs.repository_filesystem_operations().is_empty() {
            let mut requests = needs
                .repository_filesystem_operations()
                .values()
                .cloned()
                .collect::<Vec<_>>();
            requests.sort_by(|left, right| {
                left.id()
                    .owner()
                    .unique_name()
                    .cmp(right.id().owner().unique_name())
                    .then_with(|| left.id().ordinal().cmp(&right.id().ordinal()))
                    .then_with(|| left.id().call_index().cmp(&right.id().call_index()))
            });
            let mut advanced = false;
            for request in requests {
                if let Some(known) = self.filesystem_transcript.find(request.id()) {
                    if known.request() != request.as_ref() {
                        return Err(NativeDemandSessionError::ArchiveInternalNonProgress);
                    }
                    continue;
                }
                if request.id().call_index()
                    != self
                        .filesystem_transcript
                        .records_for(request.id().owner(), request.id().ordinal())
                        .count()
                    || self.filesystem_transcript.records().len()
                        >= slug_bzlmod_v2::REPOSITORY_FILESYSTEM_MAX_CALLS
                {
                    return Err(NativeDemandSessionError::ArchiveInternalNonProgress);
                }
                let materializer = &self.runtime.repository_materializer;
                let session = self.repository_session;
                let result = self
                    .filesystem_progress
                    .complete_call(
                        &request,
                        &self.runtime.runtime,
                        &|| materializer.session_is_active(session),
                        self.runtime.source_scope(),
                        &self.inputs.request.archive_distdirs,
                    )
                    .map_err(NativeDemandSessionError::RepositoryFilesystem)?;
                self.filesystem_transcript = self
                    .filesystem_transcript
                    .append(RepositoryFilesystemRecord::new(request, result))
                    .map_err(NativeDemandSessionError::ArchiveTranscript)?;
                self.check_source_scope()?;
                advanced = true;
            }
            return if advanced {
                Ok(NativeDemandProgress::Archives)
            } else {
                Err(NativeDemandSessionError::ArchiveInternalNonProgress)
            };
        }

        Err(NativeDemandSessionError::PathInternalNonProgress)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn has_fresh_path_observations(&self, needs: &slug_bzlmod_v2::SourcePreparationNeeds) -> bool {
        needs.path_observations().is_some_and(|paths| {
            paths
                .demands()
                .iter()
                .any(|demand| self.path_observations.get(demand).is_none())
        })
    }

    fn progress_checkpoint_observations(
        &mut self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
    ) -> Result<NativeDemandProgress, NativeDemandSessionError> {
        if !self.is_ordinary_extension_command() || !needs.allows_checkpoint_observation_retry() {
            return Err(NativeDemandSessionError::SelectedExtensionProcessRefused);
        }
        self.extension_discovery_scope()?;
        self.validate_source_progress(needs)?;
        if let Some(progress) = self.progress_repository_environment(needs)? {
            return Ok(progress);
        }
        // Passing the full frontier prevents anchored read lookahead across the
        // process barrier. Only the issued path observations are serviced.
        self.progress_path_observations(needs, PathObservationRound::Ordinary)?
            .ok_or(NativeDemandSessionError::PathInternalNonProgress)
    }

    fn progress_repository_environment(
        &mut self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
    ) -> Result<Option<NativeDemandProgress>, NativeDemandSessionError> {
        let Some(environment_need) = needs.repository_environment() else {
            return Ok(None);
        };
        begin_probe_phase!(need_phase, self.runtime, NeedEnvironment);
        let expected =
            NormalizedAbsolutePath::new(self.runtime.workspace.clone()).map_err(|error| {
                NativeDemandSessionError::Injection(anyhow::anyhow!(error.to_string()))
            })?;
        if environment_need.workspace() != &expected {
            return Err(NativeDemandSessionError::ForeignEnvironmentWorkspace {
                expected,
                actual: environment_need.workspace().clone(),
            });
        }
        if environment_need
            .names()
            .difference(&self.repository_environment_frontier)
            .next()
            .is_none()
        {
            return Err(NativeDemandSessionError::EnvironmentInternalNonProgress);
        }
        self.repository_environment_frontier = self
            .repository_environment_frontier
            .union(environment_need.names());
        self.repository_environment_cells_committed = false;
        finish_probe_phase!(need_phase);
        Ok(Some(NativeDemandProgress::Environment))
    }

    fn progress_path_observations(
        &mut self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
        _round: PathObservationRound,
    ) -> Result<Option<NativeDemandProgress>, NativeDemandSessionError> {
        let Some(path_needs) = needs.path_observations() else {
            return Ok(None);
        };
        #[cfg(test)]
        self.runtime
            .native_demand_sessions
            .mark_workspace_stage("path_observation");
        begin_probe_phase!(need_phase, self.runtime, NeedPath);
        let new_demands = path_needs
            .demands()
            .iter()
            .filter(|demand| self.path_observations.get(demand).is_none())
            .cloned()
            .collect::<Vec<_>>();
        if new_demands.is_empty() {
            if needs.repository_filesystem_operations().is_empty() {
                return Err(NativeDemandSessionError::PathInternalNonProgress);
            }
            finish_probe_phase!(need_phase);
            return Ok(None);
        }
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if matches!(_round, PathObservationRound::Ordinary)
            && let Some(paths) = needs.only_path_observations()
            && let Some(pair) = anchored_file_reads::try_checkout_leaf(self, paths, &new_demands)
        {
            match self.publish_path_observations(&pair.observations) {
                Ok(()) => {
                    finish_probe_phase!(need_phase);
                    return Ok(Some(NativeDemandProgress::Paths));
                }
                Err(NativeDemandSessionError::PathEpoch(
                    slug_workspace_v2::PathObservationEpochError::ConflictingDemand(demand),
                )) if demand.namespace() == slug_workspace_v2::PathObservationNamespace::Host
                    && demand.operation() == slug_workspace_v2::PathObservationOperation::FileBytes
                    && pair.observations.get(&demand).is_some() =>
                {
                    // ConflictingDemand leaves the epoch and ledger unchanged.
                    // Retry just the issued demand after dropping the pair.
                }
                Err(error) => return Err(error),
            }
        }
        let observed = input_image_bridge::observe_command_paths(self, new_demands)?;
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let observed = {
            let staged = matches!(_round, PathObservationRound::ValidatedWorkspaceFrontier);
            #[cfg(all(test, feature = "native-probe-observer"))]
            let initial_facts = observed.observations().len();
            let observed = if staged || needs.only_path_observations().is_some() {
                anchored_file_reads::extend(self, path_needs, observed)?
            } else {
                observed
            };
            #[cfg(all(test, feature = "native-probe-observer"))]
            if staged && let Some(observer) = &self.runtime.probe_observer {
                observer.record_staged_path_round(observed.observations().len() - initial_facts);
            }
            observed
        };
        self.publish_path_observations(&observed)?;
        finish_probe_phase!(need_phase);
        Ok(Some(NativeDemandProgress::Paths))
    }

    fn publish_path_observations(
        &mut self,
        observed: &PathObservationEpoch,
    ) -> Result<(), NativeDemandSessionError> {
        self.check_source_scope()?;
        self.path_input_ledger
            .append_observations(&mut self.path_observations, observed)
            .map_err(NativeDemandSessionError::PathEpoch)
    }

    fn associate_terminal_observations(
        &mut self,
        terminal: &PathObservationEpoch,
    ) -> Result<(), NativeDemandSessionError> {
        self.path_observations =
            associate_terminal_observation_epoch(terminal, &self.path_observations)?;
        Ok(())
    }

    fn retire_extension_replay_memo(&mut self) {
        if let Some(memo) = self.extension_replay_memo.take() {
            memo.retire();
        }
    }

    fn discard_in_place(&mut self) -> Result<(), NativeDemandSessionError> {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let _ = self.close_registry_epoch();
        self.cancel_owned_command_scope();
        let idle = self.wait_command_idle();
        self.retire_extension_replay_memo();
        idle?;
        // Process cancellation may have returned while its owning worker is
        // still proving namespace death. Never restore/discard/close early.
        self.retire_general_workspace()?;
        #[cfg(test)]
        if self
            .runtime
            .native_demand_sessions
            .take_restoration_failure(self.lease)?
        {
            return Err(NativeDemandSessionError::Restoration(anyhow::anyhow!(
                "forced restoration failure"
            )));
        }
        let prior = self.prior.clone();
        let command_scope = self.command_scope.clone();
        self.runtime
            .runtime
            .block_on(repository_workspace_driver::command_source_cleanup(
                command_scope.as_ref(),
                async {
                    let workspace = self.runtime.repository_materializer.workspace();
                    let mut data = self
                        .runtime
                        .user_computation_data_with_repository_host_inputs(
                            None,
                            prior.inputs.request.repository_environment.clone(),
                            prior.repository_environment_frontier.clone(),
                        )
                        .map_err(|error| {
                            NativeDemandSessionError::Restoration(anyhow::anyhow!(
                                error.to_string()
                            ))
                        })?;
                    install_selected_extension_download_transaction(
                        &mut data,
                        workspace,
                        &prior.download_results,
                    )
                    .map_err(NativeDemandSessionError::Restoration)?;
                    runtime_sources::install_declaration_transaction(
                        &mut data,
                        self.runtime,
                        prior.inputs.request.runtime_sources.as_ref(),
                    )
                    .map_err(NativeDemandSessionError::Restoration)?;
                    guest_namespace::install_transaction(
                        &mut data,
                        self.runtime,
                        prior.inputs.request.guest_namespace,
                    )
                    .map_err(NativeDemandSessionError::Restoration)?;
                    let mut updater = self.runtime.dice.updater_with_data(data);
                    inject_native_demand_snapshot(
                        &mut updater,
                        self.runtime,
                        &prior.inputs,
                        None,
                        prior.repository_results,
                        &self.materialization_input_ledger,
                        materialization_inputs::MaterializationInputUpdate::Full,
                        Some((
                            &prior.repository_environment_frontier,
                            &self.repository_environment_frontier,
                        )),
                    )
                    .map_err(NativeDemandSessionError::Restoration)?;
                    self.path_input_ledger
                        .inject(&mut updater, &prior.path_observations)
                        .context("restoring exact path inputs")
                        .map_err(NativeDemandSessionError::Restoration)?;
                    inject_selected_extension_downloads(
                        &mut updater,
                        workspace,
                        &prior.download_results,
                        &self.download_results,
                    )
                    .map_err(NativeDemandSessionError::Restoration)?;
                    if let Some(state) = &self.scratch_metadata {
                        state.inject(&mut updater, true)?;
                    }
                    self.inject_selected_extension_process(&mut updater, false)
                        .map_err(NativeDemandSessionError::Restoration)?;
                    inject_repository_filesystem_epoch(
                        &mut updater,
                        workspace,
                        RepositoryFilesystemEpoch::revoked(),
                    )
                    .map_err(NativeDemandSessionError::Restoration)?;
                    inject_repository_execute_epoch(
                        &mut updater,
                        workspace,
                        RepositoryExecuteEpoch::revoked(),
                    )
                    .map_err(NativeDemandSessionError::Restoration)?;
                    self.workspace_input_ledger
                        .inject(
                            &mut updater,
                            workspace,
                            &slug_bzlmod_v2::RepositoryWorkspaceEpoch::revoked(),
                        )
                        .map_err(NativeDemandSessionError::Restoration)?;
                    inject_repository_source_snapshot_epoch(
                        &mut updater,
                        workspace,
                        Arc::new(slug_bzlmod_v2::RepositorySourceSnapshotEpoch::revoked()),
                    )
                    .map_err(NativeDemandSessionError::Restoration)?;
                    #[allow(unused_mut)]
                    let mut transaction = self.runtime.request_revision.commit(updater).await;
                    #[cfg(test)]
                    {
                        self.restoration_host_inputs = Some(
                            transaction
                                .compute(&RepositoryHostRestorationProbeKey(self.lease.0))
                                .await
                                .map_err(|error| {
                                    NativeDemandSessionError::Restoration(anyhow::anyhow!(
                                        error.to_string()
                                    ))
                                })?,
                        );
                    }
                    drop(transaction);
                    self.runtime.dice.wait_for_idle().await;
                    Ok::<_, NativeDemandSessionError>(())
                },
            ))?;
        self.runtime
            .repository_materializer
            .discard(self.repository_session)
            .map_err(NativeDemandSessionError::Repository)?;
        self.runtime.native_demand_sessions.close(self.lease)
    }

    fn selected_snapshot(
        &self,
        selected: SelectedWorkspaceDemands,
    ) -> Result<
        (
            AcceptedNativeDemandSnapshot,
            super::repository_io::RepositoryAcceptanceValidation,
        ),
        NativeDemandSessionError,
    > {
        #[cfg(test)]
        self.runtime
            .native_demand_sessions
            .mark_workspace_stage("selection");
        let source_epoch = self.current_source_snapshot_epoch();
        #[allow(unused_mut)]
        let mut path_count = None;
        #[cfg(target_os = "linux")]
        let mut command_paths_credit: Option<
            super::repository_physical_root::ResourceCredit,
        > = None;
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let mut path_merge_credit = None;
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if source_epoch
            .states()
            .is_some_and(|states| !states.is_empty())
        {
            let owner = self.workspace_progress.as_ref().ok_or_else(|| {
                NativeDemandSessionError::Computation(anyhow::anyhow!(
                    "source selection lacks command owner"
                ))
            })?;
            let overflow = || {
                NativeDemandSessionError::Computation(anyhow::anyhow!(
                    "source selection storage overflow"
                ))
            };
            let merge_bytes = SelectionPaths::storage_bytes(&selected).ok_or_else(overflow)?;
            path_merge_credit = Some(owner.source_selection_credit(merge_bytes)?);
            // Source partition changes reuse eligibility without changing the demand union.
            let unique_paths = SelectionPaths::new(&selected).count();
            path_count = Some(unique_paths);
            let sizing = selected
                .source_selection_sizing(&source_epoch)
                .ok_or_else(overflow)?;
            let snapshot_peak = source_snapshot_selection_peak(
                sizing.retained_upper,
                unique_paths,
                sizing.validation_scope_count,
                sizing.validation_path_count,
                selection_download_map_bytes(&selected).ok_or_else(overflow)?,
            )
            .ok_or_else(overflow)?;
            // Partition buffers retire before the snapshot tables are built.
            let bytes = sizing.partition_peak.max(snapshot_peak);
            command_paths_credit = Some(owner.source_selection_credit(bytes).map_err(|error| {
                error.with_source_selection_census(SourceSelectionCensus {
                    paths: sizing.path_count,
                    unique_paths,
                    validation_scopes: sizing.validation_scope_count,
                    validation_paths: sizing.validation_path_count,
                    partition_peak: sizing.partition_peak,
                    retained_upper: sizing.retained_upper,
                    snapshot_peak,
                    prior_credit_bytes: self
                        .prior
                        ._command_paths_credit
                        .as_ref()
                        .map_or(0, |credit| credit.charged_bytes()),
                    current_rows: self.path_observations.observations().len(),
                })
            })?);
        }
        let selected = selected.partition_command_sources(&source_epoch);
        let repository_results = self
            .runtime
            .repository_materializer
            .selected_epoch(self.repository_session, selected.repository_requests())
            .map_err(NativeDemandSessionError::Repository)?;
        let path_count = path_count.unwrap_or_else(|| SelectionPaths::new(&selected).count());
        let path_observations =
            select_path_observations(&selected, &self.path_observations, path_count)?;
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        drop(path_merge_credit);
        #[allow(unused_mut)]
        let mut validation = super::repository_io::RepositoryAcceptanceValidation::from(
            select_repository_validation(&selected, &path_observations)?,
        );
        let mut download_results =
            SelectedDownloadResults::with_capacity(selected.download_requests().len());
        for request in selected.download_requests() {
            let owner = request.owner();
            let verified = self
                .download_results
                .get(owner)
                .filter(|verified| verified.request() == request)
                .ok_or_else(|| {
                    NativeDemandSessionError::MissingSelectedDownload(owner.unique_name().clone())
                })?;
            download_results.insert(owner.clone(), verified.clone());
        }
        #[cfg(target_os = "linux")]
        let command_paths_credit = if let Some(credit) = command_paths_credit.as_mut() {
            let bounds_error = || {
                NativeDemandSessionError::Computation(anyhow::anyhow!(
                    "retained source selection exceeds its preflight reservation"
                ))
            };
            let (validation_bytes, reusable_bytes) =
                selection_validation_retained_bytes(&validation.rows).ok_or_else(bounds_error)?;
            let path_bytes =
                retained_source_selection_bytes(&selected, path_observations.observations().len())
                    .ok_or_else(bounds_error)?;
            let bytes = path_bytes
                .checked_add(validation_bytes)
                .ok_or_else(bounds_error)?;
            credit
                .shrink_retained_to(bytes)
                .map_err(|_| bounds_error())?;
            let validation_credit = validation.construction_credit.insert(
                credit
                    .split_retained_bytes(validation_bytes)
                    .map_err(|_| bounds_error())?,
            );
            let paths = Arc::new(
                credit
                    .split_retained_bytes(path_bytes)
                    .map_err(|_| bounds_error())?,
            );
            if reusable_bytes != 0 {
                let reusable_credit =
                    Arc::new(super::repository_io::RepositoryReusableValidationCredit {
                        _rows: validation_credit
                            .try_split_off(reusable_bytes)
                            .map_err(|_| bounds_error())?,
                        _paths: paths.clone(),
                    });
                for row in &mut validation.rows {
                    if row.reusable_after_acceptance() {
                        row.retain_selection_credit(reusable_credit.clone());
                    }
                }
            }
            Some(paths)
        } else {
            None
        };
        Ok((
            AcceptedNativeDemandSnapshot {
                inputs: self.inputs.clone(),
                repository_results,
                path_observations,
                repository_environment_frontier: self.repository_environment_frontier.clone(),
                download_results,
                selected,
                events: self.prior.events.dupe(),
                #[cfg(target_os = "linux")]
                _command_paths_credit: command_paths_credit,
            },
            validation,
        ))
    }
}

type SelectionObservationMap = SmallMap<PathObservationDemand, Arc<PathObservationResult>>;
type SelectionValidationRow = (PathObservationDemand, PathObservationResult);
type SelectionPathHead<'a> = Reverse<(
    &'a PathObservationDemand,
    usize,
    &'a [PathObservationDemand],
)>;

/// Merge the canonical path slices with one cursor per slice, skipping duplicates.
struct SelectionPaths<'a> {
    heads: BinaryHeap<SelectionPathHead<'a>>,
    previous: Option<&'a PathObservationDemand>,
}

impl<'a> SelectionPaths<'a> {
    fn slice_count(selected: &SelectedWorkspaceDemands) -> usize {
        // Each validation row plus the unscoped and command-only slices.
        selected.repository_validations().len() + 2
    }

    #[cfg(any(
        test,
        all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )
    ))]
    fn storage_bytes(selected: &SelectedWorkspaceDemands) -> Option<usize> {
        Self::slice_count(selected).checked_mul(std::mem::size_of::<SelectionPathHead<'_>>())
    }

    fn new(selected: &'a SelectedWorkspaceDemands) -> Self {
        let slices = std::iter::once(selected.unscoped_paths())
            .chain(std::iter::once(selected.command_paths()))
            .chain(
                selected
                    .repository_validations()
                    .iter()
                    .map(|row| row.paths()),
            );
        let mut heads = Vec::with_capacity(Self::slice_count(selected));
        heads.extend(slices.enumerate().filter_map(|(index, slice)| {
            debug_assert!(slice.is_sorted());
            let (head, tail) = slice.split_first()?;
            // The unique slice index breaks ties without comparing the tails.
            Some(Reverse((head, index, tail)))
        }));
        Self {
            heads: BinaryHeap::from(heads),
            previous: None,
        }
    }
}

impl<'a> Iterator for SelectionPaths<'a> {
    type Item = &'a PathObservationDemand;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(Reverse((demand, index, tail))) = self.heads.pop() {
            if let Some((next, tail)) = tail.split_first() {
                self.heads.push(Reverse((next, index, tail)));
            }
            if self.previous != Some(demand) {
                self.previous = Some(demand);
                return Some(demand);
            }
        }
        None
    }
}

struct SelectionValidationGroup<'a> {
    request: &'a Arc<RepositoryMaterializationRequest>,
    count: usize,
    observations: Vec<SelectionValidationRow>,
}

type SelectionValidationGroups<'a> =
    SmallMap<&'a RepositoryMaterializationRequestId, SelectionValidationGroup<'a>>;

fn select_path_observations(
    selected: &SelectedWorkspaceDemands,
    current: &PathObservationEpoch,
    path_count: usize,
) -> Result<PathObservationEpoch, NativeDemandSessionError> {
    let mut observations = SelectionObservationMap::with_capacity(path_count);
    for demand in SelectionPaths::new(selected) {
        let result = current
            .get(demand)
            .ok_or_else(|| NativeDemandSessionError::MissingSelectedPath(demand.clone()))?;
        observations.insert_hashed_unique_unchecked(Hashed::new(demand.clone()), result.dupe());
    }
    debug_assert_eq!(observations.len(), path_count);
    PathObservationEpoch::from_presorted_shared(SortedMap::from_presorted(observations))
        .map_err(NativeDemandSessionError::PathEpoch)
}

fn select_repository_validation(
    selected: &SelectedWorkspaceDemands,
    observations: &PathObservationEpoch,
) -> Result<Vec<super::repository_io::RepositoryValidation>, NativeDemandSessionError> {
    let scopes = selected.repository_validations();
    let mut grouped = SelectionValidationGroups::with_capacity(scopes.len());
    for scope in scopes {
        let request = scope.request();
        let group = grouped
            .entry(&request.id)
            .or_insert_with(|| SelectionValidationGroup {
                request,
                count: 0,
                observations: Vec::new(),
            });
        if group.request != request {
            return Err(NativeDemandSessionError::ConflictingRepository(
                request.id.canonical_repo.clone(),
            ));
        }
        group.count = group
            .count
            .checked_add(scope.paths().len())
            .ok_or_else(|| {
                NativeDemandSessionError::Computation(anyhow::anyhow!(
                    "repository validation row count overflow"
                ))
            })?;
    }
    for group in grouped.values_mut() {
        group.observations = Vec::with_capacity(group.count);
    }
    for scope in scopes {
        let group = grouped
            .get_mut(&scope.request().id)
            .expect("validation group counted above");
        for demand in scope.paths() {
            let result = observations
                .get(demand)
                .ok_or_else(|| NativeDemandSessionError::MissingSelectedPath(demand.clone()))?;
            group
                .observations
                .push((demand.clone(), result.as_ref().clone()));
        }
    }
    let mut validation = Vec::with_capacity(grouped.len());
    for (_, group) in grouped {
        let mut observations = group.observations;
        observations.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        // Equal demands borrow the same current result.
        observations.dedup_by(|left, right| left.0 == right.0);
        validation.push(super::repository_io::RepositoryValidation::new(
            group.request.clone(),
            observations,
        ));
    }
    Ok(validation)
}

#[cfg(target_os = "linux")]
fn selection_download_map_bytes(selected: &SelectedWorkspaceDemands) -> Option<usize> {
    SelectedDownloadResults::storage_bytes_for_capacity(selected.download_requests().len())
}

#[cfg(target_os = "linux")]
fn selection_observation_storage_bytes(count: usize) -> Option<usize> {
    let cells = count.checked_mul(
        std::mem::size_of::<PathObservationResult>()
            + 2 * std::mem::size_of::<usize>()
            + std::mem::align_of::<PathObservationResult>(),
    )?;
    SelectionObservationMap::storage_bytes_for_capacity(count)?.checked_add(cells)
}

#[cfg(target_os = "linux")]
fn selection_validation_headers_bytes(count: usize) -> Option<usize> {
    count.checked_mul(
        std::mem::size_of::<super::repository_io::RepositoryValidation>()
            + 2 * std::mem::size_of::<usize>()
            + std::mem::align_of::<SelectionValidationRow>(),
    )
}

#[cfg(target_os = "linux")]
fn source_snapshot_selection_peak(
    retained_selected: usize,
    paths: usize,
    scopes: usize,
    validation_paths: usize,
    downloads: usize,
) -> Option<usize> {
    let rows = validation_paths.checked_mul(std::mem::size_of::<SelectionValidationRow>())?;
    let control = if scopes != 0 {
        SELECTION_REUSABLE_CREDIT_BYTES
    } else {
        0
    };
    let validation = selection_validation_headers_bytes(scopes)?
        .checked_add(rows)?
        .checked_add(control)?;
    // Validation's Vec buffers overlap their final Arc slices. Downloads follow validation.
    let grouping = SelectionValidationGroups::storage_bytes_for_capacity(scopes)?
        .checked_add(rows)?
        .checked_add(validation)?;
    let phase_peak = grouping.max(validation.checked_add(downloads)?);
    retained_selected
        .checked_add(selection_observation_storage_bytes(paths)?)?
        .checked_add(phase_peak)?
        .checked_add(4096)
}

#[cfg(target_os = "linux")]
const SELECTION_REUSABLE_CREDIT_BYTES: usize = std::mem::size_of::<
    super::repository_io::RepositoryReusableValidationCredit,
>() + 2 * std::mem::size_of::<usize>()
    + std::mem::align_of::<super::repository_io::RepositoryReusableValidationCredit>();

#[cfg(target_os = "linux")]
fn selection_validation_retained_bytes(
    validation: &Vec<super::repository_io::RepositoryValidation>,
) -> Option<(usize, usize)> {
    let vector_bytes = validation.capacity().checked_mul(std::mem::size_of::<
        super::repository_io::RepositoryValidation,
    >())?;
    let slice_header =
        2 * std::mem::size_of::<usize>() + std::mem::align_of::<SelectionValidationRow>();
    let (slices, reusable) =
        validation
            .iter()
            .try_fold((0usize, 0usize), |(slices, reusable), row| {
                let bytes = row
                    .observations()
                    .len()
                    .checked_mul(std::mem::size_of::<SelectionValidationRow>())?
                    .checked_add(slice_header)?;
                let reusable = if row.reusable_after_acceptance() {
                    reusable.checked_add(bytes)?
                } else {
                    reusable
                };
                Some((slices.checked_add(bytes)?, reusable))
            })?;
    let control = if reusable != 0 {
        SELECTION_REUSABLE_CREDIT_BYTES
    } else {
        0
    };
    Some((
        vector_bytes.checked_add(slices)?.checked_add(control)?,
        reusable.checked_add(control)?,
    ))
}

#[cfg(target_os = "linux")]
fn retained_source_selection_bytes(
    selected: &SelectedWorkspaceDemands,
    observations: usize,
) -> Option<usize> {
    selected
        .retained_source_selection_storage_bytes()?
        .checked_add(selection_observation_storage_bytes(observations)?)?
        .checked_add(selection_download_map_bytes(selected)?)?
        .checked_add(4096)
}

fn associate_terminal_observation_epoch(
    terminal: &PathObservationEpoch,
    command: &PathObservationEpoch,
) -> Result<PathObservationEpoch, NativeDemandSessionError> {
    terminal
        .try_union(command)
        .map_err(NativeDemandSessionError::PathEpoch)
}

#[cfg(test)]
fn validate_observed_terminal(
    observed: &PathObservationEpoch,
    selected: &AcceptedNativeDemandSnapshot,
) -> Result<(), NativeDemandSessionError> {
    validate_observed_terminal_with_association(
        observed,
        selected,
        ObservedSelectionAssociation::StrictPathOnly,
    )
}

fn validate_observed_terminal_with_association(
    observed: &PathObservationEpoch,
    selected: &AcceptedNativeDemandSnapshot,
    association: ObservedSelectionAssociation,
) -> Result<(), NativeDemandSessionError> {
    if matches!(association, ObservedSelectionAssociation::StrictPathOnly) {
        if !selected.selected.repository_requests().is_empty() {
            return Err(NativeDemandSessionError::ObservedTerminal(
                ObservedTerminalMismatch::RepositoryRequests,
            ));
        }
        if !selected.selected.repository_validations().is_empty() {
            return Err(NativeDemandSessionError::ObservedTerminal(
                ObservedTerminalMismatch::RepositoryValidations,
            ));
        }
    }
    let observed = observed.observations();
    let selected = selected.path_observations.observations();
    if matches!(
        association,
        ObservedSelectionAssociation::SelectedDependencySuperset
    ) {
        for (observed_demand, observed_result) in observed {
            let Some(selected_result) = selected.get(observed_demand) else {
                return Err(NativeDemandSessionError::ObservedTerminal(
                    ObservedTerminalMismatch::Demand,
                ));
            };
            if observed_result.as_ref() != selected_result.as_ref() {
                return Err(NativeDemandSessionError::ObservedTerminal(
                    ObservedTerminalMismatch::Value,
                ));
            }
            if !Arc::ptr_eq(observed_result, selected_result) {
                return Err(NativeDemandSessionError::ObservedTerminal(
                    ObservedTerminalMismatch::ResultArc,
                ));
            }
        }
        return Ok(());
    }
    if observed.len() != selected.len() {
        return Err(NativeDemandSessionError::ObservedTerminal(
            ObservedTerminalMismatch::Length,
        ));
    }
    for ((observed_demand, observed_result), (selected_demand, selected_result)) in
        observed.iter().zip(selected.iter())
    {
        if observed_demand != selected_demand {
            return Err(NativeDemandSessionError::ObservedTerminal(
                ObservedTerminalMismatch::Demand,
            ));
        }
        if observed_result.as_ref() != selected_result.as_ref() {
            return Err(NativeDemandSessionError::ObservedTerminal(
                ObservedTerminalMismatch::Value,
            ));
        }
        if !Arc::ptr_eq(observed_result, selected_result) {
            return Err(NativeDemandSessionError::ObservedTerminal(
                ObservedTerminalMismatch::ResultArc,
            ));
        }
    }
    Ok(())
}

fn preserve_equal_observation_arcs(
    prior: &PathObservationEpoch,
    observed: &PathObservationEpoch,
) -> PathObservationEpoch {
    PathObservationEpoch::from_shared(observed.observations().iter().map(|(demand, result)| {
        let result = prior
            .get(demand)
            .filter(|prior| prior.as_ref() == result.as_ref())
            .unwrap_or(result);
        (demand.dupe(), result.dupe())
    }))
    .expect("a valid observed epoch remains valid when equal result Arcs are reused")
}

#[allow(dead_code)]
impl<'a> NativeDemandAbortGuard<'a> {
    fn new(command: NativeDemandCommand<'a>) -> Self {
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let qualification_graph = command
            .command_scope
            .as_ref()
            .filter(|scope| scope.reports_qualification_graph())
            .map(|scope| QualificationGraphProgress {
                loading_query_work: scope
                    .reports_loading_query_work()
                    .then(|| Arc::new(slug_loading_v2::LoadingQueryWork::default())),
                ..QualificationGraphProgress::default()
            });
        #[cfg(not(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )))]
        let qualification_graph = None;
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let action_source_lookahead = (command.owns_command_scope
            && command
                .command_scope
                .as_ref()
                .is_some_and(|scope| scope.allows_action_source_lookahead()))
        .then(|| Arc::new(action_chain_staging::ActionSourceLookahead::default()));
        Self {
            command: Some(command),
            attempt: None,
            phase: NativeDemandAbortPhase::Restorable,
            qualification_graph,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            action_source_lookahead,
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            used_action_source_lookahead: false,
            #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
            query_paths: QueryPathProgress::default(),
            #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
            query_path_budget: None,
        }
    }

    fn command(&self) -> &NativeDemandCommand<'a> {
        self.command
            .as_ref()
            .expect("an armed native-demand guard owns its command")
    }

    fn begin_attempt(&mut self) -> Result<(), NativeDemandSessionError> {
        assert!(
            self.attempt.is_none(),
            "a native-demand guard begins only one live attempt"
        );
        self.attempt = Some(self.command().begin_attempt()?);
        Ok(())
    }

    fn attempt_user_computation_data(
        &self,
    ) -> Result<UserComputationData, NativeDemandSessionError> {
        #[allow(unused_mut)]
        let mut data = self.command().attempt_user_computation_data(
            self.attempt
                .as_ref()
                .expect("native-demand attempt is live"),
        )?;
        if let Some(work) = self
            .qualification_graph
            .as_ref()
            .and_then(|graph| graph.loading_query_work.as_ref())
        {
            data.data.set(work.clone());
        }
        #[cfg(feature = "installed-cquery-diagnostic")]
        if let Some(graph) = &self.qualification_graph {
            data.data.set(graph.action_staging.clone());
        }
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        if let Some(frame) = self.action_source_lookahead_frame() {
            data.data.set(frame);
        }
        Ok(data)
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn action_source_lookahead_frame(
        &self,
    ) -> Option<action_chain_staging::ActionSourceLookaheadFrame> {
        let store = self.action_source_lookahead.as_ref()?;
        let scope = self.command().command_scope.as_ref()?;
        if !scope.allows_action_source_lookahead() {
            return None;
        }
        Some(action_chain_staging::ActionSourceLookaheadFrame::new(
            store.clone(),
            scope.clone(),
        ))
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn clear_action_source_lookahead(&self) {
        if let Some(store) = &self.action_source_lookahead {
            store.clear();
        }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn query_path_attempt(&mut self, ordinal: usize) -> Option<QueryPathAttempt> {
        let QueryPathProgress::Active(frame) = &self.query_paths else {
            return None;
        };
        let command = self.command();
        if !command.command_scope.as_ref().is_some_and(|scope| {
            std::sync::Weak::ptr_eq(&frame.scope, &Arc::downgrade(scope))
                && scope.check().is_ok()
        }) {
            self.query_paths = QueryPathProgress::Spent;
            return None;
        }
        Some(QueryPathAttempt {
            id: QueryPathAttemptId(command.lease.0, ordinal),
            frame: Arc::downgrade(frame),
        })
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn progress_query_paths(
        &mut self,
        root: &impl NativeCommandRoot,
        progress: NativeDemandProgress,
        appended: bool,
        writer_advanced: bool,
    ) {
        if matches!(progress, NativeDemandProgress::Workspaces) && writer_advanced {
            self.query_path_budget = None;
            self.query_paths = QueryPathProgress::Available;
        } else if matches!(progress, NativeDemandProgress::Repositories) {
            self.query_paths = QueryPathProgress::Available;
        } else if !appended {
            if matches!(&self.query_paths, QueryPathProgress::Active(_)) {
                self.query_paths = QueryPathProgress::Spent;
            }
        } else if matches!(&self.query_paths, QueryPathProgress::Available)
            && let Some(root) = root.query_path_root()
        {
            self.query_paths = match self.new_query_path_frame(root) {
                Some(frame) => {
                    self.query_path_budget = None;
                    QueryPathProgress::Active(frame)
                }
                None => QueryPathProgress::Spent,
            };
        }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    fn new_query_path_frame(
        &self,
        root: &RootQueryCommandObservationKey,
    ) -> Option<Arc<QueryPathFrame>> {
        let command = self.command();
        let scope = command.command_scope.as_ref()?;
        if !command.owns_command_scope {
            return None;
        }
        scope.check().ok()?;
        let memo = command.extension_replay_memo.as_ref()?;
        if self
            .query_path_budget
            .as_ref()
            .is_some_and(|refusal| !refusal.permits(scope, memo))
        {
            slug_loading_v2::LoadingQueryWork::cursor_disposition(
                self.qualification_graph
                    .as_ref()
                    .and_then(|graph| graph.loading_query_work.as_ref()),
                slug_loading_v2::LoadingQueryCursorDisposition::RearmBlocked,
            );
            return None;
        }
        let bytes = std::mem::size_of::<QueryPathFrame>()
            .checked_add(std::mem::size_of::<[usize; 2]>())?
            .checked_add(std::mem::align_of::<QueryPathFrame>())?;
        let credit = memo.reserve_query_path_cursor(bytes)?;
        let cursor = root.path_frontier(memo.reserve_query_path_cursor(0)?)?;
        Some(Arc::new(QueryPathFrame {
            scope: Arc::downgrade(scope),
            cursor: Mutex::new(Some(cursor)),
            _credit: credit,
        }))
    }

    fn inject_attempt(
        &self,
        updater: &mut DiceTransactionUpdater,
    ) -> Result<(), NativeDemandSessionError> {
        self.command().inject_attempt(updater)
    }

    fn seal_retry(&mut self) -> Result<(), NativeDemandSessionError> {
        self.attempt
            .as_ref()
            .expect("native-demand retry attempt is live")
            .seal_retry()?;
        self.attempt = None;
        Ok(())
    }

    fn seal_terminal(&mut self) -> Result<NativeDemandSealedAttempt, NativeDemandSessionError> {
        let attempt = self
            .attempt
            .as_ref()
            .expect("native-demand terminal attempt is live");
        let sealed = attempt.seal_terminal()?;
        self.attempt = None;
        Ok(sealed)
    }

    async fn select_prepared_inputs(
        &mut self,
        transaction: &dice::DiceTransaction,
    ) -> Result<NativeDemandTerminalSelection, NativeDemandSessionError> {
        let ordinary = self.command().is_ordinary_extension_command();
        let sealed = self.seal_terminal()?;
        if ordinary {
            // A process-free generated repository can still be local to
            // discovery. Its tool or data certificate is live evidence.
            sealed
                .select_with_completed_roots(transaction, transaction.live_context_id())
                .await
        } else {
            sealed.select(transaction).await
        }
    }

    fn seal_terminal_allowing_empty_roots(
        &mut self,
    ) -> Result<NativeDemandSealedAttempt, NativeDemandSessionError> {
        let sealed = self
            .attempt
            .as_ref()
            .expect("native-demand terminal attempt is live")
            .seal_terminal_allowing_empty_roots()?;
        self.attempt = None;
        Ok(sealed)
    }

    fn seal_terminal_allowing_unavailable_roots(
        &mut self,
    ) -> Result<NativeDemandSealedAttempt, NativeDemandSessionError> {
        let sealed = self
            .attempt
            .as_ref()
            .expect("native-demand terminal attempt is live")
            .seal_terminal_allowing_unavailable_roots()?;
        self.attempt = None;
        Ok(sealed)
    }

    fn progress(
        &mut self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
    ) -> Result<NativeDemandProgress, NativeDemandSessionError> {
        self.command
            .as_mut()
            .expect("native-demand command is armed")
            .progress(needs)
    }

    fn progress_graph_retry(
        &mut self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
    ) -> Result<NativeDemandProgress, NativeDemandSessionError> {
        self.command
            .as_mut()
            .expect("native-demand command is armed")
            .progress_inner(needs, true)
    }

    fn associate_terminal_observations(
        &mut self,
        observations: &PathObservationEpoch,
    ) -> Result<(), NativeDemandSessionError> {
        self.command
            .as_mut()
            .expect("native-demand command is armed")
            .associate_terminal_observations(observations)
    }

    fn suppress_attempt(&mut self) -> Result<(), NativeDemandSessionError> {
        let Some(attempt) = self.attempt.as_ref() else {
            return Ok(());
        };
        let result = attempt
            .tracker
            .finish_suppressed()
            .map_err(NativeDemandSessionError::Effect);
        self.attempt = None;
        result
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    fn with_replay_comparison_receipt(
        &self,
        mut original: NativeDemandSessionError,
    ) -> NativeDemandSessionError {
        use super::repository_io::ReplayComparisonBankReceipt;
        use super::repository_io::RepositorySessionError;
        use super::repository_io::RepositoryStorageStage;
        use super::repository_physical_root::NativeResourceBank;

        if let NativeDemandSessionError::Repository(RepositorySessionError::NativeStorageLimit {
            stage: RepositoryStorageStage::PhysicalObservation,
            bank: NativeResourceBank::RetainedBytes,
            replay_comparison,
            ..
        }) = &mut original
            && let Some(parked) = self
                .qualification_graph
                .as_ref()
                .and_then(|graph| graph.replay_comparison_parked)
        {
            *replay_comparison = Some(Box::new(ReplayComparisonBankReceipt {
                parked,
                failed: self.command().replay_comparison_boundary(),
            }));
        }
        original
    }

    fn abort<T>(
        &mut self,
        original: NativeDemandSessionError,
    ) -> Result<T, NativeDemandSessionError> {
        if self.phase != NativeDemandAbortPhase::Restorable {
            self.phase = NativeDemandAbortPhase::FailClosed;
            return Err(original);
        }
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let original = self.with_replay_comparison_receipt(original);
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let original = if original.source_service_cause()
            == Some(&source_service::SourceServiceError::WorkDeadline)
            && let Some(graph) = &self.qualification_graph
            && let Some((stages, attempts)) = self
                .command()
                .command_scope
                .as_ref()
                .and_then(|scope| scope.installed_cquery_progress())
        {
            let (
                (admitted, pure_hits),
                (eligible, size_refused, reserve_refused),
                certificate_hits,
                (used, peak),
                replay_work,
            ) = self
                .command()
                .extension_replay_memo
                .as_ref()
                .map(|memo| {
                    (
                        memo.counts(),
                        memo.admission_counts(),
                        memo.certificate_hits(),
                        memo.descriptor_usage(),
                        memo.observation_work(),
                    )
                })
                .unwrap_or_default();
            let need_rounds: u64 = graph.needs.into_iter().map(u64::from).sum();
            let replay_work_by_phase = [
                replay_work.evaluator,
                replay_work.frontier_merge,
                replay_work.owner_finish,
                replay_work.pure_memo,
            ]
            .map(|timing| (timing.count, timing.elapsed.as_millis()));
            let cause = if matches!(
                original,
                NativeDemandSessionError::SourceService(
                    source_service::SourceServiceError::WorkDeadline
                )
            ) {
                ""
            } else {
                " (source service refused: WorkDeadline)"
            };
            let query_work = graph
                .loading_query_work
                .as_ref()
                .map(|work| work.summary())
                .unwrap_or_default();
            let path_resume = self.command().query_path_census.as_ref()
                .map(|census| census.summary()).unwrap_or_default();
            let message = format!(
                "{original}{cause}{path_resume} after {stages} writer handoffs and {attempts} source attempts with \
                 {admitted}/{eligible} pure admissions, {pure_hits} pure reuses, \
                 {certificate_hits} certificate hits, {size_refused} size refusals and \
                 {reserve_refused} budget refusals, memo descriptor bytes used/peak={used}/{peak}, \
                 graph roots={} needs={need_rounds} complete={} failed={} phase={:?} last_need={:?} \
                 need_counts(path1/path_many/mixed_path/reserve/archive/workspace_op/snapshot/materialization/env_or_download/process/other)={:?}, \
                 phase_ms(setup/root/drain/progress/claim/terminal)={:?}{query_work}, replay_observations={}, \
                 replay_count_ms(eval/frontier_merge/owner_finish/memo)={replay_work_by_phase:?}",
                graph.roots,
                graph.complete,
                graph.failed,
                graph.phase,
                graph.last_need,
                graph.needs,
                graph.wall_millis(),
                replay_work.observations,
            );
            #[cfg(feature = "installed-cquery-diagnostic")]
            let message = format!(
                "{message}, action_stage_started_ready_total_ms_ready_ms(build/plan/sources/preflight)={:?}, provisional_source_rounds={}",
                graph.action_staging.snapshot(),
                graph.action_source_rounds,
            );
            NativeDemandSessionError::Computation(anyhow::Error::new(original).context(message))
        } else {
            original.with_retained_source_reservation_site(self.command().command_scope.as_deref())
        };
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let xz_archive_context = (|| {
            use super::repository_physical_root::PhysicalRootError;
            let NativeDemandSessionError::RepositoryWorkspaceAt {
                error: PhysicalRootError::XzArchiveRetained(_),
                ..
            } = &original
            else {
                return None;
            };
            let command = self.command();
            let runtime = command.runtime;
            let active = command
                .command_scope
                .as_ref()?
                .bootstrap_graph_archive_bank()?;
            let bank = runtime.general_workspaces.as_ref()?.archive_retained_bank();
            if !Arc::ptr_eq(active, bank) {
                return None;
            }
            Some((runtime, bank, command.lease, command.xz_archive_opening?))
        })();
        let suppression = self.suppress_attempt();
        let restoration = self
            .command
            .as_mut()
            .expect("restorable native-demand guard owns its command")
            .discard_in_place();
        let replacement = match restoration {
            Err(error) => {
                self.phase = NativeDemandAbortPhase::FailClosed;
                Some(error)
            }
            Ok(()) => {
                self.phase = NativeDemandAbortPhase::Closed;
                self.command = None;
                suppression.err()
            }
        };
        #[cfg(all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        ))]
        let original = {
            use super::repository_physical_root::PhysicalRootError;
            let mut original = original;
            if let (
                Some((runtime, bank, lease, opening)),
                NativeDemandSessionError::RepositoryWorkspaceAt {
                    error: PhysicalRootError::XzArchiveRetained(error),
                    ..
                },
            ) = (xz_archive_context, &mut original)
            {
                let restored = if replacement.is_none() {
                    runtime
                        .native_demand_sessions
                        .xz_archive_restored_bytes(lease, bank)
                } else {
                    None
                };
                error.record_bank_opening(opening, restored);
            }
            original
        };
        match replacement {
            None => Err(original),
            Some(abort)
                if matches!(
                    &original,
                    NativeDemandSessionError::Revision(RequestRevisionError::OutputPublication(_))
                        | NativeDemandSessionError::AfterOutputPublication(_)
                        | NativeDemandSessionError::OutputPublicationAbort { .. }
                ) =>
            {
                Err(NativeDemandSessionError::OutputPublicationAbort {
                    publication: Box::new(original),
                    abort: Box::new(abort),
                })
            }
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Some(error @ NativeDemandSessionError::Repository(_))
                if self.qualification_graph.is_some() =>
            {
                // Repository cleanup remains the returned cause. Retain only a
                // bounded description of the error that initiated the abort.
                Err(error.with_installed_repository_abort_principal(&original))
            }
            Some(error) => Err(error),
        }
    }

    #[cfg(test)]
    fn discard(
        &mut self,
    ) -> Result<slug_bzlmod_v2::RepositoryHostInputTransaction, NativeDemandSessionError> {
        let suppression = self.suppress_attempt();
        let restoration = self
            .command
            .as_mut()
            .expect("restorable native-demand guard owns its command")
            .discard_in_place();
        match restoration {
            Err(error) => {
                self.phase = NativeDemandAbortPhase::FailClosed;
                Err(error)
            }
            Ok(()) => {
                let restoration_host_inputs = self
                    .command
                    .as_mut()
                    .expect("restored native-demand guard owns its command")
                    .restoration_host_inputs
                    .take()
                    .expect("test restoration transaction was probed");
                self.phase = NativeDemandAbortPhase::Closed;
                self.command = None;
                suppression?;
                Ok(restoration_host_inputs)
            }
        }
    }

    #[cfg(test)]
    fn accept_selected_for_test(
        &mut self,
        demands: SelectedWorkspaceDemands,
    ) -> Result<AcceptedCommand<()>, NativeDemandSessionError> {
        let selected = NativeDemandTerminalSelection {
            effects: self.command().effects.clone(),
            sidecars: SelectedCommandSidecars::for_test(demands),
        };
        let prepared = {
            let command = self.command();
            command.runtime.runtime.block_on(async {
                let updater = command.runtime.dice.updater_with_data(
                    command
                        .runtime
                        .user_computation_data(None)
                        .map_err(NativeDemandSessionError::Effect)?,
                );
                let terminal_authority = updater.existing_state().await;
                let mut prepared = self.prepare_accept(selected, &terminal_authority).await?;
                commit_prepared_native_demand_snapshot(command, &mut prepared).await?;
                drop(terminal_authority);
                Ok::<_, NativeDemandSessionError>(prepared)
            })
        };
        match prepared {
            Ok(prepared) => self.accept_prepared(prepared, ()),
            Err(error) => self.abort(error),
        }
    }

    async fn prepare_accept(
        &self,
        selected: NativeDemandTerminalSelection,
        terminal_authority: &dice::DiceTransaction,
    ) -> Result<NativeDemandPreparedAcceptance, NativeDemandSessionError> {
        self.prepare_accept_with_revision_events(
            selected,
            terminal_authority,
            None,
            EventReconciliationPolicy::Strict,
            None,
        )
        .await
    }

    async fn prepare_accept_with_revision_events(
        &self,
        selected: NativeDemandTerminalSelection,
        terminal_authority: &dice::DiceTransaction,
        revision_events: Option<&ProvisionalEventEpoch>,
        event_reconciliation_policy: EventReconciliationPolicy,
        terminal_demands: Option<&PathObservationEpoch>,
    ) -> Result<NativeDemandPreparedAcceptance, NativeDemandSessionError> {
        if !Arc::ptr_eq(&self.command().effects, &selected.effects) {
            return Err(NativeDemandSessionError::ForeignEffects);
        }
        let (events, demands, terminal_token) = selected.sidecars.into_parts();
        let demands = match terminal_demands {
            Some(observations) => {
                demands.with_additional_unscoped_paths(observations.observations().keys().cloned())
            }
            None => demands,
        };
        let (mut snapshot, validation) = self.command().selected_snapshot(demands)?;
        let (events, accepted_events, provisional_events) = events.reconcile_revision(
            &self.command().prior.events,
            revision_events,
            event_reconciliation_policy,
        );
        snapshot.events = accepted_events;
        let selected_updater =
            prepare_selected_native_demand_snapshot(self.command(), terminal_authority, &snapshot)?;
        Ok(NativeDemandPreparedAcceptance {
            events,
            provisional_events,
            snapshot,
            validation,
            selected_updater: Some(selected_updater),
            terminal_token,
        })
    }

    fn accept_prepared<T>(
        &mut self,
        prepared: NativeDemandPreparedAcceptance,
        terminal: T,
    ) -> Result<AcceptedCommand<T>, NativeDemandSessionError> {
        if prepared.selected_updater.is_some() {
            drop(prepared);
            return self.abort(NativeDemandSessionError::Injection(anyhow::anyhow!(
                "prepared native snapshot reached acceptance before publication"
            )));
        }
        if let Err(error) = self
            .command
            .as_mut()
            .expect("native command is armed")
            .retire_general_workspace()
        {
            return self.abort(error);
        }
        if let Err(error) = self.command().check_source_scope() {
            return self.abort(error);
        }
        #[cfg(test)]
        self.command()
            .runtime
            .native_demand_sessions
            .mark_workspace_stage("acceptance");
        let NativeDemandPreparedAcceptance {
            events,
            snapshot,
            validation,
            terminal_token,
            ..
        } = prepared;
        let materializer_accept = {
            let command = self.command();
            command.runtime.repository_materializer.accept(
                command.repository_session,
                snapshot.selected.repository_requests(),
                validation,
            )
        };
        if let Err(error) = materializer_accept {
            return self.abort(NativeDemandSessionError::Repository(error));
        }
        #[cfg(test)]
        self.command()
            .runtime
            .native_demand_sessions
            .record_trace(NativeDemandTestTrace::MaterializerAccepted);
        self.phase = NativeDemandAbortPhase::Irreversible;
        // Publication ends this command's authority even if a replay handle
        // still retains the source scope.
        self.command().cancel_owned_command_scope();
        self.command
            .as_mut()
            .expect("accepted command")
            .retire_extension_replay_memo();

        let replace = {
            let command = self.command();
            command
                .runtime
                .native_demand_sessions
                .replace_accepted(command.lease, snapshot)
        };
        if let Err(error) = replace {
            self.phase = NativeDemandAbortPhase::FailClosed;
            return Err(error);
        }
        #[cfg(test)]
        self.command()
            .runtime
            .native_demand_sessions
            .record_trace(NativeDemandTestTrace::AcceptedSnapshotReplaced);
        if let Err(error) = terminal_token.disarm() {
            self.phase = NativeDemandAbortPhase::FailClosed;
            return Err(NativeDemandSessionError::Effect(error));
        }
        let output = events.into_output_buffer();
        #[cfg(test)]
        self.command()
            .runtime
            .native_demand_sessions
            .record_trace(NativeDemandTestTrace::OutputBufferMoved);
        let close = {
            let command = self.command();
            command.runtime.native_demand_sessions.close(command.lease)
        };
        if let Err(error) = close {
            self.phase = NativeDemandAbortPhase::FailClosed;
            return Err(error);
        }
        #[cfg(test)]
        self.command()
            .runtime
            .native_demand_sessions
            .record_trace(NativeDemandTestTrace::LeaseClosed);
        self.phase = NativeDemandAbortPhase::Closed;
        self.command = None;
        Ok(AcceptedCommand::new(terminal, output))
    }
}

impl Drop for NativeDemandAbortGuard<'_> {
    fn drop(&mut self) {
        if self.phase != NativeDemandAbortPhase::Restorable {
            return;
        }
        let _suppressed = self.suppress_attempt();
        match self
            .command
            .as_mut()
            .expect("restorable native-demand guard owns its command")
            .discard_in_place()
        {
            Ok(()) => {
                self.phase = NativeDemandAbortPhase::Closed;
                self.command = None;
            }
            Err(_) => {
                self.phase = NativeDemandAbortPhase::FailClosed;
            }
        }
    }
}

#[allow(dead_code)]
impl NativeDemandAttempt {
    fn seal_retry(&self) -> Result<(), NativeDemandSessionError> {
        self.tracker
            .seal_retry()
            .map_err(NativeDemandSessionError::Effect)
    }

    fn seal_terminal(&self) -> Result<NativeDemandSealedAttempt, NativeDemandSessionError> {
        let sealed = self
            .tracker
            .seal_terminal()
            .map_err(NativeDemandSessionError::Effect)?;
        Ok(NativeDemandSealedAttempt {
            effects: self.effects.clone(),
            sealed,
        })
    }

    fn seal_terminal_allowing_empty_roots(
        &self,
    ) -> Result<NativeDemandSealedAttempt, NativeDemandSessionError> {
        let sealed = self
            .tracker
            .seal_terminal_allowing_empty_roots()
            .map_err(NativeDemandSessionError::Effect)?;
        Ok(NativeDemandSealedAttempt {
            effects: self.effects.clone(),
            sealed,
        })
    }

    fn seal_terminal_allowing_unavailable_roots(
        &self,
    ) -> Result<NativeDemandSealedAttempt, NativeDemandSessionError> {
        let sealed = self
            .tracker
            .seal_terminal_allowing_unavailable_roots()
            .map_err(NativeDemandSessionError::Effect)?;
        Ok(NativeDemandSealedAttempt {
            effects: self.effects.clone(),
            sealed,
        })
    }
}

#[allow(dead_code)]
impl NativeDemandSealedAttempt {
    fn root_count(&self) -> usize {
        self.sealed.root_count()
    }

    async fn select(
        self,
        transaction: &dice::DiceTransaction,
    ) -> Result<NativeDemandTerminalSelection, NativeDemandSessionError> {
        self.select_with_transient_root(transaction, None).await
    }

    async fn select_with_transient_root(
        self,
        transaction: &dice::DiceTransaction,
        expected_live_context: Option<DiceLiveContextId>,
    ) -> Result<NativeDemandTerminalSelection, NativeDemandSessionError> {
        let sidecars = self
            .sealed
            .select_with_transient_root(transaction, expected_live_context)
            .await
            .map_err(NativeDemandSessionError::Effect)?;
        Ok(NativeDemandTerminalSelection {
            effects: self.effects,
            sidecars,
        })
    }

    async fn select_with_completed_roots(
        self,
        transaction: &dice::DiceTransaction,
        expected_live_context: DiceLiveContextId,
    ) -> Result<NativeDemandTerminalSelection, NativeDemandSessionError> {
        let sidecars = self
            .sealed
            .select_with_completed_roots(transaction, expected_live_context)
            .await
            .map_err(NativeDemandSessionError::Effect)?;
        Ok(NativeDemandTerminalSelection {
            effects: self.effects,
            sidecars,
        })
    }
}

#[allow(dead_code)]
impl NativeDemandTerminalSelection {
    fn sidecars(&self) -> &SelectedCommandSidecars {
        &self.sidecars
    }
}

fn prepare_selected_native_demand_snapshot(
    command: &NativeDemandCommand<'_>,
    terminal_authority: &dice::DiceTransaction,
    snapshot: &AcceptedNativeDemandSnapshot,
) -> Result<DiceTransactionUpdater, NativeDemandSessionError> {
    #[cfg(test)]
    if command
        .runtime
        .native_demand_sessions
        .take_selected_injection_failure(command.lease)?
    {
        return Err(NativeDemandSessionError::Injection(anyhow::anyhow!(
            "forced selected snapshot injection failure"
        )));
    }
    let workspace = command.runtime.repository_materializer.workspace();
    let mut data = command
        .runtime
        .user_computation_data_with_repository_host_inputs(
            None,
            snapshot.inputs.request.repository_environment.clone(),
            snapshot.repository_environment_frontier.clone(),
        )
        .map_err(|error| NativeDemandSessionError::Injection(anyhow::anyhow!(error.to_string())))?;
    install_selected_extension_download_transaction(
        &mut data,
        workspace,
        &snapshot.download_results,
    )
    .map_err(NativeDemandSessionError::Injection)?;
    runtime_sources::install_declaration_transaction(
        &mut data,
        command.runtime,
        snapshot.inputs.request.runtime_sources.as_ref(),
    )
    .map_err(NativeDemandSessionError::Injection)?;
    guest_namespace::install_transaction(
        &mut data,
        command.runtime,
        snapshot.inputs.request.guest_namespace,
    )
    .map_err(NativeDemandSessionError::Injection)?;
    let mut updater = command.runtime.dice.updater_with_data(data);
    inject_native_demand_snapshot(
        &mut updater,
        command.runtime,
        &snapshot.inputs,
        None,
        snapshot.repository_results.clone(),
        &command.materialization_input_ledger,
        materialization_inputs::MaterializationInputUpdate::Full,
        Some((
            &snapshot.repository_environment_frontier,
            &command.prior.repository_environment_frontier,
        )),
    )
    .map_err(NativeDemandSessionError::Injection)?;
    command
        .path_input_ledger
        .inject(&mut updater, &snapshot.path_observations)
        .context("injecting selected path inputs")
        .map_err(NativeDemandSessionError::Injection)?;
    inject_selected_extension_downloads(
        &mut updater,
        workspace,
        &snapshot.download_results,
        &command.download_results,
    )
    .map_err(NativeDemandSessionError::Injection)?;
    command
        .inject_selected_extension_process(&mut updater, false)
        .map_err(NativeDemandSessionError::Injection)?;
    inject_repository_filesystem_epoch(
        &mut updater,
        workspace,
        RepositoryFilesystemEpoch::revoked(),
    )
    .map_err(NativeDemandSessionError::Injection)?;
    inject_repository_execute_epoch(&mut updater, workspace, RepositoryExecuteEpoch::revoked())
        .map_err(NativeDemandSessionError::Injection)?;
    command
        .workspace_input_ledger
        .inject(
            &mut updater,
            workspace,
            &slug_bzlmod_v2::RepositoryWorkspaceEpoch::revoked(),
        )
        .map_err(NativeDemandSessionError::Injection)?;
    inject_repository_source_snapshot_epoch(
        &mut updater,
        workspace,
        Arc::new(slug_bzlmod_v2::RepositorySourceSnapshotEpoch::revoked()),
    )
    .map_err(NativeDemandSessionError::Injection)?;
    // Keep the provisional terminal alive until its prepared updater reaches
    // revision finalization or the ordinary commit leaf.
    std::hint::black_box(terminal_authority);
    Ok(updater)
}

async fn commit_prepared_native_demand_snapshot(
    command: &NativeDemandCommand<'_>,
    prepared: &mut NativeDemandPreparedAcceptance,
) -> Result<(), NativeDemandSessionError> {
    let updater = prepared
        .selected_updater
        .take()
        .expect("prepared native acceptance owns its uncommitted updater");
    let selected_snapshot_transaction = command.runtime.request_revision.commit(updater).await;
    drop(selected_snapshot_transaction);
    #[cfg(test)]
    command
        .runtime
        .native_demand_sessions
        .record_trace(NativeDemandTestTrace::SelectedInjectionCommitted);
    Ok(())
}

fn inject_repository_filesystem_epoch(
    updater: &mut DiceTransactionUpdater,
    workspace: &NormalizedAbsolutePath,
    epoch: RepositoryFilesystemEpoch,
) -> anyhow::Result<()> {
    updater
        .changed_to([(RepositoryFilesystemEpochKey::new(workspace.dupe()), epoch)])
        .context("injecting repository archive epoch")
}

fn inject_repository_source_snapshot_epoch(
    updater: &mut DiceTransactionUpdater,
    workspace: &NormalizedAbsolutePath,
    epoch: Arc<slug_bzlmod_v2::RepositorySourceSnapshotEpoch>,
) -> anyhow::Result<()> {
    updater
        .changed_to([(
            slug_bzlmod_v2::RepositorySourceSnapshotEpochKey::new(workspace.dupe()),
            epoch,
        )])
        .context("injecting command source snapshot epoch")
}

fn inject_repository_execute_epoch(
    updater: &mut DiceTransactionUpdater,
    workspace: &NormalizedAbsolutePath,
    epoch: RepositoryExecuteEpoch,
) -> anyhow::Result<()> {
    updater
        .changed_to([(RepositoryExecuteEpochKey::new(workspace.dupe()), epoch)])
        .context("injecting repository execution epoch")
}

fn install_selected_extension_download_transaction(
    data: &mut UserComputationData,
    workspace: &NormalizedAbsolutePath,
    results: &SmallMap<Arc<HostSelectedExtensionOwner>, SelectedExtensionDownloadVerified>,
) -> anyhow::Result<()> {
    let transaction = SelectedExtensionDownloadTransaction::new(
        workspace.dupe(),
        results.keys().cloned(),
        results.values().cloned(),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    data.data.set(transaction);
    Ok(())
}

fn inject_selected_extension_downloads(
    updater: &mut DiceTransactionUpdater,
    workspace: &NormalizedAbsolutePath,
    desired: &SmallMap<Arc<HostSelectedExtensionOwner>, SelectedExtensionDownloadVerified>,
    replaced: &SmallMap<Arc<HostSelectedExtensionOwner>, SelectedExtensionDownloadVerified>,
) -> anyhow::Result<()> {
    let mut epochs = SmallMap::new();
    for (owner, verified) in desired {
        epochs.insert(
            owner.clone(),
            SelectedExtensionDownloadEpoch::Ready(verified.clone()),
        );
    }
    for owner in replaced.keys() {
        if !epochs.contains_key(owner) {
            epochs.insert(owner.clone(), SelectedExtensionDownloadEpoch::Unauthorized);
        }
    }
    let workspace = workspace.dupe();
    updater
        .changed_to(epochs.into_iter().map(move |(owner, epoch)| {
            (
                SelectedExtensionDownloadEpochKey::new(workspace.dupe(), owner),
                epoch,
            )
        }))
        .context("injecting selected extension download epochs")
}

#[allow(dead_code)]
fn inject_native_demand_snapshot(
    updater: &mut DiceTransactionUpdater,
    runtime: &WorkspaceRuntime,
    inputs: &NativeDemandInputBundle,
    workspace_status: Option<&Arc<super::workspace_status_inputs::WorkspaceStatusCapture>>,
    repository_results: RepositoryMaterializationResultEpoch,
    materialization_input_ledger: &materialization_inputs::NativeMaterializationInputLedger,
    materialization_update: materialization_inputs::MaterializationInputUpdate,
    environment_frontiers: Option<(
        &slug_bzlmod_v2::RepositoryEnvironmentNameFrontier,
        &slug_bzlmod_v2::RepositoryEnvironmentNameFrontier,
    )>,
) -> anyhow::Result<()> {
    let workspace = runtime.repository_materializer.workspace();
    updater
        .changed_to([(
            slug_bzlmod_v2::RepositoryWorkspaceExecutionPolicyKey::new(workspace.dupe()),
            runtime.repository_workspace_policy(),
        )])
        .context("injecting repository workspace execution policy")?;
    super::workspace_status_inputs::inject(updater, workspace, workspace_status)?;
    inject_root_module_request_inputs(
        updater,
        &runtime.workspace,
        inputs.request.command_policy.clone(),
        inputs.request.environment_policy.clone(),
        inputs.request.lockfile_mode.clone(),
    )
    .context("injecting fixed root module request inputs")?;
    inject_root_package_policy_inputs(
        updater,
        RootPackagePolicyInputs::new(
            workspace.dupe(),
            [workspace.dupe()],
            std::iter::empty::<&str>(),
            None,
            Some("warning"),
        )
        .context("constructing fixed root package policy inputs")?,
    )
    .context("injecting fixed root package policy inputs")?;
    inject_registry_request_inputs(
        updater,
        &runtime.workspace,
        inputs.request.registry_urls.clone(),
        inputs.generations.registry,
    )
    .context("injecting fixed registry request inputs")?;
    let platform = runtime
        .process_host
        .repository_platform()
        .map_err(anyhow::Error::msg)?;
    let environment = &inputs.request.repository_environment;
    match environment_frontiers {
        Some((desired, replaced)) => super::repository_host_input::inject_repository_host_inputs(
            updater,
            workspace,
            platform,
            environment,
            desired,
            replaced,
        ),
        None => super::repository_host_input::inject_repository_host_snapshot(
            updater,
            workspace,
            platform,
            environment,
        ),
    }
    .map_err(anyhow::Error::msg)
    .context("injecting fixed repository Host inputs")?;
    updater
        .changed_to([(
            RepositoryMaterializationGenerationKey {
                workspace: runtime.workspace.clone(),
            },
            inputs.generations.repository,
        )])
        .context("injecting fixed repository generation")?;
    updater
        .changed_to([(
            NativeDemandWorkspaceRevisionKey {
                workspace: runtime.workspace.clone(),
            },
            NativeDemandWorkspaceRevision(inputs.generations.workspace_revision),
        )])
        .context("injecting fixed workspace revision")?;
    updater
        .changed_to([(
            slug_bzlmod_v2::RawGuestNamespacePolicyKey::new(workspace.dupe()),
            inputs.request.guest_namespace,
        )])
        .context("injecting guest namespace declaration input")?;
    updater
        .changed_to([(
            slug_bzlmod_v2::RuntimeSourceDeclarationPolicyKey::new(workspace.dupe()),
            inputs.request.runtime_sources.dupe(),
        )])
        .context("injecting runtime source declaration input")?;
    materialization_input_ledger
        .inject(
            updater,
            workspace,
            &repository_results,
            materialization_update,
        )
        .context("injecting active repository materialization results")?;
    updater
        .changed_to([(
            RepositoryMaterializationResultEpochKey {
                workspace: workspace.dupe(),
            },
            repository_results,
        )])
        .context("injecting complete repository workset")
}

/// Open a one-shot workspace runtime and evaluate injected root observations.
pub fn evaluate_workspace(workspace: impl Into<PathBuf>) -> anyhow::Result<WorkspaceEvaluation> {
    let workspace = workspace.into();
    let workspace = workspace
        .canonicalize()
        .with_context(|| format!("canonicalizing workspace {}", workspace.display()))?;
    let runtime = WorkspaceRuntime::new(&workspace, super::ProcessHostOwner::native())?;
    let evaluation = runtime.evaluate_observations(observe_workspace(&workspace)?, &[])?;
    Ok(evaluation.workspace)
}

/// Evaluate root files and each requested root-repository BUILD package.
///
/// When the snapshot supplies all required facts, single custom-rule targets
/// are analyzed in the same committed transaction as package loading.
/// Package-wide and recursive patterns remain loading-only. To fulfill live
/// source preparation requests, use
/// [`super::evaluate_workspace_build_command_with_bzlmod_inputs`].
pub fn evaluate_workspace_targets(
    workspace: impl Into<PathBuf>,
    targets: &[TargetPattern],
) -> anyhow::Result<WorkspaceBuildEvaluation> {
    evaluate_workspace_targets_with_bzlmod_inputs(
        workspace,
        targets,
        BzlmodCommandPolicyKey::from_flags(None, false).expect("default bzlmod policy"),
        BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
            .expect("default bzlmod environment policy"),
        LockfileMode::Update,
        &[],
    )
}

/// Evaluate root files and requested packages with explicit normalized
/// bzlmod inputs on the one-shot retained runtime.
pub fn evaluate_workspace_targets_with_bzlmod_inputs(
    workspace: impl Into<PathBuf>,
    targets: &[TargetPattern],
    command_policy: BzlmodCommandPolicyKey,
    environment_policy: BzlmodEnvironmentPolicyKey,
    lockfile_mode: LockfileMode,
    registry_urls: &[String],
) -> anyhow::Result<WorkspaceBuildEvaluation> {
    let workspace = workspace.into();
    let workspace = workspace
        .canonicalize()
        .with_context(|| format!("canonicalizing workspace {}", workspace.display()))?;
    let runtime = WorkspaceRuntime::new(&workspace, super::ProcessHostOwner::native())?;
    runtime.evaluate_observations_with_bzlmod_inputs(
        observe_workspace(&workspace)?,
        targets,
        command_policy,
        environment_policy,
        lockfile_mode,
        registry_urls,
    )
}

/// Resolve a target pattern to its workspace-relative package directory.
pub fn package_path_for_target(
    workspace: &Path,
    target: &TargetPattern,
) -> anyhow::Result<PathBuf> {
    let (repo, package) = match target {
        TargetPattern::Single(label) => (label.repo(), label.package()),
        TargetPattern::PackageWildcard { repo, package, .. } => (repo, package),
        TargetPattern::Recursive { .. } => {
            anyhow::bail!(
                "recursive target patterns are not supported before Stage 6 analysis: {target}"
            );
        }
    };
    if !repo.is_root() {
        anyhow::bail!(
            "external repository target patterns are not supported before Stage 5 repository mapping: {target}"
        );
    }
    Ok(workspace.join(package.as_str()))
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn physical_root_owner_for_test() -> Arc<slug_bzlmod_v2::HostSelectedExtensionOwner> {
    let fixture = selected_tool_source::tests::Fixture::new(
        "def _impl(ctx):\n    pass\next = module_extension(implementation = _impl)\n",
    );
    selected_tool_source::tests::discover_owner(&fixture.runtime)
}

#[cfg(test)]
pub(in crate::runtime) fn workspace_source_request_for_test(
    workspace: &Path,
    lease: u64,
) -> Arc<slug_bzlmod_v2::RepositorySourceSnapshotRequest> {
    tests::source_snapshot_request_fixture::workspace_request(workspace, lease)
}

#[cfg(test)]
pub(in crate::runtime) fn local_source_request_for_test(
    workspace: &Path,
    lease: u64,
    local_root: &Path,
) -> Arc<slug_bzlmod_v2::RepositorySourceSnapshotRequest> {
    tests::source_snapshot_request_fixture::local_request(workspace, lease, local_root)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::hash::Hash;
    use std::hash::Hasher;
    use std::io::Read;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use std::thread;

    use dice::ActivationData;
    use dice::ActivationTracker;
    use dice::DynKey;
    use dice::RootActivation;
    use slug_analysis_v2::key::StarlarkOption;
    use slug_analysis_v2::key::StarlarkOptionScope;
    use slug_configuration_v2::CommandConfigurationOccurrence;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;
    use slug_configuration_v2::native::host::HostPathFlavor;
    use slug_events_v2::CaptureEvaluationEvents;
    use slug_workspace_v2::PathLstat;
    use slug_workspace_v2::PathNodeKind;
    use slug_workspace_v2::PathObservationKey;
    use slug_workspace_v2::PathObservationNamespace;
    use slug_workspace_v2::PathObservationOperation;
    use slug_workspace_v2::PathObservationResult;
    use slug_workspace_v2::PathOperationResult;
    use slug_workspace_v2::PathOutcome;

    use super::*;
    use crate::runtime::ProcessHostOwner;
    use crate::runtime::events::CommandEffectOwner;

    #[test]
    fn installed_repository_step_diagnostic_preserves_safe_causes_and_redacts_payloads() {
        use super::source_service::SourceServiceError;
        use crate::runtime::path_observation::PathObservationKernelError;
        use crate::runtime::repository_io::RepositorySessionError;

        let detail = |error| {
            installed_repository_step_detail(&NativeDemandSessionError::Repository(error))
                .to_string()
        };
        assert_eq!(
            detail(RepositorySessionError::NativeObservation(
                PathObservationKernelError::SourceService(SourceServiceError::RetainedBytes {
                    used: 9,
                    requested: 2,
                    limit: 10,
                }),
            )),
            "repository session failed (source_service: source service refused: RetainedBytes { used: 9, requested: 2, limit: 10 })"
        );
        assert_eq!(
            detail(RepositorySessionError::NativeWorkspace(
                "native request comparison refused".into()
            )),
            "repository session failed (native_workspace: native request comparison refused)"
        );
        assert_eq!(
            detail(RepositorySessionError::NativeWorkspace(
                "native request comparison refused: /private/untrusted-sentinel".into()
            )),
            "repository session failed (native_workspace)"
        );

        #[cfg(target_os = "linux")]
        {
            use crate::runtime::repository_io::RepositoryStorageStage;
            use crate::runtime::repository_io::WorkspaceAdoptionCheck;
            use crate::runtime::repository_io::reserve_native_storage;
            use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
            use crate::runtime::repository_physical_root::RepositoryRootResources;

            assert_eq!(
                detail(RepositorySessionError::AdoptWorkspaceRefused(
                    WorkspaceAdoptionCheck::SealedClaim,
                )),
                "repository session failed (adopt_workspace check=SealedClaim)",
            );
            assert_eq!(
                detail(RepositorySessionError::NativeStorageRefused(
                    RepositoryStorageStage::AdoptWorkspaceEntryTable,
                )),
                "repository session failed (native_storage stage=AdoptWorkspaceEntryTable)",
            );

            const BANK: usize = 8 << 20;
            const REQUESTED: usize = 4096;
            let resources = RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(BANK, 16, 4096).unwrap(),
            )
            .unwrap();
            let baseline = resources.snapshot().retained_bytes;
            let held = resources
                .reserve(BANK - baseline - REQUESTED, 0, 0)
                .unwrap();
            let extra = resources.reserve(1, 0, 0).unwrap();
            let reserve = || {
                reserve_native_storage(
                    &resources,
                    REQUESTED,
                    RepositoryStorageStage::AdoptWorkspaceProjection,
                    |_| panic!("numeric reserve refusal must not use the fallback"),
                )
            };
            assert_eq!(
                detail(reserve().unwrap_err()),
                format!(
                    "repository session failed (native_storage stage=AdoptWorkspaceProjection bank=RetainedBytes used={} requested={REQUESTED} limit={BANK})",
                    BANK - REQUESTED + 1
                ),
            );
            assert_eq!(resources.snapshot().retained_bytes, BANK - REQUESTED + 1);
            drop(extra);
            let charge = reserve().unwrap();
            assert_eq!(resources.snapshot().retained_bytes, BANK);
            drop((charge, held));
            assert_eq!(resources.snapshot().retained_bytes, baseline);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn installed_bootstrap_replay_comparison_receipt_is_bounded_native_storage_detail() {
        use crate::runtime::repository_io::ReplayComparisonBankReceipt;
        use crate::runtime::repository_io::ReplayComparisonBoundary;
        use crate::runtime::repository_io::RepositorySessionError;
        use crate::runtime::repository_io::RepositoryStorageStage;
        use crate::runtime::repository_physical_root::NativeResourceBank;

        let detail = |replay_comparison| {
            installed_repository_step_detail(&NativeDemandSessionError::Repository(
                RepositorySessionError::NativeStorageLimit {
                    stage: RepositoryStorageStage::PhysicalObservation,
                    bank: NativeResourceBank::RetainedBytes,
                    used: 536854662,
                    requested: 17056,
                    limit: 536870912,
                    replay_comparison,
                },
            ))
            .to_string()
        };
        const LIMIT: &str = "repository session failed (native_storage stage=PhysicalObservation bank=RetainedBytes used=536854662 requested=17056 limit=536870912)";
        assert_eq!(detail(None), LIMIT);
        let parked = ReplayComparisonBoundary {
            stage: 1,
            lease: 10,
            phase: "parked",
            decoder: 0,
            used: 536270000,
        };
        let failed = ReplayComparisonBoundary {
            stage: 2,
            lease: 11,
            phase: "ready",
            decoder: 582688,
            used: 536854662,
        };
        assert_eq!(
            detail(Some(Box::new(ReplayComparisonBankReceipt {
                parked,
                failed: Some(failed),
            }))),
            format!(
                "{LIMIT} [replay_comparison_bank_v1 park=1/10/parked/0/536270000 fail=2/11/ready/582688/536854662]"
            ),
        );
        assert_eq!(
            detail(Some(Box::new(ReplayComparisonBankReceipt {
                parked,
                failed: None
            }))),
            format!(
                "{LIMIT} [replay_comparison_bank_v1 park=1/10/parked/0/536270000 fail=unavailable]"
            ),
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn installed_root_observation_keeps_typed_phases_and_redacts_payloads() {
        use crate::runtime::path_observation::rooted::RootedObservationError as O;
        use crate::runtime::repository_io::NativeRootObservationOwner;
        use crate::runtime::repository_io::RepositorySessionError;
        use crate::runtime::repository_io::native_root_observation_error;
        use crate::runtime::repository_physical_root::NativeResourceBank;
        use crate::runtime::repository_physical_root::PhysicalObservationError;
        use crate::runtime::repository_physical_root::PhysicalObservationPhase as Phase;
        use crate::runtime::repository_physical_root::PhysicalRootError as E;
        use crate::runtime::repository_physical_root::WorkspaceAllocationPhase;

        let general = |phase, error| {
            native_root_observation_error(
                NativeRootObservationOwner::General,
                PhysicalObservationError { phase, error },
            )
        };
        let detail = |error| {
            installed_repository_step_detail(&NativeDemandSessionError::Repository(error))
                .to_string()
        };
        assert_eq!(
            detail(general(
                Phase::Custody,
                E::ResourceLimit {
                    bank: NativeResourceBank::NativeDescriptors,
                    used: 15,
                    requested: 3,
                    limit: 16,
                },
            )),
            "repository session failed (root_observation owner=General phase=Custody cause=ResourceLimit { allocation: None, bank: NativeDescriptors, used: 15, requested: 3, limit: 16 })",
        );
        assert_eq!(
            detail(general(
                Phase::Recheck,
                E::ResourceLimitAt {
                    phase: WorkspaceAllocationPhase::FinalizationBacking,
                    bank: NativeResourceBank::RetainedBytes,
                    used: 98,
                    requested: 3,
                    limit: 100,
                    archive_input: None,
                },
            )),
            "repository session failed (root_observation owner=General phase=Recheck cause=ResourceLimit { allocation: Some(FinalizationBacking), bank: RetainedBytes, used: 98, requested: 3, limit: 100 })",
        );
        assert_eq!(
            detail(general(
                Phase::Read,
                E::Observation(O::RootIo(std::io::Error::other(
                    "/private/untrusted-sentinel"
                ))),
            )),
            "repository session failed (root_observation owner=General phase=Read cause=RootedIo { kind: Other, errno: None })",
        );
        assert_eq!(
            detail(general(Phase::Read, E::Observation(O::Unstable))),
            "repository session failed (root_observation owner=General phase=Read cause=Unstable)",
        );
        let source = source_service::SourceServiceError::RetainedBytes {
            used: 9,
            requested: 2,
            limit: 10,
        };
        assert_eq!(
            general(Phase::Read, E::Observation(O::SourceService(source))),
            RepositorySessionError::SourceService(source),
        );
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    #[test]
    fn installed_repository_abort_preserves_cleanup_precedence_and_redacts_principal() {
        use crate::runtime::repository_io::RepositorySessionError;

        let original = NativeDemandSessionError::Computation(anyhow::anyhow!(
            "/private/untrusted-computation"
        ));
        let error = NativeDemandSessionError::Repository(RepositorySessionError::NativeWorkspace(
            "native request comparison refused".into(),
        ))
        .with_installed_repository_abort_principal(&original);
        assert_eq!(
            error.to_string(),
            "repository session failed (native_workspace: native request comparison refused) (repository restoration failed; principal: command_computation)"
        );
        let cleanup = std::error::Error::source(&error)
            .and_then(|error| error.downcast_ref::<NativeDemandSessionError>());
        assert!(matches!(
            cleanup,
            Some(NativeDemandSessionError::Repository(
                RepositorySessionError::NativeWorkspace(message)
            )) if message.as_ref() == "native request comparison refused"
        ));
    }

    fn test_string_option(label: &str, value: &str) -> StarlarkOption {
        StarlarkOption::string(
            CanonicalLabel::parse(label).unwrap(),
            value,
            StarlarkOptionScope::Default,
        )
    }

    mod registration_error_tests {
        include!("tests/registration_error_tests.rs");
    }

    #[cfg(target_os = "linux")]
    mod archive_distdir_request_tests {
        include!("tests/archive_distdir_request_tests.rs");
    }

    mod rust_toolchain_callback_tests {
        include!("tests/rust_toolchain_callback_tests.rs");
    }

    #[cfg(feature = "native-probe-observer")]
    mod probe_observer_tests {
        include!("tests/probe_observer_tests.rs");
    }

    fn root_setting_overlay(value: Option<&str>) -> CommandConfigurationOverlay {
        value
            .map(|value| CommandConfigurationOccurrence::starlark("//:setting", Some(value), false))
            .into_iter()
            .collect::<Vec<_>>()
            .into()
    }

    fn configuration_string_option<'a>(
        configuration: &'a ConfigurationKey,
        label: &str,
    ) -> Option<&'a str> {
        configuration
            .starlark_option(&CanonicalLabel::parse(label).unwrap())
            .and_then(|option| option.value().as_str())
    }

    fn test_runtime(workspace: impl Into<PathBuf>) -> anyhow::Result<WorkspaceRuntime> {
        WorkspaceRuntime::new(workspace, ProcessHostOwner::native())
    }

    const FIXTURE_PLATFORM_BUILD: &str =
        "exports_files([\"constraints.bzl\"])\nplatform(name = \"host\")\n";
    const FIXTURE_PLATFORM_CONSTRAINTS: &str = "HOST_CONSTRAINTS = []\n";
    const FIXTURE_HOST_BUILD: &str = "platform(name = \"host\")\n";

    pub(in crate::runtime::dice) fn configured_test_command_policy(
        workspace: &Path,
    ) -> BzlmodCommandPolicyKey {
        let platforms = workspace.join(".slug_test_builtin/platforms");
        fs::create_dir_all(platforms.join("host")).unwrap();
        fs::write(
            platforms.join("MODULE.bazel"),
            "module(name = \"platforms\", version = \"1.0.0\")\n",
        )
        .unwrap();
        fs::write(platforms.join("host/BUILD.bazel"), FIXTURE_PLATFORM_BUILD).unwrap();
        fs::write(
            platforms.join("host/constraints.bzl"),
            FIXTURE_PLATFORM_CONSTRAINTS,
        )
        .unwrap();
        BzlmodCommandPolicyKey::from_flags(None, false).unwrap()
    }

    pub(in crate::runtime::dice) fn configured_test_module(source: &str) -> String {
        format!(
            "{source}bazel_dep(name = \"platforms\", version = \"1.0.0\")\nlocal_path_override(module_name = \"platforms\", path = \".slug_test_builtin/platforms\")\n"
        )
    }

    pub(in crate::runtime::dice) mod general_repository_archive_tests {
        include!("tests/general_repository_archive_tests.rs");
    }

    #[test]
    fn runtime_keeps_the_explicit_process_host_arc() {
        let workspace = tempfile::tempdir().unwrap();
        let owner = ProcessHostOwner::unsupported();
        let runtime = WorkspaceRuntime::new(workspace.path(), owner.clone()).unwrap();
        assert!(Arc::ptr_eq(runtime.process_host(), &owner));
        assert_eq!(Arc::strong_count(&owner), 2);
    }

    #[test]
    fn cquery_evaluator_terminal_classification_is_narrow() {
        let evaluation = CqueryCommandError::from_evaluator_error(QueryError::evaluation(
            "argument set is empty",
        ));
        assert_eq!(evaluation.exit_code(), 1);
        assert_eq!(evaluation.to_string(), "argument set is empty");
        assert!(evaluation.missing_stderr().is_none());

        let syntax = CqueryCommandError::from_evaluator_error(QueryError::syntax("bad count"));
        assert!(matches!(syntax, CqueryCommandError::Request(_)));
        assert_eq!(syntax.exit_code(), 2);
        assert_eq!(
            CqueryCommandError::infrastructure("infrastructure").exit_code(),
            2
        );
    }

    #[test]
    fn cquery_loading_files_post_analysis_terminal_is_an_evaluation_error() {
        let terminal = CqueryCommandError::from_evaluator_error(QueryError::evaluation(
            "buildfiles() doesn't make sense for the configured target graph",
        ));
        assert_eq!(terminal.exit_code(), 1);
        assert_eq!(
            terminal.to_string(),
            "buildfiles() doesn't make sense for the configured target graph"
        );
    }

    #[test]
    fn cquery_siblings_post_analysis_terminal_only_checks_emptiness() {
        let empty = TargetSet::<&str>::default();
        let result = cquery_post_analysis_siblings(&empty).unwrap();
        assert!(result.iter().next().is_none());

        let mut nonempty = TargetSet::default();
        nonempty.insert("configured-rule");
        let error = cquery_post_analysis_siblings(&nonempty).unwrap_err();
        assert_eq!(
            error.to_string(),
            "siblings() not supported for post analysis queries"
        );
        let terminal = CqueryCommandError::from_evaluator_error(error);
        assert_eq!(terminal.exit_code(), 1);
        assert_eq!(
            terminal.to_string(),
            "siblings() not supported for post analysis queries"
        );
    }

    #[test]
    fn cquery_visible_post_analysis_terminal_preserves_vacuous_target_sets() {
        let empty = TargetSet::<&str>::default();
        let mut targets = TargetSet::default();
        targets.insert("target-b");
        targets.insert("target-a");
        targets.insert("target-b");
        let vacuous = cquery_post_analysis_visible(&empty, &targets).unwrap();
        assert_eq!(
            vacuous.iter().copied().collect::<Vec<_>>(),
            ["target-b", "target-a"]
        );

        let mut callers = TargetSet::default();
        callers.insert("caller");
        let empty_targets = cquery_post_analysis_visible(&callers, &empty).unwrap();
        assert!(empty_targets.iter().next().is_none());

        let error = cquery_post_analysis_visible(&callers, &targets).unwrap_err();
        assert_eq!(
            error.to_string(),
            "visible() is not supported on configured targets"
        );
        let terminal = CqueryCommandError::from_evaluator_error(error);
        assert_eq!(terminal.exit_code(), 1);
    }

    #[test]
    fn cquery_kind_maps_structural_kinds_and_fails_closed_as_a_request_terminal() {
        assert_eq!(
            cquery_target_kind_for_query(&ConfiguredNodeKind::SourceFile, None).unwrap(),
            "source file"
        );
        assert_eq!(
            cquery_target_kind_for_query(&ConfiguredNodeKind::GeneratedFile, None).unwrap(),
            "generated file"
        );
        assert_eq!(
            cquery_target_kind_for_query(&ConfiguredNodeKind::PackageGroup, None).unwrap(),
            "package group"
        );
        let error = cquery_target_kind_for_query(&ConfiguredNodeKind::Platform, None).unwrap_err();
        let terminal = CqueryCommandError::from_evaluator_error(error);
        assert!(matches!(terminal, CqueryCommandError::Request(_)));
        assert_eq!(terminal.exit_code(), 2);
        assert!(terminal.to_string().contains("Platform"));
    }

    #[test]
    fn cquery_label_kind_fails_closed_for_unadmitted_capability_free_nodes() {
        assert_eq!(
            cquery_target_kind(&ConfiguredNodeKind::SourceFile, None).unwrap(),
            "source file"
        );
        let error = cquery_target_kind(&ConfiguredNodeKind::Platform, None).unwrap_err();
        assert!(matches!(error, CqueryCommandError::Infrastructure(_)));
        assert!(error.to_string().contains("Platform"));
    }

    #[test]
    fn cquery_executables_uses_rule_capability_order_and_full_key_dedupe() {
        use slug_loading_v2::RuleCapability;

        #[derive(Clone)]
        struct MatrixTarget {
            key: ConfiguredTargetKey,
            capability: Option<RuleCapability>,
        }

        impl PartialEq for MatrixTarget {
            fn eq(&self, other: &Self) -> bool {
                self.key == other.key
            }
        }

        impl Eq for MatrixTarget {}

        impl Hash for MatrixTarget {
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.key.hash(state);
            }
        }

        let capability = |rule_class: &str, executable| RuleCapability {
            rule_class: rule_class.into(),
            executable,
            test_kind: None,
        };
        assert!(!is_cquery_executable_non_test(None));
        assert!(!is_cquery_executable_non_test(Some(&capability(
            "exec_rule",
            false
        ))));
        assert!(!is_cquery_executable_non_test(Some(&capability(
            "exported_test",
            true
        ))));
        assert!(is_cquery_executable_non_test(Some(&capability(
            "exec_rule",
            true
        ))));
        let target = |name: &str, capability| MatrixTarget {
            key: ConfiguredTargetKey::new(
                CanonicalLabel::parse(&format!("@@//pkg:{name}")).unwrap(),
                ConfigurationKey::target("matrix").unwrap(),
            ),
            capability,
        };
        let nonexec = target("nonexec", Some(capability("exec_rule", false)));
        let target_named_test = target("target_named_test", Some(capability("exec_rule", true)));
        let exported_test = target(
            "exported_test_target",
            Some(capability("exported_test", true)),
        );
        let executable = target("executable_non_test", Some(capability("exec_rule", true)));
        let no_capability = target("no_capability", None);
        let mut operand = TargetSet::default();
        for target in [
            nonexec,
            target_named_test,
            exported_test,
            executable.clone(),
            executable,
            no_capability,
        ] {
            operand.insert(target);
        }
        assert_eq!(operand.iter().count(), 5, "full configured key dedupes");
        let result = filter_cquery_executable_non_tests(&operand, |target| {
            is_cquery_executable_non_test(target.capability.as_ref())
        });
        assert_eq!(
            result
                .iter()
                .map(|target| target.key.label().target().as_str())
                .collect::<Vec<_>>(),
            ["target_named_test", "executable_non_test"],
        );
    }

    #[test]
    fn cquery_only_typed_missing_executable_analysis_uses_exit_one() {
        let workspace = tempfile::tempdir().unwrap();
        let command_policy = configured_test_command_policy(workspace.path());
        fs::write(
            workspace.path().join("MODULE.bazel"),
            configured_test_module("module(name = \"typed\")\n"),
        )
        .unwrap();
        fs::create_dir(workspace.path().join("pkg")).unwrap();
        fs::write(
            workspace.path().join("pkg/defs.bzl"),
            "def _missing(ctx): return [DefaultInfo()]\ndef _ordinary(ctx): return \"not a provider list\"\nmissing = rule(implementation = _missing, executable = True)\nordinary = rule(implementation = _ordinary)\n",
        )
        .unwrap();
        fs::write(
            workspace.path().join("pkg/BUILD.bazel"),
            "load(\":defs.bzl\", \"missing\", \"ordinary\")\nmissing(name = \"missing\")\nordinary(name = \"ordinary\")\n",
        )
        .unwrap();
        let runtime = test_runtime(workspace.path()).unwrap();
        let run = |expression: &str| {
            runtime
                .cquery_command_with_bzlmod_inputs(
                    expression,
                    true,
                    true,
                    command_policy.clone(),
                    BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                    LockfileMode::Update,
                    &[],
                    root_setting_overlay(None),
                )
                .unwrap()
        };
        let missing = run("//pkg:missing");
        let missing = missing.terminal_for_test().as_ref().as_ref().unwrap_err();
        assert!(matches!(
            missing,
            CqueryCommandError::ExecutableRuleMissingExecutable(_)
        ));
        assert_eq!(missing.exit_code(), 1);
        assert!(missing.missing_stderr().is_none());
        assert_eq!(
            missing.to_string(),
            "The rule 'missing' is executable. It needs to create an executable File and pass it as the 'executable' parameter to the DefaultInfo it returns."
        );

        let ordinary = run("//pkg:ordinary");
        let ordinary = ordinary.terminal_for_test().as_ref().as_ref().unwrap_err();
        assert!(matches!(ordinary, CqueryCommandError::Analysis(_)));
        assert_eq!(ordinary.exit_code(), 2);
    }

    #[derive(Debug, Clone, Allocative)]
    struct NativeDemandHandshakeKey {
        requests: Arc<[Arc<RepositoryMaterializationRequest>]>,
        path: PathObservationDemand,
        generations: NativeDemandGenerationBundle,
    }

    impl PartialEq for NativeDemandHandshakeKey {
        fn eq(&self, other: &Self) -> bool {
            self.requests == other.requests
                && self.path == other.path
                && self.generations == other.generations
        }
    }

    impl Eq for NativeDemandHandshakeKey {}

    impl Hash for NativeDemandHandshakeKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            for request in self.requests.iter() {
                request.id.workspace.hash(state);
                request.id.canonical_repo.hash(state);
            }
            self.path.hash(state);
            self.generations.workspace_revision.0.hash(state);
            self.generations.registry.0.hash(state);
            self.generations.repository.0.hash(state);
        }
    }

    impl fmt::Display for NativeDemandHandshakeKey {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "native-demand-handshake:{}:{:?}",
                self.requests
                    .iter()
                    .map(|request| request.id.canonical_repo.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
                self.path
            )
        }
    }

    #[async_trait]
    impl Key for NativeDemandHandshakeKey {
        type Value = slug_bzlmod_v2::SourcePreparationOutcome<Arc<str>>;

        async fn compute(
            &self,
            ctx: &mut DiceComputations,
            _cancellations: &CancellationContext,
        ) -> Self::Value {
            let workspace = self
                .requests
                .first()
                .expect("handshake has at least one repository")
                .id
                .workspace
                .clone();
            assert_eq!(
                ctx.compute(&RegistryRequestGenerationKey {
                    workspace: workspace.as_path().to_path_buf(),
                })
                .await
                .expect("the command injects its registry generation"),
                self.generations.registry
            );
            assert_eq!(
                ctx.compute(&RepositoryMaterializationGenerationKey {
                    workspace: workspace.as_path().to_path_buf(),
                })
                .await
                .expect("the command injects its repository generation"),
                self.generations.repository
            );
            let epoch = ctx
                .compute(&RepositoryMaterializationResultEpochKey {
                    workspace: workspace.clone(),
                })
                .await
                .expect("the command injects a complete repository epoch");
            let empty = RepositoryMaterializationResultEpoch::new(workspace.clone(), []).unwrap();
            if epoch == empty {
                let mut needs = slug_bzlmod_v2::SourcePreparationNeeds::path(
                    slug_workspace_v2::NeedPathObservations::singleton(self.path.clone()),
                );
                for request in self.requests.iter() {
                    needs = needs
                        .try_union(&slug_bzlmod_v2::SourcePreparationNeeds::repository(
                            request.as_ref().clone(),
                        ))
                        .expect("distinct handshake repositories");
                }
                return slug_bzlmod_v2::SourcePreparationOutcome::Need(needs);
            }
            let expected = RepositoryMaterializationResultEpoch::new(
                workspace,
                self.requests.iter().map(|request| {
                    slug_bzlmod_v2::RepositoryMaterializationEpochEntry {
                        request: request.clone(),
                        result: slug_bzlmod_v2::RepositoryMaterializationResult::Success(
                            slug_bzlmod_v2::RepositoryMaterializationSuccess::Local,
                        ),
                    }
                }),
            )
            .unwrap();
            assert_eq!(
                epoch, expected,
                "every retry injects the exact cumulative repository epoch"
            );
            match ctx
                .compute(&PathObservationKey::new(self.path.clone()))
                .await
                .expect("path observation projection computes")
            {
                PathOutcome::Need(need) => slug_bzlmod_v2::SourcePreparationOutcome::Need(
                    slug_bzlmod_v2::SourcePreparationNeeds::path(need),
                ),
                PathOutcome::Complete(_) => {
                    slug_bzlmod_v2::SourcePreparationOutcome::Complete("complete".into())
                }
            }
        }

        fn equality(x: &Self::Value, y: &Self::Value) -> bool {
            x.complete_eq(y)
        }

        fn validity(value: &Self::Value) -> bool {
            value.is_complete()
        }

        fn provide<'a>(&'a self, demand: &mut dice::Demand<'a>) {
            demand.provide_value_with(|| self.requests[0].clone());
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
    struct NativeDownloadHandshakeKey {
        request: Arc<SelectedExtensionDownloadRequest>,
    }

    impl fmt::Display for NativeDownloadHandshakeKey {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "native-download-handshake:{}",
                self.request.owner().unique_name()
            )
        }
    }

    #[async_trait]
    impl Key for NativeDownloadHandshakeKey {
        type Value = slug_bzlmod_v2::SourcePreparationOutcome<Arc<str>>;

        async fn compute(
            &self,
            ctx: &mut DiceComputations,
            _cancellations: &CancellationContext,
        ) -> Self::Value {
            let transaction = ctx
                .per_transaction_data()
                .data
                .get::<SelectedExtensionDownloadTransaction>()
                .expect("native command installs selected download transaction")
                .clone();
            assert_eq!(transaction.workspace(), self.request.workspace());
            if !transaction.is_authorized(self.request.owner()) {
                return slug_bzlmod_v2::SourcePreparationOutcome::Need(
                    slug_bzlmod_v2::SourcePreparationNeeds::selected_extension_download(
                        (*self.request).clone(),
                    ),
                );
            }
            let epoch = ctx
                .compute(&SelectedExtensionDownloadEpochKey::new(
                    self.request.workspace().clone(),
                    self.request.owner().clone(),
                ))
                .await
                .expect("authorized native command injects selected download epoch");
            match epoch {
                SelectedExtensionDownloadEpoch::Ready(verified)
                    if verified.request() == &self.request =>
                {
                    assert_eq!(transaction.get(self.request.owner()), Some(&verified));
                    ctx.compute(&slug_bzlmod_v2::UsedDownloadRequestKey::new(
                        self.request.clone(),
                    ))
                    .await
                    .expect("used request marker computes");
                    slug_bzlmod_v2::SourcePreparationOutcome::Complete("downloaded".into())
                }
                SelectedExtensionDownloadEpoch::Ready(_)
                | SelectedExtensionDownloadEpoch::AuthorizedEmpty => {
                    slug_bzlmod_v2::SourcePreparationOutcome::Need(
                        slug_bzlmod_v2::SourcePreparationNeeds::selected_extension_download(
                            (*self.request).clone(),
                        ),
                    )
                }
                SelectedExtensionDownloadEpoch::Unauthorized => {
                    panic!("authorized frontier cannot contain unauthorized download epoch")
                }
            }
        }

        fn equality(x: &Self::Value, y: &Self::Value) -> bool {
            x.complete_eq(y)
        }

        fn validity(value: &Self::Value) -> bool {
            value.is_complete()
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative)]
    struct NativeTerminalProbeKey;

    impl fmt::Display for NativeTerminalProbeKey {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("native-terminal-probe")
        }
    }

    #[async_trait]
    impl Key for NativeTerminalProbeKey {
        type Value = bool;

        async fn compute(
            &self,
            _ctx: &mut DiceComputations,
            _cancellations: &CancellationContext,
        ) -> Self::Value {
            true
        }

        fn equality(x: &Self::Value, y: &Self::Value) -> bool {
            x == y
        }
    }

    fn local_native_request(
        workspace: &NormalizedAbsolutePath,
        repository: &str,
        relative: &str,
    ) -> Arc<RepositoryMaterializationRequest> {
        use compact_str::CompactString;
        use slug_bzlmod_v2::OverrideAttributeValue;
        use slug_bzlmod_v2::RepoRuleId;
        use slug_bzlmod_v2::RepoSpec;
        use slug_bzlmod_v2::RepositoryMaterializationKind;
        use slug_bzlmod_v2::RepositoryMaterializationRequestId;
        use starlark_map::small_map::SmallMap;

        let logical_root = NormalizedAbsolutePath::new(workspace.as_path().join(relative)).unwrap();
        Arc::new(RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: workspace.clone(),
                canonical_repo: slug_identity_v2::CanonicalRepoName::new(repository).unwrap(),
            },
            repo_spec: RepoSpec {
                rule_id: RepoRuleId {
                    bzl_file: CanonicalLabel::parse(
                        "@@bazel_tools//tools/build_defs/repo:local.bzl",
                    )
                    .unwrap(),
                    rule_name: "local_repository".into(),
                },
                attributes: Arc::new(SmallMap::from_iter([(
                    CompactString::new("path"),
                    OverrideAttributeValue::String(relative.into()),
                )])),
            },
            kind: RepositoryMaterializationKind::Local { logical_root },
        })
    }

    fn native_host_file_demand(path: PathBuf) -> PathObservationDemand {
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(path).unwrap(),
            PathObservationOperation::FileBytes,
        )
    }

    fn synthetic_plan(
        id: u64,
        workspace: &NormalizedAbsolutePath,
        repositories: impl IntoIterator<Item = Arc<RepositoryMaterializationRequest>>,
        paths: impl IntoIterator<Item = PathObservationDemand>,
        terminal: Result<SyntheticCommandValue, SyntheticCommandError>,
    ) -> Arc<SyntheticCommandPlan> {
        Arc::new(SyntheticCommandPlan {
            id,
            workspace: workspace.clone(),
            repositories: repositories.into_iter().collect::<Vec<_>>().into(),
            paths: paths.into_iter().collect::<Vec<_>>().into(),
            terminal,
            retry_event: Some("retry-only".into()),
            terminal_event: Some("terminal-only".into()),
            behavior: SyntheticRootBehavior::Normal,
        })
    }

    fn accepted_output_text<T>(accepted: &AcceptedCommand<T>) -> Vec<&str> {
        accepted
            .batches_for_test()
            .iter()
            .flat_map(EventBatch::events)
            .map(|event| match event {
                EvaluationEvent::StarlarkPrint { text, .. } => text.as_str(),
                EvaluationEvent::Diagnostic { .. } => {
                    unreachable!("diagnostic events are not produced by this packet")
                }
                EvaluationEvent::RepositoryExecuteOutput { .. } => {
                    unreachable!("process output is not produced by this legacy fixture")
                }
            })
            .collect()
    }

    fn projected_output_text<T>(output: &crate::runtime::CommandOutput<T>) -> Vec<&str> {
        output
            .batches_for_test()
            .iter()
            .flat_map(EventBatch::events)
            .map(|event| match event {
                EvaluationEvent::StarlarkPrint { text, .. } => text.as_str(),
                EvaluationEvent::Diagnostic { .. } => {
                    unreachable!("diagnostic events are not produced by this packet")
                }
                EvaluationEvent::RepositoryExecuteOutput { .. } => {
                    unreachable!("process output is not produced by this legacy fixture")
                }
            })
            .collect()
    }

    mod query_command_tests {
        include!("tests/query_command_tests.rs");
    }

    fn configured_build_fixture_workspace() -> tempfile::TempDir {
        let parent =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/configured-build-fixtures");
        fs::create_dir_all(&parent).unwrap();
        tempfile::tempdir_in(parent.canonicalize().unwrap()).unwrap()
    }

    struct RealBuildCommandFixture {
        workspace: tempfile::TempDir,
        command_policy: BzlmodCommandPolicyKey,
        runtime: WorkspaceRuntime,
        target: TargetPattern,
    }

    impl RealBuildCommandFixture {
        fn new() -> Self {
            let workspace = configured_build_fixture_workspace();
            let command_policy = configured_test_command_policy(workspace.path());
            fs::write(
                workspace.path().join("MODULE.bazel"),
                configured_test_module("print(\"MODULE_EVENT\")\nmodule(name = \"driver\")\n"),
            )
            .unwrap();
            fs::write(
                workspace.path().join("BUILD.bazel"),
                "load(\"//pkg:defs.bzl\", \"string_setting\")\nstring_setting(name = \"setting\", build_setting_default = \"default\")\n",
            )
            .unwrap();
            fs::create_dir(workspace.path().join("pkg")).unwrap();
            fs::write(
                workspace.path().join("pkg/defs.bzl"),
                "print(\"BZL_EVENT\")\ndef _impl(ctx):\n    print(\"ANALYSIS_EVENT\")\n    return [DefaultInfo(files = depset([]))]\nprobe = rule(implementation = _impl)\ndef _setting(ctx): return []\nstring_setting = rule(implementation = _setting, build_setting = config.string(flag = True))\n",
            )
            .unwrap();
            fs::write(
                workspace.path().join("pkg/BUILD.bazel"),
                "load(\":defs.bzl\", \"probe\")\nprint(\"BUILD_EVENT\")\nprobe(name = \"probe\")\n",
            )
            .unwrap();
            let runtime = test_runtime(workspace.path()).unwrap();
            let target = TargetPattern::parse("//pkg:probe").unwrap();
            Self {
                workspace,
                command_policy,
                runtime,
                target,
            }
        }

        fn build(
            &self,
            runtime: &WorkspaceRuntime,
            targets: &[TargetPattern],
            setting: Option<&str>,
        ) -> Result<
            AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>,
            BuildCommandError,
        > {
            runtime.build_command_with_bzlmod_inputs(
                targets,
                self.command_policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                root_setting_overlay(setting),
            )
        }
    }

    #[test]
    fn real_build_cold_counts_and_event_order() {
        let fixture = RealBuildCommandFixture::new();
        let accepted = fixture
            .build(
                &fixture.runtime,
                std::slice::from_ref(&fixture.target),
                None,
            )
            .unwrap();
        let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
        assert_eq!(evaluation.loaded_package_count(), 1);
        assert_eq!(evaluation.analyzed_target_count(), 1);
        assert_eq!(evaluation.declared_action_count(), 0);
        assert_eq!(
            accepted_output_text(&accepted),
            ["MODULE_EVENT", "BZL_EVENT", "BUILD_EVENT", "ANALYSIS_EVENT"]
        );
    }

    #[test]
    fn real_build_warm_transition_restore_and_output_root() {
        let fixture = RealBuildCommandFixture::new();
        let accepted = fixture
            .build(
                &fixture.runtime,
                std::slice::from_ref(&fixture.target),
                None,
            )
            .unwrap();
        let c0 = accepted
            .terminal_for_test()
            .as_ref()
            .as_ref()
            .unwrap()
            .analyses()
            .next()
            .unwrap()
            .configured_target_key()
            .expect("current build analysis only contains configured nodes")
            .configuration()
            .clone();
        let warm = fixture
            .build(
                &fixture.runtime,
                std::slice::from_ref(&fixture.target),
                None,
            )
            .unwrap();
        assert!(warm.terminal_for_test().as_ref().is_ok());
        assert!(accepted_output_text(&warm).is_empty());

        let transitioned = fixture
            .build(
                &fixture.runtime,
                std::slice::from_ref(&fixture.target),
                Some("transitioned"),
            )
            .unwrap();
        let c1 = transitioned
            .terminal_for_test()
            .as_ref()
            .as_ref()
            .unwrap()
            .analyses()
            .next()
            .unwrap()
            .configured_target_key()
            .expect("current build analysis only contains configured nodes")
            .configuration()
            .clone();
        assert_ne!(c0, c1);
        assert_eq!(accepted_output_text(&transitioned), ["ANALYSIS_EVENT"]);
        assert_ne!(
            crate::runtime::configured_output_root(
                fixture.workspace.path(),
                &slug_build_api_v2::DerivedArtifactRoot::bin(
                    c0.slug_configuration().unwrap().clone()
                )
                .unwrap()
            ),
            crate::runtime::configured_output_root(
                fixture.workspace.path(),
                &slug_build_api_v2::DerivedArtifactRoot::bin(
                    c1.slug_configuration().unwrap().clone()
                )
                .unwrap()
            )
        );

        let restored = fixture
            .build(
                &fixture.runtime,
                std::slice::from_ref(&fixture.target),
                None,
            )
            .unwrap();
        let restored_configuration = restored
            .terminal_for_test()
            .as_ref()
            .as_ref()
            .unwrap()
            .analyses()
            .next()
            .unwrap()
            .configured_target_key()
            .expect("current build analysis only contains configured nodes")
            .configuration();
        assert_eq!(&c0, restored_configuration);
        assert!(accepted_output_text(&restored).is_empty());
    }

    #[test]
    fn real_build_empty_and_missing_target_terminal() {
        let fixture = RealBuildCommandFixture::new();
        let empty = fixture.build(&fixture.runtime, &[], None).unwrap();
        let evaluation = empty.terminal_for_test().as_ref().as_ref().unwrap();
        assert_eq!(evaluation.loaded_package_count(), 0);
        assert_eq!(evaluation.analyzed_target_count(), 0);

        let missing_runtime = test_runtime(fixture.workspace.path()).unwrap();
        let missing_target = TargetPattern::parse("//pkg:missing").unwrap();
        let missing = fixture
            .build(&missing_runtime, &[missing_target], None)
            .unwrap();
        let error = missing.terminal_for_test().as_ref().as_ref().unwrap_err();
        assert!(matches!(
            error.kind,
            BuildCommandErrorKind::TargetNotFound { .. }
        ));
        assert_eq!(
            error.to_string(),
            format!(
                "target `//pkg:missing` was not found in {}",
                fixture.workspace.path().join("pkg/BUILD.bazel").display()
            )
        );
        assert_eq!(
            accepted_output_text(&missing),
            ["MODULE_EVENT", "BZL_EVENT", "BUILD_EVENT"]
        );
    }

    #[test]
    fn real_build_analysis_error_publishes_and_recovers_without_validating_the_error_node() {
        let workspace = tempfile::tempdir().unwrap();
        let command_policy = configured_test_command_policy(workspace.path());
        fs::write(
            workspace.path().join("MODULE.bazel"),
            configured_test_module("module(name = \"driver\")\n"),
        )
        .unwrap();
        fs::write(
            workspace.path().join("defs.bzl"),
            "def _impl(ctx): return [DefaultInfo()]\nprobe_rule = rule(implementation = _impl, attrs = {\"dep\": attr.label()})\ndef _fail(ctx): fail(\"RETAINED_ANALYSIS_FAILURE\")\nbroken_rule = rule(implementation = _fail)\n",
        )
        .unwrap();
        fs::write(
            workspace.path().join("BUILD.bazel"),
            "load(\":defs.bzl\", \"broken_rule\", \"probe_rule\")\nbroken_rule(name = \"bad\")\nalias(name = \"broken\", actual = \":bad\")\nprobe_rule(name = \"probe\", dep = \":broken\")\n",
        )
        .unwrap();
        let runtime = test_runtime(workspace.path()).unwrap();
        let target = TargetPattern::parse("//:probe").unwrap();
        let build = |runtime: &WorkspaceRuntime| {
            runtime.build_command_with_bzlmod_inputs(
                std::slice::from_ref(&target),
                command_policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                root_setting_overlay(None),
            )
        };

        let failed = build(&runtime).unwrap();
        let error = failed.terminal_for_test().as_ref().as_ref().unwrap_err();
        assert!(error.is_analysis_error());
        assert!(error.to_string().contains("RETAINED_ANALYSIS_FAILURE"));

        fs::write(
            workspace.path().join("BUILD.bazel"),
            "load(\":defs.bzl\", \"probe_rule\")\nprobe_rule(name = \"leaf\")\nalias(name = \"broken\", actual = \":leaf\")\nprobe_rule(name = \"probe\", dep = \":broken\")\n",
        )
        .unwrap();
        let recovered = build(&runtime).unwrap();
        assert!(recovered.terminal_for_test().as_ref().is_ok());
    }

    struct RetainedConfigurationFixture {
        workspace: tempfile::TempDir,
        command_policy: BzlmodCommandPolicyKey,
        target: TargetPattern,
    }

    impl RetainedConfigurationFixture {
        fn new() -> Self {
            let workspace = configured_build_fixture_workspace();
            let command_policy = configured_test_command_policy(workspace.path());
            fs::write(
                workspace.path().join("MODULE.bazel"),
                configured_test_module(
                    "print(\"MODULE_EVENT\")\nmodule(name = \"configuration_driver\")\n",
                ),
            )
            .unwrap();
            fs::write(
                workspace.path().join("defs.bzl"),
                r#"SettingInfo = provider(fields = {"value": "value"})
def _setting(ctx):
    return [SettingInfo(value = ctx.build_setting_value)]
string_setting = rule(implementation = _setting, build_setting = config.string(flag = True))
def _consumer(ctx):
    print("CONSUMER_ANALYSIS")
    out = ctx.actions.declare_file("consumer.txt")
    ctx.actions.write(out, ctx.attr._setting[SettingInfo].value + "\n")
    return [DefaultInfo(files = depset([out]))]
consumer = rule(implementation = _consumer, attrs = {"_setting": attr.label(default = "//:setting")})
def _left(settings, attr):
    return {"//:setting": "left"}
left = transition(implementation = _left, inputs = [], outputs = ["//:setting"])
def _parent(ctx):
    print("PARENT_ANALYSIS")
    out = ctx.actions.declare_file("parent.txt")
    ctx.actions.write(out, "parent\n")
    return [DefaultInfo(files = depset([out]))]
parent = rule(implementation = _parent, attrs = {"child": attr.label(cfg = left)})
def _top(ctx):
    print("TOP_ANALYSIS")
    out = ctx.actions.declare_file("top.txt")
    ctx.actions.write(out, "top\n")
    return [DefaultInfo(files = depset([out]))]
top = rule(implementation = _top, attrs = {"child": attr.label()})
"#,
            )
            .unwrap();
            fs::write(
                workspace.path().join("BUILD.bazel"),
                "load(\":defs.bzl\", \"consumer\", \"parent\", \"string_setting\", \"top\")\nprint(\"BUILD_EVENT\")\nstring_setting(name = \"setting\", build_setting_default = \"default\")\nconsumer(name = \"consumer\")\nparent(name = \"parent\", child = \":consumer\")\ntop(name = \"top\", child = \":parent\")\n",
            )
            .unwrap();
            let target = TargetPattern::parse("//:parent").unwrap();
            Self {
                workspace,
                command_policy,
                target,
            }
        }

        fn build(
            &self,
            runtime: &WorkspaceRuntime,
            setting: Option<&str>,
        ) -> Result<
            AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>,
            BuildCommandError,
        > {
            runtime.build_command_with_bzlmod_inputs(
                std::slice::from_ref(&self.target),
                self.command_policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                root_setting_overlay(setting),
            )
        }
    }

    #[test]
    fn retained_configuration_c0_c1_c0_topology_and_events() {
        let fixture = RetainedConfigurationFixture::new();
        let configuration_for =
            |accepted: &AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>,
             label: &str| {
                accepted
                    .terminal_for_test()
                    .as_ref()
                    .as_ref()
                    .unwrap()
                    .analyses()
                    .find(|analysis| analysis.key().label().to_string() == label)
                    .unwrap()
                    .configured_target_key()
                    .expect("current build analysis only contains configured nodes")
                    .configuration()
                    .clone()
            };
        let topology_for =
            |accepted: &AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>| {
                accepted
                    .terminal_for_test()
                    .as_ref()
                    .as_ref()
                    .unwrap()
                    .analyses()
                    .map(|analysis| {
                        (
                            analysis.key().label().to_string(),
                            analysis
                                .providers()
                                .names()
                                .map(|name| name.to_string())
                                .collect::<Vec<_>>(),
                            analysis
                                .actions()
                                .iter()
                                .flat_map(|action| action.outputs())
                                .map(|output| output.root_relative_path().to_owned())
                                .collect::<Vec<_>>(),
                        )
                    })
                    .collect::<Vec<_>>()
            };

        let retained = test_runtime(fixture.workspace.path()).unwrap();
        let c0_build = fixture.build(&retained, None).unwrap();
        let c0 = configuration_for(&c0_build, "@@//:parent");
        assert_eq!(configuration_string_option(&c0, "@@//:setting"), None);
        assert!(accepted_output_text(&c0_build).contains(&"PARENT_ANALYSIS"));
        assert!(accepted_output_text(&c0_build).contains(&"CONSUMER_ANALYSIS"));
        let c0_topology = topology_for(&c0_build);

        let c1_build = fixture.build(&retained, Some("command")).unwrap();
        let c1 = configuration_for(&c1_build, "@@//:parent");
        assert_eq!(
            configuration_string_option(&c1, "@@//:setting"),
            Some("command")
        );
        assert_ne!(c0, c1);
        assert!(accepted_output_text(&c1_build).contains(&"PARENT_ANALYSIS"));
        assert!(!accepted_output_text(&c1_build).contains(&"CONSUMER_ANALYSIS"));
        assert_eq!(c0_topology, topology_for(&c1_build));
        assert_ne!(
            crate::runtime::configured_output_root(
                fixture.workspace.path(),
                &slug_build_api_v2::DerivedArtifactRoot::bin(
                    c0.slug_configuration().unwrap().clone()
                )
                .unwrap()
            ),
            crate::runtime::configured_output_root(
                fixture.workspace.path(),
                &slug_build_api_v2::DerivedArtifactRoot::bin(
                    c1.slug_configuration().unwrap().clone()
                )
                .unwrap()
            )
        );

        let restored_build = fixture.build(&retained, None).unwrap();
        let restored = configuration_for(&restored_build, "@@//:parent");
        assert_eq!(c0, restored);
        assert_eq!(c0_topology, topology_for(&restored_build));
    }

    #[test]
    fn retained_configuration_fresh_and_transitive_transition() {
        let fixture = RetainedConfigurationFixture::new();
        let configuration_for =
            |accepted: &AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>,
             label: &str| {
                accepted
                    .terminal_for_test()
                    .as_ref()
                    .as_ref()
                    .unwrap()
                    .analyses()
                    .find(|analysis| analysis.key().label().to_string() == label)
                    .unwrap()
                    .configured_target_key()
                    .expect("current build analysis only contains configured nodes")
                    .configuration()
                    .clone()
            };
        let retained = test_runtime(fixture.workspace.path()).unwrap();
        let c0_build = fixture.build(&retained, None).unwrap();
        let c0 = configuration_for(&c0_build, "@@//:parent");
        let fresh = test_runtime(fixture.workspace.path()).unwrap();
        let one_shot_build = fixture.build(&fresh, None).unwrap();
        let one_shot = configuration_for(&one_shot_build, "@@//:parent");
        assert_eq!(c0, one_shot);
        assert_eq!(
            c0.slug_configuration().unwrap().projection(),
            one_shot.slug_configuration().unwrap().projection()
        );

        let transitive_runtime = test_runtime(fixture.workspace.path()).unwrap();
        let top = TargetPattern::parse("//:top").unwrap();
        let transitive_c0 = transitive_runtime
            .build_command_with_bzlmod_inputs(
                std::slice::from_ref(&top),
                fixture.command_policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                root_setting_overlay(None),
            )
            .unwrap();
        let transitive_parent = configuration_for(&transitive_c0, "@@//:parent");
        let transitive_consumer = configuration_for(&transitive_c0, "@@//:consumer");
        assert_eq!(transitive_parent, c0);
        assert_eq!(
            configuration_string_option(&transitive_consumer, "@@//:setting"),
            Some("left")
        );
    }

    #[test]
    fn retained_configuration_top_change_and_setting_default() {
        let fixture = RetainedConfigurationFixture::new();
        let configuration_for =
            |accepted: &AcceptedCommand<Arc<Result<BuildCommandEvaluation, BuildCommandError>>>,
             label: &str| {
                accepted
                    .terminal_for_test()
                    .as_ref()
                    .as_ref()
                    .unwrap()
                    .analyses()
                    .find(|analysis| analysis.key().label().to_string() == label)
                    .unwrap()
                    .configured_target_key()
                    .expect("current build analysis only contains configured nodes")
                    .configuration()
                    .clone()
            };
        let transitive_runtime = test_runtime(fixture.workspace.path()).unwrap();
        let top = TargetPattern::parse("//:top").unwrap();
        transitive_runtime
            .build_command_with_bzlmod_inputs(
                std::slice::from_ref(&top),
                fixture.command_policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                root_setting_overlay(None),
            )
            .unwrap();
        let transitive_c1 = transitive_runtime
            .build_command_with_bzlmod_inputs(
                std::slice::from_ref(&top),
                fixture.command_policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                root_setting_overlay(Some("command")),
            )
            .unwrap();
        assert!(accepted_output_text(&transitive_c1).contains(&"TOP_ANALYSIS"));
        assert!(accepted_output_text(&transitive_c1).contains(&"PARENT_ANALYSIS"));
        assert!(!accepted_output_text(&transitive_c1).contains(&"CONSUMER_ANALYSIS"));

        let setting_runtime = test_runtime(fixture.workspace.path()).unwrap();
        let setting_target = TargetPattern::parse("//:setting").unwrap();
        let setting_build = setting_runtime
            .build_command_with_bzlmod_inputs(
                std::slice::from_ref(&setting_target),
                fixture.command_policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                root_setting_overlay(None),
            )
            .unwrap();
        assert_eq!(
            configuration_string_option(
                &configuration_for(&setting_build, "@@//:setting"),
                "@@//:setting",
            ),
            None
        );
    }

    #[test]
    fn cquery_drives_only_the_requested_root_across_platform_retries() {
        use std::ops::RangeInclusive;

        let workspace = tempfile::tempdir().unwrap();
        let command_policy = configured_test_command_policy(workspace.path());
        fs::write(
            workspace.path().join("MODULE.bazel"),
            configured_test_module("module(name = \"driver\")\n"),
        )
        .unwrap();
        fs::create_dir(workspace.path().join("pkg")).unwrap();
        fs::write(
            workspace.path().join("pkg/defs.bzl"),
            "def _impl(ctx):\n    return [DefaultInfo(files = depset([]))]\nprobe = rule(implementation = _impl)\n",
        )
        .unwrap();
        fs::write(
            workspace.path().join("pkg/BUILD.bazel"),
            "load(\":defs.bzl\", \"probe\")\nprobe(name = \"probe\")\n",
        )
        .unwrap();
        let activation_audit = Arc::new(ExternalQueryActivationAudit::default());
        let runtime = test_runtime(workspace.path())
            .unwrap()
            .with_activation_audit(activation_audit.clone());
        let run = |target: &str| {
            runtime.cquery_command_with_bzlmod_inputs(
                target,
                true,
                true,
                command_policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                root_setting_overlay(None),
            )
        };
        let assert_roots = |phase: &str, label: &str, expected_count: RangeInclusive<usize>| {
            let roots = activation_audit.take_configured_roots();
            assert!(
                expected_count.contains(&roots.len()),
                "{phase} cquery activated {} configured roots, expected {expected_count:?}",
                roots.len(),
            );
            for root in roots {
                let serialized = root.stable_serialize();
                assert!(serialized.starts_with(&format!("{label} [target:slugcfg-v2:")));
                assert!(serialized.ends_with(']'));
            }
        };
        let target = "//pkg:probe";
        let cold = run(target).unwrap();
        let cold_evaluation = cold.terminal_for_test().as_ref().as_ref().unwrap();
        assert_eq!(cold_evaluation.starlark_label_stdout(), "@@//pkg:probe\n");
        assert!(
            cold_evaluation
                .analyses()
                .next()
                .unwrap()
                .actions()
                .is_empty()
        );
        assert!(accepted_output_text(&cold).is_empty());
        // Retry batching can reduce cold activations while keeping the same root.
        let retried_activations = 2..=15;
        assert_roots("cold", "@@//pkg:probe", retried_activations.clone());

        let warm = run(target).unwrap();
        assert!(warm.terminal_for_test().as_ref().is_ok());
        assert!(accepted_output_text(&warm).is_empty());
        assert_roots("warm", "@@//pkg:probe", 1..=1);

        let missing = "//pkg:missing";
        let missing_result = run(missing).unwrap();
        let error = missing_result
            .terminal_for_test()
            .as_ref()
            .as_ref()
            .unwrap_err();
        assert_eq!(error.missing_stderr().unwrap().lines().count(), 3);
        assert!(accepted_output_text(&missing_result).is_empty());
        assert_roots("missing", "@@//pkg:missing", 0..=0);

        let recovered = run(target).unwrap();
        assert_eq!(
            recovered
                .terminal_for_test()
                .as_ref()
                .as_ref()
                .unwrap()
                .starlark_label_stdout(),
            "@@//pkg:probe\n"
        );
        assert!(accepted_output_text(&recovered).is_empty());
        assert_roots("recovered", "@@//pkg:probe", retried_activations);

        fs::write(
            workspace.path().join("pkg/BUILD.bazel"),
            "load(\":defs.bzl\", \"probe\")\nprobe(name = \"probe\")\n# cquery edit\n",
        )
        .unwrap();
        let build_edit = run(target).unwrap();
        assert!(build_edit.terminal_for_test().as_ref().is_ok());
        assert!(accepted_output_text(&build_edit).is_empty());
        assert_roots("BUILD edit", "@@//pkg:probe", 1..=1);

        fs::write(
            workspace.path().join("pkg/defs.bzl"),
            "def _impl(ctx):\n    return [DefaultInfo(files = depset([]))]\nprobe = rule(implementation = _impl)\n# cquery edit\n",
        )
        .unwrap();
        let bzl_edit = run(target).unwrap();
        assert!(bzl_edit.terminal_for_test().as_ref().is_ok());
        assert!(accepted_output_text(&bzl_edit).is_empty());
        assert_roots("bzl edit", "@@//pkg:probe", 1..=1);
    }

    #[test]
    fn cquery_analysis_error_retains_sidecars_from_successful_sibling_roots() {
        let workspace = tempfile::tempdir().unwrap();
        let command_policy = configured_test_command_policy(workspace.path());
        fs::write(
            workspace.path().join("MODULE.bazel"),
            configured_test_module("module(name = \"driver\")\n"),
        )
        .unwrap();
        fs::create_dir(workspace.path().join("pkg")).unwrap();
        fs::write(
            workspace.path().join("pkg/defs.bzl"),
            "def _impl(ctx):\n    print(ctx.label.name)\n    return [DefaultInfo()]\n\ndef _broken(ctx):\n    fail('CQUERY_SIBLING_FAILURE')\n\nprobe = rule(implementation = _impl)\nbroken = rule(implementation = _broken)\n",
        )
        .unwrap();
        fs::write(
            workspace.path().join("pkg/BUILD.bazel"),
            "load(\":defs.bzl\", \"broken\", \"probe\")\nprobe(name = \"ok\")\nbroken(name = \"bad\")\n",
        )
        .unwrap();
        let runtime = test_runtime(workspace.path()).unwrap();
        let accepted = runtime
            .cquery_command_with_bzlmod_inputs(
                "//pkg:ok + //pkg:bad",
                true,
                true,
                command_policy,
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                root_setting_overlay(None),
            )
            .unwrap();

        let Err(CqueryCommandError::Analysis(error)) = accepted.terminal_for_test().as_ref() else {
            panic!("expected the broken sibling's analysis failure");
        };
        assert!(error.to_string().contains("CQUERY_SIBLING_FAILURE"));
        assert_eq!(accepted_output_text(&accepted), ["ok"]);
    }

    struct CqueryDepsFixture {
        workspace: tempfile::TempDir,
        command_policy: BzlmodCommandPolicyKey,
        runtime: WorkspaceRuntime,
    }

    impl CqueryDepsFixture {
        fn new() -> Self {
            let workspace = tempfile::tempdir().unwrap();
            let command_policy = configured_test_command_policy(workspace.path());
            fs::write(
                workspace.path().join("MODULE.bazel"),
                configured_test_module("module(name = \"deps\")\n"),
            )
            .unwrap();
            fs::write(workspace.path().join("defs.bzl"), CQUERY_DELEGATING_DEFS).unwrap();
            fs::write(
                workspace.path().join("BUILD.bazel"),
                CQUERY_DELEGATING_BUILD,
            )
            .unwrap();
            fs::write(workspace.path().join("source.txt"), "source\n").unwrap();
            let runtime = test_runtime(workspace.path()).unwrap();
            Self {
                workspace,
                command_policy,
                runtime,
            }
        }

        fn run(
            &self,
            expression: &str,
            include_implicit: bool,
            include_tool: bool,
        ) -> Result<
            AcceptedCommand<Arc<Result<CqueryCommandEvaluation, CqueryCommandError>>>,
            CqueryCommandError,
        > {
            self.runtime.cquery_command_with_bzlmod_inputs(
                expression,
                include_implicit,
                include_tool,
                self.command_policy.clone(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                &[],
                root_setting_overlay(None),
            )
        }
    }

    fn cquery_deps_topology(evaluation: &CqueryCommandEvaluation) -> (Vec<String>, Vec<String>) {
        let mut graph = evaluation.graph_stdout();
        for analysis in evaluation.analyses() {
            let Some(key) = analysis.configured_target_key() else {
                continue;
            };
            let Some(configuration) = key.configuration().slug_configuration() else {
                continue;
            };
            let name = if configuration_string_option(key.configuration(), "@@//:setting")
                == Some("transitioned")
            {
                "transition"
            } else {
                "base"
            };
            graph = graph.replace(&configuration.projection().to_string(), name);
        }
        let mut nodes = graph
            .lines()
            .filter(|line| line.starts_with("  \"") && !line.contains(" -> "))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        nodes.sort_unstable();
        let mut edges = graph
            .lines()
            .filter(|line| line.contains(" -> "))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        edges.sort_unstable();
        (nodes, edges)
    }

    fn assert_cquery_deps_topology(
        evaluation: &CqueryCommandEvaluation,
        expected_nodes: &[&str],
        expected_edges: &[&str],
    ) {
        let (nodes, edges) = cquery_deps_topology(evaluation);
        assert_eq!(
            nodes,
            expected_nodes
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            edges,
            expected_edges
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn cquery_graph_occurrences_keep_duplicate_visible_edges_in_retained_order() {
        use slug_analysis_v2::ConfiguredEdgeKind;

        let node = |label| ConfiguredNodeKey::null(CanonicalLabel::parse(label).unwrap());
        let first = node("@@//:first");
        let second = node("@@//:second");
        let outside = node("@@//:outside");
        let mut selected = TargetSet::default();
        selected.insert(second.clone());
        selected.insert(first.clone());
        let edges = [
            ConfiguredEdge::new(first.clone(), ConfiguredEdgeKind::Source),
            ConfiguredEdge::new(first.clone(), ConfiguredEdgeKind::ToolchainRequirement),
            ConfiguredEdge::new(outside, ConfiguredEdgeKind::Source),
            ConfiguredEdge::new(second, ConfiguredEdgeKind::GeneratedBy),
            ConfiguredEdge::new(first, ConfiguredEdgeKind::Source),
        ];
        let parent = node("@@//:parent");
        let visible =
            cquery_graph_occurrences(&parent, &edges, true, |key| selected.get_index_of(key))
                .collect::<Vec<_>>();
        assert_eq!(
            visible,
            [(0, &edges[0], 1), (3, &edges[3], 0), (4, &edges[4], 1)]
        );
    }

    #[test]
    fn cquery_graph_orders_exact_equal_label_vertices_and_deduplicates_only_dot_edges() {
        use slug_analysis_v2::ConfiguredEdgeKind;
        use slug_build_api_v2::ProviderCollection;
        use slug_build_api_v2::RunfilesPackageDepset;

        let label = |name: &str| CanonicalLabel::parse(name).unwrap();
        let config = build_test_configuration("base");
        let key = |name| ConfiguredTargetKey::new(label(name), config.clone());
        let root = key("@@//:root");
        let leaf_a = key("@@//:a");
        let leaf_b = key("@@//:b");
        let twin_a = key("@@//:twin").with_toolchain_execution_platform(Arc::new(label("@@//:a")));
        let twin_b = key("@@//:twin").with_toolchain_execution_platform(Arc::new(label("@@//:b")));
        let source = |target: &ConfiguredTargetKey| {
            ConfiguredEdge::new(target.clone().into(), ConfiguredEdgeKind::Source)
        };
        let root_edges = vec![
            source(&twin_b),
            source(&key("@@//:outside")),
            source(&root),
            source(&twin_a),
            ConfiguredEdge::new(
                leaf_a.clone().into(),
                ConfiguredEdgeKind::ToolchainRequirement,
            ),
            source(&twin_a),
        ];
        let twin_a_edges = vec![source(&leaf_a)];
        let twin_b_edges = vec![source(&leaf_b)];
        let mut targets = TargetSet::default();
        for (key, edges) in [
            (twin_b, twin_b_edges),
            (root.clone(), root_edges),
            (leaf_b, Vec::new()),
            (twin_a, twin_a_edges),
            (leaf_a, Vec::new()),
        ] {
            let display = cquery_label_mode_label(&key.clone().into());
            let analysis = ConfiguredNodeResult::new_rule(
                key,
                ProviderCollection::from_values(Vec::new(), false).unwrap(),
                None,
                RunfilesPackageDepset::empty(),
            )
            .with_edges(edges);
            targets.insert(cquery_result_target(Arc::new(analysis), display).unwrap());
        }
        let evaluation = CqueryCommandEvaluation {
            targets,
            include_tool: true,
        };
        let projection = config.slug_configuration().unwrap().projection();
        let dot = format!(
            concat!(
                "digraph mygraph {{\n",
                "  node [shape=box];\n",
                "  \"//:root ({0})\"\n",
                "  \"//:root ({0})\" -> \"//:twin ({0})\"\n",
                "  \"//:root ({0})\" -> \"//:twin ({0})\"\n",
                "  \"//:twin ({0})\"\n",
                "  \"//:twin ({0})\" -> \"//:b ({0})\"\n",
                "  \"//:twin ({0})\"\n",
                "  \"//:twin ({0})\" -> \"//:a ({0})\"\n",
                "  \"//:b ({0})\"\n",
                "  \"//:a ({0})\"\n",
                "}}\n",
            ),
            projection,
        );
        assert_eq!(evaluation.graph_stdout(), dot);
        let root = evaluation
            .analyses()
            .find(|node| node.configured_target_key() == Some(&root))
            .unwrap();
        let raw_ordinals = evaluation
            .graph_occurrences(root)
            .map(|(ordinal, _, _)| ordinal)
            .collect::<Vec<_>>();
        assert_eq!(raw_ordinals, [0, 2, 3, 5]);
    }

    #[test]
    fn cquery_deps_traverses_explicit_tools_and_filters_by_configuration_role() {
        let fixture = CqueryDepsFixture::new();
        fs::write(
            fixture.workspace.path().join("tool_nodes.bzl"),
            r#"def _impl(ctx):
    return [DefaultInfo()]
node = rule(implementation = _impl, attrs = {
    "dep": attr.label(),
    "tools": attr.label_list(cfg = "exec", allow_files = True),
})
"#,
        )
        .unwrap();
        fs::write(
            fixture.workspace.path().join("BUILD.bazel"),
            r#"load(":tool_nodes.bzl", "node")
exports_files(["source.txt"])
node(name = "root", dep = ":same", tools = [":same", ":source.txt"])
node(name = "same", dep = ":leaf")
node(name = "leaf")
"#,
        )
        .unwrap();

        let kind = |key: &ConfiguredNodeKey| {
            key.configured_target()
                .map(|target| target.configuration().kind())
        };
        for include_tool in [true, false] {
            let accepted = fixture.run("deps(//:root)", false, include_tool).unwrap();
            let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
            let mut rows = evaluation
                .analyses()
                .map(|node| (node.key().label().to_string(), kind(node.key())))
                .collect::<Vec<_>>();
            let mut expected = vec![
                ("@@//:root".to_owned(), Some(ConfigurationKind::Target)),
                ("@@//:same".to_owned(), Some(ConfigurationKind::Target)),
                ("@@//:leaf".to_owned(), Some(ConfigurationKind::Target)),
                ("@@//:source.txt".to_owned(), None),
            ];
            if include_tool {
                expected.extend([
                    ("@@//:same".to_owned(), Some(ConfigurationKind::Exec)),
                    ("@@//:leaf".to_owned(), Some(ConfigurationKind::Exec)),
                ]);
            }
            rows.sort_unstable();
            expected.sort_unstable();
            assert_eq!(rows, expected);

            for (ordinal, analysis) in evaluation.analyses().enumerate() {
                assert_eq!(evaluation.selected_node_index(analysis.key()), Some(ordinal));
            }
            let root = evaluation.analyses().next().unwrap();
            let exec_edge = root
                .edges()
                .iter()
                .find(|edge| edge.tool() && kind(edge.target()) == Some(ConfigurationKind::Exec))
                .expect("the retained root has its original exec edge");
            assert_eq!(
                evaluation.selected_node_index(exec_edge.target()).is_some(),
                include_tool
            );
            let visible_exec_attribute_kinds = evaluation
                .graph_occurrences(root)
                .filter(|(_, edge, _)| edge.tool())
                .map(|(_, edge, _)| kind(edge.target()))
                .collect::<Vec<_>>();
            assert_eq!(
                visible_exec_attribute_kinds,
                if include_tool {
                    vec![Some(ConfigurationKind::Exec), None]
                } else {
                    vec![None]
                }
            );
        }
    }

    #[test]
    fn cquery_deps_converges_native_constraints_without_changing_action_selection() {
        use slug_analysis_v2::ConfiguredEdgeKind;

        let fixture = CqueryDepsFixture::new();
        let platforms = fixture.workspace.path().join(".slug_test_builtin/platforms");
        for (relative, contents) in registered_builtin_fixture::PLATFORM_CONSTRAINT_SOURCES {
            let path = platforms.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        fs::write(
            platforms.join("BUILD.bazel"),
            "package(default_visibility=['//visibility:public'])\n\
             constraint_setting(name='incompatible_setting')\n\
             constraint_value(name='incompatible', constraint_setting=':incompatible_setting')\n",
        )
        .unwrap();
        fs::write(
            platforms.join("host/BUILD.bazel"),
            "exports_files(['constraints.bzl'])\nplatform(name='host', constraint_values=['@@//:value'])\n",
        )
        .unwrap();
        let (module, mut defs, build) = resolved_write_sources(
            &configured_test_module("module(name = \"no_config\")\n"),
            "setting_a",
            &[(
                "constraint_value(name = \"value\", constraint_setting = \":setting_a\")",
                "constraint_value(name = \"value\", constraint_setting = \":setting_a\", visibility = [\"//visibility:public\"])",
            )],
        );
        defs.push_str(
            r#"
def _constraint_witness(ctx):
    out = ctx.actions.declare_file("witness.txt")
    ctx.actions.write(out, ctx.attr.marker)
    return [DefaultInfo(files = depset([out]))]
constraint_witness = rule(
    implementation = _constraint_witness,
    attrs = {
        "value": attr.label(),
        "tool_value": attr.label(cfg = "exec"),
        "platform_dep": attr.label(),
        "source": attr.label(allow_single_file = True),
        "marker": attr.string(),
    },
    toolchains = ["//:type"],
)
"#,
        );
        let build = format!(
            r#"load(":defs.bzl", "constraint_witness")
{build}
exports_files(["source.txt"])
constraint_witness(name = "root", value = ":value", tool_value = ":value",
    platform_dep = ":platform", source = ":source.txt",
    marker = select({{":value": "selected", "//conditions:default": "fallback"}}))
"#
        );
        for (name, content) in [
            ("MODULE.bazel", module),
            ("defs.bzl", defs),
            ("BUILD.bazel", build),
        ] {
            fs::write(fixture.workspace.path().join(name), content).unwrap();
        }
        for include_tool in [true, false] {
            let accepted = fixture.run("deps(//:root)", false, include_tool).unwrap();
            let evaluation = accepted.terminal_for_test().as_ref().as_ref().unwrap();
            let node = |name: &str| {
                evaluation
                    .analyses()
                    .find(|node| node.key().label().target().as_str() == name)
                    .unwrap()
            };
            let root = node("root");
            let value = node("value");
            let setting = node("setting_a");
            for constraint in [value, setting] {
                assert_eq!(
                    constraint
                        .configured_target_key()
                        .unwrap()
                        .configuration()
                        .kind(),
                    ConfigurationKind::NoConfig
                );
                assert!(constraint.actions().is_empty());
                assert_eq!(
                    evaluation
                        .analyses()
                        .filter(|node| node.key().label() == constraint.key().label())
                        .count(),
                    1
                );
            }
            assert!(node("source.txt").configured_target_key().is_none());
            let key = value.configured_target_key().unwrap();
            let configuration = slug_configuration_v2::SlugConfiguration::no_config();
            let witness = format!(
                r#"{{"slug_cquery_no_config":{{"version":1,"configuration":"{}"}}}}"#,
                configuration.projection(),
            );
            assert!(
                evaluation
                    .bootstrap_graph_sidecar_stderr()
                    .lines()
                    .filter(|line| line.starts_with(r#"{"slug_cquery_no_config":"#))
                    .eq([witness.as_str()])
            );
            assert_eq!(
                key.configuration().slug_configuration(),
                Some(&configuration)
            );
            let decorated =
                configuration.with_starlark_option(slug_configuration_v2::StarlarkOption::string(
                    CanonicalLabel::parse("@@//:flag").unwrap(),
                    "foreign",
                    slug_configuration_v2::StarlarkOptionScope::Target,
                ));
            for invalid in [
                key.clone().with_toolchain_execution_platform(Arc::new(
                    CanonicalLabel::parse("@@//:platform").unwrap(),
                )),
                slug_analysis_v2::ConfiguredTargetKey::new(
                    key.label().clone(),
                    ConfigurationKey::from_slug(decorated),
                ),
            ] {
                assert!(
                    ConfiguredNodeAnalysisObservationKey::new(
                        NormalizedAbsolutePath::new("/workspace").unwrap(),
                        invalid,
                    )
                    .unwrap_err()
                    .to_string()
                    .contains("noncanonical NoConfig analysis key")
                );
            }
            let incoming = evaluation
                .graph_occurrences(root)
                .filter(|(_, edge, _)| edge.target() == value.key())
                .map(|(_, edge, _)| edge.kind())
                .collect::<Vec<_>>();
            assert!(matches!(
                incoming.as_slice(),
                [
                    ConfiguredEdgeKind::Attribute { .. },
                    ConfiguredEdgeKind::Attribute { .. },
                    ConfiguredEdgeKind::SelectorCondition,
                ]
            ));
            assert!(
                evaluation
                    .graph_occurrences(node("platform"))
                    .any(|(_, edge, _)| edge.target() == value.key())
            );
            assert!(
                evaluation
                    .graph_occurrences(value)
                    .any(|(_, edge, _)| edge.target() == setting.key())
            );
            let [action] = root.actions() else {
                panic!("one witness action")
            };
            assert!(matches!(
                action.kind(),
                slug_build_api_v2::ActionKind::Write { content, .. } if content == "selected"
            ));
            let context = action.context();
            let execution = context.execution_platform().unwrap();
            assert_eq!(execution.configuration().kind(), ConfigurationKind::Exec);
            let [constraint] = context.platform_constraints() else {
                panic!("one selected constraint")
            };
            assert_eq!(constraint.constraint_value().label(), value.key().label());
            assert_eq!(
                constraint.constraint_setting().label(),
                setting.key().label()
            );
            assert_eq!(
                constraint.constraint_value().configuration(),
                execution.configuration()
            );
            assert_eq!(
                constraint.constraint_setting().configuration(),
                execution.configuration()
            );
        }
    }

    #[test]
    fn cquery_deps_preflight_depth_null_and_identity() {
        let fixture = CqueryDepsFixture::new();
        let run = |expression: &str, include_implicit: bool, include_tool: bool| {
            fixture.run(expression, include_implicit, include_tool)
        };

        let default_error = run("deps(//:root)", true, true).unwrap_err();
        assert!(matches!(default_error, CqueryCommandError::Request(_)));
        assert!(default_error.to_string().contains("--noimplicit_deps"));

        let depth_zero = run("deps(//:root, 0)", false, true).unwrap();
        let depth_zero = depth_zero.terminal_for_test().as_ref().as_ref().unwrap();
        assert_eq!(depth_zero.starlark_label_stdout(), "@@//:root\n");
        assert!(
            depth_zero
                .label_kind_stdout()
                .unwrap()
                .starts_with("ordinary_rule rule //:root (slugcfg-v2:")
        );

        let full = run("deps(//:root)", false, true).unwrap();
        let full = full.terminal_for_test().as_ref().as_ref().unwrap();
        assert_eq!(
            full.starlark_label_stdout(),
            "@@//:root\n@@//:ordinary\n@@//:ordinary\n@@//:alias_outer\n@@//:source.txt\n@@//:producer.out\n@@//:vis_top\n@@//:alias_inner\n@@//:producer\n"
        );
        assert_eq!(
            full.label_stdout()
                .lines()
                .map(|line| line.split_once(" (").unwrap().0)
                .collect::<Vec<_>>(),
            [
                "//:root",
                "//:ordinary",
                "//:ordinary",
                "//:alias_outer",
                "//:source.txt",
                "//:producer.out",
                "//:vis_top",
                "//:alias_inner",
                "//:producer",
            ]
        );
        assert!(full.label_stdout().contains("//:source.txt (null)\n"));
        assert!(full.label_stdout().contains("//:vis_top (null)\n"));
        assert_eq!(
            full.label_kind_stdout()
                .unwrap()
                .lines()
                .map(|line| line.split_once(" (").unwrap().0)
                .collect::<Vec<_>>(),
            [
                "ordinary_rule rule //:root",
                "ordinary_rule rule //:ordinary",
                "ordinary_rule rule //:ordinary",
                "alias rule //:alias_outer",
                "source file //:source.txt",
                "generated file //:producer.out",
                "package group //:vis_top",
                "alias rule //:alias_inner",
                "producer rule //:producer",
            ]
        );
        assert!(
            full.label_kind_stdout()
                .unwrap()
                .contains("source file //:source.txt (null)\n")
        );
        assert!(
            full.label_kind_stdout()
                .unwrap()
                .contains("package group //:vis_top (null)\n")
        );
        assert!(!full.starlark_label_stdout().contains("vis_leaf"));
        let ordinary = full
            .analyses()
            .filter(|analysis| analysis.key().label().target().as_str() == "ordinary")
            .map(|analysis| analysis.key().clone())
            .collect::<Vec<_>>();
        assert_eq!(ordinary.len(), 2);
        assert_ne!(ordinary[0], ordinary[1]);
    }

    #[test]
    fn cquery_deps_structural_filter_and_duplicate_identity() {
        let fixture = CqueryDepsFixture::new();
        let run = |expression: &str, include_implicit: bool, include_tool: bool| {
            fixture.run(expression, include_implicit, include_tool)
        };
        let structural = run(
            "kind('^(source file|generated file|package group)$', deps(//:root))",
            false,
            true,
        )
        .unwrap();
        let structural = structural.terminal_for_test().as_ref().as_ref().unwrap();
        assert_eq!(
            structural.starlark_label_stdout(),
            "@@//:source.txt\n@@//:producer.out\n@@//:vis_top\n"
        );
        assert!(structural.label_stdout().contains("//:source.txt (null)\n"));
        assert!(structural.label_stdout().contains("//:vis_top (null)\n"));
        assert_eq!(
            structural
                .label_kind_stdout()
                .unwrap()
                .lines()
                .map(|line| line.split_once(" (").unwrap().0)
                .collect::<Vec<_>>(),
            [
                "source file //:source.txt",
                "generated file //:producer.out",
                "package group //:vis_top",
            ]
        );
        assert_eq!(
            structural
                .graph_stdout()
                .lines()
                .filter(|line| line.contains(" -> "))
                .count(),
            0
        );
        let structural_chain = run(
            "filter('^(//:source\\.txt|//:producer\\.out|//:vis_top)$', kind('^(source file|generated file|package group)$', deps(//:root)))",
            false,
            true,
        )
        .unwrap();
        let structural_chain = structural_chain
            .terminal_for_test()
            .as_ref()
            .as_ref()
            .unwrap();
        assert_eq!(structural_chain.label_stdout(), structural.label_stdout());
        assert_eq!(
            structural_chain.starlark_label_stdout(),
            structural.starlark_label_stdout()
        );
        assert_eq!(
            structural_chain.label_kind_stdout().unwrap(),
            structural.label_kind_stdout().unwrap()
        );
        assert_eq!(structural_chain.graph_stdout(), structural.graph_stdout());

        let duplicates = run(
            "filter('^//:ordinary$', kind('^ordinary_rule rule$', deps(//:root)))",
            false,
            true,
        )
        .unwrap();
        let duplicates = duplicates.terminal_for_test().as_ref().as_ref().unwrap();
        assert_eq!(
            duplicates.starlark_label_stdout(),
            "@@//:ordinary\n@@//:ordinary\n"
        );
        assert_eq!(duplicates.analyses().count(), 2);
        assert_eq!(
            duplicates
                .graph_stdout()
                .lines()
                .filter(|line| line.contains(" -> "))
                .count(),
            0
        );
    }

    #[test]
    fn cquery_deps_depth_zero_and_full_topology() {
        let fixture = CqueryDepsFixture::new();
        let run = |expression: &str, include_implicit: bool, include_tool: bool| {
            fixture.run(expression, include_implicit, include_tool)
        };
        let depth_zero = run("deps(//:root, 0)", false, true).unwrap();
        let depth_zero = depth_zero.terminal_for_test().as_ref().as_ref().unwrap();
        assert_cquery_deps_topology(depth_zero, &["  \"//:root (base)\""], &[]);

        let reverse = run("rdeps(deps(//:root), //:ordinary)", false, true).unwrap();
        let reverse = reverse.terminal_for_test().as_ref().as_ref().unwrap();
        assert_eq!(
            reverse.starlark_label_stdout(),
            "@@//:ordinary\n@@//:ordinary\n@@//:root\n@@//:alias_inner\n@@//:alias_outer\n"
        );
        assert_eq!(reverse.analyses().count(), 5);
        assert_eq!(reverse.label_stdout().lines().count(), 5);
        assert_eq!(reverse.label_kind_stdout().unwrap().lines().count(), 5);
        assert_cquery_deps_topology(
            reverse,
            &[
                "  \"//:alias_inner (base)\"",
                "  \"//:alias_outer (base)\"",
                "  \"//:ordinary (base)\"",
                "  \"//:ordinary (transition)\"",
                "  \"//:root (base)\"",
            ],
            &[
                "  \"//:alias_inner (base)\" -> \"//:ordinary (base)\"",
                "  \"//:alias_outer (base)\" -> \"//:alias_inner (base)\"",
                "  \"//:root (base)\" -> \"//:alias_outer (base)\"",
                "  \"//:root (base)\" -> \"//:ordinary (base)\"",
                "  \"//:root (base)\" -> \"//:ordinary (transition)\"",
            ],
        );
    }

    #[test]
    fn cquery_deps_zero_and_one_reverse_topology() {
        let fixture = CqueryDepsFixture::new();
        let run = |expression: &str| fixture.run(expression, false, true).unwrap();
        let reverse_zero = run("rdeps(deps(//:root), //:ordinary, 0)");
        let reverse_zero = reverse_zero.terminal_for_test().as_ref().as_ref().unwrap();
        assert_eq!(
            reverse_zero.starlark_label_stdout(),
            "@@//:ordinary\n@@//:ordinary\n"
        );
        assert_cquery_deps_topology(
            reverse_zero,
            &["  \"//:ordinary (base)\"", "  \"//:ordinary (transition)\""],
            &[],
        );
        let reverse_one = run("rdeps(deps(//:root), //:ordinary, 1)");
        let reverse_one = reverse_one.terminal_for_test().as_ref().as_ref().unwrap();
        assert_eq!(
            reverse_one.starlark_label_stdout(),
            "@@//:ordinary\n@@//:ordinary\n@@//:root\n@@//:alias_inner\n"
        );
        assert_cquery_deps_topology(
            reverse_one,
            &[
                "  \"//:alias_inner (base)\"",
                "  \"//:ordinary (base)\"",
                "  \"//:ordinary (transition)\"",
                "  \"//:root (base)\"",
            ],
            &[
                "  \"//:alias_inner (base)\" -> \"//:ordinary (base)\"",
                "  \"//:root (base)\" -> \"//:ordinary (base)\"",
                "  \"//:root (base)\" -> \"//:ordinary (transition)\"",
            ],
        );
    }

    #[test]
    fn cquery_deps_full_and_upper_reverse_bounds() {
        let fixture = CqueryDepsFixture::new();
        let run = |expression: &str| fixture.run(expression, false, true).unwrap();
        let reverse = run("rdeps(deps(//:root), //:ordinary)");
        let reverse = reverse.terminal_for_test().as_ref().as_ref().unwrap();
        for depth in ["2", "2147483647"] {
            let bounded = run(&format!("rdeps(deps(//:root), //:ordinary, {depth})"));
            assert_eq!(
                bounded
                    .terminal_for_test()
                    .as_ref()
                    .as_ref()
                    .unwrap()
                    .graph_stdout(),
                reverse.graph_stdout(),
                "depth {depth}"
            );
        }
    }

    #[test]
    fn cquery_deps_negative_reverse_is_empty() {
        let fixture = CqueryDepsFixture::new();
        let negative = fixture
            .run(
                "rdeps(deps(//:root), //:ordinary, '-2147483648')",
                false,
                true,
            )
            .unwrap();
        let negative = negative.terminal_for_test().as_ref().as_ref().unwrap();
        assert!(negative.label_stdout().is_empty());
        assert!(negative.starlark_label_stdout().is_empty());
        assert!(negative.label_kind_stdout().unwrap().is_empty());
        assert_eq!(
            negative.graph_stdout(),
            "digraph mygraph {\n  node [shape=box];\n}\n"
        );
    }

    #[rustfmt::skip] macro_rules! cquery_deps_eval {
        ($binding:ident, $fixture:ident, $expression:expr, $implicit:expr, $tool:expr) => {
            let $binding = $fixture.run($expression, $implicit, $tool).unwrap();
            let $binding = $binding.terminal_for_test().as_ref().as_ref().unwrap();
        };
    }

    #[rustfmt::skip] macro_rules! assert_same_cquery_evaluation {
        ($actual:ident, $expected:ident, $message:expr) => {
            assert_eq!($actual.label_stdout(), $expected.label_stdout(), "{}", $message);
            assert_eq!($actual.label_kind_stdout().unwrap(), $expected.label_kind_stdout().unwrap(), "{}", $message);
            assert_eq!($actual.starlark_label_stdout(), $expected.starlark_label_stdout(), "{}", $message);
            assert_eq!($actual.graph_stdout(), $expected.graph_stdout(), "{}", $message);
            assert_eq!($actual.analyses().map(|analysis| analysis.key().clone()).collect::<Vec<_>>(), $expected.analyses().map(|analysis| analysis.key().clone()).collect::<Vec<_>>(), "{} configured keys", $message);
        };
    }

    #[rustfmt::skip] macro_rules! cquery_deps_direct_normalized_test {
        ($name:ident, $depth:literal) => {
            #[test]
            fn $name() {
                let fixture = CqueryDepsFixture::new();
                cquery_deps_eval!(direct, fixture, &format!("rdeps(//:root, //:ordinary{})", $depth), false, true);
                cquery_deps_eval!(normalized, fixture, &format!("rdeps(deps(//:root), //:ordinary{})", $depth), false, true);
                assert_same_cquery_evaluation!(direct, normalized, $depth);
            }
        };
    }
    cquery_deps_direct_normalized_test!(cquery_deps_direct_normalized_default, "");
    cquery_deps_direct_normalized_test!(cquery_deps_direct_normalized_negative, ", '-2147483648'");
    cquery_deps_direct_normalized_test!(cquery_deps_direct_normalized_zero, ", 0");
    cquery_deps_direct_normalized_test!(cquery_deps_direct_normalized_one, ", 1");
    cquery_deps_direct_normalized_test!(cquery_deps_direct_normalized_max, ", 2147483647");

    #[rustfmt::skip] macro_rules! cquery_deps_filtered_bound_test {
        ($name:ident, $depth:literal) => {
            #[test]
            fn $name() {
                let fixture = CqueryDepsFixture::new();
                cquery_deps_eval!(expected, fixture, &format!("rdeps(deps(//:root), //:ordinary{})", $depth), false, true);
                cquery_deps_eval!(filtered, fixture, &format!("filter('.*', rdeps(//:root, //:ordinary{}))", $depth), false, true);
                assert_same_cquery_evaluation!(filtered, expected, $depth);
            }
        };
    }

    #[rustfmt::skip] #[test] fn cquery_deps_filtered_default_and_max() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(expected, fixture, "rdeps(deps(//:root), //:ordinary)", false, true);
        for (depth, expression) in [("", "filter('.*', rdeps(//:root, //:ordinary))"), (", 2147483647", "filter('.*', rdeps(//:root, //:ordinary, 2147483647))")] {
            cquery_deps_eval!(filtered, fixture, expression, false, true);
            assert_same_cquery_evaluation!(filtered, expected, depth);
        }
    }
    cquery_deps_filtered_bound_test!(cquery_deps_filtered_negative, ", '-2147483648'");
    cquery_deps_filtered_bound_test!(cquery_deps_filtered_zero, ", 0");
    cquery_deps_filtered_bound_test!(cquery_deps_filtered_one, ", 1");

    #[rustfmt::skip] #[test] fn cquery_deps_selected_subgraph() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(selected, fixture, "filter('ordinary|alias_', rdeps(//:root, //:ordinary))", false, true);
        assert_eq!(selected.analyses().count(), 4);
        assert_cquery_deps_topology(selected,
            &["  \"//:alias_inner (base)\"", "  \"//:alias_outer (base)\"", "  \"//:ordinary (base)\"", "  \"//:ordinary (transition)\""],
            &["  \"//:alias_inner (base)\" -> \"//:ordinary (base)\"", "  \"//:alias_outer (base)\" -> \"//:alias_inner (base)\""]);
    }

    #[rustfmt::skip] #[test] fn cquery_deps_empty_kind_empty_and_aliases() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(filtered_empty, fixture, "filter('never-matches', rdeps(//:root, //:ordinary))", false, true);
        assert!(filtered_empty.label_stdout().is_empty());
        assert_eq!(filtered_empty.graph_stdout(), "digraph mygraph {\n  node [shape=box];\n}\n");
        cquery_deps_eval!(kind_empty, fixture, "kind('^producer rule$', rdeps(//:root, //:ordinary))", false, true);
        assert!(kind_empty.label_stdout().is_empty());
        cquery_deps_eval!(aliases, fixture, "kind('^alias rule$', rdeps(//:root, //:ordinary))", false, true);
        assert_cquery_deps_topology(aliases, &["  \"//:alias_inner (base)\"", "  \"//:alias_outer (base)\""], &["  \"//:alias_outer (base)\" -> \"//:alias_inner (base)\""]);
    }

    #[rustfmt::skip] #[test] fn cquery_deps_kind_zero_and_bounded_zero() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(kind_zero, fixture, "kind('^ordinary_rule rule$', rdeps(//:root, //:ordinary, 0))", false, true);
        assert_eq!(kind_zero.starlark_label_stdout(), "@@//:ordinary\n@@//:ordinary\n");
        let zero_keys = kind_zero.analyses().map(|analysis| analysis.key().clone()).collect::<Vec<_>>();
        assert_eq!(zero_keys.len(), 2);
        assert_ne!(zero_keys[0], zero_keys[1]);
        cquery_deps_eval!(bounded, fixture, "kind('^ordinary_rule rule$', rdeps(//:root, //:ordinary, 0))", false, true);
        assert_eq!(bounded.graph_stdout(), kind_zero.graph_stdout(), "depth 0");
    }

    #[rustfmt::skip] #[test] fn cquery_deps_kind_full_one_and_max() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(kind_full, fixture, "kind('^ordinary_rule rule$', rdeps(//:root, //:ordinary))", false, true);
        assert_eq!(kind_full.starlark_label_stdout(), "@@//:ordinary\n@@//:ordinary\n@@//:root\n");
        assert_cquery_deps_topology(kind_full,
            &["  \"//:ordinary (base)\"", "  \"//:ordinary (transition)\"", "  \"//:root (base)\""],
            &["  \"//:root (base)\" -> \"//:ordinary (base)\"", "  \"//:root (base)\" -> \"//:ordinary (transition)\""]);
        for depth in ["1", "2147483647"] {
            cquery_deps_eval!(bounded, fixture, &format!("kind('^ordinary_rule rule$', rdeps(//:root, //:ordinary, {depth}))"), false, true);
            assert_eq!(bounded.graph_stdout(), kind_full.graph_stdout(), "depth {depth}");
        }
    }

    #[rustfmt::skip] #[test] fn cquery_deps_negative_bounds() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(bounded, fixture, "kind('^ordinary_rule rule$', rdeps(//:root, //:ordinary, '-1'))", false, true);
        assert_eq!(bounded.graph_stdout(), "digraph mygraph {\n  node [shape=box];\n}\n", "depth '-1'");
        cquery_deps_eval!(max_negative, fixture, "rdeps(deps(//:root, 2147483647), //:ordinary, '-1')", false, true);
        assert!(max_negative.label_stdout().is_empty());
    }

    #[rustfmt::skip] macro_rules! cquery_deps_inner_bounds_test {
        ($name:ident, $first:literal, $second:literal) => {
            #[test]
            fn $name() {
                let fixture = CqueryDepsFixture::new();
                cquery_deps_eval!(reverse, fixture, "rdeps(deps(//:root), //:ordinary)", false, true);
                let reverse_keys = reverse.analyses().map(|analysis| analysis.key().clone()).collect::<Vec<_>>();
                for inner in [$first, $second] {
                    cquery_deps_eval!(normalized, fixture, &format!("rdeps(deps(//:root, {inner}), //:ordinary)"), false, true);
                    assert_eq!(normalized.graph_stdout(), reverse.graph_stdout(), "inner {inner} graph");
                    assert_eq!(normalized.analyses().map(|analysis| analysis.key().clone()).collect::<Vec<_>>(), reverse_keys, "inner {inner} configured keys");
                }
            }
        };
    }
    cquery_deps_inner_bounds_test!(cquery_deps_inner_zero_and_one, "0", "1");
    cquery_deps_inner_bounds_test!(cquery_deps_inner_two_and_max, "2", "2147483647");

    #[rustfmt::skip] #[test] fn cquery_deps_composed_zero() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(reverse_zero, fixture, "rdeps(deps(//:root), //:ordinary, 0)", false, true);
        cquery_deps_eval!(composed, fixture, "rdeps(deps(//:root, 0), //:ordinary, 0)", false, true);
        assert_eq!(composed.graph_stdout(), reverse_zero.graph_stdout());
    }

    #[rustfmt::skip] #[test] fn cquery_deps_broken_unreachable_and_missing() {
        let fixture = CqueryDepsFixture::new();
        let broken = fixture.run("//:broken", false, true).unwrap();
        assert!(broken.terminal_for_test().as_ref().as_ref().unwrap_err().to_string().contains("seed must not be analyzed"));
        cquery_deps_eval!(unreachable, fixture, "rdeps(//:root, //:broken)", false, true);
        assert!(unreachable.label_stdout().is_empty());
        assert_eq!(unreachable.analyses().count(), 0);
        let missing = fixture.run("rdeps(//:root, //:missing)", false, true).unwrap();
        assert!(matches!(missing.terminal_for_test().as_ref().as_ref().unwrap_err(), CqueryCommandError::MissingTarget { requested, .. } if requested.as_ref() == "//:missing"));
    }

    #[rustfmt::skip] macro_rules! cquery_deps_regex_precedence_test {
        ($name:ident, $operator:literal) => {
            #[test]
            fn $name() {
                let fixture = CqueryDepsFixture::new();
                for suffix in ["rdeps(//:universe_missing, //:ordinary))", "rdeps(//:root, //:missing))"] {
                    let invalid = fixture.run(&format!("{}('(', {}", $operator, suffix), false, true).unwrap();
                    assert!(matches!(invalid.terminal_for_test().as_ref().as_ref().unwrap_err(), CqueryCommandError::Request(message) if message.contains("invalid Slug regex")));
                }
            }
        };
    }
    cquery_deps_regex_precedence_test!(cquery_deps_filter_regex_precedence, "filter");
    cquery_deps_regex_precedence_test!(cquery_deps_kind_regex_precedence, "kind");

    #[rustfmt::skip] #[test] fn cquery_deps_universe_default_and_transitioned_seed() {
        let fixture = CqueryDepsFixture::new();
        let bad_universe = fixture.run("rdeps(//:universe_missing, //pending:seed)", false, true).unwrap();
        assert!(matches!(bad_universe.terminal_for_test().as_ref().as_ref().unwrap_err(), CqueryCommandError::MissingTarget { requested, .. } if requested.as_ref() == "//:universe_missing"));
        let default_seed = fixture.run("//:transition_only", false, true).unwrap();
        assert!(default_seed.terminal_for_test().as_ref().as_ref().unwrap_err().to_string().contains("default seed must not be analyzed"));
        cquery_deps_eval!(transitioned, fixture, "rdeps(//:transition_root, //:transition_only, 0)", false, true);
        assert_eq!(transitioned.starlark_label_stdout(), "@@//:transition_only\n");
    }

    #[rustfmt::skip] #[test] fn cquery_deps_build_edit_restore_lifecycle() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(reverse, fixture, "rdeps(deps(//:root), //:ordinary)", false, true);
        let expected_reverse_graph = reverse.graph_stdout();
        fs::write(fixture.workspace.path().join("BUILD.bazel"), CQUERY_DELEGATING_BUILD.replace("aliased = \":alias_outer\"", "aliased = \":ordinary\"")).unwrap();
        cquery_deps_eval!(bypass, fixture, "rdeps(deps(//:root), //:ordinary)", false, true);
        assert_eq!(bypass.starlark_label_stdout(), "@@//:ordinary\n@@//:ordinary\n@@//:root\n");
        fs::write(fixture.workspace.path().join("BUILD.bazel"), CQUERY_DELEGATING_BUILD).unwrap();
        cquery_deps_eval!(restored, fixture, "rdeps(deps(//:root), //:ordinary)", false, true);
        assert_eq!(restored.graph_stdout(), expected_reverse_graph);
    }

    #[rustfmt::skip] #[test] fn cquery_deps_depth_one_topology() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(depth_one, fixture, "deps(//:root, 1)", false, true);
        assert_cquery_deps_topology(depth_one,
            &["  \"//:alias_outer (base)\"", "  \"//:ordinary (base)\"", "  \"//:ordinary (transition)\"", "  \"//:producer.out (base)\"", "  \"//:root (base)\"", "  \"//:source.txt (null)\"", "  \"//:vis_top (null)\""],
            &["  \"//:root (base)\" -> \"//:alias_outer (base)\"", "  \"//:root (base)\" -> \"//:ordinary (base)\"", "  \"//:root (base)\" -> \"//:ordinary (transition)\"", "  \"//:root (base)\" -> \"//:producer.out (base)\"", "  \"//:root (base)\" -> \"//:source.txt (null)\"", "  \"//:root (base)\" -> \"//:vis_top (null)\""]);
    }

    #[rustfmt::skip] #[test] fn cquery_deps_full_and_depth_two() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(full, fixture, "deps(//:root)", false, true);
        cquery_deps_eval!(depth_two, fixture, "deps(//:root, 2)", false, true);
        assert_cquery_deps_topology(depth_two,
            &["  \"//:alias_inner (base)\"", "  \"//:alias_outer (base)\"", "  \"//:ordinary (base)\"", "  \"//:ordinary (transition)\"", "  \"//:producer (base)\"", "  \"//:producer.out (base)\"", "  \"//:root (base)\"", "  \"//:source.txt (null)\"", "  \"//:vis_top (null)\""],
            &["  \"//:alias_inner (base)\" -> \"//:ordinary (base)\"", "  \"//:alias_outer (base)\" -> \"//:alias_inner (base)\"", "  \"//:producer.out (base)\" -> \"//:producer (base)\"", "  \"//:root (base)\" -> \"//:alias_outer (base)\"", "  \"//:root (base)\" -> \"//:ordinary (base)\"", "  \"//:root (base)\" -> \"//:ordinary (transition)\"", "  \"//:root (base)\" -> \"//:producer.out (base)\"", "  \"//:root (base)\" -> \"//:source.txt (null)\"", "  \"//:root (base)\" -> \"//:vis_top (null)\""]);
        assert_eq!(cquery_deps_topology(depth_two), cquery_deps_topology(full));
    }

    #[rustfmt::skip] #[test] fn cquery_deps_full_and_depth_max() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(full, fixture, "deps(//:root)", false, true);
        cquery_deps_eval!(depth_max, fixture, "deps(//:root, 2147483647)", false, true);
        assert_eq!(cquery_deps_topology(depth_max), cquery_deps_topology(full));
        assert_eq!(depth_max.label_kind_stdout().unwrap(), full.label_kind_stdout().unwrap());
    }

    #[rustfmt::skip] #[test] fn cquery_deps_full_and_without_tools() {
        let fixture = CqueryDepsFixture::new();
        cquery_deps_eval!(full, fixture, "deps(//:root)", false, true);
        cquery_deps_eval!(without_tools, fixture, "deps(//:root)", false, false);
        assert_eq!(without_tools.starlark_label_stdout(), full.starlark_label_stdout());
        assert_eq!(without_tools.graph_stdout(), full.graph_stdout());
    }

    mod generated_owner_path_tests {
        include!("tests/generated_owner_path_tests.rs");
    }

    mod cquery_command_tests {
        include!("tests/cquery_command_tests.rs");
    }

    mod repository_host_input_tests {
        include!("tests/repository_host_input_tests.rs");
    }

    fn accepted_native_snapshot(runtime: &WorkspaceRuntime) -> AcceptedNativeDemandSnapshot {
        runtime
            .native_demand_sessions
            .state
            .lock()
            .unwrap()
            .accepted
            .clone()
    }

    fn assert_current_native_snapshot(
        runtime: &WorkspaceRuntime,
        expected: &AcceptedNativeDemandSnapshot,
    ) {
        let retained = accepted_native_snapshot(runtime);
        assert_eq!(retained.inputs, expected.inputs);
        assert_eq!(retained.repository_results, expected.repository_results);
        assert_eq!(retained.path_observations, expected.path_observations);
        assert_eq!(
            retained.repository_environment_frontier,
            expected.repository_environment_frontier
        );
        assert_eq!(retained.selected, expected.selected);
        assert_eq!(retained.events, expected.events);
        runtime.runtime.block_on(async {
            let updater = runtime
                .dice
                .updater_with_data(runtime.user_computation_data(None).unwrap());
            let mut transaction = updater.existing_state().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            let workspace = runtime.workspace.clone();
            assert_eq!(
                transaction
                    .compute(&NativeDemandWorkspaceRevisionKey {
                        workspace: workspace.clone(),
                    })
                    .await
                    .unwrap(),
                NativeDemandWorkspaceRevision(expected.inputs.generations.workspace_revision)
            );
            assert_eq!(
                transaction
                    .compute(&RegistryRequestGenerationKey {
                        workspace: workspace.clone(),
                    })
                    .await
                    .unwrap(),
                expected.inputs.generations.registry
            );
            assert_eq!(
                transaction
                    .compute(&RepositoryMaterializationGenerationKey {
                        workspace: workspace.clone(),
                    })
                    .await
                    .unwrap(),
                expected.inputs.generations.repository
            );
            assert_eq!(
                transaction
                    .compute(&RootModuleCommandPolicyKey {
                        workspace: workspace.clone(),
                    })
                    .await
                    .unwrap(),
                slug_bzlmod_v2::RootModuleCommandPolicy::from(
                    expected.inputs.request.command_policy.clone()
                )
            );
            assert_eq!(
                transaction
                    .compute(&RootModuleEnvironmentPolicyKey {
                        workspace: workspace.clone(),
                    })
                    .await
                    .unwrap(),
                slug_bzlmod_v2::RootModuleEnvironmentPolicy::from(
                    expected.inputs.request.environment_policy.clone()
                )
            );
            assert_eq!(
                transaction
                    .compute(&RootModuleLockfileModeKey {
                        workspace: workspace.clone(),
                    })
                    .await
                    .unwrap(),
                slug_bzlmod_v2::RootModuleLockfileMode::from(
                    expected.inputs.request.lockfile_mode.clone()
                )
            );
            assert_eq!(
                transaction
                    .compute(&RootModuleRegistryUrlsKey {
                        workspace: workspace.clone(),
                    })
                    .await
                    .unwrap(),
                slug_bzlmod_v2::RootModuleRegistryUrls::from(
                    expected.inputs.request.registry_urls.clone()
                )
            );
            assert_eq!(
                transaction
                    .compute(&RepositoryMaterializationResultEpochKey {
                        workspace: NormalizedAbsolutePath::new(workspace).unwrap(),
                    })
                    .await
                    .unwrap(),
                expected.repository_results
            );
            for (demand, result) in expected.path_observations.observations() {
                assert_eq!(
                    transaction
                        .compute(&slug_workspace_v2::PathObservationInputKey::new(
                            demand.clone()
                        ))
                        .await
                        .unwrap()
                        .as_ref(),
                    Some(result)
                );
            }
            assert!(transaction.compute(&PathObservationEpochKey).await.is_err());
        });
    }

    #[test]
    fn synthetic_driver_enforces_strict_progress_terminal_output_and_fresh_nonreplay() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        fs::create_dir(root.join("vendor")).unwrap();
        fs::create_dir(root.join("vendor-aux")).unwrap();
        fs::write(root.join("first.txt"), "first").unwrap();
        fs::write(root.join("second.txt"), "second").unwrap();
        let normalized = NormalizedAbsolutePath::new(root.clone()).unwrap();
        let first_repo = local_native_request(&normalized, "dep+", "vendor");
        let second_repo = local_native_request(&normalized, "aux+", "vendor-aux");
        let first_path = native_host_file_demand(root.join("first.txt"));
        let second_path = native_host_file_demand(root.join("second.txt"));
        let plan = synthetic_plan(
            100,
            &normalized,
            [first_repo, second_repo],
            [first_path, second_path],
            Ok(SyntheticCommandValue::Build("built".into())),
        );
        let root_key = SyntheticCommandRoot::Build(SyntheticBuildRootKey { plan });
        let runtime = test_runtime(&root).unwrap();

        let first = runtime
            .drive_synthetic_command(
                NativeDemandRequestInputBundle::normalized_initial(),
                root_key.clone(),
            )
            .unwrap();
        assert_eq!(
            first.accepted.terminal_for_test(),
            &Ok(SyntheticCommandValue::Build("built".into()))
        );
        assert_eq!(first.attempts, 4);
        assert_eq!(first.terminal_root_count, 1);
        assert_eq!(accepted_output_text(&first.accepted), ["terminal-only"]);
        assert_eq!(
            runtime.native_demand_sessions.take_trace(),
            [
                NativeDemandTestTrace::SelectedInjectionCommitted,
                NativeDemandTestTrace::TerminalTransactionDropped,
                NativeDemandTestTrace::MaterializerAccepted,
                NativeDemandTestTrace::AcceptedSnapshotReplaced,
                NativeDemandTestTrace::OutputBufferMoved,
                NativeDemandTestTrace::LeaseClosed,
            ]
        );
        let mut projections = 0;
        let projected = first.accepted.project(|terminal| {
            projections += 1;
            assert_eq!(terminal, &Ok(SyntheticCommandValue::Build("built".into())));
            crate::runtime::TerminalOutput::new(0, "stdout".into(), "stderr".into())
        });
        assert_eq!(projections, 1);
        assert_eq!(
            projected.terminal_for_test(),
            &Ok(SyntheticCommandValue::Build("built".into()))
        );
        assert_eq!(
            projected.output_for_test(),
            &crate::runtime::TerminalOutput::new(0, "stdout".into(), "stderr".into())
        );
        assert_eq!(projected_output_text(&projected), ["terminal-only"]);

        let fresh = runtime
            .drive_synthetic_command(
                NativeDemandRequestInputBundle::normalized_initial(),
                root_key,
            )
            .unwrap();
        assert_eq!(fresh.attempts, 1);
        assert_eq!(fresh.terminal_root_count, 1);
        assert!(
            fresh.accepted.batches_for_test().is_empty(),
            "a cached terminal child must not replay an earlier command's event"
        );
    }

    #[test]
    fn synthetic_root_identity_rejects_same_id_different_plan_reuse() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        fs::create_dir(root.join("vendor")).unwrap();
        fs::create_dir(root.join("vendor-next")).unwrap();
        let normalized = NormalizedAbsolutePath::new(root.clone()).unwrap();
        let runtime = test_runtime(&root).unwrap();
        let first_request = local_native_request(&normalized, "dep+", "vendor");
        let first_plan = synthetic_plan(
            105,
            &normalized,
            [first_request],
            [],
            Ok(SyntheticCommandValue::Build("first".into())),
        );
        let first = runtime
            .drive_synthetic_command(
                NativeDemandRequestInputBundle::normalized_initial(),
                SyntheticCommandRoot::Build(SyntheticBuildRootKey { plan: first_plan }),
            )
            .unwrap();
        assert_eq!(
            first.accepted.terminal_for_test(),
            &Ok(SyntheticCommandValue::Build("first".into()))
        );
        runtime.native_demand_sessions.take_trace();

        let second_request = local_native_request(&normalized, "dep+", "vendor-next");
        let mut second_plan = synthetic_plan(
            105,
            &normalized,
            [second_request.clone()],
            [],
            Ok(SyntheticCommandValue::Build("second".into())),
        );
        Arc::get_mut(&mut second_plan).unwrap().terminal_event = Some("second-event".into());
        let second = runtime
            .drive_synthetic_command(
                NativeDemandRequestInputBundle::normalized_initial(),
                SyntheticCommandRoot::Build(SyntheticBuildRootKey { plan: second_plan }),
            )
            .unwrap();
        assert_eq!(
            second.accepted.terminal_for_test(),
            &Ok(SyntheticCommandValue::Build("second".into()))
        );
        assert_eq!(accepted_output_text(&second.accepted), ["second-event"]);
        assert_eq!(
            accepted_native_snapshot(&runtime)
                .selected
                .repository_requests(),
            &[second_request]
        );
    }

    #[test]
    fn synthetic_driver_has_no_retry_cap_and_accepts_complete_error_and_empty_query() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        let normalized = NormalizedAbsolutePath::new(root.clone()).unwrap();
        let mut paths = Vec::new();
        for index in 0..65 {
            let path = root.join(format!("path-{index}.txt"));
            fs::write(&path, index.to_string()).unwrap();
            paths.push(native_host_file_demand(path));
        }
        let runtime = test_runtime(&root).unwrap();
        let long_plan = synthetic_plan(
            110,
            &normalized,
            [],
            paths,
            Ok(SyntheticCommandValue::Build("many-paths".into())),
        );
        let long = runtime
            .drive_synthetic_command(
                NativeDemandRequestInputBundle::normalized_initial(),
                SyntheticCommandRoot::Build(SyntheticBuildRootKey { plan: long_plan }),
            )
            .unwrap();
        assert_eq!(long.attempts, 66);
        assert_eq!(accepted_output_text(&long.accepted), ["terminal-only"]);

        let error_plan = synthetic_plan(
            111,
            &normalized,
            [],
            [],
            Err(SyntheticCommandError("terminal error".into())),
        );
        let completed_error = runtime
            .drive_synthetic_command(
                NativeDemandRequestInputBundle::normalized_initial(),
                SyntheticCommandRoot::Build(SyntheticBuildRootKey { plan: error_plan }),
            )
            .unwrap();
        assert_eq!(
            completed_error.accepted.terminal_for_test(),
            &Err(SyntheticCommandError("terminal error".into()))
        );
        assert_eq!(
            accepted_output_text(&completed_error.accepted),
            ["terminal-only"]
        );
        let completed_error = completed_error.accepted.project(|terminal| {
            assert_eq!(
                terminal,
                &Err(SyntheticCommandError("terminal error".into()))
            );
            crate::runtime::TerminalOutput::new(2, String::new(), "semantic".into())
        });
        assert_eq!(
            completed_error.terminal_for_test(),
            &Err(SyntheticCommandError("terminal error".into()))
        );
        assert_eq!(projected_output_text(&completed_error), ["terminal-only"]);

        let mut query_plan = synthetic_plan(
            112,
            &normalized,
            [],
            [],
            Ok(SyntheticCommandValue::Query(Arc::from([]))),
        );
        Arc::get_mut(&mut query_plan).unwrap().terminal_event = None;
        let query = runtime
            .drive_synthetic_command(
                NativeDemandRequestInputBundle::normalized_initial(),
                SyntheticCommandRoot::Query(SyntheticQueryRootKey { plan: query_plan }),
            )
            .unwrap();
        assert_eq!(
            query.accepted.terminal_for_test(),
            &Ok(SyntheticCommandValue::Query(Arc::from([])))
        );
        assert_eq!(query.attempts, 1);
        assert_eq!(query.terminal_root_count, 1);
        assert!(query.accepted.batches_for_test().is_empty());
        let query = query.accepted.project(|terminal| {
            assert_eq!(terminal, &Ok(SyntheticCommandValue::Query(Arc::from([]))));
            crate::runtime::TerminalOutput::new(0, String::new(), String::new())
        });
        assert_eq!(
            query.terminal_for_test(),
            &Ok(SyntheticCommandValue::Query(Arc::from([])))
        );
        assert!(query.batches_for_test().is_empty());

        let mut reopened = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        reopened.discard().unwrap();
    }

    #[test]
    fn synthetic_driver_unwind_restores_the_complete_accepted_input_snapshot() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        fs::create_dir(root.join("vendor")).unwrap();
        fs::write(root.join("probe.txt"), "probe").unwrap();
        let normalized = NormalizedAbsolutePath::new(root.clone()).unwrap();
        let request = local_native_request(&normalized, "dep+", "vendor");
        let path = native_host_file_demand(root.join("probe.txt"));
        let runtime = test_runtime(&root).unwrap();
        let accepted_inputs = NativeDemandRequestInputBundle {
            archive_distdirs: crate::runtime::ArchiveDistdirPolicy::default(),
            runtime_sources: None,
            guest_namespace: None,
            command_policy: BzlmodCommandPolicyKey::from_flags(Some("all"), true).unwrap(),
            environment_policy: BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(
                Some("all"),
            )
            .unwrap(),
            lockfile_mode: LockfileMode::Refresh,
            registry_urls: RegistryUrls::new(["https://accepted.example/"]),
            repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
        };
        let accepted_plan = synthetic_plan(
            120,
            &normalized,
            [request],
            [path],
            Ok(SyntheticCommandValue::Build("accepted".into())),
        );
        runtime
            .drive_synthetic_command(
                accepted_inputs.clone(),
                SyntheticCommandRoot::Build(SyntheticBuildRootKey {
                    plan: accepted_plan,
                }),
            )
            .unwrap();
        let before = runtime
            .native_demand_sessions
            .state
            .lock()
            .unwrap()
            .accepted
            .clone();

        let rejected_inputs = NativeDemandRequestInputBundle {
            archive_distdirs: crate::runtime::ArchiveDistdirPolicy::default(),
            runtime_sources: None,
            guest_namespace: None,
            command_policy: BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            environment_policy: BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None)
                .unwrap(),
            lockfile_mode: LockfileMode::Off,
            registry_urls: RegistryUrls::new(["https://rejected.example/"]),
            repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
        };
        let mut panic_plan = synthetic_plan(
            121,
            &normalized,
            [],
            [],
            Ok(SyntheticCommandValue::Build("unreachable".into())),
        );
        Arc::get_mut(&mut panic_plan).unwrap().behavior = SyntheticRootBehavior::PanicAfterInputs;
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime
                .drive_synthetic_command(
                    rejected_inputs,
                    SyntheticCommandRoot::Build(SyntheticBuildRootKey { plan: panic_plan }),
                )
                .unwrap();
        }));
        assert!(panic.is_err());

        let after = runtime
            .native_demand_sessions
            .state
            .lock()
            .unwrap()
            .accepted
            .clone();
        assert_eq!(after.inputs, before.inputs);
        assert_eq!(after.repository_results, before.repository_results);
        assert_eq!(after.path_observations, before.path_observations);
        assert_eq!(after.selected, before.selected);
        assert_eq!(after.inputs.request, accepted_inputs);

        runtime.runtime.block_on(async {
            let updater = runtime
                .dice
                .updater_with_data(runtime.user_computation_data(None).unwrap());
            let mut transaction = updater.existing_state().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            assert_eq!(
                transaction
                    .compute(&NativeDemandWorkspaceRevisionKey {
                        workspace: root.clone(),
                    })
                    .await
                    .unwrap(),
                NativeDemandWorkspaceRevision(before.inputs.generations.workspace_revision)
            );
            assert_eq!(
                transaction
                    .compute(&RegistryRequestGenerationKey {
                        workspace: root.clone(),
                    })
                    .await
                    .unwrap(),
                before.inputs.generations.registry
            );
            assert_eq!(
                transaction
                    .compute(&RepositoryMaterializationGenerationKey {
                        workspace: root.clone(),
                    })
                    .await
                    .unwrap(),
                before.inputs.generations.repository
            );
            assert_eq!(
                transaction
                    .compute(&RootModuleCommandPolicyKey {
                        workspace: root.clone(),
                    })
                    .await
                    .unwrap(),
                slug_bzlmod_v2::RootModuleCommandPolicy::from(
                    accepted_inputs.command_policy.clone()
                )
            );
            assert_eq!(
                transaction
                    .compute(&RootModuleEnvironmentPolicyKey {
                        workspace: root.clone(),
                    })
                    .await
                    .unwrap(),
                slug_bzlmod_v2::RootModuleEnvironmentPolicy::from(
                    accepted_inputs.environment_policy.clone()
                )
            );
            assert_eq!(
                transaction
                    .compute(&RootModuleLockfileModeKey {
                        workspace: root.clone(),
                    })
                    .await
                    .unwrap(),
                slug_bzlmod_v2::RootModuleLockfileMode::from(accepted_inputs.lockfile_mode.clone())
            );
            assert_eq!(
                transaction
                    .compute(&RootModuleRegistryUrlsKey {
                        workspace: root.clone(),
                    })
                    .await
                    .unwrap(),
                slug_bzlmod_v2::RootModuleRegistryUrls::from(accepted_inputs.registry_urls.clone())
            );
        });

        let mut reopened = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        reopened.discard().unwrap();
    }

    #[test]
    fn synthetic_compute_cancellation_restores_before_explicit_abort_and_reopens() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        fs::create_dir(root.join("vendor")).unwrap();
        fs::write(root.join("probe.txt"), "probe").unwrap();
        let normalized = NormalizedAbsolutePath::new(root.clone()).unwrap();
        let request = local_native_request(&normalized, "dep+", "vendor");
        let path = native_host_file_demand(root.join("probe.txt"));
        let runtime = test_runtime(&root).unwrap();
        let accepted_inputs = NativeDemandRequestInputBundle {
            archive_distdirs: crate::runtime::ArchiveDistdirPolicy::default(),
            runtime_sources: None,
            guest_namespace: None,
            command_policy: BzlmodCommandPolicyKey::from_flags(Some("all"), true).unwrap(),
            environment_policy: BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(
                Some("all"),
            )
            .unwrap(),
            lockfile_mode: LockfileMode::Refresh,
            registry_urls: RegistryUrls::new(["https://accepted.example/"]),
            repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty(),
        };
        let accepted_plan = synthetic_plan(
            125,
            &normalized,
            [request],
            [path],
            Ok(SyntheticCommandValue::Build("accepted".into())),
        );
        runtime
            .drive_synthetic_command(
                accepted_inputs,
                SyntheticCommandRoot::Build(SyntheticBuildRootKey {
                    plan: accepted_plan,
                }),
            )
            .unwrap();
        let before = accepted_native_snapshot(&runtime);
        runtime.native_demand_sessions.take_trace();

        let mut cancelled_plan = synthetic_plan(
            126,
            &normalized,
            [],
            [],
            Ok(SyntheticCommandValue::Build("unreachable".into())),
        );
        Arc::get_mut(&mut cancelled_plan).unwrap().behavior =
            SyntheticRootBehavior::PendForCancellation;
        let error = runtime
            .drive_synthetic_command(
                NativeDemandRequestInputBundle::normalized_initial(),
                SyntheticCommandRoot::Build(SyntheticBuildRootKey {
                    plan: cancelled_plan,
                }),
            )
            .unwrap_err();
        assert!(matches!(error, NativeDemandSessionError::Computation(_)));
        assert_eq!(
            runtime.native_demand_sessions.take_trace(),
            [NativeDemandTestTrace::AttemptTransactionDroppedBeforeAbort]
        );
        assert_current_native_snapshot(&runtime, &before);

        let mut reopened = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        reopened.discard().unwrap();
    }

    #[test]
    fn synthetic_selected_injection_failure_restores_and_exposes_no_output() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        let normalized = NormalizedAbsolutePath::new(root.clone()).unwrap();
        fs::create_dir(root.join("accepted")).unwrap();
        fs::create_dir(root.join("rejected")).unwrap();
        let accepted_request = local_native_request(&normalized, "accepted+", "accepted");
        let rejected_request = local_native_request(&normalized, "rejected+", "rejected");
        let runtime = test_runtime(&root).unwrap();
        let accepted_plan = synthetic_plan(
            130,
            &normalized,
            [accepted_request.clone()],
            [],
            Ok(SyntheticCommandValue::Build("accepted".into())),
        );
        runtime
            .drive_synthetic_command(
                NativeDemandRequestInputBundle::normalized_initial(),
                SyntheticCommandRoot::Build(SyntheticBuildRootKey {
                    plan: accepted_plan,
                }),
            )
            .unwrap();
        let before = accepted_native_snapshot(&runtime);
        runtime.native_demand_sessions.take_trace();

        runtime
            .native_demand_sessions
            .force_next_selected_injection_failure();
        let rejected_plan = synthetic_plan(
            131,
            &normalized,
            [accepted_request.clone(), rejected_request.clone()],
            [],
            Ok(SyntheticCommandValue::Build("must-not-publish".into())),
        );
        let error = runtime
            .drive_synthetic_command(
                NativeDemandRequestInputBundle::normalized_initial(),
                SyntheticCommandRoot::Build(SyntheticBuildRootKey {
                    plan: rejected_plan,
                }),
            )
            .unwrap_err();
        assert!(matches!(error, NativeDemandSessionError::Injection(_)));
        assert_eq!(
            runtime.native_demand_sessions.take_trace(),
            [
                NativeDemandTestTrace::TerminalTransactionDropped,
                NativeDemandTestTrace::AttemptTransactionDroppedBeforeAbort,
            ]
        );
        assert_current_native_snapshot(&runtime, &before);
        runtime.runtime.block_on(async {
            let mut transaction = runtime.dice.updater().existing_state().await;
            let epoch = slug_bzlmod_v2::RepositoryWorkspaceEpoch::fresh(
                normalized.clone(),
                1,
                repository_workspace_retention_limits().unwrap(),
            )
            .unwrap();
            let context =
                slug_bzlmod_v2::RepositoryWorkspaceContext::from_epoch(&epoch, &normalized)
                    .unwrap();
            for (request, present) in [(accepted_request, true), (rejected_request, false)] {
                let observed = slug_bzlmod_v2::RepositoryMaterializationObservation::observe(
                    &mut transaction,
                    context.clone(),
                    request.clone(),
                )
                .await
                .unwrap();
                assert_eq!(
                    observed.entry().map(|entry| &entry.request),
                    present.then_some(&request)
                );
            }
        });
        let mut reopened = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        reopened.discard().unwrap();
    }

    #[test]
    fn synthetic_irreversible_owner_failures_are_workspace_fail_closed_without_output() {
        for fail_close in [false, true] {
            let workspace = tempfile::tempdir().unwrap();
            let root = workspace.path().canonicalize().unwrap();
            let normalized = NormalizedAbsolutePath::new(root.clone()).unwrap();
            let runtime = test_runtime(&root).unwrap();
            if fail_close {
                runtime.native_demand_sessions.force_next_close_failure();
            } else {
                runtime
                    .native_demand_sessions
                    .force_next_replace_accepted_failure();
            }
            let plan = synthetic_plan(
                if fail_close { 141 } else { 140 },
                &normalized,
                [],
                [],
                Ok(SyntheticCommandValue::Build("must-not-publish".into())),
            );
            let error = runtime
                .drive_synthetic_command(
                    NativeDemandRequestInputBundle::normalized_initial(),
                    SyntheticCommandRoot::Build(SyntheticBuildRootKey { plan }),
                )
                .unwrap_err();
            assert!(matches!(error, NativeDemandSessionError::StaleLease));
            let trace = runtime.native_demand_sessions.take_trace();
            let expected: &[NativeDemandTestTrace] = if fail_close {
                &[
                    NativeDemandTestTrace::SelectedInjectionCommitted,
                    NativeDemandTestTrace::TerminalTransactionDropped,
                    NativeDemandTestTrace::MaterializerAccepted,
                    NativeDemandTestTrace::AcceptedSnapshotReplaced,
                    NativeDemandTestTrace::OutputBufferMoved,
                ]
            } else {
                &[
                    NativeDemandTestTrace::SelectedInjectionCommitted,
                    NativeDemandTestTrace::TerminalTransactionDropped,
                    NativeDemandTestTrace::MaterializerAccepted,
                ]
            };
            assert_eq!(trace, expected);
            assert!(matches!(
                runtime.begin_native_demand_command(),
                Err(NativeDemandSessionError::Busy)
            ));

            // Materializer acceptance consumed its token and returned that
            // owner to Idle. Only the workspace owner deliberately remains
            // Busy after the irreversible bookkeeping fault.
            let materializer = runtime.repository_materializer.begin().unwrap();
            runtime
                .repository_materializer
                .discard(materializer)
                .unwrap();
        }
    }

    #[test]
    fn runtime_user_data_factory_installs_one_passive_or_eventful_tracker() {
        let workspace = tempfile::tempdir().unwrap();
        let runtime = test_runtime(workspace.path()).unwrap();
        runtime.runtime.block_on(async {
            let passive = runtime.user_computation_data(None).unwrap();
            assert!(passive.activation_tracker.is_some());
            assert!(
                passive
                    .activation_tracker
                    .as_ref()
                    .unwrap()
                    .tracks_rich_activations()
            );
            assert!(passive.cycle_detector.is_some());
            assert!(passive.data.get::<CaptureEvaluationEvents>().is_err());

            let effects = CommandEffectOwner::new();
            let attempt = effects.begin_attempt().unwrap();
            let eventful = runtime
                .user_computation_data(Some(attempt.clone()))
                .unwrap();
            assert!(eventful.activation_tracker.is_some());
            assert!(
                eventful
                    .activation_tracker
                    .as_ref()
                    .unwrap()
                    .tracks_rich_activations()
            );
            assert!(eventful.cycle_detector.is_some());
            assert!(eventful.data.get::<CaptureEvaluationEvents>().is_ok());
            attempt.finish_suppressed().unwrap();
        });
    }

    #[test]
    fn workspace_runtime_owns_distinct_exact_repository_materializers() {
        let workspace = tempfile::tempdir().unwrap();
        let first = test_runtime(workspace.path()).unwrap();
        let second = test_runtime(workspace.path()).unwrap();
        let expected =
            NormalizedAbsolutePath::new(workspace.path().canonicalize().unwrap()).unwrap();

        assert_eq!(first.repository_materializer.workspace(), &expected);
        assert_eq!(second.repository_materializer.workspace(), &expected);
        assert!(!Arc::ptr_eq(
            &first.repository_materializer,
            &second.repository_materializer,
        ));
    }

    #[test]
    fn native_demand_session_drives_real_dice_repository_then_path_then_complete() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        fs::create_dir(root.join("vendor")).unwrap();
        fs::create_dir(root.join("vendor-aux")).unwrap();
        fs::create_dir(root.join("vendor-next")).unwrap();
        fs::create_dir(root.join("vendor-third")).unwrap();
        fs::write(root.join("probe.txt"), "observed").unwrap();
        fs::write(root.join("unprocessed.txt"), "must remain unobserved").unwrap();
        let normalized = NormalizedAbsolutePath::new(root.clone()).unwrap();
        let request = local_native_request(&normalized, "dep+", "vendor");
        let auxiliary = local_native_request(&normalized, "aux+", "vendor-aux");
        let path = PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(root.join("probe.txt")).unwrap(),
            PathObservationOperation::FileBytes,
        );
        let unprocessed_path = PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(root.join("unprocessed.txt")).unwrap(),
            PathObservationOperation::FileBytes,
        );
        let runtime = test_runtime(&root).unwrap();
        let preflight = runtime.begin_native_demand_command().unwrap();
        assert_eq!(
            preflight.generations(),
            preflight.command.inputs.generations
        );
        assert_eq!(
            preflight.repository_results(),
            &RepositoryMaterializationResultEpoch::new(normalized.clone(), []).unwrap()
        );
        assert!(preflight.path_observations().observations().is_empty());
        assert!(matches!(
            runtime.begin_native_demand_command(),
            Err(NativeDemandSessionError::Busy)
        ));
        let fixed = preflight.generations();
        let key = NativeDemandHandshakeKey {
            requests: Arc::from([request.clone(), auxiliary]),
            path: path.clone(),
            generations: fixed,
        };
        let mut command = NativeDemandAbortGuard::new(preflight.into_command());

        command.begin_attempt().unwrap();
        let first_need = runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(command.attempt_user_computation_data().unwrap());
            command.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            let first_outcome = transaction.compute(&key).await.unwrap();
            let first_need = match first_outcome {
                slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => need,
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(value) => {
                    panic!("first attempt unexpectedly completed: {value:?}")
                }
            };
            command.seal_retry().unwrap();
            drop(transaction);
            first_need
        });
        assert_eq!(first_need.repository_materializations().len(), 2);
        assert_eq!(
            first_need.path_observations().unwrap().demands(),
            &[path.clone()]
        );
        assert!(command.command().path_observations.get(&path).is_none());
        let progress = command.progress(&first_need).unwrap();
        assert_eq!(progress, NativeDemandProgress::Repositories);
        assert!(
            command.command().path_observations.get(&path).is_none(),
            "repository priority must not observe a simultaneous path Need"
        );
        assert_eq!(command.command().inputs.generations, fixed);

        command.begin_attempt().unwrap();
        let second_need = runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(command.attempt_user_computation_data().unwrap());
            command.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            let second_outcome = transaction.compute(&key).await.unwrap();
            let second_need = match second_outcome {
                slug_bzlmod_v2::SourcePreparationOutcome::Need(need) => need,
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(value) => {
                    panic!("second attempt unexpectedly completed: {value:?}")
                }
            };
            assert!(second_need.repository_materializations().is_empty());
            assert_eq!(
                second_need.path_observations().unwrap().demands(),
                &[path.clone()]
            );
            command.seal_retry().unwrap();
            drop(transaction);
            second_need
        });
        let progress = command.progress(&second_need).unwrap();
        assert_eq!(progress, NativeDemandProgress::Paths);
        assert_eq!(command.command().inputs.generations, fixed);
        let first_arc = command
            .command()
            .path_observations
            .get(&path)
            .unwrap()
            .dupe();
        let another_need = slug_bzlmod_v2::SourcePreparationNeeds::path(
            slug_workspace_v2::NeedPathObservations::singleton(unprocessed_path.clone()),
        );
        assert_eq!(
            command.progress(&another_need).unwrap(),
            NativeDemandProgress::Paths
        );
        assert!(Arc::ptr_eq(
            command.command().path_observations.get(&path).unwrap(),
            &first_arc
        ));

        command.begin_attempt().unwrap();
        let prepared = runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(command.attempt_user_computation_data().unwrap());
            command.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            let terminal_outcome = transaction.compute(&key).await.unwrap();
            assert!(matches!(
                terminal_outcome,
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref value)
                    if value.as_ref() == "complete"
            ));
            let sealed = command.seal_terminal().unwrap();
            let sidecars = sealed.select(&transaction).await.unwrap();
            assert_eq!(
                sidecars.sidecars().demands().repository_requests(),
                &[request.clone()]
            );
            assert_eq!(
                sidecars.sidecars().demands().unscoped_paths(),
                &[path.clone()]
            );
            let mut prepared = command
                .prepare_accept(sidecars, &transaction)
                .await
                .unwrap();
            commit_prepared_native_demand_snapshot(command.command(), &mut prepared)
                .await
                .unwrap();
            drop(terminal_outcome);
            drop(transaction);
            prepared
        });
        let accepted_terminal = command.accept_prepared(prepared, "complete").unwrap();
        assert_eq!(accepted_terminal.terminal_for_test(), &"complete");
        assert!(accepted_terminal.batches_for_test().is_empty());

        let accepted = runtime.begin_native_demand_command().unwrap();
        assert_ne!(
            accepted.repository_results(),
            &RepositoryMaterializationResultEpoch::new(normalized.clone(), []).unwrap()
        );
        assert!(accepted.path_observations().get(&path).is_some());
        assert_eq!(
            accepted.generations().workspace_revision.0,
            fixed.workspace_revision.0 + 1
        );
        assert_eq!(accepted.generations().registry.0, fixed.registry.0 + 1);
        assert_eq!(accepted.generations().repository.0, fixed.repository.0 + 1);

        // The next command's changed generations are the values actually
        // visible inside its fresh DICE attempt, not merely counters held by
        // the native owner.
        let next_key = NativeDemandHandshakeKey {
            requests: Arc::from([request.clone()]),
            path: path.clone(),
            generations: accepted.generations(),
        };
        let mut accepted = NativeDemandAbortGuard::new(accepted.into_command());
        accepted.begin_attempt().unwrap();
        runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(accepted.attempt_user_computation_data().unwrap());
            accepted.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            assert!(matches!(
                transaction.compute(&next_key).await.unwrap(),
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(_)
            ));
            accepted.seal_retry().unwrap();
            drop(transaction);
        });

        // Even with new path work present, an equal inherited repository Need
        // wins with typed repository nonprogress and consumes the command via
        // restore-before-discard.
        let inherited =
            slug_bzlmod_v2::SourcePreparationNeeds::repository(request.as_ref().clone());
        let inherited_with_path = inherited
            .try_union(&slug_bzlmod_v2::SourcePreparationNeeds::path(
                slug_workspace_v2::NeedPathObservations::singleton(unprocessed_path.clone()),
            ))
            .unwrap();
        let error = accepted.progress(&inherited_with_path).unwrap_err();
        assert!(matches!(
            error,
            NativeDemandSessionError::RepositoryInternalNonProgress
        ));
        let restored_error = accepted.abort::<()>(error).unwrap_err();
        assert!(matches!(
            restored_error,
            NativeDemandSessionError::RepositoryInternalNonProgress
        ));

        let replacement = local_native_request(&normalized, "dep+", "vendor-next");
        let reopened = runtime.begin_native_demand_command().unwrap();
        assert!(
            reopened
                .path_observations()
                .get(&unprocessed_path)
                .is_none()
        );
        let mut reopened = NativeDemandAbortGuard::new(reopened.into_command());
        let progress = reopened
            .progress(&slug_bzlmod_v2::SourcePreparationNeeds::repository(
                replacement.as_ref().clone(),
            ))
            .unwrap();
        assert_eq!(progress, NativeDemandProgress::Repositories);
        let competing = local_native_request(&normalized, "dep+", "vendor-third");
        let conflict_with_path =
            slug_bzlmod_v2::SourcePreparationNeeds::repository(competing.as_ref().clone())
                .try_union(&slug_bzlmod_v2::SourcePreparationNeeds::path(
                    slug_workspace_v2::NeedPathObservations::singleton(unprocessed_path.clone()),
                ))
                .unwrap();
        let error = reopened.progress(&conflict_with_path).unwrap_err();
        assert!(matches!(
            &error,
            NativeDemandSessionError::ConflictingRepository(repo) if repo.as_str() == "dep+"
        ));
        let restored_error = reopened.abort::<()>(error).unwrap_err();
        assert!(matches!(
            restored_error,
            NativeDemandSessionError::ConflictingRepository(repo) if repo.as_str() == "dep+"
        ));

        // Both failure paths restored the accepted A/path snapshot before
        // discard and reopened the lease; neither observed the masked path.
        let restored = runtime.begin_native_demand_command().unwrap();
        assert!(restored.path_observations().get(&path).is_some());
        assert!(
            restored
                .path_observations()
                .get(&unprocessed_path)
                .is_none()
        );
        let mut restored = NativeDemandAbortGuard::new(restored.into_command());
        let progress = restored
            .progress(&slug_bzlmod_v2::SourcePreparationNeeds::repository(
                replacement.as_ref().clone(),
            ))
            .unwrap();
        assert_eq!(progress, NativeDemandProgress::Repositories);
        restored.discard().unwrap();

        let mut repeated_path = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        let error = repeated_path
            .progress(&slug_bzlmod_v2::SourcePreparationNeeds::path(
                slug_workspace_v2::NeedPathObservations::singleton(path.clone()),
            ))
            .unwrap_err();
        assert!(matches!(
            error,
            NativeDemandSessionError::PathInternalNonProgress
        ));
        repeated_path.abort::<()>(error).unwrap_err();
        let mut final_command = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        final_command.discard().unwrap();
    }

    #[test]
    fn native_selected_download_need_accept_warm_revoke_and_abort() {
        use sha2::Digest;

        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        let runtime = test_runtime(&root).unwrap();
        let owner = runtime.runtime.block_on(crate::runtime::generated_repository_definition::tests::selected_owner());
        let content = b"portable-generator-proof";
        let artifact = root.join("generator.bin");
        fs::write(&artifact, content).unwrap();
        let mut capture_inputs = NativeDemandRequestInputBundle::normalized_initial();
        let artifact_url = if cfg!(target_os = "linux") {
            capture_inputs.archive_distdirs =
                crate::runtime::ArchiveDistdirPolicy::from_request(&root, &[".".to_owned()])
                    .unwrap();
            "https://fixture.invalid/generator.bin".to_owned()
        } else {
            url::Url::from_file_path(&artifact).unwrap().into()
        };
        let begin_capture = || {
            NativeDemandAbortGuard::new(
                runtime
                    .begin_native_demand_command_with_inputs(capture_inputs.clone())
                    .unwrap()
                    .into_command(),
            )
        };
        let mut sha256 = [0u8; 32];
        sha256.copy_from_slice(sha2::Sha256::digest(content).as_slice());
        let request = Arc::new(
            SelectedExtensionDownloadRequest::new(
                NormalizedAbsolutePath::new(root.clone()).unwrap(),
                owner.clone(),
                host_repository_relative_path(PathBuf::from("cargo-bazel")).unwrap(),
                artifact_url,
                sha256,
                true,
            )
            .unwrap(),
        );
        let key = NativeDownloadHandshakeKey {
            request: request.clone(),
        };

        let mut command = begin_capture();
        command.begin_attempt().unwrap();
        let first_need = runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(command.attempt_user_computation_data().unwrap());
            command.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            let outcome = transaction.compute(&key).await.unwrap();
            let slug_bzlmod_v2::SourcePreparationOutcome::Need(need) = outcome else {
                panic!("cold selected download unexpectedly completed")
            };
            command.seal_retry().unwrap();
            drop(transaction);
            need
        });
        assert_eq!(first_need.selected_extension_downloads().len(), 1);
        assert_eq!(
            command.progress(&first_need).unwrap(),
            NativeDemandProgress::Downloads
        );
        let captured = command
            .command()
            .download_results
            .get(&owner)
            .unwrap()
            .clone();
        assert_eq!(captured.bytes(), content);

        command.begin_attempt().unwrap();
        let prepared = runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(command.attempt_user_computation_data().unwrap());
            command.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            assert!(matches!(
                transaction.compute(&key).await.unwrap(),
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(ref result)
                    if result.as_ref() == "downloaded"
            ));
            let sealed = command.seal_terminal().unwrap();
            let selection = sealed.select(&transaction).await.unwrap();
            assert_eq!(
                selection.sidecars().demands().download_requests(),
                &[request.clone()]
            );
            let mut prepared = command
                .prepare_accept(selection, &transaction)
                .await
                .unwrap();
            commit_prepared_native_demand_snapshot(command.command(), &mut prepared)
                .await
                .unwrap();
            drop(transaction);
            prepared
        });
        command.accept_prepared(prepared, "accepted").unwrap();

        let replace = |replacement: Arc<SelectedExtensionDownloadRequest>| {
            let key = NativeDownloadHandshakeKey {
                request: replacement.clone(),
            };
            let mut command = begin_capture();
            command.begin_attempt().unwrap();
            let need = runtime.runtime.block_on(async {
                let mut updater = runtime
                    .dice
                    .updater_with_data(command.attempt_user_computation_data().unwrap());
                command.inject_attempt(&mut updater).unwrap();
                let mut transaction = updater.commit().await;
                runtime.request_revision.bind_cycle_detector(&transaction);
                let outcome = transaction.compute(&key).await.unwrap();
                let slug_bzlmod_v2::SourcePreparationOutcome::Need(need) = outcome else {
                    panic!("changed download request reused stale bytes")
                };
                command.seal_retry().unwrap();
                drop(transaction);
                need
            });
            assert_eq!(
                command.progress(&need).unwrap(),
                NativeDemandProgress::Downloads
            );
            command.begin_attempt().unwrap();
            let prepared = runtime.runtime.block_on(async {
                let mut updater = runtime
                    .dice
                    .updater_with_data(command.attempt_user_computation_data().unwrap());
                command.inject_attempt(&mut updater).unwrap();
                let mut transaction = updater.commit().await;
                runtime.request_revision.bind_cycle_detector(&transaction);
                assert!(matches!(
                    transaction.compute(&key).await.unwrap(),
                    slug_bzlmod_v2::SourcePreparationOutcome::Complete(_)
                ));
                let sealed = command.seal_terminal().unwrap();
                let selection = sealed.select(&transaction).await.unwrap();
                assert_eq!(
                    selection.sidecars().demands().download_requests(),
                    &[replacement.clone()]
                );
                let mut prepared = command
                    .prepare_accept(selection, &transaction)
                    .await
                    .unwrap();
                commit_prepared_native_demand_snapshot(command.command(), &mut prepared)
                    .await
                    .unwrap();
                drop(transaction);
                prepared
            });
            command.accept_prepared(prepared, "replaced").unwrap();
            accepted_native_snapshot(&runtime)
                .download_results
                .get(replacement.owner())
                .unwrap()
                .clone()
        };
        let other_bytes = b"portable-generator-B";
        let other_artifact = root.join("generator-b.bin");
        fs::write(&other_artifact, other_bytes).unwrap();
        let mut other_sha = [0u8; 32];
        other_sha.copy_from_slice(sha2::Sha256::digest(other_bytes).as_slice());
        let other_request = Arc::new(
            SelectedExtensionDownloadRequest::new(
                request.workspace().clone(),
                owner.clone(),
                request.output().clone(),
                url::Url::from_file_path(&other_artifact)
                    .unwrap()
                    .to_string(),
                other_sha,
                true,
            )
            .unwrap(),
        );
        let b = replace(other_request);
        assert_eq!(b.bytes(), other_bytes);
        let restored_a = replace(request.clone());
        assert_eq!(restored_a.bytes(), content);
        assert!(!captured.shares_payload(&restored_a));

        let mut warm = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        assert!(warm.command().download_results.get(&owner).unwrap().shares_payload(&restored_a));
        warm.begin_attempt().unwrap();
        runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(warm.attempt_user_computation_data().unwrap());
            warm.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            assert!(matches!(
                transaction.compute(&key).await.unwrap(),
                slug_bzlmod_v2::SourcePreparationOutcome::Complete(_)
            ));
            warm.seal_retry().unwrap();
            drop(transaction);
        });
        warm.discard().unwrap();

        let mut deselect = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        deselect.begin_attempt().unwrap();
        let prepared = runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(deselect.attempt_user_computation_data().unwrap());
            deselect.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            assert!(transaction.compute(&NativeTerminalProbeKey).await.unwrap());
            let sealed = deselect.seal_terminal().unwrap();
            let selection = sealed.select(&transaction).await.unwrap();
            assert!(
                selection
                    .sidecars()
                    .demands()
                    .download_requests()
                    .is_empty()
            );
            let mut prepared = deselect
                .prepare_accept(selection, &transaction)
                .await
                .unwrap();
            commit_prepared_native_demand_snapshot(deselect.command(), &mut prepared)
                .await
                .unwrap();
            drop(transaction);
            prepared
        });
        deselect.accept_prepared(prepared, "deselected").unwrap();
        assert!(
            accepted_native_snapshot(&runtime)
                .download_results
                .is_empty()
        );

        let mut reselected = begin_capture();
        reselected.begin_attempt().unwrap();
        let need = runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(reselected.attempt_user_computation_data().unwrap());
            reselected.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            let outcome = transaction.compute(&key).await.unwrap();
            let slug_bzlmod_v2::SourcePreparationOutcome::Need(need) = outcome else {
                panic!("deselected download leaked into a warm DICE owner")
            };
            reselected.seal_retry().unwrap();
            drop(transaction);
            need
        });
        assert_eq!(
            reselected.progress(&need).unwrap(),
            NativeDemandProgress::Downloads
        );
        reselected.discard().unwrap();
        assert!(
            accepted_native_snapshot(&runtime)
                .download_results
                .is_empty()
        );
    }

    #[test]
    fn native_demand_acceptance_failure_restores_prior_snapshot_and_reopens_lease() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        fs::create_dir(root.join("vendor")).unwrap();
        fs::create_dir(root.join("other")).unwrap();
        fs::write(root.join("probe.txt"), "observed").unwrap();
        let normalized = NormalizedAbsolutePath::new(root.clone()).unwrap();
        let accepted_request = local_native_request(&normalized, "dep+", "vendor");
        let unselected_request = local_native_request(&normalized, "other+", "other");
        let path = PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(root.join("probe.txt")).unwrap(),
            PathObservationOperation::FileBytes,
        );
        let runtime = test_runtime(&root).unwrap();

        let mut initial = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        initial
            .progress(&slug_bzlmod_v2::SourcePreparationNeeds::repository(
                accepted_request.as_ref().clone(),
            ))
            .unwrap();
        initial
            .progress(&slug_bzlmod_v2::SourcePreparationNeeds::path(
                slug_workspace_v2::NeedPathObservations::singleton(path.clone()),
            ))
            .unwrap();
        let accepted = initial
            .accept_selected_for_test(SelectedWorkspaceDemands::for_test(
                Arc::from([accepted_request.clone()]),
                Arc::from([path.clone()]),
            ))
            .unwrap();
        assert_eq!(accepted.terminal_for_test(), &());

        let mut failing = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        failing
            .progress(&slug_bzlmod_v2::SourcePreparationNeeds::repository(
                unselected_request.as_ref().clone(),
            ))
            .unwrap();
        let error = failing
            .accept_selected_for_test(SelectedWorkspaceDemands::for_test_with_validation(
                Arc::from([accepted_request.clone()]),
                unselected_request,
                path.clone(),
            ))
            .unwrap_err();
        assert!(matches!(
            error,
            NativeDemandSessionError::Repository(
                super::super::repository_io::RepositorySessionError::InvalidValidation(repo)
            ) if repo.as_str() == "other+"
        ));

        let restored = runtime.begin_native_demand_command().unwrap();
        assert!(restored.path_observations().get(&path).is_some());
        let mut restored = NativeDemandAbortGuard::new(restored.into_command());
        let error = restored
            .progress(&slug_bzlmod_v2::SourcePreparationNeeds::repository(
                accepted_request.as_ref().clone(),
            ))
            .unwrap_err();
        assert!(matches!(
            error,
            NativeDemandSessionError::RepositoryInternalNonProgress
        ));
        restored.abort::<()>(error).unwrap_err();
        let mut final_command = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        final_command.discard().unwrap();
    }

    #[test]
    fn native_demand_restoration_failure_keeps_lease_and_materializer_fail_closed() {
        let workspace = tempfile::tempdir().unwrap();
        let runtime = test_runtime(workspace.path()).unwrap();
        let mut command = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        runtime
            .native_demand_sessions
            .force_next_restoration_failure();
        let error = command.discard().unwrap_err();
        assert!(matches!(error, NativeDemandSessionError::Restoration(_)));
        assert!(matches!(
            runtime.begin_native_demand_command(),
            Err(NativeDemandSessionError::Busy)
        ));
        assert!(matches!(
            runtime.repository_materializer.begin(),
            Err(super::super::repository_io::RepositorySessionError::Busy)
        ));
    }

    #[test]
    fn native_demand_materializer_begin_conflict_keeps_workspace_lease_fail_closed() {
        let workspace = tempfile::tempdir().unwrap();
        let runtime = test_runtime(workspace.path()).unwrap();
        let foreign = runtime.repository_materializer.begin().unwrap();
        assert!(matches!(
            runtime.begin_native_demand_command(),
            Err(NativeDemandSessionError::Repository(
                super::super::repository_io::RepositorySessionError::Busy
            ))
        ));
        assert!(matches!(
            runtime.begin_native_demand_command(),
            Err(NativeDemandSessionError::Busy)
        ));
        runtime.repository_materializer.discard(foreign).unwrap();
    }

    #[test]
    fn native_demand_closure_selection_failure_discards_then_reopens_lease() {
        let workspace = tempfile::tempdir().unwrap();
        let runtime = test_runtime(workspace.path()).unwrap();
        let foreign_runtime = test_runtime(workspace.path()).unwrap();
        let mut command = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        command.begin_attempt().unwrap();

        runtime.runtime.block_on(async {
            let mut updater = runtime
                .dice
                .updater_with_data(command.attempt_user_computation_data().unwrap());
            command.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            assert!(transaction.compute(&NativeTerminalProbeKey).await.unwrap());
            let sealed = command.seal_terminal().unwrap();

            let updater = foreign_runtime
                .dice
                .updater_with_data(foreign_runtime.user_computation_data(None).unwrap());
            let foreign_transaction = updater.commit().await;
            assert!(sealed.select(&foreign_transaction).await.is_err());
            drop(foreign_transaction);
            drop(transaction);
        });
        command.discard().unwrap();
        let reopened = runtime.begin_native_demand_command().unwrap();
        NativeDemandAbortGuard::new(reopened.into_command())
            .discard()
            .unwrap();
    }

    #[test]
    fn native_demand_accept_rejects_foreign_command_sidecars_and_restores() {
        let workspace = tempfile::tempdir().unwrap();
        let runtime = test_runtime(workspace.path()).unwrap();
        let foreign_runtime = test_runtime(workspace.path()).unwrap();
        let mut foreign = NativeDemandAbortGuard::new(
            foreign_runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        foreign.begin_attempt().unwrap();
        let foreign_selection = foreign_runtime.runtime.block_on(async {
            let mut updater = foreign_runtime
                .dice
                .updater_with_data(foreign.attempt_user_computation_data().unwrap());
            foreign.inject_attempt(&mut updater).unwrap();
            let mut transaction = updater.commit().await;
            foreign_runtime
                .request_revision
                .bind_cycle_detector(&transaction);
            assert!(transaction.compute(&NativeTerminalProbeKey).await.unwrap());
            let sealed = foreign.seal_terminal().unwrap();
            let selected = sealed.select(&transaction).await.unwrap();
            drop(transaction);
            selected
        });

        let mut command = NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        );
        let error = runtime.runtime.block_on(async {
            let updater = runtime
                .dice
                .updater_with_data(runtime.user_computation_data(None).unwrap());
            let transaction = updater.existing_state().await;
            let error = match command
                .prepare_accept(foreign_selection, &transaction)
                .await
            {
                Ok(_) => panic!("foreign command sidecars unexpectedly prepared"),
                Err(error) => error,
            };
            drop(transaction);
            error
        });
        assert!(matches!(error, NativeDemandSessionError::ForeignEffects));
        command.abort::<()>(error).unwrap_err();
        NativeDemandAbortGuard::new(
            runtime
                .begin_native_demand_command()
                .unwrap()
                .into_command(),
        )
        .discard()
        .unwrap();
        foreign.discard().unwrap();
    }

    fn serve_registry_once(body: &'static [u8]) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        });
        (format!("http://{address}/registry-file"), handle)
    }

    fn current_registry_inputs(
        runtime: &WorkspaceRuntime,
    ) -> (
        slug_bzlmod_v2::RootModuleRegistryUrls,
        slug_bzlmod_v2::RegistryRequestGeneration,
    ) {
        runtime.runtime.block_on(async {
            let updater = runtime.dice.updater_with_data(
                runtime
                    .user_computation_data(None)
                    .expect("install passive workspace activation tracking"),
            );
            let mut transaction = updater.existing_state().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            let urls = transaction
                .compute(&slug_bzlmod_v2::RootModuleRegistryUrlsKey {
                    workspace: runtime.workspace.clone(),
                })
                .await
                .unwrap();
            let generation = transaction
                .compute(&slug_bzlmod_v2::RegistryRequestGenerationKey {
                    workspace: runtime.workspace.clone(),
                })
                .await
                .unwrap();
            (urls, generation)
        })
    }

    fn fetch_registry_file(
        runtime: &WorkspaceRuntime,
        url: &str,
    ) -> Arc<Result<slug_bzlmod_v2::RegistryFileValue, slug_bzlmod_v2::RegistryFileError>> {
        runtime.runtime.block_on(async {
            let updater = runtime.dice.updater_with_data(
                runtime
                    .user_computation_data(None)
                    .expect("install passive workspace activation tracking"),
            );
            let mut transaction = updater.existing_state().await;
            runtime.request_revision.bind_cycle_detector(&transaction);
            transaction
                .compute(&slug_bzlmod_v2::RegistryFileKey {
                    workspace: runtime.workspace.clone(),
                    url: slug_bzlmod_v2::RegistryFileUrl::new(url),
                })
                .await
                .unwrap()
        })
    }

    #[test]
    fn query_and_build_share_registry_request_inputs_and_io_capability() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        fs::write(root.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
        fs::write(root.join("BUILD.bazel"), "").unwrap();
        fs::create_dir(root.join("pkg")).unwrap();
        fs::write(
            root.join("pkg/BUILD.bazel"),
            "filegroup(name = \"probe\")\n",
        )
        .unwrap();
        let runtime = test_runtime(&root).unwrap();

        runtime
            .query_observations(
                observe_workspace(&root).unwrap(),
                "//pkg:probe",
                QueryOrder::Auto,
            )
            .unwrap();
        let (query_urls, query_generation) = current_registry_inputs(&runtime);
        assert_eq!(
            query_urls,
            slug_bzlmod_v2::RootModuleRegistryUrls::from(RegistryUrls::default_bazel_registry())
        );
        let (query_url, query_server) = serve_registry_once(b"query");
        assert!(matches!(
            fetch_registry_file(&runtime, &query_url).as_ref(),
            Ok(slug_bzlmod_v2::RegistryFileValue::Found { bytes, .. })
                if bytes.as_ref() == b"query"
        ));
        query_server.join().unwrap();

        runtime
            .evaluate_observations(observe_workspace(&root).unwrap(), &[])
            .unwrap();
        let (build_urls, build_generation) = current_registry_inputs(&runtime);
        assert_eq!(query_urls, build_urls);
        assert_ne!(query_generation, build_generation);
        let (build_url, build_server) = serve_registry_once(b"build");
        assert!(matches!(
            fetch_registry_file(&runtime, &build_url).as_ref(),
            Ok(slug_bzlmod_v2::RegistryFileValue::Found { bytes, .. })
                if bytes.as_ref() == b"build"
        ));
        build_server.join().unwrap();
    }

    #[test]
    fn registry_request_inputs_restore_a_b_a_and_malformed_input_consumes_nothing() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        fs::write(root.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
        fs::create_dir(root.join("pkg")).unwrap();
        fs::write(
            root.join("pkg/BUILD.bazel"),
            "filegroup(name = \"probe\")\n",
        )
        .unwrap();
        let runtime = test_runtime(&root).unwrap();
        let query = |registry_urls: &[String]| {
            runtime.query_observations_with_policy_and_bzlmod_inputs(
                observe_workspace(&root).unwrap(),
                "//pkg:probe",
                QueryOrder::Auto,
                QueryPolicy::default(),
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
                registry_urls,
            )
        };

        query(&[]).unwrap();
        let (default_urls, default_generation) = current_registry_inputs(&runtime);
        let override_urls = vec!["https://registry.example/a/".to_owned()];
        query(&override_urls).unwrap();
        let (override_value, override_generation) = current_registry_inputs(&runtime);
        assert_ne!(default_urls, override_value);
        assert_ne!(default_generation, override_generation);

        let malformed = query(&["file://bad".to_owned()]).unwrap_err().to_string();
        assert!(
            malformed.contains("Unsupported non-local file URL"),
            "{malformed}"
        );
        let (_, after_malformed_generation) = current_registry_inputs(&runtime);
        assert_eq!(after_malformed_generation, override_generation);

        query(&[]).unwrap();
        let (last_urls, last_generation) = current_registry_inputs(&runtime);
        assert_eq!(last_urls, default_urls);
        assert_ne!(last_generation, after_malformed_generation);
    }

    #[test]
    fn selected_directory_keys_preserve_absent_read_error_and_request_revision() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        let unknown = root.join("unknown");
        let unreadable = root.join("unreadable");
        fs::write(root.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
        fs::write(root.join("BUILD.bazel"), "").unwrap();
        assert_eq!(
            WorkspaceDirectorySnapshot::empty().value(&unknown),
            WorkspaceDirectoryValue::Absent
        );

        let runtime = test_runtime(&root).unwrap();
        let (evaluation, directories) = runtime
            .evaluate_observations_with_directory_probes(
                WorkspaceObservation {
                    files: vec![
                        WorkspaceFileObservation::read(root.join("MODULE.bazel")),
                        WorkspaceFileObservation::read(root.join("BUILD.bazel")),
                    ],
                    raw_files: Vec::new(),
                    directories: vec![
                        WorkspaceDirectoryObservation {
                            path: unknown.clone(),
                            value: WorkspaceDirectoryValue::Absent,
                        },
                        WorkspaceDirectoryObservation {
                            path: unreadable.clone(),
                            value: WorkspaceDirectoryValue::ReadError(Arc::new(
                                "permission denied".to_owned(),
                            )),
                        },
                    ],
                },
                &[],
                &[unknown.clone(), unreadable.clone()],
            )
            .unwrap();

        assert_eq!(
            probed_directory_value(&directories, &unknown),
            WorkspaceDirectoryValue::Absent
        );
        assert_eq!(
            probed_directory_value(&directories, &unreadable),
            WorkspaceDirectoryValue::ReadError(Arc::new("permission denied".to_owned()))
        );
        assert!(
            directories
                .iter()
                .all(|(_, _, revision)| *revision == evaluation.revision)
        );
    }

    #[test]
    fn selected_directory_key_observes_create_rename_delete() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        let package = root.join("pkg");
        let unrelated = root.join("unrelated");
        fs::write(root.join("MODULE.bazel"), "module(name = \"root\")\n").unwrap();
        fs::write(root.join("BUILD.bazel"), "").unwrap();
        fs::create_dir(&package).unwrap();
        fs::create_dir(&unrelated).unwrap();
        let runtime = test_runtime(&root).unwrap();
        let probes = [package.clone(), unrelated.clone()];

        let (empty_evaluation, empty_directories) = runtime
            .evaluate_observations_with_directory_probes(
                observe_workspace(&root).unwrap(),
                &[],
                &probes,
            )
            .unwrap();
        let unchanged = probed_directory_value(&empty_directories, &unrelated);
        assert_directory_names(&probed_directory_value(&empty_directories, &package), &[]);

        fs::write(package.join("before"), "").unwrap();
        let (created_evaluation, created_directories) = runtime
            .evaluate_observations_with_directory_probes(
                observe_workspace(&root).unwrap(),
                &[],
                &probes,
            )
            .unwrap();
        assert_eq!(
            created_evaluation.revision,
            created_evaluation.workspace.revision
        );
        assert!(
            created_directories
                .iter()
                .all(|(_, _, revision)| *revision == created_evaluation.revision)
        );
        assert_directory_names(
            &probed_directory_value(&created_directories, &package),
            &["before"],
        );
        assert_eq!(
            unchanged,
            probed_directory_value(&created_directories, &unrelated)
        );

        fs::rename(package.join("before"), package.join("after")).unwrap();
        let (renamed_evaluation, renamed_directories) = runtime
            .evaluate_observations_with_directory_probes(
                observe_workspace(&root).unwrap(),
                &[],
                &probes,
            )
            .unwrap();
        assert_eq!(
            renamed_evaluation.revision,
            renamed_evaluation.workspace.revision
        );
        assert_directory_names(
            &probed_directory_value(&renamed_directories, &package),
            &["after"],
        );
        assert_eq!(
            unchanged,
            probed_directory_value(&renamed_directories, &unrelated)
        );

        fs::remove_file(package.join("after")).unwrap();
        let (deleted_evaluation, deleted_directories) = runtime
            .evaluate_observations_with_directory_probes(
                observe_workspace(&root).unwrap(),
                &[],
                &probes,
            )
            .unwrap();
        assert_ne!(deleted_evaluation.revision, empty_evaluation.revision);
        assert_eq!(
            deleted_evaluation.revision,
            deleted_evaluation.workspace.revision
        );
        assert_directory_names(&probed_directory_value(&deleted_directories, &package), &[]);
        assert_eq!(
            unchanged,
            probed_directory_value(&deleted_directories, &unrelated)
        );
    }

    #[test]
    fn explicit_query_inputs_restore_all_root_module_values_a_b_a() {
        use slug_identity_v2::ApparentRepoName;

        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path().canonicalize().unwrap();
        fs::write(
            root.join("MODULE.bazel"),
            "module(name = \"root\")\nbazel_dep(name = \"dev_dep\", version = \"1.0\", dev_dependency = True)\n",
        )
        .unwrap();
        fs::create_dir(root.join("pkg")).unwrap();
        fs::write(
            root.join("pkg/BUILD.bazel"),
            "filegroup(name = \"probe\")\n",
        )
        .unwrap();
        let runtime = test_runtime(&root).unwrap();
        let query = |command, environment, mode| {
            runtime
                .query_observations_with_policy_and_bzlmod_inputs(
                    observe_workspace(&root).unwrap(),
                    "//pkg:probe",
                    QueryOrder::Auto,
                    QueryPolicy::default(),
                    command,
                    environment,
                    mode,
                    &[],
                )
                .unwrap()
        };

        assert_eq!(
            query(
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
            )
            .stdout(),
            "//pkg:probe\n"
        );
        let first = runtime.current_root_module_graph_for_test().unwrap();
        fs::write(
            root.join("MODULE.bazel.lock"),
            "{\"lockFileVersion\":28, nope\n",
        )
        .unwrap();
        assert_eq!(
            query(
                BzlmodCommandPolicyKey::from_flags(Some("all"), true).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(Some("all")).unwrap(),
                LockfileMode::Off,
            )
            .stdout(),
            "//pkg:probe\n"
        );
        let middle = runtime.current_root_module_graph_for_test().unwrap();
        fs::remove_file(root.join("MODULE.bazel.lock")).unwrap();
        assert_eq!(
            query(
                BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
                BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
                LockfileMode::Update,
            )
            .stdout(),
            "//pkg:probe\n"
        );
        let last = runtime.current_root_module_graph_for_test().unwrap();

        let dev_dep = ApparentRepoName::new("dev_dep").unwrap();
        assert_eq!(
            first.repository_mapping.resolve(&dev_dep).as_str(),
            "dev_dep+"
        );
        assert_eq!(
            middle.repository_mapping.resolve(&dev_dep).as_str(),
            "dev_dep"
        );
        assert_ne!(first.command_policy, middle.command_policy);
        assert_ne!(first.environment_policy, middle.environment_policy);
        assert_ne!(first.lockfile_mode, middle.lockfile_mode);
        assert!(matches!(
            first.visible_lockfile,
            slug_bzlmod_v2::VisibleLockfileRead::Parsed(_)
        ));
        assert_eq!(
            middle.visible_lockfile,
            slug_bzlmod_v2::VisibleLockfileRead::Ignored
        );
        assert_eq!(first.as_ref(), last.as_ref());
    }

    fn probed_directory_value(
        directories: &[(PathBuf, WorkspaceDirectoryValue, WorkspaceRevision)],
        path: &Path,
    ) -> WorkspaceDirectoryValue {
        directories
            .iter()
            .find(|(directory, _, _)| directory == path)
            .unwrap_or_else(|| panic!("missing evaluated directory for {}", path.display()))
            .1
            .clone()
    }

    fn assert_directory_names(value: &WorkspaceDirectoryValue, expected: &[&str]) {
        let WorkspaceDirectoryValue::Present(entries) = value else {
            panic!("expected present directory value: {value:?}");
        };
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            expected
        );
    }

    fn build_test_configuration(_value: &str) -> ConfigurationKey {
        ConfigurationKey::from_slug(
            SlugConfiguration::default_target(
                &HostConversionInputs::new(
                    Some(AutoCpuToken::K8),
                    Some(HostPathFlavor::Unix),
                    None,
                    Arc::from([]),
                    Arc::from([]),
                )
                .unwrap()
                .with_action_environment_host(
                    slug_configuration_v2::native::host::ActionEnvironmentHost::without_environment(
                        slug_configuration_v2::native::host::ActionEnvironmentHostOs::Linux,
                    ),
                ),
            )
            .unwrap()
            .with_host_platform_label(&CanonicalLabel::parse("@@//.slug_test_host:host").unwrap()),
        )
    }

    fn build_test_configuration_with_root_setting(value: &str) -> ConfigurationKey {
        build_test_configuration("base")
            .with_starlark_option(test_string_option("@@//:setting", value))
    }

    mod registered_builtin_fixture {
        include!("tests/registered_builtin_fixture.rs");
    }
    use registered_builtin_fixture::RegisteredBuildFixture;

    #[derive(Default)]
    struct BuildRootEpoch {
        entries: SmallMap<PathObservationDemand, PathObservationResult>,
    }

    impl BuildRootEpoch {
        const ROOT_MODULE: &str = "/workspace/MODULE.bazel";

        fn demand(path: &str, operation: PathObservationOperation) -> PathObservationDemand {
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(path).unwrap(),
                operation,
            )
        }

        fn node(&mut self, path: &str, kind: PathNodeKind, variant: i64) {
            self.entries.insert(
                Self::demand(path, PathObservationOperation::Lstat),
                PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
                    kind, variant, variant, variant, variant, 0o755,
                ))),
            );
        }

        fn missing(&mut self, path: &str) {
            self.entries.insert(
                Self::demand(path, PathObservationOperation::Lstat),
                PathObservationResult::Lstat(PathOperationResult::Missing),
            );
        }

        fn file(&mut self, path: &str, source: &str, variant: i64) {
            self.node(path, PathNodeKind::RegularFile, variant);
            self.entries.insert(
                Self::demand(path, PathObservationOperation::FileBytes),
                PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                    source.as_bytes(),
                ))),
            );
        }

        fn base(variant: i64) -> Self {
            let mut epoch = Self::default();
            epoch.node("/", PathNodeKind::Directory, variant);
            epoch.node("/workspace", PathNodeKind::Directory, variant);
            epoch.file(Self::ROOT_MODULE, "", variant);
            epoch.missing("/workspace/MODULE.bazel.lock");
            epoch.missing("/workspace/REPO.bazel");
            epoch.missing("/workspace/.bazelignore");
            epoch.package(".slug_test_host", FIXTURE_HOST_BUILD, variant);
            epoch
        }

        fn package(&mut self, name: &str, source: &str, variant: i64) {
            let directory = format!("/workspace/{name}");
            self.node(&directory, PathNodeKind::Directory, variant);
            self.file(&format!("{directory}/BUILD.bazel"), source, variant);
        }

        fn deleted_package(&mut self, name: &str, variant: i64) {
            let directory = format!("/workspace/{name}");
            self.node(&directory, PathNodeKind::Directory, variant);
            self.missing(&format!("{directory}/BUILD.bazel"));
            self.missing(&format!("{directory}/BUILD"));
        }

        fn build(self) -> PathObservationEpoch {
            self.build_with_supplied_builtin_modules(&[])
        }

        fn build_with_supplied_builtin_modules(
            self,
            supplied: &[&str],
        ) -> PathObservationEpoch {
            self.build_with_builtin_modules(supplied, false)
        }

        fn build_with_registered_builtins(self) -> PathObservationEpoch {
            self.build_with_builtin_modules(&[], true)
        }

        fn registered_source_inputs(&mut self, module: &str, root: &str) {
            use slug_workspace_v2::PathDirectoryEntries;
            use slug_workspace_v2::PathDirectoryEntry;
            use slug_workspace_v2::PathDirectoryEntryKind;
            use slug_workspace_v2::PathDirectoryName;

            let constraints = (module == "platforms")
                .then_some(registered_builtin_fixture::PLATFORM_CONSTRAINT_SOURCES);
            for (path, source) in registered_builtin_fixture::files(module)
                .chain(constraints.into_iter().flatten())
            {
                let absolute = format!("{root}/{path}");
                self.file(&absolute, source, 1);
                for parent in Path::new(&absolute)
                    .ancestors()
                    .skip(1)
                    .take_while(|parent| parent.starts_with(root))
                {
                    self.node(parent.to_str().unwrap(), PathNodeKind::Directory, 1);
                    for name in ["BUILD.bazel", "BUILD"] {
                        let demand = Self::demand(
                            parent.join(name).to_str().unwrap(),
                            PathObservationOperation::Lstat,
                        );
                        self.entries
                            .entry(demand)
                            .or_insert(PathObservationResult::Lstat(PathOperationResult::Missing));
                    }
                }
            }
            for leaf in ["REPO.bazel", ".bazelignore"] {
                self.missing(&format!("{root}/{leaf}"));
            }
            for (relative, _) in constraints.into_iter().flatten() {
                let path = Path::new(relative);
                let parent = path.parent().unwrap().to_str().unwrap();
                let entries = PathDirectoryEntries::new(vec![PathDirectoryEntry::new(
                    PathDirectoryName::new(path.file_name().unwrap().to_os_string()).unwrap(),
                    PathDirectoryEntryKind::File,
                )]);
                self.entries.insert(
                    Self::demand(
                        &format!("{root}/{parent}"),
                        PathObservationOperation::DirectoryEntries,
                    ),
                    PathObservationResult::DirectoryEntries(PathOperationResult::Present(entries)),
                );
            }
        }

        fn build_with_builtin_modules(
            mut self,
            supplied: &[&str],
            registered: bool,
        ) -> PathObservationEpoch {
            let metadata = Self::demand(Self::ROOT_MODULE, PathObservationOperation::Lstat);
            let source = Self::demand(Self::ROOT_MODULE, PathObservationOperation::FileBytes);
            if matches!(
                self.entries.get(&metadata),
                Some(PathObservationResult::Lstat(PathOperationResult::Present(stat)))
                    if stat.kind() == PathNodeKind::RegularFile
            ) && let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) =
                self.entries.get(&source)
            {
                let mut module = std::str::from_utf8(bytes).unwrap().to_owned();
                module.push('\n');
                self.node("/workspace/.slug_test_builtin", PathNodeKind::Directory, 1);
                let extras = registered.then_some(registered_builtin_fixture::EXTRA_MODULES);
                for (name, version) in
                    build_root_builtin_prerequisites().chain(extras.into_iter().flatten().copied())
                {
                    if supplied.contains(&name) {
                        continue;
                    }
                    let relative = build_root_builtin_module_path(name);
                    let root = format!("/workspace/{relative}");
                    self.node(&root, PathNodeKind::Directory, 1);
                    let dependencies = if registered {
                        registered_builtin_fixture::module_dependencies(name)
                    } else {
                        ""
                    };
                    self.file(
                        &format!("{root}/MODULE.bazel"),
                        &format!("module(name='{name}',version='{version}')\n{dependencies}"),
                        1,
                    );
                    if registered {
                        self.registered_source_inputs(name, &root);
                    }
                    if name == "platforms" {
                        self.package(&format!("{relative}/host"), FIXTURE_PLATFORM_BUILD, 1);
                        self.file(
                            &format!("{root}/host/constraints.bzl"),
                            FIXTURE_PLATFORM_CONSTRAINTS,
                            1,
                        );
                        self.missing(&format!("{root}/REPO.bazel"));
                        self.missing(&format!("{root}/.bazelignore"));
                    }
                    module.push_str(&format!(
                        "local_path_override(module_name='{name}',path='{relative}')\n"
                    ));
                    // The pinned builtin has four version-only dependencies. Explicit root
                    // edges admit their local fixtures through the ordinary module resolver.
                    if matches!(
                        name,
                        "platforms"
                            | "bazel_features"
                            | "rules_apple"
                            | "rules_swift"
                            | "abseil-cpp"
                    ) || registered_builtin_fixture::EXTRA_MODULES
                        .iter()
                        .any(|(extra, _)| *extra == name)
                    {
                        module.push_str(&format!("bazel_dep(name='{name}',version='{version}')\n"));
                    }
                }
                self.entries.insert(
                    source,
                    PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                        module.into_bytes(),
                    ))),
                );
            }
            self.build_from_authored_module_inputs()
        }

        fn build_from_authored_module_inputs(self) -> PathObservationEpoch {
            PathObservationEpoch::new(self.entries).unwrap()
        }
    }

    fn build_root_builtin_prerequisites() -> impl Iterator<Item = (&'static str, &'static str)> {
        std::iter::once(("platforms", "1.0.0")).chain(
            general_repository_archive_tests::BUILTIN_MODULE_PREREQUISITES
                .iter()
                .copied(),
        )
    }

    fn build_root_builtin_module_path(name: &str) -> String {
        format!(".slug_test_builtin/{name}")
    }

    fn build_root_local_materialization(
        workspace: &NormalizedAbsolutePath,
        canonical_repo: &str,
        relative: &str,
    ) -> slug_bzlmod_v2::RepositoryMaterializationEpochEntry {
        let mut attributes = SmallMap::new();
        attributes.insert(
            "path".into(),
            slug_bzlmod_v2::OverrideAttributeValue::String(relative.into()),
        );
        slug_bzlmod_v2::RepositoryMaterializationEpochEntry {
            request: Arc::new(RepositoryMaterializationRequest {
                id: RepositoryMaterializationRequestId {
                    workspace: workspace.dupe(),
                    canonical_repo: slug_identity_v2::CanonicalRepoName::new(canonical_repo)
                        .unwrap(),
                },
                repo_spec: slug_bzlmod_v2::RepoSpec {
                    rule_id: slug_bzlmod_v2::RepoRuleId {
                        bzl_file: CanonicalLabel::parse(
                            "@@bazel_tools//tools/build_defs/repo:local.bzl",
                        )
                        .unwrap(),
                        rule_name: "local_repository".into(),
                    },
                    attributes: Arc::new(attributes),
                },
                kind: slug_bzlmod_v2::RepositoryMaterializationKind::Local {
                    logical_root: NormalizedAbsolutePath::new(workspace.as_path().join(relative))
                        .unwrap(),
                },
            }),
            result: slug_bzlmod_v2::RepositoryMaterializationResult::Success(
                slug_bzlmod_v2::RepositoryMaterializationSuccess::Local,
            ),
        }
    }

    async fn build_root_transaction(
        dice: &Arc<Dice>,
        epoch: PathObservationEpoch,
    ) -> dice::DiceTransaction {
        build_root_transaction_with_local_modules(dice, epoch, &[]).await
    }

    async fn build_root_transaction_with_local_modules(
        dice: &Arc<Dice>,
        epoch: PathObservationEpoch,
        local_modules: &[(&str, &str)],
    ) -> dice::DiceTransaction {
        build_root_transaction_with_inputs(
            dice,
            epoch,
            UserComputationData::default(),
            local_modules,
            None,
        )
        .await
    }

    async fn build_root_transaction_with_data(
        dice: &Arc<Dice>,
        epoch: PathObservationEpoch,
        user_data: UserComputationData,
    ) -> dice::DiceTransaction {
        build_root_transaction_with_inputs(dice, epoch, user_data, &[], None).await
    }

    async fn build_root_transaction_with_inputs(
        dice: &Arc<Dice>,
        epoch: PathObservationEpoch,
        mut user_data: UserComputationData,
        local_modules: &[(&str, &str)],
        generated: Option<&RepositoryMaterializationResultEpoch>,
    ) -> dice::DiceTransaction {
        let mut text_files = Vec::new();
        let mut raw_files = Vec::new();
        for (demand, result) in epoch.observations() {
            let PathObservationResult::FileBytes(result) = result.as_ref() else {
                continue;
            };
            let path = demand.path().as_path().to_path_buf();
            match result {
                PathOperationResult::Present(bytes) => {
                    text_files.push((
                        path.clone(),
                        WorkspaceFileValue::Present(Arc::new(
                            String::from_utf8(bytes.to_vec())
                                .expect("build-root test sources are valid UTF-8"),
                        )),
                    ));
                    raw_files.push((path, WorkspaceRawFileValue::Present(bytes.dupe())));
                }
                PathOperationResult::Missing => {
                    text_files.push((path.clone(), WorkspaceFileValue::Absent));
                    raw_files.push((path, WorkspaceRawFileValue::Absent));
                }
                PathOperationResult::Error(error) => {
                    let error = Arc::new(format!("{error:?}"));
                    text_files.push((path.clone(), WorkspaceFileValue::ReadError(error.dupe())));
                    raw_files.push((path, WorkspaceRawFileValue::ReadError(error)));
                }
            }
        }
        user_data.cycle_detector = Some(analysis_cycle_detector());
        let host_inputs = generated.map(|_| {
            let snapshot = slug_bzlmod_v2::RepositoryEnvironmentSnapshot::empty();
            let frontier = slug_bzlmod_v2::RepositoryEnvironmentNameFrontier::from_unsorted(
                registered_builtin_fixture::ABSENT_WINSDK_ENVIRONMENT
                    .iter()
                    .map(|name| (*name).into()),
            );
            crate::runtime::repository_host_input::install_repository_host_input_transaction(
                &mut user_data,
                snapshot.clone(),
                frontier.clone(),
            );
            (snapshot, frontier)
        });
        let mut updater = dice.updater_with_data(user_data);
        updater
            .changed_to(vec![(
                WorkspaceSnapshotKey {
                    workspace: PathBuf::from("/workspace"),
                },
                Arc::new(WorkspaceSnapshot {
                    files: Arc::new(text_files.into_iter().collect()),
                }),
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceRawSnapshotKey {
                    workspace: PathBuf::from("/workspace"),
                },
                Arc::new(WorkspaceRawSnapshot {
                    files: Arc::new(raw_files.into_iter().collect()),
                }),
            )])
            .unwrap();
        updater
            .changed_to(slug_workspace_v2::path_observation_shards(&epoch))
            .unwrap();
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        if let Some((snapshot, frontier)) = host_inputs {
            crate::runtime::repository_host_input::inject_repository_host_inputs(
                &mut updater,
                &workspace,
                slug_bzlmod_v2::RepositoryPlatform::new("linux", "x86_64"),
                &snapshot,
                &frontier,
                &slug_bzlmod_v2::RepositoryEnvironmentNameFrontier::empty(),
            )
            .unwrap();
        }
        let stub_modules = build_root_builtin_prerequisites()
            .chain(registered_builtin_fixture::EXTRA_MODULES.iter().copied())
            .filter_map(|(name, _)| {
                let relative = build_root_builtin_module_path(name);
                let module = BuildRootEpoch::demand(
                    &format!("/workspace/{relative}/MODULE.bazel"),
                    PathObservationOperation::FileBytes,
                );
                epoch.get(&module).map(|_| (name, relative))
            })
            .flat_map(|(name, relative)| {
                let legacy = build_root_local_materialization(
                    &workspace,
                    &slug_bzlmod_v2::bazel_canonical_module_repo_name(name),
                    &relative,
                );
                // These fixtures exercise both the legacy route and selected
                // toolchain resolution, which reserves the bare platforms spelling.
                let selected = (name == "platforms")
                    .then(|| build_root_local_materialization(&workspace, name, &relative));
                std::iter::once(legacy).chain(selected)
            });
        let materializations = RepositoryMaterializationResultEpoch::new(
            workspace.dupe(),
            stub_modules
                .chain(local_modules.iter().map(|&(name, relative)| {
                    build_root_local_materialization(
                        &workspace,
                        &slug_bzlmod_v2::bazel_canonical_module_repo_name(name),
                        relative,
                    )
                }))
                .chain(generated.into_iter().flat_map(|epoch| {
                    epoch.borrowed_entries(&workspace, 128).unwrap().cloned()
                })),
        )
        .unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, epoch)])
            .unwrap();
        updater
            .changed_to(vec![(
                RepositoryMaterializationResultEpochKey { workspace },
                materializations,
            )])
            .unwrap();
        slug_bzlmod_v2::inject_root_package_policy_inputs(
            &mut updater,
            slug_bzlmod_v2::RootPackagePolicyInputs::new(
                NormalizedAbsolutePath::new("/workspace").unwrap(),
                [NormalizedAbsolutePath::new("/workspace").unwrap()],
                std::iter::empty::<&str>(),
                None,
                Some("warning"),
            )
            .unwrap(),
        )
        .unwrap();
        inject_root_module_request_inputs(
            &mut updater,
            Path::new("/workspace"),
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
        )
        .unwrap();
        inject_registry_request_inputs(
            &mut updater,
            Path::new("/workspace"),
            RegistryUrls::new(std::iter::empty::<&str>()),
            RegistryRequestGeneration(1),
        )
        .unwrap();
        updater.commit().await
    }

    #[tokio::test]
    async fn prepared_command_configuration_keeps_distinct_transitioned_children() {
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let mut epoch = BuildRootEpoch::base(1);
        epoch.file(
            "/workspace/defs.bzl",
            r#"ConsumerInfo = provider(fields = {"value": "value"})
ParentInfo = provider(fields = {"value": "value"})
SettingInfo = provider(fields = {"value": "value"})
def _setting(ctx): return [SettingInfo(value = ctx.build_setting_value)]
string_setting = rule(implementation = _setting, build_setting = config.string(flag = True))
def _consumer(ctx): return [ConsumerInfo(value = ctx.attr._setting[SettingInfo].value)]
consumer = rule(implementation = _consumer, attrs = {"_setting": attr.label(default = "//:setting")})
def _left(settings, attr): return {"//:setting": "left"}
def _right(settings, attr): return {"//:setting": "right"}
left = transition(implementation = _left, inputs = [], outputs = ["//:setting"])
right = transition(implementation = _right, inputs = [], outputs = ["//:setting"])
def _parent(ctx): return [ParentInfo(value = "%s,%s" % (ctx.attr.left[0][ConsumerInfo].value, ctx.attr.right[0][ConsumerInfo].value))]
parent = rule(implementation = _parent, attrs = {"left": attr.label(cfg = left), "right": attr.label(cfg = right)})
"#,
            1,
        );
        epoch.package("", "load(\":defs.bzl\", \"consumer\", \"parent\", \"string_setting\")\nstring_setting(name = \"setting\", build_setting_default = \"default\")\nconsumer(name = \"consumer\")\nparent(name = \"parent\", left = \":consumer\", right = \":consumer\")\n", 1);
        let mut transaction = build_root_transaction(&dice, epoch.build()).await;
        let build_key = BuildCommandRootKey::new_with_overlay(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            &[TargetPattern::parse("//:parent").unwrap()],
            build_test_configuration("first-build"),
            root_setting_overlay(Some("default")),
        )
        .unwrap();
        let outcome = transaction.compute(&build_key).await.unwrap();
        let evaluation = complete_build_evaluation(&outcome);
        assert_eq!(
            evaluation
                .analyses()
                .map(|analysis| analysis.key().label().to_string())
                .collect::<Vec<_>>(),
            [
                "@@//:parent",
                "@@//:consumer",
                "@@//:consumer",
                "@@//.slug_test_host:host",
                "@@//:setting",
                "@@//.slug_test_host:host",
                "@@//:setting",
                "@@//.slug_test_host:host",
            ]
        );
        let configured = evaluation
            .analyses()
            .map(|analysis| analysis.key())
            .collect::<Vec<_>>();
        assert_ne!(configured[1], configured[2]);
        assert_eq!(configured[1].label(), configured[2].label());
        assert_ne!(configured[4], configured[6]);
        assert_eq!(configured[4].label(), configured[6].label());
    }

    #[test]
    fn build_root_rejects_new_all_target_wildcards_before_dice() {
        for raw in ["//pkg:*", "//pkg:all-targets"] {
            let result = BuildCommandRootKey::new(
                NormalizedAbsolutePath::new("/workspace").unwrap(),
                &[TargetPattern::parse(raw).unwrap()],
                build_test_configuration("all-target-pattern"),
            );
            match result {
                Err(BuildCommandRequestError::AllTargetsPattern { pattern }) => {
                    assert_eq!(pattern.as_ref(), raw)
                }
                _ => panic!("{raw} must stop before package loading"),
            }
        }
    }

    #[derive(Default)]
    struct ActionClosureTracker {
        roots: Mutex<Vec<(String, dice::ActivationKind, Option<EventBatch>)>>,
    }

    impl ActionClosureTracker {
        fn take(&self) -> Vec<(String, dice::ActivationKind, Option<EventBatch>)> {
            std::mem::take(&mut *self.roots.lock().unwrap())
        }
    }

    impl ActivationTracker for ActionClosureTracker {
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
            let label = if let Some(key) = key.downcast_ref::<ConfiguredNodeAnalysisKey>() {
                key.node().label().to_string()
            } else if let Some(key) = key.downcast_ref::<ConfiguredNodeAnalysisObservationKey>() {
                key.node().label().to_string()
            } else if key
                .downcast_ref::<RootPackageLoadObservationKey>()
                .is_some()
            {
                key.to_string()
            } else {
                return;
            };
            self.roots.lock().unwrap().push((
                label,
                activation.kind(),
                activation
                    .evaluation_data()
                    .and_then(
                        slug_loading_v2::bzl_module::LoadingEventBatch::batch_from_evaluation_data,
                    )
                    .map(Dupe::dupe),
            ));
        }
    }

    #[derive(Default)]
    struct LegacyBuildTracker {
        typed_roots: AtomicUsize,
        forbidden: AtomicUsize,
    }

    impl ActivationTracker for LegacyBuildTracker {
        fn root_activated(&self, key: &DynKey, _activation: RootActivation) {
            if key.downcast_ref::<BuildCommandRootKey>().is_some() {
                self.typed_roots.fetch_add(1, Ordering::Relaxed);
            }
        }

        fn key_activated(
            &self,
            key: &DynKey,
            _deps: &mut dyn Iterator<Item = &DynKey>,
            _activation: ActivationData,
        ) {
            let key_text = key.to_string();
            if key_text.contains(".slug_test_host")
                || key_text == "workspace-file:/workspace/MODULE.bazel"
                || key_text == "workspace-raw-file:/workspace/MODULE.bazel.lock"
            {
                return;
            }
            if key.downcast_ref::<RootModuleGraphKey>().is_some()
                || key.downcast_ref::<WorkspaceEvaluationKey>().is_some()
                || key
                    .downcast_ref::<slug_loading_v2::keys::PackageLoadKey>()
                    .is_some()
                || key
                    .downcast_ref::<slug_loading_v2::keys::WorkspaceDirectorySnapshotKey>()
                    .is_some()
                || key
                    .downcast_ref::<slug_workspace_v2::WorkspaceFileKey>()
                    .is_some()
                || key
                    .downcast_ref::<slug_workspace_v2::WorkspaceRawFileKey>()
                    .is_some()
                || key
                    .downcast_ref::<slug_workspace_v2::WorkspaceDirectoryKey>()
                    .is_some()
            {
                self.forbidden.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    async fn compute_build_root(
        transaction: &mut dice::DiceTransaction,
        key: &BuildCommandRootKey,
        tracker: &LegacyBuildTracker,
    ) -> BuildCommandOutcome {
        let before = tracker.typed_roots.load(Ordering::Relaxed);
        let value = transaction.compute(key).await.unwrap();
        assert_eq!(
            tracker.typed_roots.load(Ordering::Relaxed),
            before + 1,
            "each command compute must activate exactly one typed build root"
        );
        assert_eq!(tracker.forbidden.load(Ordering::Relaxed), 0);
        value
    }

    fn build_test_error(pattern: &str) -> BuildCommandError {
        BuildCommandError::target_not_found(
            Arc::from(pattern),
            PackagePath::parse("pkg").unwrap(),
            TargetName::parse("missing").unwrap(),
            PathBuf::from("/workspace/pkg/BUILD.bazel"),
        )
    }

    fn build_test_need(path: &str) -> slug_bzlmod_v2::SourcePreparationNeeds {
        slug_bzlmod_v2::SourcePreparationNeeds::path(
            slug_workspace_v2::NeedPathObservations::singleton(PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(path).unwrap(),
                PathObservationOperation::Lstat,
            )),
        )
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    #[test]
    fn qualification_graph_timeout_keeps_the_exact_source_error() {
        use source_service::SourceServiceError;

        let primary = NativeDemandSessionError::SourceService(SourceServiceError::WorkDeadline);
        let nested = NativeDemandSessionError::Computation(
            anyhow::Error::new(primary).context("while resuming a source observation"),
        );
        assert_eq!(
            nested.source_service_cause(),
            Some(&SourceServiceError::WorkDeadline)
        );
        assert!(
            anyhow::Error::new(nested)
                .context("qualification graph progress")
                .chain()
                .any(|error| error.downcast_ref::<SourceServiceError>()
                    == Some(&SourceServiceError::WorkDeadline))
        );

        let misleading = NativeDemandSessionError::Computation(anyhow::anyhow!(
            "source service refused: WorkDeadline"
        ));
        assert_eq!(misleading.source_service_cause(), None);
        let cleanup = NativeDemandSessionError::SourceService(SourceServiceError::CleanupDeadline);
        assert_eq!(
            cleanup.source_service_cause(),
            Some(&SourceServiceError::CleanupDeadline)
        );
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    #[test]
    fn qualification_archive_buffer_reports_only_the_winning_protected_site() {
        use source_service::InstalledCommandClock;
        use source_service::SourceBufferReservation;
        use source_service::SourceBufferSite;
        use source_service::SourceServiceError;
        use source_service::SourceServiceLimits;
        use source_service::SourceServiceScope;

        use crate::runtime::repository_physical_root::PhysicalRootError;
        use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
        use crate::runtime::repository_physical_root::RepositoryRootResources;

        const BANK: usize = 1024 * 1024;
        const REQUEST: usize = 64 * 1024;
        let debit = REQUEST + std::mem::size_of::<SourceBufferReservation>();
        for (protected, expected_site, label) in [
            (true, SourceBufferSite::GeneratedTarParser, "generated-tar-parser"),
            (true, SourceBufferSite::BcrTarParser, "bcr-tar-parser"),
            (true, SourceBufferSite::RegistryAddress, "RegistryAddress"),
            (true, SourceBufferSite::SharedIoBuffer, "SharedIoBuffer"),
            (true, SourceBufferSite::RootedObservationBatch, "RootedObservationBatch"),
            (true, SourceBufferSite::Unattributed, "Unattributed"),
            (false, SourceBufferSite::GeneratedTarParser, "generated-tar-parser"),
        ] {
            let bank = RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(BANK, 1, 4096).unwrap(),
            )
            .unwrap();
            let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
            let limits = SourceServiceLimits::default();
            let scope = if protected {
                SourceServiceScope::new_installed_command(
                    workspace,
                    limits,
                    limits.into(),
                    Arc::clone(&bank),
                    InstalledCommandClock::BootstrapConfiguredGraph,
                )
            } else {
                let work = std::time::Instant::now() + std::time::Duration::from_secs(5);
                SourceServiceScope::new_command(
                    workspace,
                    work,
                    work + std::time::Duration::from_secs(1),
                    limits,
                    Arc::clone(&bank),
                )
            }
            .unwrap();
            let hold = bank
                .reserve(BANK - bank.snapshot().retained_bytes - debit, 0, 0)
                .unwrap();
            let exact = scope.reserve_buffer(REQUEST).unwrap();
            assert_eq!(bank.snapshot().retained_bytes, BANK);
            drop(exact);
            let one = bank.reserve(1, 0, 0).unwrap();
            let first = SourceServiceError::RetainedBytes {
                used: (BANK - debit + 1) as u64,
                requested: debit as u64,
                limit: BANK as u64,
            };

            assert_eq!(scope.try_reserve_buffer(REQUEST).err(), Some(first));
            assert_eq!(scope.first_error(), None);
            assert_eq!(scope.retained_reservation_site(&first), None);
            let line = match expected_site {
                SourceBufferSite::SharedIoBuffer => {
                    use super::super::repository_io::source_service::buffer;
                    let line = line!() + 1;
                    let failure = buffer(Some(&scope), REQUEST);
                    assert_eq!(failure.err(), Some(first.to_string()));
                    line
                }
                SourceBufferSite::Unattributed => {
                    let line = line!() + 1;
                    let failure = scope.reserve_buffer(REQUEST);
                    assert_eq!(failure.err(), Some(first));
                    line
                }
                site => {
                    let line = line!() + 1;
                    let failure = scope.reserve_buffer_at(REQUEST, site);
                    assert_eq!(failure.err(), Some(first));
                    line
                }
            };
            drop((one, hold));
            assert_eq!(
                scope
                    .reserve_buffer_at(REQUEST, SourceBufferSite::SelectedScratch)
                    .err(),
                Some(first)
            );

            let unrelated = NativeDemandSessionError::SourceService(SourceServiceError::Cancelled)
                .with_retained_source_reservation_site(Some(&scope));
            assert!(matches!(
                unrelated,
                NativeDemandSessionError::SourceService(SourceServiceError::Cancelled)
            ));

            let terminal = NativeDemandSessionError::RepositoryWorkspace(
                PhysicalRootError::SourceService(first),
            )
            .with_retained_source_reservation_site(Some(&scope));
            assert_eq!(terminal.source_service_cause(), Some(&first));
            if protected {
                let NativeDemandSessionError::RetainedSourceReservationAt {
                    ref error,
                    site,
                    caller,
                } = terminal
                else {
                    panic!("missing protected buffer reservation site");
                };
                assert_eq!(
                    site,
                    source_service::RetainedSourceReservationSite::Buffer(expected_site)
                );
                assert_eq!(caller.file(), file!());
                assert_eq!(caller.line(), line);
                assert!(matches!(
                    error.as_ref(),
                    NativeDemandSessionError::RepositoryWorkspace(PhysicalRootError::SourceService(actual))
                        if *actual == first
                ));
                let detail = terminal.to_string();
                assert!(detail.contains(&format!(
                    "(retained bytes {} + {debit} > {BANK})",
                    BANK - debit + 1,
                )));
                assert!(
                    detail.ends_with(&format!("(retained source buffer: {label} at dice.rs:{line})"))
                );
            } else {
                assert!(matches!(
                    terminal,
                    NativeDemandSessionError::RepositoryWorkspace(_)
                ));
            }
        }
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_pointer_width = "64"))]
    #[test]
    fn query_cursor_budget_replan_needs_headroom_only_in_the_exact_writer() {
        use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
        use crate::runtime::repository_physical_root::RepositoryRootResources;

        let resources =
            RepositoryRootResources::new(RepositoryRootResourceLimits::new(1 << 20, 1, 1).unwrap())
                .unwrap();
        let scope = || {
            let work = std::time::Instant::now() + std::time::Duration::from_secs(5);
            source_service::SourceServiceScope::new_command(
                NormalizedAbsolutePath::new("/workspace").unwrap(),
                work,
                work + std::time::Duration::from_secs(1),
                source_service::SourceServiceLimits::default(),
                resources.clone(),
            )
            .unwrap()
        };
        let original = scope();
        let successor = scope();
        let resources = slug_bzlmod_v2::SelectedScratchResources::new(
            slug_bzlmod_v2::SelectedScratchPayloadBudget::new(0),
            slug_workspace_v2::ImageDescriptorBudget::new(16),
        );
        let memo = slug_loading_v2::SelectedExtensionReplayMemo::new_with_build_glob_prefix(
            &resources, 4096,
        )
        .unwrap();
        let floor = QueryPathBudgetRefusal {
            scope: Arc::downgrade(&original),
            required: 301,
        };
        let fixed = memo.descriptor_usage().0;
        let occupancy = memo.reserve_query_path_cursor(4096 - fixed - 301).unwrap();
        let one = memo.reserve_query_path_cursor(1).unwrap();
        let failed = memo.descriptor_usage();
        assert!(!floor.permits(&original, &memo));
        assert!(!floor.permits(&original, &memo));
        assert!(floor.permits(&successor, &memo));
        assert_eq!(memo.descriptor_usage(), failed);
        drop(one);
        assert!(floor.permits(&original, &memo));
        assert_eq!(memo.descriptor_usage(), (failed.0 - 1, failed.1));
        drop(occupancy);
    }

    #[test]
    fn qualification_graph_progress_separates_needs_and_incomplete_roots() {
        let mut graph = QualificationGraphProgress::default();
        let single = build_test_need("/workspace/one");
        let batch = single
            .try_union(&build_test_need("/workspace/two"))
            .unwrap();
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let request = local_native_request(&workspace, "dep+", "local");
        let mixed = batch
            .try_union(&slug_bzlmod_v2::SourcePreparationNeeds::repository(
                request.as_ref().clone(),
            ))
            .unwrap();
        for need in [single, batch, mixed] {
            graph.start_root();
            graph.finish_root::<()>(&Ok(PreparationOutcome::Need(need)));
        }
        graph.start_root();
        graph.finish_root(&Ok(PreparationOutcome::Complete(())));
        graph.start_root();
        graph.finish_root::<()>(&Err(NativeDemandSessionError::PathInternalNonProgress));
        graph.start_root();

        assert_eq!(graph.roots, 6);
        assert_eq!(graph.needs[..3], [1, 1, 1]);
        assert!(graph.needs[3..].iter().all(|count| *count == 0));
        assert_eq!((graph.complete, graph.failed), (1, 1));
        assert_eq!(graph.last_need, Some(QualificationNeed::MixedPaths));
        assert!(matches!(graph.phase, QualificationGraphPhase::Root));
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    #[test]
    fn installed_source_selection_failure_reports_bounded_census() {
        use crate::runtime::repository_physical_root::NativeResourceBank;
        use crate::runtime::repository_physical_root::PhysicalRootError;

        let census = || SourceSelectionCensus {
            paths: 70_001,
            unique_paths: 69_901,
            validation_scopes: 19,
            validation_paths: 812,
            partition_peak: 30_000_000,
            retained_upper: 20_000_000,
            snapshot_peak: 31_460_909,
            prior_credit_bytes: 24_000_000,
            current_rows: 71_234,
        };
        let failure = |stage, bank| NativeDemandSessionError::RepositoryWorkspaceAt {
            error: PhysicalRootError::ResourceLimit {
                bank,
                used: 536_291_733,
                requested: 31_460_909,
                limit: 536_870_912,
            },
            stage,
            operation: None,
            source_selection: None,
        };
        let selected = failure("source_selection", NativeResourceBank::RetainedBytes);
        let original = installed_repository_step_detail(&selected).to_string();
        let selected = selected.with_source_selection_census(census());
        assert_eq!(
            installed_repository_step_detail(&selected).to_string(),
            format!(
                "{original} (source selection paths=70001 unique_paths=69901 validation_scopes=19 validation_paths=812 partition_peak=30000000 retained_upper=20000000 snapshot_peak=31460909 prior_credit_bytes=24000000 current_rows=71234)"
            )
        );
        let digest_stage = failure("finalization", NativeResourceBank::RetainedBytes);
        let original = digest_stage.to_string();
        assert_eq!(
            digest_stage
                .with_source_selection_census(census())
                .to_string(),
            original
        );
        let fd_stage = failure("source_selection", NativeResourceBank::NativeDescriptors);
        let original = fd_stage.to_string();
        assert_eq!(
            fd_stage.with_source_selection_census(census()).to_string(),
            original
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn source_selection_preflight_covers_shared_observations_and_validation() {
        use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
        use crate::runtime::repository_physical_root::RepositoryRootResources;

        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let demand = |path| {
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(path).unwrap(),
                PathObservationOperation::Lstat,
            )
        };
        let first = demand("/workspace/a");
        let second = demand("/workspace/b");
        let unselected = demand("/workspace/c");
        let request = local_native_request(&workspace, "dep+", "local");
        let selected = SelectedWorkspaceDemands::for_test_with_validation(
            vec![request.clone()],
            request.clone(),
            second.clone(),
        )
        .with_additional_unscoped_paths([first.clone(), demand("/workspace/b")]);
        let original = PathObservationEpoch::new([
            (
                first.clone(),
                PathObservationResult::Lstat(PathOperationResult::Missing),
            ),
            (
                second.clone(),
                PathObservationResult::Lstat(PathOperationResult::Missing),
            ),
            (
                unselected.clone(),
                PathObservationResult::Lstat(PathOperationResult::Missing),
            ),
        ])
        .unwrap();
        let sizing = selected
            .source_selection_sizing(&slug_bzlmod_v2::RepositorySourceSnapshotEpoch::revoked())
            .unwrap();
        assert_eq!(sizing.path_count, 3);
        let paths = SelectionPaths::new(&selected).count();
        assert_eq!(paths, 2);
        let peak = sizing.partition_peak.max(
            source_snapshot_selection_peak(
                sizing.retained_upper,
                paths,
                sizing.validation_scope_count,
                sizing.validation_path_count,
                selection_download_map_bytes(&selected).unwrap(),
            )
            .unwrap(),
        );
        let resources = |limit| {
            RepositoryRootResources::new(RepositoryRootResourceLimits::new(limit, 1, 1).unwrap())
                .unwrap()
        };
        let control_bytes = resources(peak).snapshot().retained_bytes;
        let merge_bytes = SelectionPaths::storage_bytes(&selected).unwrap();
        let short = resources(control_bytes + peak + merge_bytes - 1);
        let _merge = short.reserve(merge_bytes, 0, 0).unwrap();
        assert!(short.reserve(peak, 0, 0).is_err());
        let bank = resources(control_bytes + peak + merge_bytes);
        let merge = bank.reserve(merge_bytes, 0, 0).unwrap();
        let mut credit = bank.reserve(peak, 0, 0).unwrap();
        let projected = select_path_observations(&selected, &original, paths).unwrap();
        drop(merge);
        let validation = select_repository_validation(&selected, &projected).unwrap();
        assert_eq!(projected.observations().len(), 2);
        assert!(projected.get(&unselected).is_none());
        assert!(Arc::ptr_eq(
            projected.get(&second).unwrap(),
            original.get(&second).unwrap()
        ));
        assert!(Arc::ptr_eq(validation[0].request(), &request));
        assert_eq!(validation[0].observations().len(), 1);
        let retained = retained_source_selection_bytes(&selected, 2).unwrap();
        let (validation_bytes, reusable) =
            selection_validation_retained_bytes(&validation).unwrap();
        let vector = validation.capacity() * std::mem::size_of_val(&validation[0]);
        assert_eq!(validation_bytes - reusable, vector);
        credit
            .shrink_retained_to(retained + validation_bytes)
            .unwrap();
        let mut construction = credit.split_retained_bytes(validation_bytes).unwrap();
        let legacy = construction.try_split_off(reusable).unwrap();
        assert_eq!(
            bank.snapshot().retained_bytes,
            control_bytes + retained + validation_bytes
        );
        drop(validation);
        drop(construction);
        assert_eq!(
            bank.snapshot().retained_bytes,
            control_bytes + retained + reusable
        );
        drop(legacy);
        assert_eq!(bank.snapshot().retained_bytes, control_bytes + retained);
    }

    const ACTION_CLOSURE_DEFS: &str = r#"NodeInfo = provider(fields = {"value": "target name"})
def _node(ctx):
    print(ctx.label.name)
    out = ctx.actions.declare_file(ctx.label.name + ".txt")
    ctx.actions.write(out, ctx.attr.marker + "\n")
    return [DefaultInfo(files = depset([out])), NodeInfo(value = ctx.label.name)]
node = rule(implementation = _node, attrs = {"deps": attr.label_list(), "marker": attr.string()})
"#;

    fn action_closure_epoch(
        variant: i64,
        shared_marker: &str,
        link_shared: bool,
        shared_present: bool,
    ) -> PathObservationEpoch {
        let mut epoch = BuildRootEpoch::base(variant);
        epoch.package("rules", "", variant);
        epoch.file("/workspace/rules/defs.bzl", ACTION_CLOSURE_DEFS, variant);
        epoch.package(
            "top",
            "load(\"//rules:defs.bzl\", \"node\")\nnode(name = \"top\", deps = [\"//left:left\", \"//right:right\"], marker = \"top\")\n",
            variant,
        );
        for side in ["left", "right"] {
            let deps = if link_shared {
                "deps = [\"//shared:shared\"], "
            } else {
                ""
            };
            epoch.package(
                side,
                &format!(
                    "load(\"//rules:defs.bzl\", \"node\")\nnode(name = \"{side}\", {deps}marker = \"{side}\")\n"
                ),
                variant,
            );
        }
        if shared_present {
            epoch.package(
                "shared",
                &format!(
                    "load(\"//rules:defs.bzl\", \"node\")\nnode(name = \"shared\", marker = \"{shared_marker}\")\n"
                ),
                variant,
            );
        } else {
            epoch.deleted_package("shared", variant);
        }
        epoch.build()
    }

    const RESOLVED_WRITE_DEFS: &str = r#"def _toolchain(ctx):
    return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]
toolchain_impl = rule(implementation = _toolchain, attrs = {"marker": attr.string(mandatory = True)})
def _write(ctx):
    out = ctx.actions.declare_file("write.txt")
    ctx.actions.write(out, "content\n")
    return [DefaultInfo(files = depset([out]))]
write = rule(implementation = _write, toolchains = ["//:type"])
def _ordered_write(ctx):
    z = ctx.actions.declare_file("z-root.txt")
    a = ctx.actions.declare_file("a-root.txt")
    ctx.actions.write(z, "z\n")
    ctx.actions.write(a, "a\n")
    return [DefaultInfo(files = depset([z, a]))]
ordered_write = rule(
    implementation = _ordered_write,
    attrs = {"deps": attr.label_list()},
    toolchains = ["//:type"],
)
def _empty_write(ctx): return [DefaultInfo()]
empty_write = rule(implementation = _empty_write, toolchains = ["//:type"])
"#;

    fn resolved_write_sources(
        module: &str,
        setting: &str,
        replacements: &[(&str, &str)],
    ) -> (String, String, String) {
        let mut module = format!(
            "{module}register_execution_platforms(\"//:platform\")\nregister_toolchains(\"//:toolchain\")\n"
        );
        let mut defs = RESOLVED_WRITE_DEFS.to_owned();
        let mut build = format!(
            "load(\":defs.bzl\", \"empty_write\", \"ordered_write\", \"toolchain_impl\", \"write\")\nconstraint_setting(name = \"setting_a\")\nconstraint_setting(name = \"setting_b\")\nconstraint_value(name = \"value\", constraint_setting = \":{setting}\")\nplatform(name = \"platform\", constraint_values = [\":value\"], exec_properties = {{\"z\": \"last\", \"a\": \"first\"}})\nplatform(name = \"platform_alt\", constraint_values = [\":value\"], exec_properties = {{\"z\": \"last\", \"a\": \"first\"}})\ntoolchain_type(name = \"type\")\ntoolchain_impl(name = \"implementation\", marker = \"toolchain\")\ntoolchain(name = \"toolchain\", toolchain_type = \":type\", toolchain = \":implementation\")\nwrite(name = \"write\")\nwrite(name = \"other\")\nordered_write(name = \"ordered\", deps = [\":other\"])\nempty_write(name = \"empty\")\n"
        );
        for (from, to) in replacements {
            module = module.replace(from, to);
            defs = defs.replace(from, to);
            build = build.replace(from, to);
        }
        (module, defs, build)
    }

    fn resolved_write_epoch(
        variant: i64,
        setting: &str,
        replacements: &[(&str, &str)],
    ) -> PathObservationEpoch {
        let mut epoch = BuildRootEpoch::base(variant);
        let (module, defs, build) =
            resolved_write_sources("module(name = \"root\")\n", setting, replacements);
        epoch.file("/workspace/MODULE.bazel", &module, variant);
        epoch.file("/workspace/defs.bzl", &defs, variant);
        epoch.package("", &build, variant);
        epoch.build_with_registered_builtins()
    }

    const DELEGATING_DEFS: &str = r#"def _producer(ctx):
    out = ctx.actions.declare_file("producer.out")
    ctx.actions.write(out, "producer\n")
    return [DefaultInfo(files = depset([out]))]
producer = rule(implementation = _producer, attrs = {"out": attr.output()})
def _root(ctx): return [DefaultInfo()]
root_rule = rule(implementation = _root, attrs = {
    "aliased": attr.label(),
    "src": attr.label(allow_single_file = True),
    "generated": attr.label(allow_single_file = True),
})
"#;

    const DELEGATING_BUILD: &str = r#"load(":defs.bzl", "producer", "root_rule")
producer(name = "producer", out = "producer.out")
alias(name = "alias_inner", actual = ":producer")
alias(name = "alias_outer", actual = ":alias_inner")
package_group(name = "vis_leaf", packages = ["//..."])
package_group(name = "vis_top", includes = [":vis_leaf"])
root_rule(
    name = "root",
    aliased = ":alias_outer",
    src = "source.txt",
    generated = ":producer.out",
    visibility = [":vis_top"],
)
"#;

    const CQUERY_DELEGATING_DEFS: &str = r#"SettingInfo = provider(fields = {"value": "value"})
def _setting(ctx):
    return [SettingInfo(value = ctx.build_setting_value)]
string_setting = rule(implementation = _setting, build_setting = config.string(flag = True))
def _transition(settings, attr):
    return {"//:setting": "transitioned"}
to_transition = transition(implementation = _transition, inputs = [], outputs = ["//:setting"])
def _ordinary(ctx):
    return [DefaultInfo()]
ordinary_rule = rule(implementation = _ordinary, attrs = {
    "normal": attr.label(),
    "transitioned": attr.label(cfg = to_transition),
    "aliased": attr.label(),
    "src": attr.label(allow_single_file = True),
    "generated": attr.label(allow_single_file = True),
})
def _broken(ctx): fail("seed must not be analyzed")
broken_rule = rule(implementation = _broken)
def _transition_only(ctx):
    if ctx.attr._setting[SettingInfo].value != "transitioned": fail("default seed must not be analyzed")
    return [DefaultInfo()]
transition_only_rule = rule(implementation = _transition_only, attrs = {"_setting": attr.label(default = "//:setting")})
def _producer(ctx):
    out = ctx.actions.declare_file("producer.out")
    ctx.actions.write(out, "producer\n")
    return [DefaultInfo(files = depset([out]))]
producer = rule(implementation = _producer, attrs = {"out": attr.output()})
"#;

    const CQUERY_DELEGATING_BUILD: &str = r#"load(":defs.bzl", "broken_rule", "ordinary_rule", "producer", "string_setting", "transition_only_rule")
string_setting(name = "setting", build_setting_default = "default")
ordinary_rule(name = "ordinary")
broken_rule(name = "broken")
transition_only_rule(name = "transition_only")
ordinary_rule(name = "transition_root", transitioned = ":transition_only")
producer(name = "producer", out = "producer.out")
alias(name = "alias_inner", actual = ":ordinary")
alias(name = "alias_outer", actual = ":alias_inner")
package_group(name = "vis_leaf", packages = ["//..."])
package_group(name = "vis_top", includes = [":vis_leaf"])
ordinary_rule(
    name = "root",
    normal = ":ordinary",
    transitioned = ":ordinary",
    aliased = ":alias_outer",
    src = "source.txt",
    generated = ":producer.out",
    visibility = [":vis_top"],
)
"#;

    fn delegating_action_closure_epoch(variant: i64) -> PathObservationEpoch {
        let mut epoch = BuildRootEpoch::base(variant);
        epoch.file("/workspace/defs.bzl", DELEGATING_DEFS, variant);
        epoch.package("", DELEGATING_BUILD, variant);
        epoch.file("/workspace/source.txt", "source\n", variant);
        epoch.build()
    }

    fn complete_build_evaluation(outcome: &BuildCommandOutcome) -> &BuildCommandEvaluation {
        let slug_bzlmod_v2::SourcePreparationOutcome::Complete(value) = outcome else {
            panic!("build command retained Needs: {outcome:?}")
        };
        value.as_ref().as_ref().unwrap()
    }

    fn resolved_setting_label(evaluation: &BuildCommandEvaluation) -> String {
        evaluation.resolved_file_write_semantic_views().unwrap()[0].platform_constraints()[0]
            .constraint_setting()
            .label()
            .to_string()
    }

    async fn resolved_identity(
        fixture: &RegisteredBuildFixture,
        key: &BuildCommandRootKey,
        epoch: PathObservationEpoch,
    ) -> crate::runtime::FileWriteSemanticIdentity {
        let mut transaction = fixture.transaction(epoch).await;
        let outcome = transaction.compute(key).await.unwrap();
        let views = complete_build_evaluation(&outcome)
            .resolved_file_write_semantic_views()
            .unwrap();
        crate::runtime::FileWriteSemanticIdentity::from_resolved(&views[0]).unwrap()
    }

    #[tokio::test]
    async fn selected_toolchain_request_closure_resolves_implementation_action_platform() {
        let fixture = RegisteredBuildFixture::new(Dice::builder().build(DetectCycles::Enabled));
        let key = BuildCommandRootKey::new(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            &[TargetPattern::parse("//:write").unwrap()],
            build_test_configuration("target"),
        )
        .unwrap();
        let replacements = [
            (
                "register_execution_platforms(\"//:platform\")",
                "register_execution_platforms(\"//:platform_alt\", \"//:platform\")",
            ),
            (
                "platform(name = \"platform_alt\", constraint_values = [\":value\"]",
                "platform(name = \"platform_alt\", constraint_values = []",
            ),
            (
                "toolchain = \":implementation\")",
                "toolchain = \":implementation\", exec_compatible_with = [\":value\"])",
            ),
            (
                "def _toolchain(ctx):",
                "def _toolchain(ctx):\n    out = ctx.actions.declare_file(\"implementation.txt\")\n    ctx.actions.write(out, \"implementation\")",
            ),
        ];
        let mut identities = Vec::new();
        for (revision, setting) in [(70, "setting_a"), (71, "setting_b"), (72, "setting_a")] {
            let mut transaction = fixture
                .transaction(resolved_write_epoch(revision, setting, &replacements))
                .await;
            let outcome = transaction.compute(&key).await.unwrap();
            let views = complete_build_evaluation(&outcome)
                .resolved_file_write_semantic_views_in_closure()
                .unwrap();
            let implementation = views
                .iter()
                .find(|view| view.action().owner().label().to_string() == "@@//:implementation")
                .unwrap();
            assert_eq!(
                implementation.action().owner().configuration().kind(),
                slug_analysis_v2::ConfigurationKind::Target
            );
            assert_eq!(
                implementation
                    .action()
                    .owner()
                    .toolchain_execution_platform()
                    .unwrap()
                    .to_string(),
                "@@//:platform"
            );
            assert_eq!(
                implementation
                    .action()
                    .execution_platform()
                    .label()
                    .to_string(),
                "@@//:platform"
            );
            identities.push(
                crate::runtime::FileWriteSemanticIdentity::from_resolved(implementation).unwrap(),
            );
        }
        assert_ne!(identities[0], identities[1]);
        assert_eq!(identities[0], identities[2]);
    }

    #[tokio::test]
    async fn selected_toolchain_request_conflicting_outputs_require_preexecution_rejection() {
        let fixture = RegisteredBuildFixture::new(Dice::builder().build(DetectCycles::Enabled));
        let mut epoch = BuildRootEpoch::base(80);
        epoch.file("/workspace/MODULE.bazel", "module(name = 'root')\nregister_execution_platforms('//:pa', '//:pb')\nregister_toolchains('//:ta', '//:tb', '//:la', '//:lb')\n", 80);
        epoch.file(
            "/workspace/defs.bzl",
            r#"def _empty(ctx): return []
root = rule(implementation = _empty, attrs = {"deps": attr.label_list()})
parent_a = rule(implementation = _empty, toolchains = ["//:a"])
parent_b = rule(implementation = _empty, toolchains = ["//:b"])
def _leaf(ctx): return [platform_common.ToolchainInfo(marker = ctx.attr.marker)]
leaf = rule(implementation = _leaf, attrs = {"marker": attr.string()})
def _impl(ctx):
    out = ctx.actions.declare_file("implementation.txt")
    ctx.actions.write(out, ctx.toolchains["//:leaf_type"].marker)
    return [platform_common.ToolchainInfo()]
impl = rule(implementation = _impl, toolchains = ["//:leaf_type"])
"#,
            80,
        );
        epoch.package("", r#"load(":defs.bzl", "root", "parent_a", "parent_b", "impl", "leaf")
constraint_setting(name = "setting")
constraint_value(name = "va", constraint_setting = ":setting")
constraint_value(name = "vb", constraint_setting = ":setting")
platform(name = "pa", constraint_values = [":va"])
platform(name = "pb", constraint_values = [":vb"])
toolchain_type(name = "a")
toolchain_type(name = "b")
toolchain_type(name = "leaf_type")
impl(name = "implementation")
leaf(name = "leaf_a", marker = "A")
leaf(name = "leaf_b", marker = "B")
toolchain(name = "ta", toolchain_type = ":a", toolchain = ":implementation", exec_compatible_with = [":va"])
toolchain(name = "tb", toolchain_type = ":b", toolchain = ":implementation", exec_compatible_with = [":vb"])
toolchain(name = "la", toolchain_type = ":leaf_type", toolchain = ":leaf_a", exec_compatible_with = [":va"])
toolchain(name = "lb", toolchain_type = ":leaf_type", toolchain = ":leaf_b", exec_compatible_with = [":vb"])
parent_a(name = "parent_a")
parent_b(name = "parent_b")
root(name = "root", deps = [":parent_a", ":parent_b"])
"#, 80);
        let key = BuildCommandRootKey::new(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            &[TargetPattern::parse("//:root").unwrap()],
            build_test_configuration("target"),
        )
        .unwrap();
        let mut transaction = fixture.transaction(epoch.build_with_registered_builtins()).await;
        let outcome = transaction.compute(&key).await.unwrap();
        let slug_bzlmod_v2::SourcePreparationOutcome::Complete(value) = outcome else {
            panic!("conflicting closure retained Needs: {outcome:?}")
        };
        let error = value.as_ref().as_ref().unwrap_err();
        let BuildCommandErrorKind::ActionClosure(ConfiguredActionClosureError::OutputConflict {
            path,
            first_owner,
            second_owner,
        }) = &error.kind
        else {
            panic!("expected a toolchain implementation output conflict, got {error:?}");
        };
        assert_eq!(first_owner.configuration(), second_owner.configuration());
        let implementation = CanonicalLabel::parse("@@//:implementation").unwrap();
        for (owner, platform) in [(first_owner, "@@//:pa"), (second_owner, "@@//:pb")] {
            assert_eq!(owner.label(), &implementation);
            assert_eq!(
                owner.toolchain_execution_platform().map(Arc::as_ref),
                Some(&CanonicalLabel::parse(platform).unwrap())
            );
        }
        let root = slug_build_api_v2::DerivedArtifactRoot::bin(
            first_owner.configuration().slug_configuration().unwrap().dupe(),
        )
        .unwrap();
        assert_eq!(path.as_ref(), format!("{}/implementation.txt", root.path()));
        assert_eq!(error.terminal_error(), ("configured_action_conflict", 2));
        assert!(
            error
                .to_string()
                .contains("configured action output conflict")
        );
    }

    pub(super) mod source_snapshot_request_fixture {
        use super::*;
        include!("tests/source_snapshot_request_fixture.rs");
    }

    mod workspace_epoch_tests {
        include!("tests/workspace_epoch_tests.rs");
    }

    mod build_command_tests {
        include!("tests/build_command_tests.rs");
    }

    mod source_input_tests {
        include!("tests/source_input_tests.rs");
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    mod local_registry_retirement_tests {
        include!("tests/local_registry_retirement_tests.rs");
    }

    mod configured_action_conflicts_tests {
        include!("tests/configured_action_conflicts_tests.rs");
    }

    mod spawn_aquery_tests {
        include!("tests/spawn_aquery_tests.rs");
    }

    mod symlink_aquery_tests {
        include!("tests/symlink_aquery_tests.rs");
    }

    mod runfiles_aquery_tests {
        include!("tests/runfiles_aquery_tests.rs");
    }

    mod solib_aquery_tests {
        include!("tests/solib_aquery_tests.rs");
    }

    mod build_info_aquery_tests {
        include!("tests/build_info_aquery_tests.rs");
    }

    mod cpp_compile_aquery_tests {
        include!("tests/cpp_compile_aquery_tests.rs");
    }

    mod file_write_executable_aquery_tests {
        include!("tests/file_write_executable_aquery_tests.rs");
    }

    mod file_write_external_aquery_tests {
        include!("tests/file_write_external_aquery_tests.rs");
    }

    #[cfg(target_os = "linux")]
    mod rules_rust_public_source_prerequisite_tests {
        include!("tests/rules_rust_public_source_prerequisite_tests.rs");
    }
}
