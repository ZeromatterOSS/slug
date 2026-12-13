/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

#[cfg(feature = "native-probe-observer")]
mod repository_package_child_probe;
pub(crate) mod build_glob_prefix;

use std::any::TypeId;
use std::cell::RefCell;
use std::ffi::OsString;
use std::fmt;
use std::hash::Hash;
use std::ops::ControlFlow;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;
use std::path::Path;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use allocative::Allocative;
use async_trait::async_trait;
use compact_str::CompactString;
use dice::CancellableResult;
use dice::DiceComputations;
use dice::DiceTransaction;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;
#[cfg(feature = "native-probe-observer")]
pub use repository_package_child_probe::REPOSITORY_PACKAGE_CHILD_PROBE_LABELS;
#[cfg(feature = "native-probe-observer")]
pub use repository_package_child_probe::RepositoryPackageChildProbeSnapshot;
#[cfg(feature = "native-probe-observer")]
pub use repository_package_child_probe::repository_package_child_probe_snapshot;
use sha2::Digest;
use sha2::Sha256;
use slug_build_api_v2::RunfilesRepositoryMapping;
use slug_bzlmod_v2::HostCanonicalRepositoryRoute;
use slug_bzlmod_v2::HostModuleExtensionUsageScope;
use slug_bzlmod_v2::HostRepositorySourceFileValue;
use slug_bzlmod_v2::HostRepositorySourceObservation;
use slug_bzlmod_v2::HostRepositorySourceObservationError;
use slug_bzlmod_v2::HostRepositorySourceReadKey;
use slug_bzlmod_v2::HostRepositorySourceReadObservationKey;
use slug_bzlmod_v2::HostRepositorySourceRoute;
use slug_bzlmod_v2::HostRootRepositoryMappingKey;
use slug_bzlmod_v2::HostRootRepositoryMappingObservationKey;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionLoadRequest;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionLoadRequests;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionLoadRequestsError;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionLoadRequestsKey;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionLoadRequestsObservationError;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionLoadRequestsObservationKey;
use slug_bzlmod_v2::HostSelectedExtensionDefinitionSource;
use slug_bzlmod_v2::HostSelectedExtensionEvaluationInput;
use slug_bzlmod_v2::HostSelectedExtensionEvaluationInputRequests;
use slug_bzlmod_v2::HostSelectedExtensionEvaluationInputRequestsError;
use slug_bzlmod_v2::HostSelectedExtensionEvaluationInputRequestsKey;
use slug_bzlmod_v2::HostSelectedExtensionEvaluationInputRequestsObservationError;
use slug_bzlmod_v2::HostSelectedExtensionEvaluationInputRequestsObservationKey;
use slug_bzlmod_v2::HostSelectedObservationFrontier;
use slug_bzlmod_v2::LogicalSpan;
use slug_bzlmod_v2::RepositoryPackageSource;
use slug_bzlmod_v2::RepositoryPackageSourceAddress;
use slug_bzlmod_v2::RepositoryPackageSourceError;
use slug_bzlmod_v2::RepositoryPackageSourceKey;
use slug_bzlmod_v2::RepositoryPackageSourceObservationKey;
use slug_bzlmod_v2::RepositorySourceFileError;
use slug_bzlmod_v2::RootModuleGraphKey;
use slug_bzlmod_v2::RootModuleLoadingAnchorError;
use slug_bzlmod_v2::RootModuleLoadingAnchorKey;
use slug_bzlmod_v2::RootModuleLoadingAnchorObservationKey;
use slug_bzlmod_v2::RootPackageBzlTarget;
use slug_bzlmod_v2::RootPackageBzlTargetError;
use slug_bzlmod_v2::RootPackageSource;
use slug_bzlmod_v2::RootPackageSourceError;
use slug_bzlmod_v2::RootPackageSourceKey;
use slug_bzlmod_v2::RootPackageSourceObservationKey;
use slug_bzlmod_v2::RootRepositoryBzlLoadRoute;
use slug_bzlmod_v2::RootRepositoryRoute;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_bzlmod_v2::SourcePreparationNeedsError;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_bzlmod_v2::host_repository_relative_path;
use slug_events_v2::CaptureEvaluationEvents;
use slug_events_v2::EvaluationEvent;
use slug_events_v2::EventBatch;
use slug_events_v2::StarlarkSourceLocation;
use slug_identity_v2::ApparentLabel;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;
use slug_identity_v2::PackageIdentifier;
use slug_identity_v2::PackagePath;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::ObservedPathFrontierError;
use slug_workspace_v2::PathObservationEpoch;
use starlark::PrintHandler;
use starlark::PrintLocation;
use starlark::environment::FrozenModule;
use starlark::environment::Module;
use starlark::eval::Evaluator;
use starlark::syntax::AstModule;
use starlark::syntax::Dialect;
use starlark::syntax::StringEncoding;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

use crate::HostCanonicalRepositoryLoadRouteError;
use crate::HostCanonicalRepositoryLoadRouteKey;
use crate::HostCanonicalRepositoryLoadRouteObservationKey;
use crate::HostRootRepositoryLoadRouteError;
use crate::HostRootRepositoryLoadRouteKey;
use crate::HostRootRepositoryLoadRouteObservationKey;
use crate::bzl_visibility::BzlLoadVisibility;
use crate::bzl_visibility::BzlLoadVisibilityError;
use crate::bzl_visibility::validate_bzl_load_visibility;
use crate::cycle_detector::BzlLoadCycle;
use crate::cycle_detector::BzlLoadCycleGuard;
use crate::cycle_detector::ExternalBzlLoadCycle;
use crate::cycle_detector::ExternalBzlLoadCycleGuard;
use crate::cycle_detector::HostBzlLoadCycle;
use crate::cycle_detector::HostBzlLoadCycleGuard;
use crate::dependency_cycle::DependencyComputeError;
use crate::dependency_cycle::DependencyCycle;
use crate::glob::PackageListing;
use crate::host_glob::HostGlobBoundaryScope;
use crate::host_glob::HostGlobLoadingRequest;
use crate::host_glob::HostGlobPrepared;
use crate::host_glob::HostGlobRequestInputError;
use crate::host_glob::compute_host_glob_request;
use crate::keys::BzlModuleEvalKey;
use crate::keys::BzlParseKey;
use crate::keys::LoadLabelResolutionKey;
use crate::keys::PackageListingKey;
use crate::keys::PackageLoadKey;
use crate::keys::WorkspaceDirectoryEntryKind;
use crate::keys::WorkspaceDirectoryKey;
use crate::keys::WorkspaceDirectoryValue;
use crate::keys::WorkspaceFileKey;
use crate::keys::WorkspaceFileValue;
use crate::load_label::LoadLabel;
use crate::package::ExplicitStarlarkQueryOutputs;
use crate::package::FrozenModuleExtensionDefinition;
use crate::package::HostGlobAttemptControl;
use crate::package::HostGlobAttemptError;
use crate::package::LegacyLoadedPackage;
use crate::package::LoadedPackage;
use crate::package::ModuleExtensionDefinitionProjection;
use crate::package::ModuleExtensionTagCoercionError;
use crate::package::PackageRecorder;
use crate::package::PackageTargetKind;
use crate::package::build_file_loading_globals;
#[cfg(test)]
use crate::package::bzlmod_loading_globals;
use crate::package::bzlmod_loading_globals_for_source;
#[cfg(test)]
use crate::package::loading_globals;
use crate::package::loading_globals_for_source;
use crate::package::prepare_module_extension_tag_attributes;
use crate::package::validate_module_extension_tag_schema;
use crate::provider::BzlEvaluationContext;
use crate::subrule::ConfiguredDependencyDefault;

/// Local-root loading operations over a caller-owned DICE transaction.
///
/// This intentionally owns no DICE instance or asynchronous runtime. The
/// workspace runtime supplies one committed transaction containing all file
/// observations for root and package loading. Loading-capable transactions
/// must install [`crate::bzl_load_cycle_detector`] in their
/// `UserComputationData`; the modern DICE engine does not detect key cycles
/// itself.
#[derive(Clone)]
pub struct BzlModuleEvaluator {
    workspace: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluatedBzlModule {
    pub path: PathBuf,
    pub loads: Vec<String>,
    pub manifest: BzlLoadManifest,
}

/// A nonempty loading print batch and the exact operands that produced it.
/// Core reconciles this sidecar only after selecting the command's closure.
#[derive(Clone, Eq, PartialEq, Allocative, Dupe)]
pub struct LoadingEventBatch {
    batch: EventBatch,
    origin: LoadingEventOrigin,
}

pub(crate) mod event_origin;
mod package_events;

#[derive(Clone, Eq, PartialEq, Allocative, Dupe)]
enum LoadingEventOrigin {
    Bzl(semantic_evaluation::BzlEventOrigin),
    Package([u8; 32]),
}

impl LoadingEventBatch {
    pub fn batch(&self) -> &EventBatch {
        &self.batch
    }

    /// Event payload for audits that do not reconcile command output.
    #[doc(hidden)]
    pub fn batch_from_evaluation_data(
        data: &(dyn std::any::Any + Send + Sync),
    ) -> Option<&EventBatch> {
        data.downcast_ref::<Arc<Self>>()
            .map(|batch| batch.batch())
            .or_else(|| data.downcast_ref::<EventBatch>())
    }
}

impl fmt::Debug for LoadingEventBatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoadingEventBatch")
            .field("event_count", &self.batch.events().len())
            .finish_non_exhaustive()
    }
}

fn store_loading_event_batch(ctx: &DiceComputations<'_>, batch: Option<LoadingEventBatch>) {
    match batch {
        Some(batch) => ctx.store_evaluation_data(Arc::new(batch)),
        None => ctx.store_evaluation_data(EventBatch::empty()),
    }
    .expect("complete loading evaluation stores one local event batch");
}

#[derive(Debug, Default)]
pub(crate) struct LoadingPrintCapture {
    events: RefCell<Vec<EvaluationEvent>>,
}

impl LoadingPrintCapture {
    fn into_batch(self) -> EventBatch {
        EventBatch::from_events(self.events.into_inner())
    }

    pub(crate) fn drain_batch(&self) -> EventBatch {
        EventBatch::from_events(self.events.borrow_mut().drain(..).collect::<Vec<_>>())
    }
}

impl PrintHandler for LoadingPrintCapture {
    fn println(&self, location: PrintLocation, text: &str) -> starlark::Result<()> {
        let (file, line, column) = location.into_parts();
        self.events
            .borrow_mut()
            .push(EvaluationEvent::StarlarkPrint {
                location: StarlarkSourceLocation::new(file, line, column),
                text: text.into(),
            });
        Ok(())
    }
}

/// Stable identity for one `.bzl` module evaluated through a logical source path.
///
/// `label` is the canonical repository label and `source` distinguishes observed workspace paths from private bundled catalogs. `repository_mapping` is the
/// defining module's already-selected apparent-to-canonical mapping. The value
/// intentionally carries no evaluator handle, so it can be used at semantic
/// equality boundaries.
pub use slug_build_api_v2::CallableModuleIdentity as BzlModuleIdentity;
/// Observed bytes associated with a lexical module identity. This is produced
/// from the same source used for evaluation, never from a later host read.
pub use slug_build_api_v2::CallableModuleSource as BzlModuleSourceProvenance;

/// Flat, immutable loading provenance for one evaluated `.bzl` root.
///
/// Direct children retain source order with label-first deduplication.
/// `reachable` is a label-first, first-seen closure and is
/// deliberately flat: consumers do not need to walk an `Arc` DAG to compare
/// the loading semantics.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct BzlLoadManifest {
    pub root: BzlModuleIdentity,
    pub direct_children: Arc<[BzlModuleIdentity]>,
    pub reachable: Arc<[BzlModuleSourceProvenance]>,
    pub fingerprint: [u8; 32],
}

/// Parse-independent discovery result for a package's active BUILD basename.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct BuildFileCompanion {
    pub label: CanonicalLabel,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
#[doc(hidden)]
pub struct LoadingError {
    message: String,
    absent: bool,
    #[allocative(skip)]
    cycle: Option<BzlLoadCycle>,
}

impl LoadingError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            absent: false,
            cycle: None,
        }
    }

    fn absent(path: &Path) -> Self {
        Self {
            message: format!("workspace file is absent: {}", path.display()),
            absent: true,
            cycle: None,
        }
    }

    fn is_absent(&self) -> bool {
        self.absent
    }

    fn load_cycle(cycle: BzlLoadCycle) -> Self {
        Self {
            message: "cycle detected in extension files".to_owned(),
            absent: false,
            cycle: Some(cycle),
        }
    }

    fn with_package_cycle_origin(&self, workspace: &Path, package: &Path) -> Self {
        let Some(cycle) = &self.cycle else {
            return self.clone();
        };
        let package = package
            .strip_prefix(workspace)
            .unwrap_or(package)
            .to_string_lossy()
            .replace('\\', "/");
        let origin = if package.is_empty() {
            "BUILD".to_owned()
        } else {
            format!("{package}/BUILD")
        };
        let path = cycle
            .path
            .iter()
            .map(|key| {
                bzl_source_label(workspace, &key.path)
                    .unwrap_or_else(|_| key.path.display().to_string())
            })
            .collect::<Vec<_>>();
        let keys = cycle
            .keys
            .iter()
            .map(|key| {
                bzl_source_label(workspace, &key.path)
                    .unwrap_or_else(|_| key.path.display().to_string())
            })
            .collect::<Vec<_>>();
        Self::new(render_bzl_cycle(&origin, &path, &keys))
    }
}

impl fmt::Display for LoadingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LoadingError {}

fn load_error(load_label: &str, error: &LoadingError) -> LoadingError {
    if error.is_absent() {
        LoadingError::new(format!("cannot load '{load_label}': no such file"))
    } else {
        error.clone()
    }
}

fn render_bzl_cycle(origin: &str, path: &[String], cycle: &[String]) -> String {
    // Bazel 9 source of truth:
    // BzlLoadCycleReporter + AbstractLabelCycleReporter::printCycle.
    let mut message = format!("cycle detected in extension files: \n    {origin}");
    for label in path {
        message.push_str("\n    ");
        message.push_str(label);
    }
    let Some((first, rest)) = cycle.split_first() else {
        return message;
    };
    message.push_str("\n.-> ");
    message.push_str(first);
    if rest.is_empty() {
        message.push_str(" [self-edge]\n`--");
        return message;
    }
    for label in rest {
        message.push_str("\n|   ");
        message.push_str(label);
    }
    message.push_str("\n`-- ");
    message.push_str(first);
    message
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct BzlLoadCyclePoisonKey;

impl fmt::Display for BzlLoadCyclePoisonKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bzl-load-cycle-poison")
    }
}

#[async_trait]
impl Key for BzlLoadCyclePoisonKey {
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

    fn validity(_value: &Self::Value) -> bool {
        false
    }
}

/// Leaves a live activation receipt only for a completed observed Host BUILD load cycle.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct ObservedHostBzlCyclePoisonKey;

impl fmt::Display for ObservedHostBzlCyclePoisonKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("observed-host-bzl-cycle-poison")
    }
}

#[async_trait]
impl Key for ObservedHostBzlCyclePoisonKey {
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

    fn validity(_value: &Self::Value) -> bool {
        false
    }

    fn retain_transient_activation(_value: &Self::Value) -> bool {
        true
    }
}

#[async_trait]
impl Key for PackageListingKey {
    type Value = LoadResult<PackageListing>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        if !self.workspace.is_absolute()
            || !self.package.is_absolute()
            || !self.package.starts_with(&self.workspace)
            || self.package.components().any(|component| {
                matches!(
                    component,
                    std::path::Component::CurDir | std::path::Component::ParentDir
                )
            })
        {
            return Arc::new(Err(LoadingError::new(format!(
                "package listing key requires a normalized absolute package inside workspace {}: {}",
                self.workspace.display(),
                self.package.display()
            ))));
        }

        let mut regular_files = Vec::new();
        let mut directories = Vec::new();
        let mut watched_directories = Vec::new();
        let mut subpackages = Vec::new();
        let mut pending = vec![(self.package.clone(), String::new())];

        while let Some((directory, relative_directory)) = pending.pop() {
            let value = match ctx
                .compute(&WorkspaceDirectoryKey {
                    workspace: self.workspace.clone(),
                    directory: directory.clone(),
                })
                .await
            {
                Ok(value) => value,
                Err(error) => {
                    return Arc::new(Err(LoadingError::new(format!(
                        "reading package directory {} through DICE: {error}",
                        directory.display()
                    ))));
                }
            };
            let entries = match value {
                WorkspaceDirectoryValue::Present(entries) => entries,
                WorkspaceDirectoryValue::Absent => {
                    return Arc::new(Err(LoadingError::new(format!(
                        "package directory is absent: {}",
                        directory.display()
                    ))));
                }
                WorkspaceDirectoryValue::ReadError(error) => {
                    return Arc::new(Err(LoadingError::new(format!(
                        "reading package directory {}: {error}",
                        directory.display()
                    ))));
                }
            };

            watched_directories.push(CompactString::new(&relative_directory));
            let is_subpackage = !relative_directory.is_empty()
                && entries.iter().any(|entry| {
                    matches!(entry.name.as_str(), "BUILD.bazel" | "BUILD")
                        && entry.kind == WorkspaceDirectoryEntryKind::RegularFile
                });
            if is_subpackage {
                subpackages.push(CompactString::new(&relative_directory));
                continue;
            }

            if !relative_directory.is_empty() {
                directories.push(CompactString::new(&relative_directory));
            }
            for entry in entries.iter().rev() {
                let relative = if relative_directory.is_empty() {
                    entry.name.to_string()
                } else {
                    format!("{relative_directory}/{}", entry.name)
                };
                match entry.kind {
                    WorkspaceDirectoryEntryKind::RegularFile => {
                        regular_files.push(CompactString::new(&relative));
                    }
                    WorkspaceDirectoryEntryKind::Directory => {
                        pending.push((directory.join(entry.name.as_str()), relative));
                    }
                    WorkspaceDirectoryEntryKind::Symlink => {
                        return Arc::new(Err(LoadingError::new(format!(
                            "symlink entries are unsupported while listing package {}: {relative}",
                            self.package.display()
                        ))));
                    }
                    WorkspaceDirectoryEntryKind::Other => {
                        return Arc::new(Err(LoadingError::new(format!(
                            "special filesystem entries are unsupported while listing package {}: {relative}",
                            self.package.display()
                        ))));
                    }
                }
            }
        }

        Arc::new(Ok(PackageListing::new(
            regular_files,
            directories,
            watched_directories,
            subpackages,
        )))
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        matches!((x.as_ref(), y.as_ref()), (Ok(x), Ok(y)) if x == y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

async fn observed_file(
    ctx: &mut DiceComputations<'_>,
    workspace: &Path,
    path: &Path,
) -> Result<Arc<String>, LoadingError> {
    let value = ctx
        .compute(&WorkspaceFileKey {
            workspace: workspace.to_path_buf(),
            path: path.to_path_buf(),
        })
        .await
        .map_err(|error| {
            LoadingError::new(format!("reading {} through DICE: {error}", path.display()))
        })?;
    match value {
        WorkspaceFileValue::Present(source) => Ok(source.clone()),
        WorkspaceFileValue::Absent => Err(LoadingError::absent(path)),
        WorkspaceFileValue::ReadError(error) => Err(LoadingError::new(format!(
            "reading {}: {error}",
            path.display()
        ))),
    }
}

#[derive(Allocative, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub struct ParsedBzl {
    source: Arc<String>,
    loads: Vec<String>,
    source_digest: [u8; 32],
}

#[derive(Debug, Allocative, Clone)]
#[doc(hidden)]
pub struct FrozenBzlModule {
    semantic_inputs: Option<Arc<semantic_evaluation::PreparedSemanticBzlEvaluation>>,
    #[allocative(skip)]
    pub(crate) module: FrozenModule,
    path: PathBuf,
    loads: Vec<String>,
    pub(crate) manifest: BzlLoadManifest,
    pub(crate) bzl_load_visibility: BzlLoadVisibility,
    /// Kept separately from `manifest`: frozen module pointers are lifetime
    /// ownership, never semantic equality.
    retained_bzl_modules: Arc<[FrozenBzlLifetimeEntry]>,
}

/// Lifetime-only pairing kept structurally aligned with its identity.
#[derive(Debug, Allocative, Clone)]
pub(crate) struct FrozenBzlLifetimeEntry {
    identity: BzlModuleIdentity,
    #[allocative(skip)]
    module: FrozenModule,
}

impl FrozenBzlLifetimeEntry {
    pub(crate) fn retain_in(&self, heap: &starlark::values::FrozenHeap) {
        heap.add_reference(self.module.frozen_heap());
    }
}

impl PartialEq for FrozenBzlModule {
    fn eq(&self, other: &Self) -> bool {
        let inputs_equal = match (&self.semantic_inputs, &other.semantic_inputs) {
            (Some(left), Some(right)) => left == right,
            (None, None) => self.manifest == other.manifest,
            _ => false,
        };
        inputs_equal && self.bzl_load_visibility == other.bzl_load_visibility
    }
}

impl Eq for FrozenBzlModule {}
impl FrozenBzlModule {
    pub(crate) fn forecast_clone(
        &self,
        budget: &mut semantic_evaluation::budget::Budget,
        context: semantic_evaluation::budget::peak_context::PeakContext,
    ) -> Result<(), String> {
        budget.charge_with_context(
            context,
            1,
            self.path
                .as_os_str()
                .len()
                .saturating_add(std::mem::size_of::<Self>()),
        )?;
        budget.identity_with_context(context, &self.manifest.root)?;
        budget.array_with_context::<String>(context, self.loads.len().saturating_mul(2))?;
        for load in &self.loads {
            budget.charge_with_context(context, 1, load.len())?;
        }
        Ok(())
    }
    pub(crate) fn semantic_input_facts(
        &self,
    ) -> Option<&Arc<semantic_evaluation::PreparedSemanticBzlEvaluation>> {
        self.semantic_inputs.as_ref()
    }
}

impl FrozenBzlModule {
    fn lifetime_modules(&self) -> impl Iterator<Item = (&BzlModuleIdentity, FrozenModule)> {
        std::iter::once((&self.manifest.root, self.module.dupe())).chain(
            self.retained_bzl_modules
                .iter()
                .map(|entry| (&entry.identity, entry.module.dupe())),
        )
    }
}

fn validate_direct_bzl_load_visibilities<K>(
    importer: &PackageIdentifier,
    loaded_modules: &[(K, FrozenBzlModule)],
) -> Result<(), BzlLoadVisibilityError> {
    validate_module_bzl_load_visibilities(importer, loaded_modules.iter().map(|(_, module)| module))
}

fn validate_module_bzl_load_visibilities<'a>(
    importer: &PackageIdentifier,
    loaded_modules: impl IntoIterator<Item = &'a FrozenBzlModule>,
) -> Result<(), BzlLoadVisibilityError> {
    for module in loaded_modules {
        validate_bzl_load_visibility(
            importer,
            &module.manifest.root.label,
            &module.bzl_load_visibility,
        )?;
    }
    Ok(())
}

impl BzlLoadManifest {
    fn new(
        root: BzlModuleIdentity,
        source_digest: [u8; 32],
        direct_modules: impl IntoIterator<Item = impl std::borrow::Borrow<FrozenBzlModule>>,
    ) -> Self {
        let direct_modules = direct_modules.into_iter().collect::<Vec<_>>();
        let mut direct_indices = Vec::with_capacity(direct_modules.len());
        let mut direct_children = Vec::with_capacity(direct_modules.len());
        let mut direct_seen_labels = SmallSet::with_capacity(direct_modules.len());
        for (index, module) in direct_modules.iter().enumerate() {
            let identity = &module.borrow().manifest.root;
            if direct_seen_labels.insert(&identity.label) {
                direct_children.push(identity.clone());
                direct_indices.push(index);
            }
        }
        let mut reachable = vec![BzlModuleSourceProvenance::new(root.clone(), source_digest)];
        let mut seen_labels = SmallSet::with_capacity(direct_children.len() + 1);
        seen_labels.insert(&root.label);
        for module in &direct_modules {
            for provenance in module.borrow().manifest.reachable.iter() {
                if seen_labels.insert(&provenance.identity.label) {
                    reachable.push(provenance.clone());
                }
            }
        }
        drop(seen_labels);
        let fingerprint = manifest_fingerprint(
            source_digest,
            direct_indices
                .iter()
                .map(|index| direct_modules[*index].borrow()),
        );
        Self {
            root,
            direct_children: direct_children.into(),
            reachable: reachable.into(),
            fingerprint,
        }
    }
}

type LoadResult<T> = Arc<Result<T, LoadingError>>;

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
#[allow(dead_code)] // Private dormant owner; activated only by a future Host package key.
pub(crate) enum HostPackageAttemptError {
    Loading(LoadingError),
    Glob(HostGlobAttemptError),
    Input(HostGlobRequestInputError),
    Invariant(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
#[allow(dead_code)]
struct HostPackageAttemptTerminal {
    result: Result<LoadedPackage, HostPackageAttemptError>,
    event_batch: EventBatch,
}

struct HostPackageAttemptCompletion {
    terminal: HostPackageAttemptTerminal,
    observations: PathObservationEpoch,
    events: package_events::PackageEvents,
    quiet_query_globs: Option<QuietQueryGlobs>,
}

struct QuietQueryGlobs {
    prepared: Arc<SmallMap<HostGlobLoadingRequest, HostGlobPrepared>>,
    remember_bare: bool,
}

enum ProjectedHostPackageAttempt<T> {
    Evaluated(HostPackageAttemptCompletion),
    Reused {
        graph: Arc<T>,
        observations: PathObservationEpoch,
    },
}

#[allow(dead_code)]
type HostPackageAttemptOutcome = SourcePreparationOutcome<Arc<HostPackageAttemptTerminal>>;

type HostPackageAttemptDriverOutcome =
    SourcePreparationOutcome<Result<HostPackageAttemptCompletion, ObservedPathFrontierError>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative)]
#[allow(dead_code)] // Private observed sibling is callerless until a later cutover packet.
enum HostPackageLoadMode {
    Legacy,
    Observed,
}

#[cfg(test)]
struct ForceRootPackageObservationOuter(ObservedPathFrontierError);

/// BUILD load rows borrow modules from their checked, original DICE carriers.
#[derive(Clone, Copy)]
enum PackageDirectLoads<'a> {
    Root(&'a [(&'a str, DefinitionBzlModuleCarrier)]),
    Repository(&'a [(String, ExternalBzlModuleCarrier)]),
    Modules(&'a [(String, FrozenBzlModule)]),
}

impl<'a> PackageDirectLoads<'a> {
    fn len(self) -> usize {
        match self {
            Self::Root(rows) => rows.len(),
            Self::Repository(rows) => rows.len(),
            Self::Modules(rows) => rows.len(),
        }
    }

    fn iter(self) -> impl ExactSizeIterator<Item = (&'a str, &'a FrozenBzlModule)> + Clone {
        (0..self.len()).map(move |index| match self {
            Self::Root(rows) => {
                let (raw, carrier) = &rows[index];
                let module = match carrier {
                    DefinitionBzlModuleCarrier::Root(carrier) => {
                        successful_host_bzl_module(carrier)
                    }
                    DefinitionBzlModuleCarrier::Selected(carrier) => {
                        successful_external_bzl_module(carrier)
                    }
                };
                (*raw, module)
            }
            Self::Repository(rows) => {
                let (raw, carrier) = &rows[index];
                (raw.as_str(), successful_external_bzl_module(carrier))
            }
            Self::Modules(rows) => {
                let (raw, module) = &rows[index];
                (raw.as_str(), module)
            }
        })
    }

    fn modules(self) -> impl ExactSizeIterator<Item = &'a FrozenBzlModule> + Clone {
        self.iter().map(|(_, module)| module)
    }
}

#[allow(dead_code)]
struct HostPackageAttemptInput<'a> {
    canonical_repository_route: Option<&'a HostCanonicalRepositoryRoute>,
    repository_features: Arc<[CompactString]>,
    associated_module_metadata: Option<(CompactString, CompactString)>,
    workspace: NormalizedAbsolutePath,
    logical_package_root: NormalizedAbsolutePath,
    package: PackagePath,
    package_identifier: PackageIdentifier,
    package_dir: PathBuf,
    build_file: PathBuf,
    source: Arc<[u8]>,
    package_label: CompactString,
    loaded_modules: PackageDirectLoads<'a>,
    capture_events: bool,
}

impl HostPackageAttemptInput<'_> {
    fn source_text(&self) -> &str {
        std::str::from_utf8(&self.source)
            .expect("selected BUILD source already passed UTF-8 validation")
    }
}

#[allow(dead_code)]
enum HostPackageAttemptStep {
    Pending {
        request: HostGlobLoadingRequest,
        event_batch: EventBatch,
    },
    Terminal(HostPackageAttemptTerminal),
}

#[allow(dead_code)]
fn host_package_terminal(
    result: Result<LoadedPackage, HostPackageAttemptError>,
    event_batch: EventBatch,
) -> HostPackageAttemptStep {
    HostPackageAttemptStep::Terminal(HostPackageAttemptTerminal {
        result,
        event_batch,
    })
}

fn host_package_attempt_source_name(
    repo: &CanonicalRepoName,
    package: &PackagePath,
    build_file: &Path,
) -> String {
    if repo.is_root() {
        return build_file.display().to_string();
    }
    let build_name = build_file
        .file_name()
        .expect("repository BUILD file has a basename")
        .to_string_lossy();
    format!("{repo}//{package}:{build_name}")
}

type PackageBzlCallSources = Option<Arc<[(CompactString, BzlModuleSourceProvenance)]>>;
// Outer None means uninitialized; Some(None) is the initialized no-load result.
type PackageBzlCallSourcesSlot = Option<PackageBzlCallSources>;

#[allow(dead_code)]
fn evaluate_host_package_attempt(
    input: &HostPackageAttemptInput<'_>,
    prepared: Arc<SmallMap<HostGlobLoadingRequest, HostGlobPrepared>>,
    repository_mapping: Arc<RunfilesRepositoryMapping>,
) -> HostPackageAttemptStep {
    evaluate_host_package_attempt_with_call_sources(
        input,
        input.source_text(),
        prepared,
        repository_mapping,
        &mut None,
    )
}

fn evaluate_host_package_attempt_with_call_sources(
    input: &HostPackageAttemptInput<'_>,
    source_text: &str,
    prepared: Arc<SmallMap<HostGlobLoadingRequest, HostGlobPrepared>>,
    repository_mapping: Arc<RunfilesRepositoryMapping>,
    call_sources: &mut PackageBzlCallSourcesSlot,
) -> HostPackageAttemptStep {
    let source_name = host_package_attempt_source_name(
        input.package_identifier.repo(),
        &input.package,
        &input.build_file,
    );
    let ast = match AstModule::parse_with_string_encoding(
        &source_name,
        source_text.to_owned(),
        &Dialect::Bazel,
        StringEncoding::BazelInternal,
    ) {
        Ok(ast) => ast,
        Err(error) => {
            return host_package_terminal(
                Err(HostPackageAttemptError::Loading(LoadingError::new(
                    error.to_string(),
                ))),
                EventBatch::empty(),
            );
        }
    };
    evaluate_parsed_host_package_attempt(input, ast, prepared, repository_mapping, call_sources)
}

fn evaluate_parsed_host_package_attempt(
    input: &HostPackageAttemptInput<'_>,
    ast: AstModule,
    prepared: Arc<SmallMap<HostGlobLoadingRequest, HostGlobPrepared>>,
    repository_mapping: Arc<RunfilesRepositoryMapping>,
    call_sources: &mut PackageBzlCallSourcesSlot,
) -> HostPackageAttemptStep {
    if let Err(error) = validate_module_bzl_load_visibilities(
        &input.package_identifier,
        input.loaded_modules.modules(),
    ) {
        return host_package_terminal(
            Err(HostPackageAttemptError::Loading(LoadingError::new(
                error.to_string(),
            ))),
            EventBatch::empty(),
        );
    }
    let print_capture = input
        .capture_events
        .then(|| Rc::new(LoadingPrintCapture::default()));
    let call_sources =
        call_sources.get_or_insert_with(|| package_bzl_call_sources(input.loaded_modules));
    let recorder = PackageRecorder::new_host(
        prepared,
        input.package_identifier.clone(),
        repository_mapping,
    )
    .with_associated_module_metadata(input.associated_module_metadata.clone())
    .with_repository_features(input.repository_features.dupe())
    .with_bzl_call_sources(call_sources.dupe())
    .with_print_capture(print_capture.clone());
    let module = Module::new();
    let loader = LocalBzlLoader {
        modules: input
            .loaded_modules
            .iter()
            .map(|(load, module)| (load, &module.module)),
    };
    let globals = build_file_loading_globals();
    let evaluation = {
        let mut evaluator = Evaluator::new(&module);
        evaluator.extra = Some(&recorder);
        evaluator.set_loader(&loader);
        if let Some(print_capture) = print_capture.as_deref() {
            evaluator.set_print_handler(print_capture);
        }
        evaluator.eval_module(ast, &globals).map(|_| ())
    };
    let event_batch = print_capture
        .as_deref()
        .map(LoadingPrintCapture::drain_batch)
        .unwrap_or_else(EventBatch::empty);
    let control = recorder.take_host_glob_control();

    match (evaluation, control) {
        (Ok(()), None) => {
            let direct_load_roots = first_seen_direct_roots(input.loaded_modules);
            // The call-source table already contains the first-seen
            // provenance in manifest order.
            let reachable_loads = call_sources
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|(_, source)| source.identity.clone())
                .collect();
            let retained_bzl_modules = flattened_lifetime_closure(input.loaded_modules);
            let load_fingerprint = package_load_fingerprint(input.loaded_modules);
            host_package_terminal(
                Ok(recorder.finish(
                    input.package_dir.clone(),
                    input.build_file.clone(),
                    direct_load_roots.into(),
                    reachable_loads,
                    load_fingerprint,
                    retained_bzl_modules.into(),
                )),
                event_batch,
            )
        }
        (Ok(()), Some(_)) => host_package_terminal(
            Err(HostPackageAttemptError::Invariant(
                "successful package attempt retained Host glob control",
            )),
            event_batch,
        ),
        (Err(error), Some(control)) => {
            if !PackageRecorder::is_host_glob_control_error(&error) {
                return host_package_terminal(
                    Err(HostPackageAttemptError::Invariant(
                        "Host glob control accompanied a different evaluator error",
                    )),
                    event_batch,
                );
            }
            match control {
                HostGlobAttemptControl::Pending(request) => HostPackageAttemptStep::Pending {
                    request,
                    event_batch,
                },
                HostGlobAttemptControl::Terminal(error) => {
                    host_package_terminal(Err(HostPackageAttemptError::Glob(error)), event_batch)
                }
            }
        }
        (Err(error), None) => {
            let error = if PackageRecorder::is_host_glob_control_error(&error) {
                HostPackageAttemptError::Invariant(
                    "Host glob control error had no attempt-local control",
                )
            } else {
                HostPackageAttemptError::Loading(LoadingError::new(error.to_string()))
            };
            host_package_terminal(Err(error), event_batch)
        }
    }
}

#[allow(dead_code)]
async fn evaluate_host_package_attempts_driver(
    ctx: &mut DiceComputations<'_>,
    input: HostPackageAttemptInput<'_>,
    mode: HostPackageLoadMode,
    repository_mapping: Arc<RunfilesRepositoryMapping>,
    boundary_scope: HostGlobBoundaryScope,
    capture_origin: bool,
    first_ast: Option<AstModule>,
) -> CancellableResult<HostPackageAttemptDriverOutcome> {
    Ok(evaluate_query_projectable_package::<()>(
        ctx,
        &input,
        mode,
        &repository_mapping,
        boundary_scope,
        capture_origin,
        first_ast,
        None,
    )
    .await?
    .map(|result| {
        result.map(|result| match result {
            ProjectedHostPackageAttempt::Evaluated(result) => result,
            ProjectedHostPackageAttempt::Reused { .. } => {
                unreachable!("the ordinary attempt offers no graph projection")
            }
        })
    }))
}

/// The outer option admits the Query projection. The projector and apparent
/// spelling identify the pure projection of the checked package.
async fn evaluate_query_projectable_package<T: build_glob_prefix::QueryGraphBody>(
    ctx: &mut DiceComputations<'_>,
    input: &HostPackageAttemptInput<'_>,
    mode: HostPackageLoadMode,
    repository_mapping: &Arc<RunfilesRepositoryMapping>,
    boundary_scope: HostGlobBoundaryScope,
    capture_origin: bool,
    mut first_ast: Option<AstModule>,
    query_projection: Option<(TypeId, Option<&ApparentRepoName>)>,
) -> CancellableResult<
    SourcePreparationOutcome<Result<ProjectedHostPackageAttempt<T>, ObservedPathFrontierError>>,
> {
    use crate::query_qualification::LoadingQueryPhase as Phase;
    use crate::query_qualification::LoadingQueryWork as Work;
    use crate::query_qualification::PackageAttemptDisposition;

    let work = Work::from_ctx(ctx);
    // One immutable input owns this finite table until its driver invocation drops.
    let mut call_sources = None;
    let mut prepared = Arc::new(SmallMap::new());
    let mut observations = PathObservationEpoch::empty();
    let source_text = input.source_text();
    let external = !matches!(&boundary_scope, HostGlobBoundaryScope::Root);
    let memo_owner = (mode == HostPackageLoadMode::Observed && input.capture_events)
        .then(|| {
            ctx.per_transaction_data()
                .data
                .get::<crate::SelectedExtensionReplayMemo>()
                .ok()
                .cloned()
        })
        .flatten();
    let memo = memo_owner.as_ref().and_then(|memo| memo.build_glob_prefix());
    let candidate = memo.and_then(|memo| memo.find(&input, &repository_mapping));
    let mut prefix = candidate.as_ref().map(|row| row.get().requests.iter());
    // The optional AST cannot span an asynchronous glob traversal.
    if candidate
        .as_ref()
        .is_some_and(|row| !row.get().requests.is_empty())
    {
        first_ast = None;
    }
    let mut synchronous_steps = 0u64;
    let mut synchronous_ns = 0u64;
    loop {
        // The synchronous attempt returns only compact terminal state or one
        // request, so no evaluator/module/recorder borrow can cross this await.
        let prior = prefix.as_mut().and_then(Iterator::next);
        let step = if let Some((request, _)) = prior {
            if let Some(work) = &work {
                work.record_glob_prefix_replay(external);
            }
            // Each prior success reached the next request with these exact
            // preceding results. A Need/outer error discards local prints.
            HostPackageAttemptStep::Pending {
                request: request.dupe(),
                event_batch: EventBatch::empty(),
            }
        } else {
            // The same loop handles every demand and observes each glob
            // before moving to the next request. A drift clears `prefix`.
            if let Some((projector, apparent)) = query_projection
                && prefix.is_some()
                && let Some(row) = &candidate
                && row.get().requests.len() == prepared.len()
                && let Some(graph) = row.get().query_graph(projector, apparent)
            {
                if let Some(memo) = memo {
                    memo.record_query_graph_hit(row);
                }
                if let Some(work) = &work {
                    work.record_detached_query_hit();
                    work.record_package_attempt(
                        external,
                        PackageAttemptDisposition::Complete,
                        0,
                        0,
                    );
                }
                return Ok(SourcePreparationOutcome::Complete(Ok(
                    ProjectedHostPackageAttempt::Reused {
                        graph,
                        observations,
                    },
                )));
            }
            let step_timer = Work::timer(work.as_ref(), Phase::PackageStep);
            let step = match first_ast.take() {
                Some(ast) => evaluate_parsed_host_package_attempt(
                    &input,
                    ast,
                    prepared.dupe(),
                    repository_mapping.dupe(),
                    &mut call_sources,
                ),
                None => evaluate_host_package_attempt_with_call_sources(
                    &input,
                    source_text,
                    prepared.dupe(),
                    repository_mapping.dupe(),
                    &mut call_sources,
                ),
            };
            if let Some(mut timer) = step_timer {
                synchronous_steps += 1;
                synchronous_ns = synchronous_ns.saturating_add(timer.finish());
            }
            step
        };
        let record = |disposition| {
            if let Some(work) = &work {
                work.record_package_attempt(external, disposition, synchronous_steps, synchronous_ns);
            }
        };
        match step {
            HostPackageAttemptStep::Terminal(terminal) => {
                record(PackageAttemptDisposition::Complete);
                let remember_bare = terminal.result.is_ok()
                    && (prefix.is_none()
                        || candidate
                            .as_ref()
                            .is_some_and(|row| row.get().requests.len() != prepared.len()))
                    && !prepared.is_empty();
                let quiet_query_globs = (query_projection.is_some()
                    && terminal.result.is_ok()
                    && terminal.event_batch.events().is_empty())
                .then(|| QuietQueryGlobs {
                    prepared: prepared.dupe(),
                    remember_bare,
                });
                if quiet_query_globs.is_none()
                    && remember_bare
                    && let Some(memo) = memo
                {
                    let outcome = memo.remember(&input, &repository_mapping, &prepared);
                    if let Some(work) = &work {
                        work.record_glob_prefix_admission(outcome);
                    }
                }
                return Ok(complete_host_package_attempt(
                    &input,
                    &repository_mapping,
                    &prepared,
                    terminal,
                    observations,
                    None,
                    capture_origin,
                    quiet_query_globs,
                )
                .map(|result| result.map(ProjectedHostPackageAttempt::Evaluated)));
            }
            HostPackageAttemptStep::Pending {
                request,
                event_batch,
            } => {
                let glob_timer = Work::timer(work.as_ref(), Phase::PackageGlob);
                let outcome = compute_host_glob_request(
                    ctx,
                    input.workspace.dupe(),
                    boundary_scope.clone(),
                    input.logical_package_root.dupe(),
                    input.package.clone(),
                    request.dupe(),
                    matches!(mode, HostPackageLoadMode::Observed),
                )
                .await?;
                drop(glob_timer);
                let outcome = match outcome {
                    Ok(outcome) => outcome,
                    Err(_) if prior.is_some() => {
                        // Construction failed before computing a traversal.
                        // Reproduce the VM print/error at the original point.
                        prefix = None;
                        continue;
                    }
                    Err(error) => {
                        record(PackageAttemptDisposition::Complete);
                        return Ok(complete_host_package_attempt(
                            &input,
                            &repository_mapping,
                            &prepared,
                            HostPackageAttemptTerminal {
                                result: Err(HostPackageAttemptError::Input(error.clone())),
                                event_batch,
                            },
                            observations,
                            Some((&request, &error)),
                            capture_origin,
                            None,
                        )
                        .map(|result| result.map(ProjectedHostPackageAttempt::Evaluated)));
                    }
                };
                match outcome {
                    SourcePreparationOutcome::Need(need) => {
                        record(if need.only_path_observations().is_some() {
                            PackageAttemptDisposition::PathNeed {
                                already_prepared_globs: !prepared.is_empty(),
                            }
                        } else {
                            PackageAttemptDisposition::OtherNeed
                        });
                        return Ok(SourcePreparationOutcome::Need(need));
                    }
                    SourcePreparationOutcome::Complete(Err(error)) => {
                        record(PackageAttemptDisposition::Complete);
                        return Ok(SourcePreparationOutcome::Complete(Err(error)));
                    }
                    SourcePreparationOutcome::Complete(Ok((value, incoming))) => {
                        observations =
                            match merge_root_package_observations(mode, observations, &incoming) {
                                Ok(observations) => observations,
                                Err(error) => {
                                    record(PackageAttemptDisposition::Complete);
                                    return Ok(SourcePreparationOutcome::Complete(Err(error)));
                                }
                            };
                        if prior.is_some_and(|(_, old)| old != &value) {
                            // The certified prefix proves this request alone.
                            // An unequal result gives no authority for another.
                            prefix = None;
                        }
                        let replaced = Arc::make_mut(&mut prepared).insert(request, value);
                        debug_assert!(replaced.is_none());
                    }
                }
            }
        }
    }
}

fn complete_host_package_attempt(
    input: &HostPackageAttemptInput<'_>,
    repository_mapping: &RunfilesRepositoryMapping,
    prepared: &SmallMap<HostGlobLoadingRequest, HostGlobPrepared>,
    terminal: HostPackageAttemptTerminal,
    observations: PathObservationEpoch,
    input_error: Option<(&HostGlobLoadingRequest, &HostGlobRequestInputError)>,
    capture_origin: bool,
    quiet_query_globs: Option<QuietQueryGlobs>,
) -> HostPackageAttemptDriverOutcome {
    let events = if capture_origin {
        package_events::capture(
            input,
            repository_mapping,
            prepared,
            &terminal.event_batch,
            input_error,
        )
    } else {
        None
    };
    SourcePreparationOutcome::Complete(Ok(HostPackageAttemptCompletion {
        terminal,
        observations,
        events,
        quiet_query_globs,
    }))
}

#[cfg(test)]
async fn evaluate_host_package_attempts(
    ctx: &mut DiceComputations<'_>,
    input: HostPackageAttemptInput<'_>,
) -> CancellableResult<HostPackageAttemptOutcome> {
    Ok(
        match evaluate_host_package_attempts_driver(
            ctx,
            input,
            HostPackageLoadMode::Legacy,
            Arc::new(RunfilesRepositoryMapping::empty()),
            HostGlobBoundaryScope::Root,
            false,
            None,
        )
        .await?
        {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Ok(HostPackageAttemptCompletion {
                terminal,
                observations,
                ..
            })) => {
                debug_assert!(observations.observations().is_empty());
                SourcePreparationOutcome::Complete(Arc::new(terminal))
            }
            SourcePreparationOutcome::Complete(Err(error)) => {
                panic!("legacy Host package attempt produced frontier error: {error}")
            }
        },
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct HostRootBzlLabel {
    package: PackagePath,
    target: RootPackageBzlTarget,
}

impl HostRootBzlLabel {
    pub(crate) fn new(package: PackagePath, target: RootPackageBzlTarget) -> Self {
        Self { package, target }
    }

    fn path_fragment(&self) -> String {
        if self.package.as_str().is_empty() {
            self.target.to_string()
        } else {
            format!("{}/{}", self.package, self.target)
        }
    }

    fn canonical_label(&self) -> CanonicalLabel {
        CanonicalLabel::parse(&format!("@@//{}:{}", self.package, self.target))
            .expect("validated root .bzl identity is a canonical label")
    }
}

impl fmt::Display for HostRootBzlLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "//{}:{}", self.package, self.target)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum HostLoadLabelError {
    Invalid {
        load: Arc<str>,
        message: Arc<str>,
    },
    Target {
        load: Arc<str>,
        error: RootPackageBzlTargetError,
    },
    UnsupportedExternalRepository {
        load: Arc<str>,
    },
    CanonicalExternalRepository {
        load: Arc<str>,
    },
    ExternalPackage {
        load: Arc<str>,
    },
}

impl fmt::Display for HostLoadLabelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid { load, message } => {
                write!(f, "invalid load label `{load}`: {message}")
            }
            Self::Target { load, error } => {
                write!(f, "invalid load label `{load}`: {error}")
            }
            Self::UnsupportedExternalRepository { load } => write!(
                f,
                "external repository load is not available in the root Host loader: {load}"
            ),
            Self::CanonicalExternalRepository { load } => write!(
                f,
                "canonical nonroot repository load is deferred in a root BUILD file: {load}"
            ),
            Self::ExternalPackage { load } => {
                write!(
                    f,
                    "Starlark files may not be loaded from //external: {load}"
                )
            }
        }
    }
}

impl std::error::Error for HostLoadLabelError {}

fn resolve_host_load_label(
    requesting_package: &PackagePath,
    load: &str,
) -> Result<HostRootBzlLabel, HostLoadLabelError> {
    let (package, target) = if let Some(target) = load.strip_prefix(':') {
        (
            requesting_package.clone(),
            RootPackageBzlTarget::parse(target).map_err(|error| HostLoadLabelError::Target {
                load: Arc::from(load),
                error,
            })?,
        )
    } else {
        if load.starts_with("@@") && !load.starts_with("@@//") {
            return Err(HostLoadLabelError::CanonicalExternalRepository {
                load: Arc::from(load),
            });
        }
        if load.starts_with('@') && !load.starts_with("@@//") && !load.starts_with("@//") {
            return Err(HostLoadLabelError::UnsupportedExternalRepository {
                load: Arc::from(load),
            });
        }
        let apparent = if let Some(root) = load.strip_prefix("@@//") {
            format!("//{root}")
        } else {
            load.to_owned()
        };
        let label =
            ApparentLabel::parse(&apparent).map_err(|message| HostLoadLabelError::Invalid {
                load: Arc::from(load),
                message: Arc::from(message),
            })?;
        if !label.repo().is_root() {
            return Err(HostLoadLabelError::UnsupportedExternalRepository {
                load: Arc::from(load),
            });
        }
        (
            label.package().clone(),
            RootPackageBzlTarget::parse(label.target().as_str()).map_err(|error| {
                HostLoadLabelError::Target {
                    load: Arc::from(load),
                    error,
                }
            })?,
        )
    };
    if package.as_str() == "external" {
        return Err(HostLoadLabelError::ExternalPackage {
            load: Arc::from(load),
        });
    }
    Ok(HostRootBzlLabel::new(package, target))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct RepositoryBzlLabel {
    package: PackagePath,
    target: RootPackageBzlTarget,
}

impl RepositoryBzlLabel {
    pub(crate) fn new(
        package: PackagePath,
        target: RootPackageBzlTarget,
    ) -> Result<Self, ExternalLoadLabelError> {
        if target.raw_bytes().contains(&b'/') {
            return Err(ExternalLoadLabelError::SlashTarget {
                target: target.to_string().into(),
            });
        }
        Ok(Self { package, target })
    }

    fn canonical_label(&self, route: &HostRepositorySourceRoute) -> CanonicalLabel {
        CanonicalLabel::parse(&format!(
            "{}//{}:{}",
            route.canonical_repo(),
            self.package,
            self.target
        ))
        .expect("typed external bzl label is canonical")
    }

    fn repository_relative_path(&self) -> PathBuf {
        let target = repository_bzl_target_os_string(&self.target);
        let mut path = PathBuf::from(self.package.as_str());
        path.push(target);
        path
    }
}

#[cfg(unix)]
fn repository_bzl_target_os_string(target: &RootPackageBzlTarget) -> OsString {
    OsString::from_vec(target.raw_bytes().to_vec())
}

#[cfg(not(unix))]
fn repository_bzl_target_os_string(target: &RootPackageBzlTarget) -> OsString {
    target
        .raw_bytes()
        .iter()
        .copied()
        .map(char::from)
        .collect::<String>()
        .into()
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum ExternalLoadLabelError {
    Invalid {
        load: Arc<str>,
        message: Arc<str>,
    },
    Target {
        load: Arc<str>,
        error: RootPackageBzlTargetError,
    },
    Repository {
        load: Arc<str>,
    },
    CrossPackage {
        load: Arc<str>,
        requesting_package: PackagePath,
        loaded_package: PackagePath,
    },
    SlashTarget {
        target: Arc<str>,
    },
}

impl fmt::Display for ExternalLoadLabelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid { load, message } => {
                write!(f, "invalid external load label `{load}`: {message}")
            }
            Self::Target { load, error } => {
                write!(f, "invalid external load label `{load}`: {error}")
            }
            Self::Repository { load } => {
                write!(f, "repository-qualified external load is deferred: {load}")
            }
            Self::CrossPackage {
                load,
                requesting_package,
                loaded_package,
            } => write!(
                f,
                "cross-package external load is deferred: {load} ({requesting_package} -> {loaded_package})"
            ),
            Self::SlashTarget { target } => write!(
                f,
                "external load target must be a direct file in its package: {target}"
            ),
        }
    }
}

fn resolve_external_load_label(
    requesting_package: &PackagePath,
    load: &str,
) -> Result<RepositoryBzlLabel, ExternalLoadLabelError> {
    if load.starts_with('@') {
        return Err(ExternalLoadLabelError::Repository {
            load: Arc::from(load),
        });
    }
    let (package, target) = if let Some(target) = load.strip_prefix(':') {
        (
            requesting_package.clone(),
            RootPackageBzlTarget::parse(target).map_err(|error| {
                ExternalLoadLabelError::Target {
                    load: Arc::from(load),
                    error,
                }
            })?,
        )
    } else {
        let label =
            ApparentLabel::parse(load).map_err(|message| ExternalLoadLabelError::Invalid {
                load: Arc::from(load),
                message: Arc::from(message),
            })?;
        if !label.repo().is_root() {
            return Err(ExternalLoadLabelError::Repository {
                load: Arc::from(load),
            });
        }
        if label.package() != requesting_package {
            return Err(ExternalLoadLabelError::CrossPackage {
                load: Arc::from(load),
                requesting_package: requesting_package.clone(),
                loaded_package: label.package().clone(),
            });
        }
        (
            label.package().clone(),
            RootPackageBzlTarget::parse(label.target().as_str()).map_err(|error| {
                ExternalLoadLabelError::Target {
                    load: Arc::from(load),
                    error,
                }
            })?,
        )
    };
    RepositoryBzlLabel::new(package, target)
}

#[derive(Debug, Clone)]
struct ResolvedExternalBzlLoad {
    route: HostRepositorySourceRoute,
    label: RepositoryBzlLabel,
}

enum ExternalBzlChildLoad<'a> {
    Canonical(&'a str),
    Resolved(&'a str, ResolvedExternalBzlLoad),
}

fn resolve_external_bzl_load_label(
    route: &RootRepositoryRoute,
    package: &PackagePath,
    load: &str,
) -> Result<(RootRepositoryBzlLoadRoute, RepositoryBzlLabel), ExternalLoadLabelError> {
    if !matches!(
        route.source(),
        slug_bzlmod_v2::RootRepositorySource::SelectedRegistry(_)
            | slug_bzlmod_v2::RootRepositorySource::SelectedLocal(_)
    ) {
        return resolve_external_load_label(package, load)
            .map(|label| (RootRepositoryBzlLoadRoute::Root(route.clone()), label));
    }
    if let Some(target) = load.strip_prefix(':') {
        return RepositoryBzlLabel::new(
            package.clone(),
            RootPackageBzlTarget::parse(target).map_err(|error| {
                ExternalLoadLabelError::Target {
                    load: Arc::from(load),
                    error,
                }
            })?,
        )
        .map(|label| (RootRepositoryBzlLoadRoute::Root(route.clone()), label));
    }
    let label = ApparentLabel::parse(load).map_err(|message| ExternalLoadLabelError::Invalid {
        load: Arc::from(load),
        message: Arc::from(message),
    })?;
    let child_route = if label.repo().is_root() {
        RootRepositoryBzlLoadRoute::Root(route.clone())
    } else {
        route.selected_bzl_load_route(label.repo()).ok_or_else(|| {
            ExternalLoadLabelError::Repository {
                load: Arc::from(load),
            }
        })?
    };
    RepositoryBzlLabel::new(
        label.package().clone(),
        RootPackageBzlTarget::parse(label.target().as_str()).map_err(|error| {
            ExternalLoadLabelError::Target {
                load: Arc::from(load),
                error,
            }
        })?,
    )
    .map(|label| (child_route, label))
}

pub(crate) fn resolve_canonical_external_bzl_load_label(
    route: &slug_bzlmod_v2::HostCanonicalRepositorySourceInput,
    package: &PackagePath,
    load: &str,
) -> Result<(Option<CanonicalRepoName>, RepositoryBzlLabel), ExternalLoadLabelError> {
    if let Some(target) = load.strip_prefix(':') {
        return RepositoryBzlLabel::new(
            package.clone(),
            RootPackageBzlTarget::parse(target).map_err(|error| {
                ExternalLoadLabelError::Target {
                    load: Arc::from(load),
                    error,
                }
            })?,
        )
        .map(|label| (None, label));
    }
    if load.starts_with("@@") {
        let canonical =
            CanonicalLabel::parse(load).map_err(|message| ExternalLoadLabelError::Invalid {
                load: Arc::from(load),
                message: Arc::from(message),
            })?;
        let child_repo = canonical.package().repo();
        if child_repo.is_root() {
            return Err(ExternalLoadLabelError::Invalid {
                load: Arc::from(load),
                message: Arc::from("canonical main-repository loads are not supported here"),
            });
        }
        let child = (child_repo != route.view().route().view().canonical_repo())
            .then(|| child_repo.clone());
        return RepositoryBzlLabel::new(
            canonical.package().package().clone(),
            RootPackageBzlTarget::parse(canonical.target().as_str()).map_err(|error| {
                ExternalLoadLabelError::Target {
                    load: Arc::from(load),
                    error,
                }
            })?,
        )
        .map(|label| (child, label));
    }
    let apparent =
        ApparentLabel::parse(load).map_err(|message| ExternalLoadLabelError::Invalid {
            load: Arc::from(load),
            message: Arc::from(message),
        })?;
    let child = if apparent.repo().is_root() {
        None
    } else {
        Some(
            route
                .view()
                .route()
                .mapping_target(apparent.repo())
                .cloned()
                .ok_or_else(|| ExternalLoadLabelError::Repository {
                    load: Arc::from(load),
                })?,
        )
    };
    RepositoryBzlLabel::new(
        apparent.package().clone(),
        RootPackageBzlTarget::parse(apparent.target().as_str()).map_err(|error| {
            ExternalLoadLabelError::Target {
                load: Arc::from(load),
                error,
            }
        })?,
    )
    .map(|label| (child, label))
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum HostSourceInputError {
    UnsupportedSourceEncoding {
        logical_path: NormalizedAbsolutePath,
    },
    #[cfg(not(unix))]
    UnsupportedPathEncoding {
        logical_path: NormalizedAbsolutePath,
    },
}

impl fmt::Display for HostSourceInputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedSourceEncoding { logical_path } => write!(
                f,
                "Host Starlark source is not valid UTF-8: {}",
                logical_path.as_path().display()
            ),
            #[cfg(not(unix))]
            Self::UnsupportedPathEncoding { logical_path } => write!(
                f,
                "Host Starlark source path is not representable without loss: {}",
                logical_path.as_path().display()
            ),
        }
    }
}

fn host_source_text(source: &RootPackageSource) -> Result<&str, HostSourceInputError> {
    std::str::from_utf8(source.bytes().as_ref()).map_err(|_| {
        HostSourceInputError::UnsupportedSourceEncoding {
            logical_path: source.logical_path().dupe(),
        }
    })
}

fn host_source_name(source: &RootPackageSource) -> Result<String, HostSourceInputError> {
    #[cfg(unix)]
    {
        Ok(starlark_source_name(source.logical_path().as_path()).expect("Unix paths are accepted"))
    }
    #[cfg(not(unix))]
    {
        starlark_source_name(source.logical_path().as_path()).ok_or_else(|| {
            HostSourceInputError::UnsupportedPathEncoding {
                logical_path: source.logical_path().dupe(),
            }
        })
    }
}

pub(crate) fn starlark_source_name(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        Some(
            path.as_os_str()
                .as_bytes()
                .iter()
                .copied()
                .map(char::from)
                .collect(),
        )
    }
    #[cfg(not(unix))]
    {
        path.to_str().map(str::to_owned)
    }
}

fn origin_starlark_source_name(source: &slug_build_api_v2::ModuleSourceOrigin) -> String {
    match source.repository_filename() {
        Some(filename) => filename.to_owned(),
        None => starlark_source_name(source.diagnostic_path().as_ref())
            .expect("manifest paths were accepted as Starlark source names"),
    }
}

pub(crate) fn manifest_starlark_sources(
    manifest: &BzlLoadManifest,
) -> Arc<[(CompactString, BzlModuleSourceProvenance)]> {
    manifest
        .reachable
        .iter()
        .map(|identity| {
            let source = origin_starlark_source_name(&identity.identity.source);
            (source.into(), identity.clone())
        })
        .collect::<Vec<_>>()
        .into()
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum HostBzlModuleError {
    Source(RootPackageSourceError),
    Input(HostSourceInputError),
    Parse {
        label: HostRootBzlLabel,
        message: Arc<str>,
    },
    LoadLabel {
        source: HostRootBzlLabel,
        error: HostLoadLabelError,
    },
    Child {
        load: Arc<str>,
        label: HostRootBzlLabel,
        error: Arc<HostBzlModuleError>,
    },
    Cycle(HostBzlLoadCycle),
    Evaluation(LoadingError),
    Freeze {
        label: HostRootBzlLabel,
        message: Arc<str>,
    },
}

impl fmt::Display for HostBzlModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(error) => error.fmt(f),
            Self::Input(error) => error.fmt(f),
            Self::Parse { label, message } => write!(
                f,
                "parsing {label}: {message}\ncompilation of module '{}' failed",
                label.path_fragment()
            ),
            Self::LoadLabel { source, error } => {
                write!(f, "resolving a load in {source}: {error}")
            }
            Self::Child { load, error, .. } => {
                write!(f, "loading `{load}`: {error}")
            }
            Self::Cycle(_) => f.write_str("cycle detected in extension files"),
            Self::Evaluation(error) => error.fmt(f),
            Self::Freeze { label, message } => write!(f, "freezing {label}: {message}"),
        }
    }
}

impl std::error::Error for HostBzlModuleError {}

impl HostBzlLoadCycle {
    fn has_build_sources(&self) -> bool {
        self.keys
            .first()
            .is_some_and(|key| key.context == BzlModuleContext::Build)
    }
}

#[allow(dead_code)]
impl HostBzlModuleError {
    fn cycle(&self) -> Option<&HostBzlLoadCycle> {
        match self {
            Self::Cycle(cycle) => Some(cycle),
            Self::Child { error, .. } => error.cycle(),
            Self::Source(_)
            | Self::Input(_)
            | Self::Parse { .. }
            | Self::LoadLabel { .. }
            | Self::Evaluation(_)
            | Self::Freeze { .. } => None,
        }
    }

    fn missing_label<'a>(
        &'a self,
        current_label: &'a HostRootBzlLabel,
    ) -> Option<&'a HostRootBzlLabel> {
        match self {
            Self::Source(error) if error.is_missing() => Some(current_label),
            Self::Child { label, error, .. } => error.missing_label(label),
            Self::Source(_) => None,
            Self::Input(_)
            | Self::Parse { .. }
            | Self::LoadLabel { .. }
            | Self::Cycle(_)
            | Self::Evaluation(_)
            | Self::Freeze { .. } => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Dupe, PartialEq, Eq, Hash, Allocative)]
pub(crate) enum BzlModuleContext {
    Build,
    Bzlmod,
}

impl BzlModuleContext {
    fn globals(self, source: &CanonicalLabel) -> starlark::environment::Globals {
        match self {
            Self::Build => loading_globals_for_source(source),
            Self::Bzlmod => bzlmod_loading_globals_for_source(source),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct HostBzlModuleEvalKey {
    workspace: NormalizedAbsolutePath,
    label: HostRootBzlLabel,
    context: BzlModuleContext,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct HostBzlCycleIdentity {
    workspace: NormalizedAbsolutePath,
    label: HostRootBzlLabel,
    context: BzlModuleContext,
}

impl HostBzlCycleIdentity {
    fn source_key(&self) -> RootPackageSourceObservationKey {
        RootPackageSourceObservationKey::for_bzl(
            self.workspace.dupe(),
            self.label.package.clone(),
            self.label.target.dupe(),
        )
    }
}

impl HostBzlModuleEvalKey {
    pub(crate) fn new(workspace: NormalizedAbsolutePath, label: HostRootBzlLabel) -> Self {
        Self::with_context(workspace, label, BzlModuleContext::Build)
    }

    pub(crate) fn new_bzlmod(workspace: NormalizedAbsolutePath, label: HostRootBzlLabel) -> Self {
        Self::with_context(workspace, label, BzlModuleContext::Bzlmod)
    }

    fn with_context(
        workspace: NormalizedAbsolutePath,
        label: HostRootBzlLabel,
        context: BzlModuleContext,
    ) -> Self {
        Self {
            workspace,
            label,
            context,
        }
    }

    pub(crate) fn cycle_identity(&self) -> HostBzlCycleIdentity {
        HostBzlCycleIdentity {
            workspace: self.workspace.dupe(),
            label: self.label.clone(),
            context: self.context,
        }
    }
}

impl fmt::Display for HostBzlModuleEvalKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.context {
            BzlModuleContext::Build => {
                write!(f, "host-bzl-module:{}:{}", self.workspace, self.label)
            }
            BzlModuleContext::Bzlmod => {
                write!(
                    f,
                    "bzlmod-host-bzl-module:{}:{}",
                    self.workspace, self.label
                )
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) struct ObservedHostBzlModule {
    result: Arc<Result<FrozenBzlModule, HostBzlModuleError>>,
    observations: PathObservationEpoch,
}

impl ObservedHostBzlModule {
    pub(crate) fn result(&self) -> &Result<FrozenBzlModule, HostBzlModuleError> {
        &self.result
    }

    pub(crate) fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct HostBzlModuleObservationKey {
    workspace: NormalizedAbsolutePath,
    label: HostRootBzlLabel,
    context: BzlModuleContext,
}

impl HostBzlModuleObservationKey {
    pub(crate) fn new(workspace: NormalizedAbsolutePath, label: HostRootBzlLabel) -> Self {
        Self::with_context(workspace, label, BzlModuleContext::Build)
    }

    pub(crate) fn new_bzlmod(workspace: NormalizedAbsolutePath, label: HostRootBzlLabel) -> Self {
        Self::with_context(workspace, label, BzlModuleContext::Bzlmod)
    }

    fn with_context(
        workspace: NormalizedAbsolutePath,
        label: HostRootBzlLabel,
        context: BzlModuleContext,
    ) -> Self {
        Self {
            workspace,
            label,
            context,
        }
    }

    pub(crate) fn cycle_identity(&self) -> HostBzlCycleIdentity {
        HostBzlCycleIdentity {
            workspace: self.workspace.dupe(),
            label: self.label.clone(),
            context: self.context,
        }
    }
}

impl fmt::Display for HostBzlModuleObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.context {
            BzlModuleContext::Build => {
                write!(
                    f,
                    "observed-host-bzl-module:{}:{}",
                    self.workspace, self.label
                )
            }
            BzlModuleContext::Bzlmod => write!(
                f,
                "observed-bzlmod-host-bzl-module:{}:{}",
                self.workspace, self.label
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct ExternalBzlModuleEvalKey {
    route: HostRepositorySourceRoute,
    label: RepositoryBzlLabel,
    context: BzlModuleContext,
}

impl ExternalBzlModuleEvalKey {
    pub(crate) fn new(route: RootRepositoryRoute, label: RepositoryBzlLabel) -> Self {
        Self::from_source_route(
            HostRepositorySourceRoute::root(route),
            label,
            BzlModuleContext::Build,
        )
    }
    pub(crate) fn new_bzlmod(route: RootRepositoryRoute, label: RepositoryBzlLabel) -> Self {
        Self::from_source_route(
            HostRepositorySourceRoute::root(route),
            label,
            BzlModuleContext::Bzlmod,
        )
    }
    #[allow(dead_code)] // Direct canonical entry is exercised by the packet proof surface.
    pub(crate) fn new_canonical(
        input: slug_bzlmod_v2::HostCanonicalRepositorySourceInput,
        label: RepositoryBzlLabel,
    ) -> Self {
        Self::from_source_route(
            HostRepositorySourceRoute::canonical(input),
            label,
            BzlModuleContext::Build,
        )
    }
    pub(crate) fn new_canonical_bzlmod(
        input: slug_bzlmod_v2::HostCanonicalRepositorySourceInput,
        label: RepositoryBzlLabel,
    ) -> Self {
        Self::from_source_route(
            HostRepositorySourceRoute::canonical(input),
            label,
            BzlModuleContext::Bzlmod,
        )
    }
    fn from_source_route(
        route: HostRepositorySourceRoute,
        label: RepositoryBzlLabel,
        context: BzlModuleContext,
    ) -> Self {
        Self {
            route,
            label,
            context,
        }
    }
    fn canonical_label(&self) -> CanonicalLabel {
        self.label.canonical_label(&self.route)
    }
    pub(crate) fn cycle_identity(&self) -> ExternalBzlCycleIdentity {
        ExternalBzlCycleIdentity {
            route: self.route.clone(),
            label: self.label.clone(),
            context: self.context,
        }
    }
}
impl fmt::Display for ExternalBzlModuleEvalKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.context {
            BzlModuleContext::Build => {
                write!(f, "external-bzl-module:{}", self.canonical_label())
            }
            BzlModuleContext::Bzlmod => {
                write!(f, "bzlmod-external-bzl-module:{}", self.canonical_label())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct ExternalBzlCycleIdentity {
    route: HostRepositorySourceRoute,
    label: RepositoryBzlLabel,
    context: BzlModuleContext,
}
impl ExternalBzlCycleIdentity {
    pub(crate) fn canonical_label(&self) -> CanonicalLabel {
        self.label.canonical_label(&self.route)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct ExternalBzlModuleObservationKey(ExternalBzlModuleEvalKey);
impl ExternalBzlModuleObservationKey {
    pub(crate) fn new(route: RootRepositoryRoute, label: RepositoryBzlLabel) -> Self {
        Self(ExternalBzlModuleEvalKey::new(route, label))
    }
    pub(crate) fn new_bzlmod(route: RootRepositoryRoute, label: RepositoryBzlLabel) -> Self {
        Self(ExternalBzlModuleEvalKey::new_bzlmod(route, label))
    }
    #[allow(dead_code)] // Direct canonical entry is exercised by the packet proof surface.
    pub(crate) fn new_canonical(
        input: slug_bzlmod_v2::HostCanonicalRepositorySourceInput,
        label: RepositoryBzlLabel,
    ) -> Self {
        Self(ExternalBzlModuleEvalKey::new_canonical(input, label))
    }
    pub(crate) fn new_canonical_bzlmod(
        input: slug_bzlmod_v2::HostCanonicalRepositorySourceInput,
        label: RepositoryBzlLabel,
    ) -> Self {
        Self(ExternalBzlModuleEvalKey::new_canonical_bzlmod(input, label))
    }
    fn from_source_route(
        route: HostRepositorySourceRoute,
        label: RepositoryBzlLabel,
        context: BzlModuleContext,
    ) -> Self {
        Self(ExternalBzlModuleEvalKey::from_source_route(
            route, label, context,
        ))
    }
    pub(crate) fn cycle_identity(&self) -> ExternalBzlCycleIdentity {
        self.0.cycle_identity()
    }
}
impl fmt::Display for ExternalBzlModuleObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) struct ObservedExternalBzlModule {
    result: Arc<Result<FrozenBzlModule, ExternalBzlModuleError>>,
    observations: PathObservationEpoch,
}

impl ObservedExternalBzlModule {
    pub(crate) fn result(&self) -> &Arc<Result<FrozenBzlModule, ExternalBzlModuleError>> {
        &self.result
    }

    pub(crate) fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum ExternalBzlModuleError {
    SourceCompute {
        label: CanonicalLabel,
        message: Arc<str>,
    },
    Source {
        label: CanonicalLabel,
        error: RepositorySourceFileError,
    },
    SourceObservation {
        label: CanonicalLabel,
        error: HostRepositorySourceObservationError,
    },
    Route {
        source: CanonicalLabel,
        load: Arc<str>,
        error: ExternalBzlRouteError,
    },
    RepositoryMapping {
        source: CanonicalLabel,
        error: ExternalBzlRouteError,
    },
    Absent {
        label: CanonicalLabel,
    },
    Encoding {
        label: CanonicalLabel,
    },
    Parse {
        label: CanonicalLabel,
        message: Arc<str>,
    },
    LoadLabel {
        source: CanonicalLabel,
        error: ExternalLoadLabelError,
    },
    Child {
        raw_load: Arc<str>,
        canonical_label: CanonicalLabel,
        error: Arc<ExternalBzlModuleError>,
    },
    IncompatibleNeeds {
        label: CanonicalLabel,
        message: Arc<str>,
    },
    Cycle(ExternalBzlLoadCycle),
    DependencyCycle(DependencyCycle),
    Evaluation {
        label: CanonicalLabel,
        message: Arc<str>,
    },
    Freeze {
        label: CanonicalLabel,
        message: Arc<str>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum ExternalBzlRouteError {
    Compute(Arc<str>),
    Observation(Arc<str>),
    Load(Box<HostCanonicalRepositoryLoadRouteError>),
    Admission(Arc<str>),
}

impl fmt::Display for ExternalBzlRouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Compute(message) => write!(f, "route computation failed: {message}"),
            Self::Observation(message) => write!(f, "route observation failed: {message}"),
            Self::Load(error) => error.fmt(f),
            Self::Admission(message) => write!(f, "complete mapping admission failed: {message}"),
        }
    }
}

impl fmt::Display for ExternalBzlModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SourceCompute { label, message } => {
                write!(f, "computing source for {label}: {message}")
            }
            Self::Source { label, error } => write!(f, "reading {label}: {error:?}"),
            Self::SourceObservation { label, error } => write!(f, "reading {label}: {error}"),
            Self::Route {
                source,
                load,
                error,
            } => {
                write!(f, "resolving `{load}` from {source}: {error}")
            }
            Self::RepositoryMapping { source, error } => {
                write!(f, "preparing repository mapping for {source}: {error}")
            }
            Self::Absent { label } => write!(f, "cannot load '{label}': no such file"),
            Self::Encoding { label } => {
                write!(
                    f,
                    "external Starlark source bytes or parser path have unsupported encoding: {label}"
                )
            }
            Self::Parse { label, message } => write!(f, "parsing {label}: {message}"),
            Self::LoadLabel { source, error } => {
                write!(f, "resolving a load in {source}: {error}")
            }
            Self::Child {
                raw_load, error, ..
            } => write!(f, "loading `{raw_load}`: {error}"),
            Self::IncompatibleNeeds { label, message } => {
                write!(
                    f,
                    "loading dependencies of {label}: incompatible requests: {message}"
                )
            }
            Self::Cycle(_) => f.write_str("cycle detected in extension files"),
            Self::DependencyCycle(cycle) => cycle.fmt(f),
            Self::Evaluation { label, message } => write!(f, "evaluating {label}: {message}"),
            Self::Freeze { label, message } => write!(f, "freezing {label}: {message}"),
        }
    }
}

impl std::error::Error for ExternalBzlModuleError {}

impl ExternalBzlModuleError {
    pub(crate) fn cycle(&self) -> Option<&ExternalBzlLoadCycle> {
        match self {
            Self::Cycle(cycle) => Some(cycle),
            Self::Child { error, .. } => error.cycle(),
            Self::DependencyCycle(_)
            | Self::SourceCompute { .. }
            | Self::Source { .. }
            | Self::SourceObservation { .. }
            | Self::Route { .. }
            | Self::RepositoryMapping { .. }
            | Self::Absent { .. }
            | Self::Encoding { .. }
            | Self::Parse { .. }
            | Self::LoadLabel { .. }
            | Self::IncompatibleNeeds { .. }
            | Self::Evaluation { .. }
            | Self::Freeze { .. } => None,
        }
    }

    fn missing_label(&self) -> Option<&CanonicalLabel> {
        match self {
            Self::Absent { label } => Some(label),
            Self::Child { error, .. } => error.missing_label(),
            Self::DependencyCycle(_)
            | Self::SourceCompute { .. }
            | Self::Source { .. }
            | Self::SourceObservation { .. }
            | Self::Route { .. }
            | Self::RepositoryMapping { .. }
            | Self::Encoding { .. }
            | Self::Parse { .. }
            | Self::LoadLabel { .. }
            | Self::IncompatibleNeeds { .. }
            | Self::Cycle(_)
            | Self::Evaluation { .. }
            | Self::Freeze { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
enum RootPackageLoadErrorInner {
    RootModule(RootModuleLoadingAnchorError),
    Source(RootPackageSourceError),
    Input(HostSourceInputError),
    Parse {
        package: PackagePath,
        message: Arc<str>,
    },
    LoadLabel {
        package: PackagePath,
        error: HostLoadLabelError,
    },
    RepositoryMapping {
        message: Arc<str>,
    },
    RepositoryMappingInfrastructure {
        message: Arc<str>,
    },
    Bzl {
        origin: Arc<str>,
        load: Arc<str>,
        label: HostRootBzlLabel,
        error: Arc<HostBzlModuleError>,
    },
    ExternalRoute {
        load: Arc<str>,
        apparent_repo: slug_identity_v2::ApparentRepoName,
        error: HostRootRepositoryLoadRouteError,
    },
    ExternalInfrastructure {
        load: Arc<str>,
        message: Arc<str>,
    },
    ExternalBzl {
        origin: Arc<str>,
        load: Arc<str>,
        label: CanonicalLabel,
        error: Arc<ExternalBzlModuleError>,
    },
    Attempt(HostPackageAttemptError),
}

/// Terminal root-package loading failure.
///
/// The concrete loading stages remain private so downstream typed callers
/// cannot couple themselves to Host implementation details.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct RootPackageLoadError {
    inner: RootPackageLoadErrorInner,
}

impl RootPackageLoadError {
    fn new(inner: RootPackageLoadErrorInner) -> Self {
        Self { inner }
    }

    #[doc(hidden)]
    pub fn is_host_bzl_load_cycle(&self) -> bool {
        matches!(&self.inner, RootPackageLoadErrorInner::Bzl { error, .. } if error.cycle().is_some_and(HostBzlLoadCycle::has_build_sources))
    }

    /// Slug-native presentation stage; never a semantic identity or input.
    pub fn diagnostic_stage(&self) -> &'static str {
        match &self.inner {
            RootPackageLoadErrorInner::RootModule(_) => "root_module",
            RootPackageLoadErrorInner::Source(_) => "source",
            RootPackageLoadErrorInner::Input(_) => "input",
            RootPackageLoadErrorInner::Parse { .. } => "parse",
            RootPackageLoadErrorInner::LoadLabel { .. } => "load_label",
            RootPackageLoadErrorInner::RepositoryMapping { .. } => "repository_mapping",
            RootPackageLoadErrorInner::RepositoryMappingInfrastructure { .. } => {
                "repository_mapping_infrastructure"
            }
            RootPackageLoadErrorInner::Bzl { .. } => "bzl",
            RootPackageLoadErrorInner::ExternalRoute { .. } => "external_route",
            RootPackageLoadErrorInner::ExternalInfrastructure { .. } => "external_infrastructure",
            RootPackageLoadErrorInner::ExternalBzl { .. } => "external_bzl",
            RootPackageLoadErrorInner::Attempt(HostPackageAttemptError::Loading(_)) => {
                "attempt_loading"
            }
            RootPackageLoadErrorInner::Attempt(HostPackageAttemptError::Glob(_)) => "attempt_glob",
            RootPackageLoadErrorInner::Attempt(HostPackageAttemptError::Input(_)) => {
                "attempt_input"
            }
            RootPackageLoadErrorInner::Attempt(HostPackageAttemptError::Invariant(_)) => {
                "attempt_invariant"
            }
        }
    }

    pub(crate) fn diagnostic_view(&self) -> RootPackageLoadDiagnostic<'_> {
        match &self.inner {
            RootPackageLoadErrorInner::Bzl {
                origin,
                load,
                error,
                ..
            } => RootPackageLoadDiagnostic::Bzl {
                origin,
                load,
                error,
            },
            RootPackageLoadErrorInner::ExternalBzl {
                origin,
                load,
                label,
                error,
            } => RootPackageLoadDiagnostic::ExternalBzl {
                origin,
                load,
                label,
                error,
            },
            RootPackageLoadErrorInner::ExternalRoute {
                load,
                apparent_repo,
                error,
            } => RootPackageLoadDiagnostic::ExternalRoute {
                load,
                apparent_repo,
                error,
            },
            inner => RootPackageLoadDiagnostic::Leaf(RootPackageLoadDiagnosticLeaf(inner)),
        }
    }
}

pub(crate) enum RootPackageLoadDiagnostic<'a> {
    ExternalRoute {
        load: &'a str,
        apparent_repo: &'a slug_identity_v2::ApparentRepoName,
        error: &'a HostRootRepositoryLoadRouteError,
    },
    Leaf(RootPackageLoadDiagnosticLeaf<'a>),
    Bzl {
        origin: &'a str,
        load: &'a str,
        error: &'a HostBzlModuleError,
    },
    ExternalBzl {
        origin: &'a str,
        load: &'a str,
        label: &'a CanonicalLabel,
        error: &'a ExternalBzlModuleError,
    },
}

pub(crate) struct RootPackageLoadDiagnosticLeaf<'a>(&'a RootPackageLoadErrorInner);

impl RootPackageLoadDiagnosticLeaf<'_> {
    pub(crate) fn write(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        use RootPackageLoadErrorInner as E;
        match self.0 {
            E::RootModule(_) => out.write_str("[diagnostic incomplete: RootModule]"),
            E::Source(error) if error.is_missing() => out.write_str("Missing"),
            E::Source(_) => out.write_str("[diagnostic incomplete: Source]"),
            E::Input(error) => {
                let (kind, path) = match error {
                    HostSourceInputError::UnsupportedSourceEncoding { logical_path } => {
                        ("UnsupportedSourceEncoding", logical_path)
                    }
                    #[cfg(not(unix))]
                    HostSourceInputError::UnsupportedPathEncoding { logical_path } => {
                        ("UnsupportedPathEncoding", logical_path)
                    }
                };
                write!(out, "{kind} path=hex:")?;
                for byte in path.as_path().as_os_str().as_encoded_bytes() {
                    write!(out, "{byte:02x}")?;
                }
                Ok(())
            }
            E::Parse { package, message } => write!(out, "//{package}: {message}"),
            E::LoadLabel { package, .. } => {
                write!(out, "//{package} [diagnostic incomplete: LoadLabel]")
            }
            E::RepositoryMapping { message } | E::RepositoryMappingInfrastructure { message } => {
                out.write_str(message)
            }
            E::ExternalInfrastructure { load, message } => write!(out, "{load}: {message}"),
            E::Attempt(HostPackageAttemptError::Loading(error)) => write!(out, "{error}"),
            E::Attempt(HostPackageAttemptError::Invariant(message)) => out.write_str(message),
            E::Attempt(HostPackageAttemptError::Glob(_)) => {
                out.write_str("[diagnostic incomplete: Attempt.Glob]")
            }
            E::Attempt(HostPackageAttemptError::Input(_)) => {
                out.write_str("[diagnostic incomplete: Attempt.Input]")
            }
            E::Bzl { .. } | E::ExternalBzl { .. } | E::ExternalRoute { .. } => {
                unreachable!("bzl causes have borrowed traversable views")
            }
        }
    }
}

#[cfg(test)]
#[path = "root_package_diagnostic_tests.rs"]
mod root_package_diagnostic_tests;

impl fmt::Display for RootPackageLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.inner {
            RootPackageLoadErrorInner::RootModule(error) => error.fmt(f),
            RootPackageLoadErrorInner::Source(error) => error.fmt(f),
            RootPackageLoadErrorInner::Input(error) => error.fmt(f),
            RootPackageLoadErrorInner::Parse { package, message } => {
                write!(f, "parsing BUILD file for //{package}: {message}")
            }
            RootPackageLoadErrorInner::LoadLabel { package, error } => {
                write!(f, "resolving a load in //{package}: {error}")
            }
            RootPackageLoadErrorInner::RepositoryMapping { message } => {
                write!(f, "resolving the root repository mapping: {message}")
            }
            RootPackageLoadErrorInner::RepositoryMappingInfrastructure { message } => {
                write!(f, "computing the root repository mapping: {message}")
            }
            RootPackageLoadErrorInner::Bzl {
                origin,
                load,
                label,
                error,
            } => {
                if let Some(cycle) = error.cycle() {
                    let path = cycle
                        .path
                        .iter()
                        .map(|key| key.label.to_string())
                        .collect::<Vec<_>>();
                    let keys = cycle
                        .keys
                        .iter()
                        .map(|key| key.label.to_string())
                        .collect::<Vec<_>>();
                    f.write_str(&render_bzl_cycle(origin, &path, &keys))
                } else if let Some(missing) = error.missing_label(label) {
                    write!(f, "cannot load '{missing}': no such file")
                } else {
                    write!(f, "loading `{load}`: {error}")
                }
            }
            RootPackageLoadErrorInner::ExternalRoute { error, .. } => error.fmt(f),
            RootPackageLoadErrorInner::ExternalInfrastructure { message, .. } => {
                f.write_str(message)
            }
            RootPackageLoadErrorInner::ExternalBzl { load, error, .. } => {
                write!(f, "loading `{load}`: {error}")
            }
            RootPackageLoadErrorInner::Attempt(error) => write!(f, "{error:?}"),
        }
    }
}

enum RootPackageDirectLoad {
    Root(HostRootBzlLabel),
    External {
        apparent_repo: slug_identity_v2::ApparentRepoName,
        label: RepositoryBzlLabel,
    },
}

fn resolve_root_package_direct_load(
    requesting_package: &PackagePath,
    load: &str,
) -> Result<RootPackageDirectLoad, HostLoadLabelError> {
    if !load.starts_with('@') || load.starts_with("@@//") {
        return resolve_host_load_label(requesting_package, load).map(RootPackageDirectLoad::Root);
    }
    if load.starts_with("@@") {
        return Err(HostLoadLabelError::CanonicalExternalRepository {
            load: Arc::from(load),
        });
    }
    let label = ApparentLabel::parse(load).map_err(|message| HostLoadLabelError::Invalid {
        load: Arc::from(load),
        message: Arc::from(message),
    })?;
    if label.repo().is_root() {
        return resolve_host_load_label(requesting_package, load).map(RootPackageDirectLoad::Root);
    }
    let target = RootPackageBzlTarget::parse(label.target().as_str()).map_err(|error| {
        HostLoadLabelError::Target {
            load: Arc::from(load),
            error,
        }
    })?;
    let label = RepositoryBzlLabel::new(label.package().clone(), target).map_err(|error| {
        HostLoadLabelError::Invalid {
            load: Arc::from(load),
            message: Arc::from(error.to_string()),
        }
    })?;
    Ok(RootPackageDirectLoad::External {
        apparent_repo: label_for_root_build_repo(load)?,
        label,
    })
}

fn label_for_root_build_repo(
    load: &str,
) -> Result<slug_identity_v2::ApparentRepoName, HostLoadLabelError> {
    ApparentLabel::parse(load)
        .map_err(|message| HostLoadLabelError::Invalid {
            load: Arc::from(load),
            message: Arc::from(message),
        })
        .map(|label| label.repo().clone())
}

impl std::error::Error for RootPackageLoadError {}

/// DICE identity for loading one root-repository package through Host inputs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RootPackageLoadKey {
    workspace: NormalizedAbsolutePath,
    package: PackagePath,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
#[allow(dead_code)] // Private observed sibling is callerless until a later cutover packet.
#[doc(hidden)]
pub struct RootPackageLoadObservationKey(RootPackageLoadKey);

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
#[allow(dead_code)] // Retained only by the callerless observed key.
#[doc(hidden)]
pub struct ObservedRootPackageLoad {
    result: Arc<Result<LoadedPackage, RootPackageLoadError>>,
    observations: PathObservationEpoch,
}

#[allow(dead_code)]
impl ObservedRootPackageLoad {
    #[doc(hidden)]
    pub fn result(&self) -> &Arc<Result<LoadedPackage, RootPackageLoadError>> {
        &self.result
    }

    #[doc(hidden)]
    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
enum RepositoryPackageLoadErrorInner {
    Source {
        error: RepositoryPackageSourceError,
    },
    SourceCompute {
        canonical_repo: CompactString,
        package: PackagePath,
        message: Arc<str>,
    },
    Encoding {
        path: PathBuf,
    },
    Parse {
        canonical_repo: CompactString,
        package: PackagePath,
        message: Arc<str>,
    },
    #[allow(dead_code)] // Retained for exact typed root-route error compatibility.
    LoadLabel {
        canonical_repo: CompactString,
        package: PackagePath,
        error: ExternalLoadLabelError,
    },
    Bzl {
        origin: Arc<str>,
        raw_load: Arc<str>,
        canonical_label: CanonicalLabel,
        error: Arc<ExternalBzlModuleError>,
    },
    LoadedTargetKind {
        canonical_repo: CompactString,
        package: PackagePath,
        target: Arc<str>,
        kind: Arc<str>,
    },
    LoadedStarlarkRule {
        canonical_repo: CompactString,
        package: PackagePath,
        target: Arc<str>,
        reason: LoadedStarlarkRuleReason,
    },
    GlobSourceRoot {
        canonical_repo: CompactString,
        package: PackagePath,
        build_file: PathBuf,
    },
    Attempt(HostPackageAttemptError),
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
enum LoadedStarlarkRuleReason {
    Visibility,
    Test,
    Executable,
    SchemaValues,
    ReachableLabels(Arc<str>),
    HiddenConfigurationField(Arc<str>),
}

impl fmt::Display for LoadedStarlarkRuleReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Visibility => {
                f.write_str("visibility requires an unsupported external package predicate")
            }
            Self::Test => f.write_str("test rules are deferred"),
            Self::Executable => f.write_str("executable rules are deferred"),
            Self::SchemaValues => f.write_str("schema/value relationship is malformed"),
            Self::ReachableLabels(attribute) => {
                write!(f, "attribute `{attribute}` contains a reachable label")
            }
            Self::HiddenConfigurationField(attribute) => {
                write!(
                    f,
                    "configuration-dependent hidden attribute `{attribute}` is deferred"
                )
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct RepositoryPackageLoadError {
    inner: RepositoryPackageLoadErrorInner,
}

pub(crate) enum RepositoryPackageLoadDiagnostic<'a> {
    Leaf(RepositoryPackageLoadDiagnosticLeaf<'a>),
    AttemptLoading(&'a LoadingError),
    Bzl {
        raw_load: &'a str,
        canonical_label: &'a CanonicalLabel,
        error: &'a ExternalBzlModuleError,
    },
}

pub(crate) struct RepositoryPackageLoadDiagnosticLeaf<'a>(&'a RepositoryPackageLoadErrorInner);

impl RepositoryPackageLoadDiagnosticLeaf<'_> {
    pub(crate) fn write(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        match self.0 {
            RepositoryPackageLoadErrorInner::Source { error } => {
                error.write_registration_diagnostic(out)
            }
            RepositoryPackageLoadErrorInner::SourceCompute {
                canonical_repo,
                package,
                ..
            } => write!(out, "SourceCompute @@{canonical_repo}//{package}"),
            RepositoryPackageLoadErrorInner::Encoding { path } => {
                write!(out, "Encoding {}", path.display())
            }
            RepositoryPackageLoadErrorInner::Parse {
                canonical_repo,
                package,
                ..
            } => write!(out, "Parse @@{canonical_repo}//{package}"),
            RepositoryPackageLoadErrorInner::LoadLabel {
                canonical_repo,
                package,
                ..
            } => write!(out, "LoadLabel @@{canonical_repo}//{package}"),
            RepositoryPackageLoadErrorInner::LoadedTargetKind {
                canonical_repo,
                package,
                target,
                kind,
            } => write!(
                out,
                "LoadedTargetKind @@{canonical_repo}//{package}:{target} kind={kind}"
            ),
            RepositoryPackageLoadErrorInner::LoadedStarlarkRule {
                canonical_repo,
                package,
                target,
                reason,
            } => write!(
                out,
                "LoadedStarlarkRule @@{canonical_repo}//{package}:{target}: {reason}"
            ),
            RepositoryPackageLoadErrorInner::GlobSourceRoot {
                canonical_repo,
                package,
                build_file,
            } => write!(
                out,
                "GlobSourceRoot @@{canonical_repo}//{package} build_file={}",
                build_file.display()
            ),
            RepositoryPackageLoadErrorInner::Attempt(error) => out.write_str(match error {
                HostPackageAttemptError::Loading(_) => "Attempt.Loading",
                HostPackageAttemptError::Glob(_) => "Attempt.Glob",
                HostPackageAttemptError::Input(_) => "Attempt.Input",
                HostPackageAttemptError::Invariant(_) => "Attempt.Invariant",
            }),
            RepositoryPackageLoadErrorInner::Bzl { .. } => {
                unreachable!("Bzl errors have a traversable diagnostic view")
            }
        }
    }
}

impl RepositoryPackageLoadError {
    fn new(inner: RepositoryPackageLoadErrorInner) -> Self {
        Self { inner }
    }

    pub fn is_unsupported_feature(&self) -> bool {
        matches!(
            &self.inner,
            RepositoryPackageLoadErrorInner::Source { error }
                if error.is_unsupported_feature()
        )
    }

    pub(crate) fn registration_diagnostic(&self) -> RepositoryPackageLoadDiagnostic<'_> {
        match &self.inner {
            RepositoryPackageLoadErrorInner::Attempt(HostPackageAttemptError::Loading(error)) => {
                RepositoryPackageLoadDiagnostic::AttemptLoading(error)
            }
            RepositoryPackageLoadErrorInner::Bzl {
                raw_load,
                canonical_label,
                error,
                ..
            } => RepositoryPackageLoadDiagnostic::Bzl {
                raw_load,
                canonical_label,
                error,
            },
            inner => {
                RepositoryPackageLoadDiagnostic::Leaf(RepositoryPackageLoadDiagnosticLeaf(inner))
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn diagnostic_test_attempt_loading(message: impl Into<String>) -> Self {
        Self::new(RepositoryPackageLoadErrorInner::Attempt(
            HostPackageAttemptError::Loading(LoadingError::new(message)),
        ))
    }
}

impl fmt::Display for RepositoryPackageLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.inner {
            RepositoryPackageLoadErrorInner::Source { error } => error.fmt(f),
            RepositoryPackageLoadErrorInner::SourceCompute {
                canonical_repo,
                package,
                message,
            } => write!(
                f,
                "computing external repository BUILD source for @@{canonical_repo}//{package}: {message}"
            ),
            RepositoryPackageLoadErrorInner::Encoding { path } => {
                write!(
                    f,
                    "external repository BUILD file is not UTF-8: {}",
                    path.display()
                )
            }
            RepositoryPackageLoadErrorInner::Parse {
                canonical_repo,
                package,
                message,
            } => write!(
                f,
                "parsing BUILD file for @@{canonical_repo}//{package}: {message}"
            ),
            RepositoryPackageLoadErrorInner::LoadLabel {
                canonical_repo,
                package,
                error,
            } => write!(
                f,
                "resolving a load in @@{canonical_repo}//{package}: {error}"
            ),
            RepositoryPackageLoadErrorInner::Bzl {
                origin,
                raw_load,
                canonical_label: _,
                error,
            } => {
                if let Some(cycle) = error.cycle() {
                    let path = cycle
                        .path
                        .iter()
                        .map(|key| key.canonical_label().to_string())
                        .collect::<Vec<_>>();
                    let keys = cycle
                        .keys
                        .iter()
                        .map(|key| key.canonical_label().to_string())
                        .collect::<Vec<_>>();
                    f.write_str(&render_bzl_cycle(origin, &path, &keys))
                } else if let Some(missing) = error.missing_label() {
                    write!(f, "cannot load '{missing}': no such file")
                } else {
                    write!(f, "loading `{raw_load}`: {error}")
                }
            }
            RepositoryPackageLoadErrorInner::LoadedTargetKind {
                canonical_repo,
                package,
                target,
                kind,
            } => write!(
                f,
                "loaded external package @@{canonical_repo}//{package} produced unsupported target `{target}` of kind {kind}"
            ),
            RepositoryPackageLoadErrorInner::LoadedStarlarkRule {
                canonical_repo,
                package,
                target,
                reason,
            } => write!(
                f,
                "loaded external Starlark rule @@{canonical_repo}//{package}:{target} is deferred: {reason}"
            ),
            RepositoryPackageLoadErrorInner::GlobSourceRoot {
                canonical_repo,
                package,
                build_file,
            } => write!(
                f,
                "external repository BUILD source does not identify the materialized root for @@{canonical_repo}//{package}: {}",
                build_file.display()
            ),
            RepositoryPackageLoadErrorInner::Attempt(error) => write!(f, "{error:?}"),
        }
    }
}

impl std::error::Error for RepositoryPackageLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.inner {
            RepositoryPackageLoadErrorInner::Source { error } => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) struct RepositoryPackageInventoryKey {
    route: HostRepositorySourceRoute,
    package: PackagePath,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct RepositoryPackageInventoryObservationKey(RepositoryPackageInventoryKey);

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) struct ObservedRepositoryPackageInventory {
    result: Arc<Result<LoadedPackage, RepositoryPackageLoadError>>,
    observations: PathObservationEpoch,
}

impl ObservedRepositoryPackageInventory {
    pub(crate) fn result(&self) -> &Arc<Result<LoadedPackage, RepositoryPackageLoadError>> {
        &self.result
    }

    pub(crate) fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative)]
enum RepositoryPackageProjection {
    Source,
    UnconfiguredQuery,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RepositoryPackageLoadKey {
    inventory: RepositoryPackageInventoryKey,
    projection: RepositoryPackageProjection,
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RepositoryPackageLoadObservationKey(RepositoryPackageLoadKey);

impl RepositoryPackageLoadObservationKey {
    pub fn new(route: RootRepositoryRoute, package: PackagePath) -> Self {
        Self(RepositoryPackageLoadKey::new(route, package))
    }

    pub fn new_canonical(
        input: slug_bzlmod_v2::HostCanonicalRepositorySourceInput,
        package: PackagePath,
    ) -> Self {
        Self(RepositoryPackageLoadKey::new_canonical(input, package))
    }

    #[doc(hidden)]
    pub fn for_unconfigured_query(route: HostRepositorySourceRoute, package: PackagePath) -> Self {
        Self(RepositoryPackageLoadKey::for_unconfigured_query(
            route, package,
        ))
    }
}

impl fmt::Display for RepositoryPackageLoadObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ObservedRepositoryPackageLoad {
    result: Arc<Result<LoadedPackage, RepositoryPackageLoadError>>,
    observations: PathObservationEpoch,
}

impl ObservedRepositoryPackageLoad {
    pub fn result(&self) -> &Arc<Result<LoadedPackage, RepositoryPackageLoadError>> {
        &self.result
    }

    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

impl RepositoryPackageLoadKey {
    pub fn new(route: RootRepositoryRoute, package: PackagePath) -> Self {
        Self {
            inventory: RepositoryPackageInventoryKey::new(
                HostRepositorySourceRoute::root(route),
                package,
            ),
            projection: RepositoryPackageProjection::Source,
        }
    }

    pub fn new_canonical(
        input: slug_bzlmod_v2::HostCanonicalRepositorySourceInput,
        package: PackagePath,
    ) -> Self {
        Self {
            inventory: RepositoryPackageInventoryKey::new(
                HostRepositorySourceRoute::canonical(input),
                package,
            ),
            projection: RepositoryPackageProjection::Source,
        }
    }

    #[doc(hidden)]
    pub fn for_unconfigured_query(route: HostRepositorySourceRoute, package: PackagePath) -> Self {
        Self {
            inventory: RepositoryPackageInventoryKey::new(route, package),
            projection: RepositoryPackageProjection::UnconfiguredQuery,
        }
    }
}

impl RepositoryPackageInventoryKey {
    pub(crate) fn new(route: HostRepositorySourceRoute, package: PackagePath) -> Self {
        Self { route, package }
    }
}

impl RepositoryPackageInventoryObservationKey {
    pub(crate) fn new(route: HostRepositorySourceRoute, package: PackagePath) -> Self {
        Self(RepositoryPackageInventoryKey::new(route, package))
    }
}

impl std::hash::Hash for RepositoryPackageInventoryKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.route.hash(state);
        self.package.hash(state);
    }
}

impl fmt::Display for RepositoryPackageLoadKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "repository-package-load:{}//{}",
            self.inventory.route.canonical_repo(),
            self.inventory.package
        )
    }
}

impl fmt::Display for RepositoryPackageInventoryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "repository-package-inventory:{}//{}",
            self.route.canonical_repo(),
            self.package
        )
    }
}

impl fmt::Display for RepositoryPackageInventoryObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

impl RootPackageLoadKey {
    pub fn new(workspace: NormalizedAbsolutePath, package: PackagePath) -> Self {
        Self { workspace, package }
    }
}

#[allow(dead_code)]
impl RootPackageLoadObservationKey {
    #[doc(hidden)]
    pub fn new(workspace: NormalizedAbsolutePath, package: PackagePath) -> Self {
        Self(RootPackageLoadKey::new(workspace, package))
    }
}

impl fmt::Display for RootPackageLoadKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "host-package-load:{}//{}", self.workspace, self.package)
    }
}

impl fmt::Display for RootPackageLoadObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

#[track_caller]
fn host_dice_invariant<T, E: fmt::Debug>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|error| panic!("Host loading DICE invariant failed: {error:?}"))
}

type HostBzlModuleCarrier = Arc<Result<FrozenBzlModule, HostBzlModuleError>>;
type HostBzlModuleProjection = (HostBzlModuleCarrier, PathObservationEpoch);
type HostBzlModuleDriverOutcome =
    SourcePreparationOutcome<Result<HostBzlModuleProjection, ObservedPathFrontierError>>;

#[derive(Clone, Copy)]
enum HostBzlModuleMode {
    Legacy,
    Observed,
}

#[cfg(test)]
struct ForceHostBzlFreezeFailure;

fn host_bzl_complete(
    result: Result<FrozenBzlModule, HostBzlModuleError>,
    observations: PathObservationEpoch,
) -> HostBzlModuleDriverOutcome {
    SourcePreparationOutcome::Complete(Ok((Arc::new(result), observations)))
}

fn union_host_observations(
    left: &PathObservationEpoch,
    right: &PathObservationEpoch,
) -> Result<PathObservationEpoch, ObservedPathFrontierError> {
    let result = left
        .try_union(right)
        .map_err(ObservedPathFrontierError::from);
    #[cfg(feature = "native-probe-observer")]
    crate::observation_union_probe::record(
        crate::observation_union_probe::Helper::HostBzl,
        left.observations().len(),
        right.observations().len(),
        result
            .as_ref()
            .ok()
            .map(|epoch| crate::observation_union_probe::Returned {
                rows: epoch.observations().len(),
                reused_left: std::ptr::eq(epoch.observations(), left.observations()),
                reused_right: std::ptr::eq(epoch.observations(), right.observations()),
            }),
    );
    result
}

async fn complete_observed_host_bzl_cycle(
    ctx: &mut DiceComputations<'_>,
    current: &HostBzlCycleIdentity,
    cycle: &HostBzlLoadCycle,
    mut observations: PathObservationEpoch,
) -> HostBzlModuleDriverOutcome {
    if !cycle.keys.is_empty() {
        let current_index = cycle
            .keys
            .iter()
            .position(|identity| identity == current)
            .expect("detected Host bzl cycle contains the current observed module");
        for offset in 1..cycle.keys.len() {
            let identity = &cycle.keys[(current_index + offset) % cycle.keys.len()];
            let source = match host_dice_invariant(ctx.compute(&identity.source_key()).await) {
                SourcePreparationOutcome::Need(need) => {
                    // The source observation already makes this attempt transient.
                    return SourcePreparationOutcome::Need(need);
                }
                SourcePreparationOutcome::Complete(Err(error)) => {
                    let _unused = ctx.compute(&BzlLoadCyclePoisonKey).await;
                    return SourcePreparationOutcome::Complete(Err(error));
                }
                SourcePreparationOutcome::Complete(Ok(source)) => source,
            };
            observations = match union_host_observations(&observations, source.observations()) {
                Ok(observations) => observations,
                Err(error) => {
                    let _unused = ctx.compute(&BzlLoadCyclePoisonKey).await;
                    return SourcePreparationOutcome::Complete(Err(error));
                }
            };
            if let Err(error) = source.result() {
                let _unused = ctx.compute(&BzlLoadCyclePoisonKey).await;
                return host_bzl_complete(
                    Err(HostBzlModuleError::Source(error.clone())),
                    observations,
                );
            }
        }
    }
    if cycle.has_build_sources() {
        let _unused = ctx.compute(&ObservedHostBzlCyclePoisonKey).await;
    } else {
        let _unused = ctx.compute(&BzlLoadCyclePoisonKey).await;
    }
    host_bzl_complete(Err(HostBzlModuleError::Cycle(cycle.clone())), observations)
}

fn successful_host_bzl_module(carrier: &HostBzlModuleCarrier) -> &FrozenBzlModule {
    carrier
        .as_ref()
        .as_ref()
        .expect("Host scratch contains only checked successful carriers")
}

mod root_bzl_mapping;
pub(crate) mod semantic_evaluation;

struct HostBzlChildBreak(HostBzlModuleDriverOutcome);

impl crate::path_need_lookahead::PathNeedBreak for HostBzlChildBreak {
    fn into_need(self) -> Result<SourcePreparationNeeds, Self> {
        match self.0 {
            SourcePreparationOutcome::Need(need) => Ok(need),
            other => Err(Self(other)),
        }
    }

    fn from_need(need: SourcePreparationNeeds) -> Self {
        Self(SourcePreparationOutcome::Need(need))
    }
}

async fn compute_host_bzl_direct_load(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    label: &HostRootBzlLabel,
    context: BzlModuleContext,
    mode: HostBzlModuleMode,
    load: &str,
    observations: &mut PathObservationEpoch,
) -> Result<HostBzlModuleCarrier, HostBzlChildBreak> {
    let child_label = resolve_host_load_label(&label.package, load).map_err(|error| {
        HostBzlChildBreak(host_bzl_complete(
            Err(HostBzlModuleError::LoadLabel {
                source: label.clone(),
                error,
            }),
            observations.dupe(),
        ))
    })?;
    let guard = host_dice_invariant(ctx.cycle_guard::<HostBzlLoadCycleGuard>())
        .expect("Host bzl loading requires the request cycle detector");
    let child = match mode {
        HostBzlModuleMode::Legacy => {
            let child =
                HostBzlModuleEvalKey::with_context(workspace.dupe(), child_label.clone(), context);
            match guard.guard_this(ctx.compute(&child)).await {
                Ok(result) => host_dice_invariant(result)
                    .map(|value| Ok((value, PathObservationEpoch::empty()))),
                Err(cycle) => {
                    let _unused = ctx.compute(&BzlLoadCyclePoisonKey).await;
                    return Err(HostBzlChildBreak(host_bzl_complete(
                        Err(HostBzlModuleError::Cycle(cycle)),
                        observations.dupe(),
                    )));
                }
            }
        }
        HostBzlModuleMode::Observed => {
            let child = HostBzlModuleObservationKey::with_context(
                workspace.dupe(),
                child_label.clone(),
                context,
            );
            match guard.guard_this(ctx.compute(&child)).await {
                Ok(result) => host_dice_invariant(result).map(|observed| {
                    observed.map(|value| (value.result.dupe(), value.observations().dupe()))
                }),
                Err(cycle) => {
                    let outcome = complete_observed_host_bzl_cycle(
                        ctx,
                        &HostBzlCycleIdentity {
                            workspace: workspace.dupe(),
                            label: label.clone(),
                            context,
                        },
                        &cycle,
                        observations.dupe(),
                    )
                    .await;
                    return Err(HostBzlChildBreak(outcome));
                }
            }
        }
    };
    let (child, incoming) = match child {
        SourcePreparationOutcome::Need(need) => {
            return Err(HostBzlChildBreak(SourcePreparationOutcome::Need(need)));
        }
        SourcePreparationOutcome::Complete(Err(error)) => {
            return Err(HostBzlChildBreak(SourcePreparationOutcome::Complete(Err(error))));
        }
        SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    match mode {
        HostBzlModuleMode::Legacy => debug_assert!(incoming.observations().is_empty()),
        HostBzlModuleMode::Observed => {
            *observations = union_host_observations(observations, &incoming)
                .map_err(|error| HostBzlChildBreak(SourcePreparationOutcome::Complete(Err(error))))?;
        }
    }
    if let Err(error) = child.as_ref() {
        return Err(HostBzlChildBreak(host_bzl_complete(
            Err(HostBzlModuleError::Child {
                load: Arc::from(load),
                label: child_label,
                error: Arc::new(error.clone()),
            }),
            observations.dupe(),
        )));
    }
    // Only checked successful immutable carriers enter evaluation scratch.
    Ok(child)
}

async fn compute_host_bzl_module(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    label: &HostRootBzlLabel,
    context: BzlModuleContext,
    mode: HostBzlModuleMode,
    capture_events: bool,
    event_batch: &mut Option<LoadingEventBatch>,
) -> HostBzlModuleDriverOutcome {
    let source = match mode {
        HostBzlModuleMode::Legacy => match host_dice_invariant(
            ctx.compute(&RootPackageSourceKey::for_bzl(
                workspace.dupe(),
                label.package.clone(),
                label.target.dupe(),
            ))
            .await,
        ) {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(result) => SourcePreparationOutcome::Complete(Ok((
                result.as_ref().clone(),
                PathObservationEpoch::empty(),
            ))),
        },
        HostBzlModuleMode::Observed => match host_dice_invariant(
            ctx.compute(&RootPackageSourceObservationKey::for_bzl(
                workspace.dupe(),
                label.package.clone(),
                label.target.dupe(),
            ))
            .await,
        ) {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => {
                SourcePreparationOutcome::Complete(Err(error))
            }
            SourcePreparationOutcome::Complete(Ok(source)) => SourcePreparationOutcome::Complete(
                Ok((source.result().clone(), source.observations().dupe())),
            ),
        },
    };
    let (source, observations) = match source {
        SourcePreparationOutcome::Need(need) => return SourcePreparationOutcome::Need(need),
        SourcePreparationOutcome::Complete(Err(error)) => {
            return SourcePreparationOutcome::Complete(Err(error));
        }
        SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    let source = match source {
        Ok(source) => source,
        Err(error) => {
            return host_bzl_complete(Err(HostBzlModuleError::Source(error)), observations);
        }
    };
    let source_text = match host_source_text(&source) {
        Ok(source) => source,
        Err(error) => {
            return host_bzl_complete(Err(HostBzlModuleError::Input(error)), observations);
        }
    };
    let source_name = match host_source_name(&source) {
        Ok(name) => name,
        Err(error) => {
            return host_bzl_complete(Err(HostBzlModuleError::Input(error)), observations);
        }
    };
    let ast = match AstModule::parse_with_string_encoding(
        &source_name,
        source_text.to_owned(),
        &Dialect::Bazel,
        StringEncoding::BazelInternal,
    ) {
        Ok(ast) => ast,
        Err(error) => {
            return host_bzl_complete(
                Err(HostBzlModuleError::Parse {
                    label: label.clone(),
                    message: Arc::from(error.to_string()),
                }),
                observations,
            );
        }
    };
    let loads = ast
        .loads()
        .into_iter()
        .map(|load| load.module_id.to_owned())
        .collect::<Vec<_>>();
    let mut loaded_modules = Vec::with_capacity(loads.len());
    let mut observations = observations;
    let mut lookahead = (matches!(mode, HostBzlModuleMode::Observed) && capture_events)
        .then(crate::path_need_lookahead::HomogeneousPathLookahead::new);
    for load in &loads {
        if lookahead.as_ref().is_some_and(|window| !window.can_inspect_next()) {
            break;
        }
        let result =
            compute_host_bzl_direct_load(ctx, workspace, label, context, mode, load, &mut observations)
                .await
                .map(|child| loaded_modules.push((load.as_str(), child)));
        if let Some(window) = &mut lookahead {
            let observation = window.observe(ctx, result);
            #[cfg(test)]
            crate::path_need_lookahead::assert_observer_layout(&observation);
            if let ControlFlow::Break(HostBzlChildBreak(outcome)) = observation.await {
                return outcome;
            }
        } else if let Err(HostBzlChildBreak(outcome)) = result {
            return outcome;
        }
    }
    if let Some(window) = lookahead
        && let Err(HostBzlChildBreak(outcome)) = window.finish::<HostBzlChildBreak>()
    {
        return outcome;
    }

    // Build-context functions retain the same tracked root mapping as BUILD
    // evaluation. Bzlmod definition loading precedes the selected module graph;
    // it must not depend on that graph while constructing repository mappings.
    let repository_mapping = match context {
        BzlModuleContext::Build => {
            match root_bzl_mapping::load(ctx, workspace, mode, &mut observations).await {
                Ok(mapping) => mapping,
                Err(terminal) => return terminal,
            }
        }
        BzlModuleContext::Bzlmod => Arc::from([]),
    };
    // The AST above is the synopsis required for source-first child loading.
    // The actual evaluation parse belongs to the immutable semantic owner.
    drop(ast);
    let identity = BzlModuleIdentity {
        label: label.canonical_label(),
        source: slug_build_api_v2::ModuleSourceOrigin::Workspace(
            source.logical_path().as_path().to_path_buf(),
        ),
        repository_mapping,
    };
    if let Err(error) = validate_module_bzl_load_visibilities(
        identity.label.package(),
        loaded_modules
            .iter()
            .map(|(_, child)| successful_host_bzl_module(child)),
    ) {
        return host_bzl_complete(
            Err(HostBzlModuleError::Evaluation(LoadingError::new(
                error.to_string(),
            ))),
            observations,
        );
    }
    let environment = match semantic_evaluation::environment::load(
        ctx,
        workspace,
        context,
        matches!(mode, HostBzlModuleMode::Observed),
        &mut observations,
    )
    .await
    {
        SourcePreparationOutcome::Need(need) => return SourcePreparationOutcome::Need(need),
        SourcePreparationOutcome::Complete(Ok(value)) => value,
        SourcePreparationOutcome::Complete(Err(
            semantic_evaluation::environment::EnvironmentFailure::Path(error),
        )) => return SourcePreparationOutcome::Complete(Err(error)),
        SourcePreparationOutcome::Complete(Err(
            semantic_evaluation::environment::EnvironmentFailure::Message(error),
        )) => {
            // Preparation can fail on caller-dependent physical/work admission.
            let _ = ctx.compute(&BzlLoadCyclePoisonKey).await;
            return host_bzl_complete(
                Err(HostBzlModuleError::Evaluation(LoadingError::new(error))),
                observations,
            );
        }
    };
    let key = match semantic_evaluation::prepare(
        &identity,
        &source_name,
        source.bytes(),
        context,
        &environment,
        loaded_modules
            .iter()
            .map(|(raw, child)| (*raw, successful_host_bzl_module(child))),
    ) {
        Ok(key) => key,
        Err(error) => {
            // The existing always-transient dependency also prevents physical
            // pre-copy admission failures from becoming cached semantic facts.
            let _ = ctx.compute(&BzlLoadCyclePoisonKey).await;
            return host_bzl_complete(
                Err(HostBzlModuleError::Evaluation(LoadingError::new(error))),
                observations,
            );
        }
    };
    let semantic = host_dice_invariant(ctx.compute(&key).await);
    if capture_events {
        *event_batch = semantic.captured_loading_events();
    }
    let result = semantic.result().cloned().map_err(|error| {
        use semantic_evaluation::SemanticBzlEvaluationError as Error;
        match error {
            Error::Parse(message) => HostBzlModuleError::Parse {
                label: label.clone(),
                message: message.clone(),
            },
            Error::Freeze(message) => HostBzlModuleError::Freeze {
                label: label.clone(),
                message: message.clone(),
            },
            Error::Evaluation(message) | Error::Resource(message) => {
                HostBzlModuleError::Evaluation(LoadingError::new(message.to_string()))
            }
        }
    });
    #[cfg(test)]
    if result.is_ok()
        && ctx
            .per_transaction_data()
            .data
            .get::<ForceHostBzlFreezeFailure>()
            .is_ok()
    {
        return host_bzl_complete(
            Err(HostBzlModuleError::Freeze {
                label: label.clone(),
                message: Arc::from("forced test freeze failure"),
            }),
            observations,
        );
    }
    host_bzl_complete(result, observations)
}

fn stores_host_bzl_event_batch(value: &HostBzlModuleDriverOutcome) -> bool {
    matches!(value, SourcePreparationOutcome::Complete(Ok(_)))
}

#[async_trait]
impl Key for HostBzlModuleEvalKey {
    type Value = SourcePreparationOutcome<HostBzlModuleCarrier>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = compute_host_bzl_module(
            ctx,
            &self.workspace,
            &self.label,
            self.context,
            HostBzlModuleMode::Legacy,
            capture_events,
            &mut event_batch,
        )
        .await;
        if capture_events && stores_host_bzl_event_batch(&value) {
            store_loading_event_batch(ctx, event_batch);
        }
        match value {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                debug_assert!(observations.observations().is_empty());
                SourcePreparationOutcome::Complete(result)
            }
            SourcePreparationOutcome::Complete(Err(error)) => {
                panic!("legacy Host bzl module produced frontier error: {error}")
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

#[async_trait]
impl Key for HostBzlModuleObservationKey {
    type Value = SourcePreparationOutcome<Result<ObservedHostBzlModule, ObservedPathFrontierError>>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = compute_host_bzl_module(
            ctx,
            &self.workspace,
            &self.label,
            self.context,
            HostBzlModuleMode::Observed,
            capture_events,
            &mut event_batch,
        )
        .await;
        if capture_events && stores_host_bzl_event_batch(&value) {
            store_loading_event_batch(ctx, event_batch);
        }
        match value {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => {
                SourcePreparationOutcome::Complete(Err(error))
            }
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                SourcePreparationOutcome::Complete(Ok(ObservedHostBzlModule {
                    result,
                    observations,
                }))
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

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
#[allow(dead_code)] // Callerless owner; activated only by a future extension evaluator.
pub(crate) struct HostLoadedModuleExtensionDefinition {
    request: HostSelectedExtensionDefinitionLoadRequest,
    pub(crate) manifest: BzlLoadManifest,
    pub(crate) definition: ModuleExtensionDefinitionProjection,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
#[allow(dead_code)] // Callerless owner; activated only by a future extension evaluator.
pub(crate) struct HostLoadedModuleExtensionDefinitions {
    requests: Arc<HostSelectedExtensionDefinitionLoadRequests>,
    pub(crate) definitions: Arc<[HostLoadedModuleExtensionDefinition]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
#[allow(dead_code)] // Callerless owner; activated only by a future extension evaluator.
pub(crate) enum HostLoadedModuleExtensionDefinitionsError {
    Requests(HostSelectedExtensionDefinitionLoadRequestsError),
    RequestsCompute(CompactString),
    Request {
        requests: Arc<HostSelectedExtensionDefinitionLoadRequests>,
        request: HostSelectedExtensionDefinitionLoadRequest,
        error: HostLoadedModuleExtensionDefinitionError,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum HostLoadedModuleExtensionDefinitionError {
    Label {
        label: CanonicalLabel,
        message: CompactString,
    },
    Bzl {
        label: CanonicalLabel,
        error: HostBzlModuleError,
    },
    SelectedBzl {
        label: CanonicalLabel,
        error: ExternalBzlModuleError,
    },
    Export {
        label: CanonicalLabel,
        name: CompactString,
        message: CompactString,
    },
    WrongKind {
        label: CanonicalLabel,
        name: CompactString,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum DefinitionBzlModuleCarrier {
    Root(HostBzlModuleCarrier),
    Selected(ExternalBzlModuleCarrier),
}

impl fmt::Display for HostLoadedModuleExtensionDefinitionsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for HostLoadedModuleExtensionDefinitionsError {}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
#[allow(dead_code)] // Callerless owner; activated only by a future extension evaluator.
pub(crate) struct HostLoadedModuleExtensionDefinitionsKey {
    workspace: NormalizedAbsolutePath,
    scope: HostModuleExtensionUsageScope,
}

impl HostLoadedModuleExtensionDefinitionsKey {
    #[allow(dead_code)]
    pub(crate) fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self::new_with_scope(workspace, HostModuleExtensionUsageScope::AllSelected)
    }

    pub(crate) fn new_with_scope(
        workspace: NormalizedAbsolutePath,
        scope: HostModuleExtensionUsageScope,
    ) -> Self {
        Self { workspace, scope }
    }
}

impl fmt::Display for HostLoadedModuleExtensionDefinitionsKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "host-loaded-module-extension-definitions:{}{}",
            self.workspace, self.scope
        )
    }
}

#[allow(dead_code)]
type HostLoadedModuleExtensionDefinitionsOutcome = SourcePreparationOutcome<
    Arc<Result<HostLoadedModuleExtensionDefinitions, HostLoadedModuleExtensionDefinitionsError>>,
>;

#[async_trait]
impl Key for HostLoadedModuleExtensionDefinitionsKey {
    type Value = HostLoadedModuleExtensionDefinitionsOutcome;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        project_legacy_loaded_extension_definitions(
            drive_loaded_extension_definitions(
                ctx,
                self,
                LoadedModuleExtensionDefinitionsMode::Legacy,
            )
            .await,
        )
    }
    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
#[allow(dead_code)] // Private observed sibling; a later packet owns consumer activation.
struct HostLoadedModuleExtensionDefinitionsObservationKey(HostLoadedModuleExtensionDefinitionsKey);

impl HostLoadedModuleExtensionDefinitionsObservationKey {
    fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self::new_with_scope(workspace, HostModuleExtensionUsageScope::AllSelected)
    }

    fn new_with_scope(
        workspace: NormalizedAbsolutePath,
        scope: HostModuleExtensionUsageScope,
    ) -> Self {
        Self(HostLoadedModuleExtensionDefinitionsKey::new_with_scope(
            workspace, scope,
        ))
    }
}

impl fmt::Display for HostLoadedModuleExtensionDefinitionsObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
#[allow(dead_code)] // Retained only by the callerless observed sibling.
struct ObservedHostLoadedModuleExtensionDefinitions {
    result: Arc<
        Result<HostLoadedModuleExtensionDefinitions, HostLoadedModuleExtensionDefinitionsError>,
    >,
    observations: PathObservationEpoch,
}

impl ObservedHostLoadedModuleExtensionDefinitions {
    fn result(
        &self,
    ) -> &Arc<Result<HostLoadedModuleExtensionDefinitions, HostLoadedModuleExtensionDefinitionsError>>
    {
        &self.result
    }

    fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative, Dupe)]
enum LoadedModuleExtensionDefinitionsObservationStage {
    Bzl,
    Merge,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
enum LoadedModuleExtensionDefinitionsObservationError {
    Requests(HostSelectedExtensionDefinitionLoadRequestsObservationError),
    Request {
        requests: Arc<HostSelectedExtensionDefinitionLoadRequests>,
        request: HostSelectedExtensionDefinitionLoadRequest,
        stage: LoadedModuleExtensionDefinitionsObservationStage,
        error: ObservedPathFrontierError,
    },
}

impl Dupe for LoadedModuleExtensionDefinitionsObservationError {}

type LoadedModuleExtensionDefinitionsResult =
    Arc<Result<HostLoadedModuleExtensionDefinitions, HostLoadedModuleExtensionDefinitionsError>>;
type LoadedModuleExtensionDefinitionsDriverOutcome = SourcePreparationOutcome<
    Result<
        (LoadedModuleExtensionDefinitionsResult, PathObservationEpoch),
        LoadedModuleExtensionDefinitionsObservationError,
    >,
>;

#[derive(Clone, Copy)]
enum LoadedModuleExtensionDefinitionsMode {
    Legacy,
    Observed,
}

fn loaded_extension_definitions_driver_complete(
    value: Result<HostLoadedModuleExtensionDefinitions, HostLoadedModuleExtensionDefinitionsError>,
    observations: PathObservationEpoch,
) -> LoadedModuleExtensionDefinitionsDriverOutcome {
    SourcePreparationOutcome::Complete(Ok((Arc::new(value), observations)))
}

async fn loaded_extension_definition_requests(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    scope: HostModuleExtensionUsageScope,
    mode: LoadedModuleExtensionDefinitionsMode,
) -> Result<
    (
        Arc<
            Result<
                HostSelectedExtensionDefinitionLoadRequests,
                HostSelectedExtensionDefinitionLoadRequestsError,
            >,
        >,
        PathObservationEpoch,
    ),
    LoadedModuleExtensionDefinitionsDriverOutcome,
> {
    match mode {
        LoadedModuleExtensionDefinitionsMode::Legacy => match ctx
            .compute(
                &HostSelectedExtensionDefinitionLoadRequestsKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                ),
            )
            .await
        {
            Err(error) => Err(loaded_extension_definitions_driver_complete(
                Err(HostLoadedModuleExtensionDefinitionsError::RequestsCompute(
                    error.to_string().into(),
                )),
                PathObservationEpoch::empty(),
            )),
            Ok(SourcePreparationOutcome::Need(need)) => Err(SourcePreparationOutcome::Need(need)),
            Ok(SourcePreparationOutcome::Complete(result)) => {
                Ok((result, PathObservationEpoch::empty()))
            }
        },
        LoadedModuleExtensionDefinitionsMode::Observed => match ctx
            .compute(
                &HostSelectedExtensionDefinitionLoadRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                ),
            )
            .await
        {
            Err(error) => Err(loaded_extension_definitions_driver_complete(
                Err(HostLoadedModuleExtensionDefinitionsError::RequestsCompute(
                    error.to_string().into(),
                )),
                PathObservationEpoch::empty(),
            )),
            Ok(SourcePreparationOutcome::Need(need)) => Err(SourcePreparationOutcome::Need(need)),
            Ok(SourcePreparationOutcome::Complete(Err(error))) => {
                Err(SourcePreparationOutcome::Complete(Err(
                    LoadedModuleExtensionDefinitionsObservationError::Requests(error),
                )))
            }
            Ok(SourcePreparationOutcome::Complete(Ok(observed))) => {
                Ok((observed.result().dupe(), observed.observations().dupe()))
            }
        },
    }
}

/// Root is the only definition source that may select workspace evaluation.
pub(crate) fn selected_extension_definition_route(
    workspace: NormalizedAbsolutePath,
    source: &HostSelectedExtensionDefinitionSource,
) -> Result<Option<RootRepositoryRoute>, &'static str> {
    match source {
        HostSelectedExtensionDefinitionSource::Root => Ok(None),
        source => RootRepositoryRoute::for_selected_extension_definition(workspace, source)
            .map(Some)
            .ok_or("selected extension definition source has no supported external route"),
    }
}

async fn loaded_extension_definition_bzl(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    request: &HostSelectedExtensionDefinitionLoadRequest,
    target: RootPackageBzlTarget,
    mode: LoadedModuleExtensionDefinitionsMode,
) -> Result<
    (DefinitionBzlModuleCarrier, PathObservationEpoch),
    SourcePreparationOutcome<ObservedPathFrontierError>,
> {
    let root_label =
        HostRootBzlLabel::new(request.parts().0.package().package().clone(), target.dupe());
    let selected_label =
        RepositoryBzlLabel::new(request.parts().0.package().package().clone(), target)
            .expect("the definition target was parsed before selected-source dispatch");
    let selected_route =
        match selected_extension_definition_route(workspace.dupe(), request.source()) {
            Ok(route) => route,
            Err(message) => {
                return Ok((
                    DefinitionBzlModuleCarrier::Selected(Arc::new(Err(
                        ExternalBzlModuleError::SourceCompute {
                            label: request.parts().0.clone(),
                            message: Arc::from(message),
                        },
                    ))),
                    PathObservationEpoch::empty(),
                ));
            }
        };
    match (mode, selected_route) {
        (LoadedModuleExtensionDefinitionsMode::Legacy, None) => {
            match host_dice_invariant(
                ctx.compute(&HostBzlModuleEvalKey::new_bzlmod(
                    workspace.dupe(),
                    root_label,
                ))
                .await,
            ) {
                SourcePreparationOutcome::Need(need) => Err(SourcePreparationOutcome::Need(need)),
                SourcePreparationOutcome::Complete(result) => Ok((
                    DefinitionBzlModuleCarrier::Root(result),
                    PathObservationEpoch::empty(),
                )),
            }
        }
        (LoadedModuleExtensionDefinitionsMode::Observed, None) => {
            match host_dice_invariant(
                ctx.compute(&HostBzlModuleObservationKey::new_bzlmod(
                    workspace.dupe(),
                    root_label,
                ))
                .await,
            ) {
                SourcePreparationOutcome::Need(need) => Err(SourcePreparationOutcome::Need(need)),
                SourcePreparationOutcome::Complete(Err(error)) => {
                    Err(SourcePreparationOutcome::Complete(error))
                }
                SourcePreparationOutcome::Complete(Ok(observed)) => Ok((
                    DefinitionBzlModuleCarrier::Root(observed.result.dupe()),
                    observed.observations().dupe(),
                )),
            }
        }
        (LoadedModuleExtensionDefinitionsMode::Legacy, Some(route)) => match ctx
            .compute(&ExternalBzlModuleEvalKey::new_bzlmod(
                route,
                selected_label.clone(),
            ))
            .await
        {
            Ok(SourcePreparationOutcome::Need(need)) => Err(SourcePreparationOutcome::Need(need)),
            Ok(SourcePreparationOutcome::Complete(result)) => Ok((
                DefinitionBzlModuleCarrier::Selected(result),
                PathObservationEpoch::empty(),
            )),
            Err(error) => Ok((
                DefinitionBzlModuleCarrier::Selected(Arc::new(Err(
                    ExternalBzlModuleError::SourceCompute {
                        label: request.parts().0.clone(),
                        message: Arc::from(error.to_string()),
                    },
                ))),
                PathObservationEpoch::empty(),
            )),
        },
        (LoadedModuleExtensionDefinitionsMode::Observed, Some(route)) => match ctx
            .compute(&ExternalBzlModuleObservationKey::new_bzlmod(
                route,
                selected_label,
            ))
            .await
        {
            Ok(SourcePreparationOutcome::Need(need)) => Err(SourcePreparationOutcome::Need(need)),
            Ok(SourcePreparationOutcome::Complete(Err(error))) => {
                Err(SourcePreparationOutcome::Complete(error))
            }
            Ok(SourcePreparationOutcome::Complete(Ok(observed))) => Ok((
                DefinitionBzlModuleCarrier::Selected(observed.result().dupe()),
                observed.observations().dupe(),
            )),
            Err(error) => Ok((
                DefinitionBzlModuleCarrier::Selected(Arc::new(Err(
                    ExternalBzlModuleError::SourceCompute {
                        label: request.parts().0.clone(),
                        message: Arc::from(error.to_string()),
                    },
                ))),
                PathObservationEpoch::empty(),
            )),
        },
    }
}

fn finish_loaded_extension_definition_observed_child(
    requests: &Arc<HostSelectedExtensionDefinitionLoadRequests>,
    request: &HostSelectedExtensionDefinitionLoadRequest,
    current: PathObservationEpoch,
    child: SourcePreparationOutcome<
        Result<(DefinitionBzlModuleCarrier, PathObservationEpoch), ObservedPathFrontierError>,
    >,
) -> Result<
    (DefinitionBzlModuleCarrier, PathObservationEpoch),
    LoadedModuleExtensionDefinitionsDriverOutcome,
> {
    let (carrier, incoming) = match child {
        SourcePreparationOutcome::Need(need) => return Err(SourcePreparationOutcome::Need(need)),
        SourcePreparationOutcome::Complete(Err(error)) => {
            return Err(SourcePreparationOutcome::Complete(Err(
                LoadedModuleExtensionDefinitionsObservationError::Request {
                    requests: requests.dupe(),
                    request: request.clone(),
                    stage: LoadedModuleExtensionDefinitionsObservationStage::Bzl,
                    error,
                },
            )));
        }
        SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    let observations = union_host_observations(&current, &incoming).map_err(|error| {
        SourcePreparationOutcome::Complete(Err(
            LoadedModuleExtensionDefinitionsObservationError::Request {
                requests: requests.dupe(),
                request: request.clone(),
                stage: LoadedModuleExtensionDefinitionsObservationStage::Merge,
                error,
            },
        ))
    })?;
    Ok((carrier, observations))
}

async fn drive_loaded_extension_definitions(
    ctx: &mut DiceComputations<'_>,
    key: &HostLoadedModuleExtensionDefinitionsKey,
    mode: LoadedModuleExtensionDefinitionsMode,
) -> LoadedModuleExtensionDefinitionsDriverOutcome {
    let (requests_result, mut observations) =
        match loaded_extension_definition_requests(ctx, &key.workspace, key.scope, mode).await {
            Ok(value) => value,
            Err(terminal) => return terminal,
        };
    let requests = match requests_result.as_ref() {
        Ok(requests) => Arc::new(requests.clone()),
        Err(error) => {
            return loaded_extension_definitions_driver_complete(
                Err(HostLoadedModuleExtensionDefinitionsError::Requests(
                    error.clone(),
                )),
                observations,
            );
        }
    };
    drop(requests_result);

    let mut definitions = Vec::new();
    let mut needs = None;
    for request in requests.parts().1 {
        let (label, export, _, _) = request.parts();
        let target = match RootPackageBzlTarget::parse(label.target().as_str()) {
            Ok(target) => target,
            Err(error) => {
                if let Some(need) = needs.take() {
                    return SourcePreparationOutcome::Need(need);
                }
                return loaded_extension_definitions_driver_complete(
                    Err(HostLoadedModuleExtensionDefinitionsError::Request {
                        requests: requests.clone(),
                        request: request.clone(),
                        error: HostLoadedModuleExtensionDefinitionError::Label {
                            label: label.clone(),
                            message: error.to_string().into(),
                        },
                    }),
                    observations,
                );
            }
        };
        let child =
            match loaded_extension_definition_bzl(ctx, &key.workspace, request, target, mode).await
            {
                Ok(value) => SourcePreparationOutcome::Complete(Ok(value)),
                Err(SourcePreparationOutcome::Need(need)) => SourcePreparationOutcome::Need(need),
                Err(SourcePreparationOutcome::Complete(error)) => {
                    SourcePreparationOutcome::Complete(Err(error))
                }
            };
        // Preserve the prefix observation owner: the finisher consumes it.
        let child = match child {
            SourcePreparationOutcome::Need(need)
                if matches!(mode, LoadedModuleExtensionDefinitionsMode::Observed) =>
            {
                if try_accumulate_external_bzl_need(&mut needs, need).is_err() {
                    return SourcePreparationOutcome::Need(needs.take().unwrap());
                }
                continue;
            }
            child => child,
        };
        let (module_result, merged) = match finish_loaded_extension_definition_observed_child(
            &requests,
            request,
            observations,
            child,
        ) {
            Ok(observations) => observations,
            Err(terminal) => return terminal,
        };
        observations = merged;
        let module = match &module_result {
            DefinitionBzlModuleCarrier::Root(result) => match result.as_ref() {
                Ok(module) => module,
                Err(error) => {
                    if let Some(need) = needs.take() {
                        return SourcePreparationOutcome::Need(need);
                    }
                    return loaded_extension_definitions_driver_complete(
                        Err(HostLoadedModuleExtensionDefinitionsError::Request {
                            requests: requests.clone(),
                            request: request.clone(),
                            error: HostLoadedModuleExtensionDefinitionError::Bzl {
                                label: label.clone(),
                                error: error.clone(),
                            },
                        }),
                        observations,
                    );
                }
            },
            DefinitionBzlModuleCarrier::Selected(result) => match result.as_ref() {
                Ok(module) => module,
                Err(error) => {
                    if let Some(need) = needs.take() {
                        return SourcePreparationOutcome::Need(need);
                    }
                    return loaded_extension_definitions_driver_complete(
                        Err(HostLoadedModuleExtensionDefinitionsError::Request {
                            requests: requests.clone(),
                            request: request.clone(),
                            error: HostLoadedModuleExtensionDefinitionError::SelectedBzl {
                                label: label.clone(),
                                error: error.clone(),
                            },
                        }),
                        observations,
                    );
                }
            },
        };
        let exported = match module.module.get_assigned(export) {
            Ok((value, _visibility)) => value,
            Err(error) => {
                if let Some(need) = needs.take() {
                    return SourcePreparationOutcome::Need(need);
                }
                return loaded_extension_definitions_driver_complete(
                    Err(HostLoadedModuleExtensionDefinitionsError::Request {
                        requests: requests.clone(),
                        request: request.clone(),
                        error: HostLoadedModuleExtensionDefinitionError::Export {
                            label: label.clone(),
                            name: export.into(),
                            message: error.to_string().into(),
                        },
                    }),
                    observations,
                );
            }
        };
        let exported = match exported.downcast::<FrozenModuleExtensionDefinition>() {
            Ok(value) => value,
            Err(_) => {
                if let Some(need) = needs.take() {
                    return SourcePreparationOutcome::Need(need);
                }
                return loaded_extension_definitions_driver_complete(
                    Err(HostLoadedModuleExtensionDefinitionsError::Request {
                        requests: requests.clone(),
                        request: request.clone(),
                        error: HostLoadedModuleExtensionDefinitionError::WrongKind {
                            label: label.clone(),
                            name: export.into(),
                        },
                    }),
                    observations,
                );
            }
        };
        if needs.is_none() {
            definitions.push(HostLoadedModuleExtensionDefinition {
                request: request.clone(),
                manifest: module.manifest.clone(),
                definition: exported.projection(),
            });
        }
    }
    if let Some(need) = needs {
        return SourcePreparationOutcome::Need(need);
    }
    loaded_extension_definitions_driver_complete(
        Ok(HostLoadedModuleExtensionDefinitions {
            requests,
            definitions: definitions.into(),
        }),
        observations,
    )
}

fn project_legacy_loaded_extension_definitions(
    outcome: LoadedModuleExtensionDefinitionsDriverOutcome,
) -> HostLoadedModuleExtensionDefinitionsOutcome {
    match outcome {
        SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
        SourcePreparationOutcome::Complete(Ok((result, observations))) => {
            debug_assert!(observations.observations().is_empty());
            SourcePreparationOutcome::Complete(result)
        }
        SourcePreparationOutcome::Complete(Err(_)) => {
            unreachable!("legacy loaded module extension definitions have no observed frontier")
        }
    }
}

#[async_trait]
impl Key for HostLoadedModuleExtensionDefinitionsObservationKey {
    type Value = SourcePreparationOutcome<
        Result<
            ObservedHostLoadedModuleExtensionDefinitions,
            LoadedModuleExtensionDefinitionsObservationError,
        >,
    >;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        match drive_loaded_extension_definitions(
            ctx,
            &self.0,
            LoadedModuleExtensionDefinitionsMode::Observed,
        )
        .await
        {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => {
                SourcePreparationOutcome::Complete(Err(error))
            }
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                SourcePreparationOutcome::Complete(Ok(
                    ObservedHostLoadedModuleExtensionDefinitions {
                        result,
                        observations,
                    },
                ))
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
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) struct PreparedModuleExtensionTag {
    pub(crate) tag_class: CompactString,
    pub(crate) attributes: Arc<[(CompactString, crate::attrs::CoercedAttributeValue)]>,
    pub(crate) dev_dependency: bool,
    pub(crate) location: LogicalSpan,
    pub(crate) module_index: usize,
    pub(crate) tag_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) struct PreparedModuleExtensionInput {
    pub(crate) input: HostSelectedExtensionEvaluationInput,
    pub(crate) tags: Arc<[PreparedModuleExtensionTag]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
#[allow(dead_code)]
pub(crate) struct HostPreparedModuleExtensionInputs {
    pub(crate) raw: Arc<HostSelectedExtensionEvaluationInputRequests>,
    pub(crate) definitions: Arc<HostLoadedModuleExtensionDefinitions>,
    pub(crate) inputs: Arc<[PreparedModuleExtensionInput]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
#[allow(dead_code)]
pub(crate) enum HostPreparedModuleExtensionInputsError {
    Raw(HostSelectedExtensionEvaluationInputRequestsError),
    RawCompute(CompactString),
    Definitions {
        raw: Arc<HostSelectedExtensionEvaluationInputRequests>,
        error: Result<HostLoadedModuleExtensionDefinitionsError, CompactString>,
    },
    AfterInputs {
        raw: Arc<HostSelectedExtensionEvaluationInputRequests>,
        definitions: Arc<HostLoadedModuleExtensionDefinitions>,
        request: Option<HostSelectedExtensionDefinitionLoadRequest>,
        error: HostPreparedModuleExtensionInputError,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum HostPreparedModuleExtensionInputError {
    Join(CompactString),
    UnknownTagClass(CompactString),
    Attribute(ModuleExtensionTagCoercionError),
}

fn prepare_module_extension_inputs(
    raw: Arc<HostSelectedExtensionEvaluationInputRequests>,
    definitions: Arc<HostLoadedModuleExtensionDefinitions>,
) -> Result<HostPreparedModuleExtensionInputs, HostPreparedModuleExtensionInputsError> {
    let after = |request: Option<&HostSelectedExtensionDefinitionLoadRequest>, error| {
        HostPreparedModuleExtensionInputsError::AfterInputs {
            raw: raw.clone(),
            definitions: definitions.clone(),
            request: request.cloned(),
            error,
        }
    };
    if definitions.requests.as_ref() != raw.parts().0 {
        return Err(after(
            None,
            HostPreparedModuleExtensionInputError::Join(
                "definition and raw-input request aggregates differ".into(),
            ),
        ));
    }
    let raw_inputs = raw.parts().1;
    if raw_inputs.len() != definitions.definitions.len() {
        return Err(after(
            None,
            HostPreparedModuleExtensionInputError::Join(
                "definition and raw-input counts differ".into(),
            ),
        ));
    }
    let mut inputs = Vec::with_capacity(raw_inputs.len());
    for (input, loaded) in raw_inputs.iter().zip(definitions.definitions.iter()) {
        let (request, _, _, _, _, tags) = input.parts();
        if request != &loaded.request {
            return Err(after(
                Some(request),
                HostPreparedModuleExtensionInputError::Join(
                    "definition and raw-input request order differs".into(),
                ),
            ));
        }
        for (_, schema) in loaded.definition.tag_classes.iter() {
            validate_module_extension_tag_schema(schema).map_err(|error| {
                after(
                    Some(request),
                    HostPreparedModuleExtensionInputError::Attribute(error),
                )
            })?;
        }
        let (_, _, context_repo, mapping) = request.parts();
        let mut prepared_tags = Vec::with_capacity(tags.len());
        for (tag_index, tag) in tags.iter().enumerate() {
            let schema = loaded
                .definition
                .tag_classes
                .iter()
                .find_map(|(name, schema)| (name == &tag.tag_class).then_some(schema.as_ref()))
                .ok_or_else(|| {
                    after(
                        Some(request),
                        HostPreparedModuleExtensionInputError::UnknownTagClass(
                            tag.tag_class.clone(),
                        ),
                    )
                })?;
            let attributes = prepare_module_extension_tag_attributes(
                schema,
                &tag.attributes,
                context_repo,
                mapping,
            )
            .map_err(|error| {
                after(
                    Some(request),
                    HostPreparedModuleExtensionInputError::Attribute(error),
                )
            })?;
            prepared_tags.push(PreparedModuleExtensionTag {
                tag_class: tag.tag_class.clone(),
                attributes,
                dev_dependency: tag.dev_dependency,
                location: tag.location.clone(),
                module_index: 0,
                tag_index,
            });
        }
        inputs.push(PreparedModuleExtensionInput {
            input: input.clone(),
            tags: prepared_tags.into(),
        });
    }
    Ok(HostPreparedModuleExtensionInputs {
        raw,
        definitions,
        inputs: inputs.into(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
#[allow(dead_code)]
pub(crate) struct HostPreparedModuleExtensionInputsKey {
    workspace: NormalizedAbsolutePath,
    scope: HostModuleExtensionUsageScope,
}

impl HostPreparedModuleExtensionInputsKey {
    #[allow(dead_code)]
    pub(crate) fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self::new_with_scope(workspace, HostModuleExtensionUsageScope::AllSelected)
    }

    pub(crate) fn new_with_scope(
        workspace: NormalizedAbsolutePath,
        scope: HostModuleExtensionUsageScope,
    ) -> Self {
        Self { workspace, scope }
    }
}

impl fmt::Display for HostPreparedModuleExtensionInputsKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "host-prepared-module-extension-inputs:{}{}",
            self.workspace, self.scope
        )
    }
}

type HostPreparedModuleExtensionInputsOutcome = SourcePreparationOutcome<
    Arc<Result<HostPreparedModuleExtensionInputs, HostPreparedModuleExtensionInputsError>>,
>;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
#[allow(dead_code)] // Private observed sibling; a later packet owns consumer activation.
pub(crate) struct HostPreparedModuleExtensionInputsObservationKey(
    HostPreparedModuleExtensionInputsKey,
);

#[allow(dead_code)]
impl HostPreparedModuleExtensionInputsObservationKey {
    pub(crate) fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self::new_with_scope(workspace, HostModuleExtensionUsageScope::AllSelected)
    }

    pub(crate) fn new_with_scope(
        workspace: NormalizedAbsolutePath,
        scope: HostModuleExtensionUsageScope,
    ) -> Self {
        Self(HostPreparedModuleExtensionInputsKey::new_with_scope(
            workspace, scope,
        ))
    }
}

impl fmt::Display for HostPreparedModuleExtensionInputsObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
#[allow(dead_code)] // Retained only by the callerless observed sibling.
pub(crate) struct ObservedHostPreparedModuleExtensionInputs {
    result: PreparedModuleExtensionInputsResult,
    observations: PathObservationEpoch,
}

#[allow(dead_code)]
impl ObservedHostPreparedModuleExtensionInputs {
    pub(crate) fn result(
        &self,
    ) -> &Arc<Result<HostPreparedModuleExtensionInputs, HostPreparedModuleExtensionInputsError>>
    {
        &self.result
    }

    pub(crate) fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
enum PreparedModuleExtensionInputsObservationError {
    Raw(HostSelectedExtensionEvaluationInputRequestsObservationError),
    Definitions {
        raw: Arc<HostSelectedExtensionEvaluationInputRequests>,
        error: LoadedModuleExtensionDefinitionsObservationError,
    },
    Merge {
        raw: Arc<HostSelectedExtensionEvaluationInputRequests>,
        error: ObservedPathFrontierError,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) struct HostPreparedModuleExtensionInputsObservationError(
    PreparedModuleExtensionInputsObservationError,
);

type PreparedModuleExtensionInputsResult =
    Arc<Result<HostPreparedModuleExtensionInputs, HostPreparedModuleExtensionInputsError>>;
type PreparedModuleExtensionInputsDriverOutcome = SourcePreparationOutcome<
    Result<
        (PreparedModuleExtensionInputsResult, PathObservationEpoch),
        PreparedModuleExtensionInputsObservationError,
    >,
>;
type PreparedChildOutcome<T, E, O> =
    SourcePreparationOutcome<Result<(Arc<Result<T, E>>, PathObservationEpoch), O>>;

#[derive(Clone, Copy)]
enum PreparedModuleExtensionInputsMode {
    Legacy,
    Observed,
}

fn prepared_module_extension_inputs_complete(
    value: Result<HostPreparedModuleExtensionInputs, HostPreparedModuleExtensionInputsError>,
    observations: PathObservationEpoch,
) -> PreparedModuleExtensionInputsDriverOutcome {
    SourcePreparationOutcome::Complete(Ok((Arc::new(value), observations)))
}

fn finish_prepared_module_extension_raw(
    child: PreparedChildOutcome<
        HostSelectedExtensionEvaluationInputRequests,
        HostSelectedExtensionEvaluationInputRequestsError,
        HostSelectedExtensionEvaluationInputRequestsObservationError,
    >,
) -> Result<
    (
        Arc<HostSelectedExtensionEvaluationInputRequests>,
        PathObservationEpoch,
    ),
    PreparedModuleExtensionInputsDriverOutcome,
> {
    let (result, observations) = match child {
        SourcePreparationOutcome::Need(need) => {
            return Err(SourcePreparationOutcome::Need(need));
        }
        SourcePreparationOutcome::Complete(Err(error)) => {
            return Err(SourcePreparationOutcome::Complete(Err(
                PreparedModuleExtensionInputsObservationError::Raw(error),
            )));
        }
        SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    match result.as_ref() {
        Ok(raw) => Ok((Arc::new(raw.clone()), observations)),
        Err(error) => Err(prepared_module_extension_inputs_complete(
            Err(HostPreparedModuleExtensionInputsError::Raw(error.clone())),
            observations,
        )),
    }
}

async fn prepared_module_extension_raw(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    scope: HostModuleExtensionUsageScope,
    mode: PreparedModuleExtensionInputsMode,
) -> Result<
    (
        Arc<HostSelectedExtensionEvaluationInputRequests>,
        PathObservationEpoch,
    ),
    PreparedModuleExtensionInputsDriverOutcome,
> {
    let child = match mode {
        PreparedModuleExtensionInputsMode::Legacy => match ctx
            .compute(
                &HostSelectedExtensionEvaluationInputRequestsKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                ),
            )
            .await
        {
            Err(error) => {
                return Err(prepared_module_extension_inputs_complete(
                    Err(HostPreparedModuleExtensionInputsError::RawCompute(
                        error.to_string().into(),
                    )),
                    PathObservationEpoch::empty(),
                ));
            }
            Ok(SourcePreparationOutcome::Need(need)) => SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(result)) => {
                SourcePreparationOutcome::Complete(Ok((result, PathObservationEpoch::empty())))
            }
        },
        PreparedModuleExtensionInputsMode::Observed => match ctx
            .compute(
                &HostSelectedExtensionEvaluationInputRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                ),
            )
            .await
        {
            Err(error) => {
                return Err(prepared_module_extension_inputs_complete(
                    Err(HostPreparedModuleExtensionInputsError::RawCompute(
                        error.to_string().into(),
                    )),
                    PathObservationEpoch::empty(),
                ));
            }
            Ok(SourcePreparationOutcome::Need(need)) => SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(Err(error))) => {
                SourcePreparationOutcome::Complete(Err(error))
            }
            Ok(SourcePreparationOutcome::Complete(Ok(observed))) => {
                SourcePreparationOutcome::Complete(Ok((
                    observed.result().dupe(),
                    observed.observations().dupe(),
                )))
            }
        },
    };
    finish_prepared_module_extension_raw(child)
}

fn finish_prepared_module_extension_definitions(
    raw: &Arc<HostSelectedExtensionEvaluationInputRequests>,
    observations: PathObservationEpoch,
    child: PreparedChildOutcome<
        HostLoadedModuleExtensionDefinitions,
        HostLoadedModuleExtensionDefinitionsError,
        LoadedModuleExtensionDefinitionsObservationError,
    >,
) -> Result<
    (
        Arc<HostLoadedModuleExtensionDefinitions>,
        PathObservationEpoch,
    ),
    PreparedModuleExtensionInputsDriverOutcome,
> {
    let (result, incoming) = match child {
        SourcePreparationOutcome::Need(need) => {
            return Err(SourcePreparationOutcome::Need(need));
        }
        SourcePreparationOutcome::Complete(Err(error)) => {
            return Err(SourcePreparationOutcome::Complete(Err(
                PreparedModuleExtensionInputsObservationError::Definitions {
                    raw: raw.dupe(),
                    error,
                },
            )));
        }
        SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    let merged = union_host_observations(&observations, &incoming).map_err(|error| {
        SourcePreparationOutcome::Complete(Err(
            PreparedModuleExtensionInputsObservationError::Merge {
                raw: raw.dupe(),
                error,
            },
        ))
    })?;
    match result.as_ref() {
        Ok(definitions) => Ok((Arc::new(definitions.clone()), merged)),
        Err(error) => Err(prepared_module_extension_inputs_complete(
            Err(HostPreparedModuleExtensionInputsError::Definitions {
                raw: raw.dupe(),
                error: Ok(error.clone()),
            }),
            merged,
        )),
    }
}

async fn prepared_module_extension_definitions(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    scope: HostModuleExtensionUsageScope,
    raw: &Arc<HostSelectedExtensionEvaluationInputRequests>,
    observations: PathObservationEpoch,
    mode: PreparedModuleExtensionInputsMode,
) -> Result<
    (
        Arc<HostLoadedModuleExtensionDefinitions>,
        PathObservationEpoch,
    ),
    PreparedModuleExtensionInputsDriverOutcome,
> {
    let child = match mode {
        PreparedModuleExtensionInputsMode::Legacy => match ctx
            .compute(&HostLoadedModuleExtensionDefinitionsKey::new_with_scope(
                workspace.dupe(),
                scope,
            ))
            .await
        {
            Err(error) => {
                return Err(prepared_module_extension_inputs_complete(
                    Err(HostPreparedModuleExtensionInputsError::Definitions {
                        raw: raw.dupe(),
                        error: Err(error.to_string().into()),
                    }),
                    observations,
                ));
            }
            Ok(SourcePreparationOutcome::Need(need)) => SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(result)) => {
                SourcePreparationOutcome::Complete(Ok((result, PathObservationEpoch::empty())))
            }
        },
        PreparedModuleExtensionInputsMode::Observed => match ctx
            .compute(
                &HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                ),
            )
            .await
        {
            Err(error) => {
                return Err(prepared_module_extension_inputs_complete(
                    Err(HostPreparedModuleExtensionInputsError::Definitions {
                        raw: raw.dupe(),
                        error: Err(error.to_string().into()),
                    }),
                    observations,
                ));
            }
            Ok(SourcePreparationOutcome::Need(need)) => SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(Err(error))) => {
                SourcePreparationOutcome::Complete(Err(error))
            }
            Ok(SourcePreparationOutcome::Complete(Ok(observed))) => {
                SourcePreparationOutcome::Complete(Ok((
                    observed.result().dupe(),
                    observed.observations().dupe(),
                )))
            }
        },
    };
    finish_prepared_module_extension_definitions(raw, observations, child)
}

async fn drive_prepared_module_extension_inputs(
    ctx: &mut DiceComputations<'_>,
    key: &HostPreparedModuleExtensionInputsKey,
    mode: PreparedModuleExtensionInputsMode,
) -> PreparedModuleExtensionInputsDriverOutcome {
    let (raw, observations) =
        match prepared_module_extension_raw(ctx, &key.workspace, key.scope, mode).await {
            Ok(value) => value,
            Err(terminal) => return terminal,
        };
    let (definitions, observations) = match prepared_module_extension_definitions(
        ctx,
        &key.workspace,
        key.scope,
        &raw,
        observations,
        mode,
    )
    .await
    {
        Ok(value) => value,
        Err(terminal) => return terminal,
    };
    prepared_module_extension_inputs_complete(
        prepare_module_extension_inputs(raw, definitions),
        observations,
    )
}

#[async_trait]
impl Key for HostPreparedModuleExtensionInputsKey {
    type Value = HostPreparedModuleExtensionInputsOutcome;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        match drive_prepared_module_extension_inputs(
            ctx,
            self,
            PreparedModuleExtensionInputsMode::Legacy,
        )
        .await
        {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                debug_assert!(observations.observations().is_empty());
                SourcePreparationOutcome::Complete(result)
            }
            SourcePreparationOutcome::Complete(Err(_)) => {
                unreachable!("legacy prepared module extension inputs have no observed frontier")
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

#[async_trait]
impl Key for HostPreparedModuleExtensionInputsObservationKey {
    type Value = SourcePreparationOutcome<
        Result<
            ObservedHostPreparedModuleExtensionInputs,
            HostPreparedModuleExtensionInputsObservationError,
        >,
    >;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        match drive_prepared_module_extension_inputs(
            ctx,
            &self.0,
            PreparedModuleExtensionInputsMode::Observed,
        )
        .await
        {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => SourcePreparationOutcome::Complete(
                Err(HostPreparedModuleExtensionInputsObservationError(error)),
            ),
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                SourcePreparationOutcome::Complete(Ok(ObservedHostPreparedModuleExtensionInputs {
                    result,
                    observations,
                }))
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

mod external_bzl_route;
use external_bzl_route::compute_canonical_external_child_input;
use external_bzl_route::compute_external_bzl_effective_route;
mod external_bzl_syntax;
use external_bzl_syntax::ExternalBzlSyntaxKey;
use external_bzl_syntax::parse_external_bzl;

type ExternalBzlModuleCarrier = Arc<Result<FrozenBzlModule, ExternalBzlModuleError>>;
type ExternalBzlDriverOutcome = SourcePreparationOutcome<
    Result<(ExternalBzlModuleCarrier, PathObservationEpoch), ObservedPathFrontierError>,
>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative)]
enum ExternalBzlModuleMode {
    Legacy,
    Observed,
}

enum ExternalBzlSourceChild {
    Root(
        Result<HostRepositorySourceFileValue, RepositorySourceFileError>,
        PathObservationEpoch,
    ),
    Observation(
        Arc<Result<HostRepositorySourceObservation, HostRepositorySourceObservationError>>,
        PathObservationEpoch,
    ),
    VerifiedArchive(
        Arc<[u8]>,
        slug_bzlmod_v2::VerifiedArchiveSourceCoordinate,
        PathObservationEpoch,
    ),
    VerifiedGeneratedFile(
        Arc<[u8]>,
        slug_bzlmod_v2::source_preparation::VerifiedGeneratedFileSourceCoordinate,
        PathObservationEpoch,
    ),
    Compute(Arc<str>),
    DependencyCycle(DependencyCycle),
}

fn external_bzl_observed_child<T>(
    outcome: SourcePreparationOutcome<Result<T, ObservedPathFrontierError>>,
) -> ControlFlow<SourcePreparationOutcome<Result<(), ObservedPathFrontierError>>, T> {
    match outcome {
        SourcePreparationOutcome::Need(need) => {
            ControlFlow::Break(SourcePreparationOutcome::Need(need))
        }
        SourcePreparationOutcome::Complete(Err(error)) => {
            ControlFlow::Break(SourcePreparationOutcome::Complete(Err(error)))
        }
        SourcePreparationOutcome::Complete(Ok(value)) => ControlFlow::Continue(value),
    }
}

fn external_bzl_complete(
    result: Result<FrozenBzlModule, ExternalBzlModuleError>,
    observations: PathObservationEpoch,
) -> ExternalBzlDriverOutcome {
    SourcePreparationOutcome::Complete(Ok((Arc::new(result), observations)))
}
mod external_bzl_source;
use external_bzl_source::ExternalBzlSourceValue;
use external_bzl_source::finish_external_bzl_source;

async fn compute_external_guarded<K: Key>(
    ctx: &mut DiceComputations<'_>,
    key: &K,
) -> Result<K::Value, DependencyComputeError> {
    let guard = ctx
        .cycle_guard::<ExternalBzlLoadCycleGuard>()
        .map_err(|error| DependencyComputeError::Dice(anyhow::Error::new(error)))?;
    crate::dependency_cycle::compute_with_guard(
        ctx,
        key,
        guard.as_deref().map(ExternalBzlLoadCycleGuard::dependency),
    )
    .await
}

async fn compute_external_bzl_source(
    ctx: &mut DiceComputations<'_>,
    key: &ExternalBzlModuleEvalKey,
    mode: ExternalBzlModuleMode,
) -> SourcePreparationOutcome<Result<ExternalBzlSourceChild, ObservedPathFrontierError>> {
    let source_path = key.label.repository_relative_path();
    let relative = host_repository_relative_path(source_path)
        .expect("typed external bzl labels form repository-relative paths");
    match mode {
        ExternalBzlModuleMode::Legacy => match key.route.source_read_key(relative) {
            HostRepositorySourceReadKey::RootRequest(source_key) => {
                match compute_external_guarded(ctx, &source_key).await {
                    Ok(SourcePreparationOutcome::Need(need)) => {
                        SourcePreparationOutcome::Need(need)
                    }
                    Ok(SourcePreparationOutcome::Complete(result)) => {
                        SourcePreparationOutcome::Complete(Ok(ExternalBzlSourceChild::Root(
                            result,
                            PathObservationEpoch::empty(),
                        )))
                    }
                    Err(DependencyComputeError::Cycle(cycle)) => {
                        SourcePreparationOutcome::Complete(Ok(
                            ExternalBzlSourceChild::DependencyCycle(cycle),
                        ))
                    }
                    Err(error) => SourcePreparationOutcome::Complete(Ok(
                        ExternalBzlSourceChild::Compute(Arc::from(error.to_string())),
                    )),
                }
            }
            HostRepositorySourceReadKey::Observation(source_key) => {
                match compute_external_guarded(ctx, &source_key).await {
                    Ok(SourcePreparationOutcome::Need(need)) => {
                        SourcePreparationOutcome::Need(need)
                    }
                    Ok(SourcePreparationOutcome::Complete(result)) => {
                        SourcePreparationOutcome::Complete(Ok(ExternalBzlSourceChild::Observation(
                            result,
                            PathObservationEpoch::empty(),
                        )))
                    }
                    Err(DependencyComputeError::Cycle(cycle)) => {
                        SourcePreparationOutcome::Complete(Ok(
                            ExternalBzlSourceChild::DependencyCycle(cycle),
                        ))
                    }
                    Err(error) => SourcePreparationOutcome::Complete(Ok(
                        ExternalBzlSourceChild::Compute(Arc::from(error.to_string())),
                    )),
                }
            }
        },
        ExternalBzlModuleMode::Observed => match key.route.source_read_observation_key(relative) {
            HostRepositorySourceReadObservationKey::RootRequest(source_key) => {
                match compute_external_guarded(ctx, &source_key).await {
                    Ok(outcome) => match external_bzl_observed_child(outcome) {
                        ControlFlow::Continue(source) => {
                            let observed = source.observations().dupe();
                            let child = match source.verified_archive_source() {
                                Some((bytes, coordinate)) => ExternalBzlSourceChild::VerifiedArchive(
                                    bytes.dupe(), coordinate.clone(), observed,
                                ),
                                None => ExternalBzlSourceChild::Root(source.result().as_ref().clone(), observed),
                            };
                            SourcePreparationOutcome::Complete(Ok(child))
                        }
                        ControlFlow::Break(outcome) => {
                            outcome.map(|result| result.map(|()| unreachable!()))
                        }
                    },
                    Err(DependencyComputeError::Cycle(cycle)) => {
                        SourcePreparationOutcome::Complete(Ok(
                            ExternalBzlSourceChild::DependencyCycle(cycle),
                        ))
                    }
                    Err(error) => SourcePreparationOutcome::Complete(Ok(
                        ExternalBzlSourceChild::Compute(Arc::from(error.to_string())),
                    )),
                }
            }
            HostRepositorySourceReadObservationKey::Observation(source_key) => {
                match compute_external_guarded(ctx, &source_key).await {
                    Ok(outcome) => match external_bzl_observed_child(outcome) {
                        ControlFlow::Continue(source) => {
                            let observed = source.observations().dupe();
                            let child = if let Some((bytes, coordinate)) =
                                source.verified_archive_source()
                            {
                                ExternalBzlSourceChild::VerifiedArchive(
                                    bytes.dupe(), coordinate.clone(), observed,
                                )
                            } else if let Some((bytes, coordinate)) =
                                source.verified_generated_file_source()
                            {
                                ExternalBzlSourceChild::VerifiedGeneratedFile(
                                    bytes.dupe(), coordinate.dupe(), observed,
                                )
                            } else {
                                ExternalBzlSourceChild::Observation(source.result().dupe(), observed)
                            };
                            SourcePreparationOutcome::Complete(Ok(child))
                        }
                        ControlFlow::Break(outcome) => {
                            outcome.map(|result| result.map(|()| unreachable!()))
                        }
                    },
                    Err(DependencyComputeError::Cycle(cycle)) => {
                        SourcePreparationOutcome::Complete(Ok(
                            ExternalBzlSourceChild::DependencyCycle(cycle),
                        ))
                    }
                    Err(error) => SourcePreparationOutcome::Complete(Ok(
                        ExternalBzlSourceChild::Compute(Arc::from(error.to_string())),
                    )),
                }
            }
        },
    }
}

async fn complete_observed_external_bzl_cycle(
    ctx: &mut DiceComputations<'_>,
    current: &ExternalBzlCycleIdentity,
    cycle: &ExternalBzlLoadCycle,
    mut observations: PathObservationEpoch,
) -> ExternalBzlDriverOutcome {
    let _unused = ctx.compute(&BzlLoadCyclePoisonKey).await;
    if !cycle.keys.is_empty() {
        let current_index = cycle
            .keys
            .iter()
            .position(|identity| identity == current)
            .expect("detected external bzl cycle contains the current observed module");
        for offset in 1..cycle.keys.len() {
            let identity = &cycle.keys[(current_index + offset) % cycle.keys.len()];
            let source_key = ExternalBzlModuleEvalKey::from_source_route(
                identity.route.clone(),
                identity.label.clone(),
                identity.context,
            );
            let source = match compute_external_bzl_source(
                ctx,
                &source_key,
                ExternalBzlModuleMode::Observed,
            )
            .await
            {
                SourcePreparationOutcome::Need(need) => {
                    return SourcePreparationOutcome::Need(need);
                }
                SourcePreparationOutcome::Complete(Err(error)) => {
                    return SourcePreparationOutcome::Complete(Err(error));
                }
                SourcePreparationOutcome::Complete(Ok(source)) => source,
            };
            let finished = match finish_external_bzl_source(source, identity.canonical_label()) {
                Ok(source) => source,
                Err(value) => return value,
            };
            observations = match union_host_observations(&observations, &finished.observations) {
                Ok(observations) => observations,
                Err(error) => return SourcePreparationOutcome::Complete(Err(error)),
            };
        }
    }
    external_bzl_complete(
        Err(ExternalBzlModuleError::Cycle(cycle.clone())),
        observations,
    )
}

enum ExternalBzlRecursiveChild {
    Value(ExternalBzlModuleCarrier, PathObservationEpoch),
    Compute(Arc<str>),
    Cycle(ExternalBzlLoadCycle),
    DependencyCycle(DependencyCycle),
}

async fn compute_external_bzl_child(
    ctx: &mut DiceComputations<'_>,
    route: &HostRepositorySourceRoute,
    label: RepositoryBzlLabel,
    context: BzlModuleContext,
    mode: ExternalBzlModuleMode,
) -> SourcePreparationOutcome<Result<ExternalBzlRecursiveChild, ObservedPathFrontierError>> {
    let guard = host_dice_invariant(ctx.cycle_guard::<ExternalBzlLoadCycleGuard>())
        .expect("external Bzl loading requires the request cycle detector");
    match mode {
        ExternalBzlModuleMode::Legacy => {
            let child = ExternalBzlModuleEvalKey::from_source_route(route.clone(), label, context);
            let result = match guard
                .dependency()
                .guard_this(guard.guard_this(ctx.compute(&child)))
                .await
            {
                Ok(result) => result,
                Err(cycle) => {
                    let _unused = ctx.compute(&BzlLoadCyclePoisonKey).await;
                    return SourcePreparationOutcome::Complete(Ok(
                        ExternalBzlRecursiveChild::DependencyCycle(cycle),
                    ));
                }
            };
            match result {
                Ok(Ok(SourcePreparationOutcome::Need(need))) => {
                    SourcePreparationOutcome::Need(need)
                }
                Ok(Ok(SourcePreparationOutcome::Complete(value))) => {
                    SourcePreparationOutcome::Complete(Ok(ExternalBzlRecursiveChild::Value(
                        value,
                        PathObservationEpoch::empty(),
                    )))
                }
                Ok(Err(error)) => SourcePreparationOutcome::Complete(Ok(
                    ExternalBzlRecursiveChild::Compute(Arc::from(error.to_string())),
                )),
                Err(cycle) => {
                    SourcePreparationOutcome::Complete(Ok(ExternalBzlRecursiveChild::Cycle(cycle)))
                }
            }
        }
        ExternalBzlModuleMode::Observed => {
            let child =
                ExternalBzlModuleObservationKey::from_source_route(route.clone(), label, context);
            let result = match guard
                .dependency()
                .guard_this(guard.guard_this(ctx.compute(&child)))
                .await
            {
                Ok(result) => result,
                Err(cycle) => {
                    let _unused = ctx.compute(&BzlLoadCyclePoisonKey).await;
                    return SourcePreparationOutcome::Complete(Ok(
                        ExternalBzlRecursiveChild::DependencyCycle(cycle),
                    ));
                }
            };
            match result {
                Ok(Ok(outcome)) => match external_bzl_observed_child(outcome) {
                    ControlFlow::Continue(value) => {
                        SourcePreparationOutcome::Complete(Ok(ExternalBzlRecursiveChild::Value(
                            value.result().dupe(),
                            value.observations().dupe(),
                        )))
                    }
                    ControlFlow::Break(SourcePreparationOutcome::Need(need)) => {
                        SourcePreparationOutcome::Need(need)
                    }
                    ControlFlow::Break(SourcePreparationOutcome::Complete(Err(error))) => {
                        SourcePreparationOutcome::Complete(Err(error))
                    }
                    ControlFlow::Break(SourcePreparationOutcome::Complete(Ok(()))) => {
                        unreachable!()
                    }
                },
                Ok(Err(error)) => SourcePreparationOutcome::Complete(Ok(
                    ExternalBzlRecursiveChild::Compute(Arc::from(error.to_string())),
                )),
                Err(cycle) => {
                    SourcePreparationOutcome::Complete(Ok(ExternalBzlRecursiveChild::Cycle(cycle)))
                }
            }
        }
    }
}

fn external_source_name(logical_path: &NormalizedAbsolutePath) -> Result<String, ()> {
    starlark_source_name(logical_path.as_path()).ok_or(())
}

fn external_repository_mapping(
    route: &HostRepositorySourceRoute,
) -> Arc<[(ApparentRepoName, CanonicalRepoName)]> {
    match route {
        HostRepositorySourceRoute::Root(route) => route.bzl_repository_mapping(),
        HostRepositorySourceRoute::Canonical(input) => {
            input.view().route().bzl_repository_mapping()
        }
    }
}

fn external_runfiles_repository_mapping(
    route: &HostRepositorySourceRoute,
) -> Arc<RunfilesRepositoryMapping> {
    let compact_group = route.runfiles_mapping_compact_group();
    if let HostRepositorySourceRoute::Canonical(input) = route
        && let Some(entries) = input.view().route().checked_runfiles_mapping()
    {
        return Arc::new(RunfilesRepositoryMapping::new_checked(
            entries,
            compact_group,
        ));
    }
    Arc::new(RunfilesRepositoryMapping::new(
        external_repository_mapping(route),
        compact_group,
    ))
}

fn accumulate_external_bzl_need(
    needs: &mut Option<SourcePreparationNeeds>,
    need: SourcePreparationNeeds,
    first_failure: &mut Option<ExternalBzlDriverOutcome>,
    key: &ExternalBzlModuleEvalKey,
    observations: &PathObservationEpoch,
) {
    if let Err(error) = try_accumulate_external_bzl_need(needs, need) {
        first_failure.get_or_insert_with(|| {
            external_bzl_complete(
                Err(ExternalBzlModuleError::IncompatibleNeeds {
                    label: key.canonical_label(),
                    message: format!("{error:?}").into(),
                }),
                observations.dupe(),
            )
        });
    }
}

fn try_accumulate_external_bzl_need(
    needs: &mut Option<SourcePreparationNeeds>,
    need: SourcePreparationNeeds,
) -> Result<(), SourcePreparationNeedsError> {
    *needs = match needs.take() {
        None => Some(need),
        Some(current) => match current.try_union(&need) {
            Ok(union) => Some(union),
            Err(error) => {
                *needs = Some(current);
                return Err(error);
            }
        },
    };
    Ok(())
}

async fn resolve_external_bzl_child_route(
    ctx: &mut DiceComputations<'_>,
    route: &HostRepositorySourceRoute,
    package: &PackagePath,
    source: CanonicalLabel,
    mode: ExternalBzlModuleMode,
    load: &str,
    observations: PathObservationEpoch,
) -> ControlFlow<ExternalBzlDriverOutcome, (ResolvedExternalBzlLoad, PathObservationEpoch)> {
    let HostRepositorySourceRoute::Canonical(input) = route else {
        let HostRepositorySourceRoute::Root(route) = route else {
            unreachable!()
        };
        let (child_route, label) = match resolve_external_bzl_load_label(route, package, load) {
            Ok(resolved) => resolved,
            Err(error) => {
                return ControlFlow::Break(external_bzl_complete(
                    Err(ExternalBzlModuleError::LoadLabel { source, error }),
                    observations,
                ));
            }
        };
        return match child_route {
            RootRepositoryBzlLoadRoute::Root(child_route) => ControlFlow::Continue((
                ResolvedExternalBzlLoad {
                    route: HostRepositorySourceRoute::root(child_route),
                    label,
                },
                observations,
            )),
            RootRepositoryBzlLoadRoute::Canonical(child_repo) => {
                let (child_input, observations) = match compute_canonical_external_child_input(
                    ctx,
                    route.workspace().dupe(),
                    child_repo,
                    source,
                    load,
                    mode,
                    observations,
                )
                .await
                {
                    ControlFlow::Continue(value) => value,
                    ControlFlow::Break(outcome) => return ControlFlow::Break(outcome),
                };
                ControlFlow::Continue((
                    ResolvedExternalBzlLoad {
                        route: HostRepositorySourceRoute::canonical(child_input),
                        label,
                    },
                    observations,
                ))
            }
        };
    };
    let (child_repo, label) = match resolve_canonical_external_bzl_load_label(input, package, load)
    {
        Ok(resolved) => resolved,
        Err(error) => {
            return ControlFlow::Break(external_bzl_complete(
                Err(ExternalBzlModuleError::LoadLabel { source, error }),
                observations,
            ));
        }
    };
    let Some(child_repo) = child_repo else {
        return ControlFlow::Continue((
            ResolvedExternalBzlLoad {
                route: route.clone(),
                label,
            },
            observations,
        ));
    };
    let (child_input, observations) = match compute_canonical_external_child_input(
        ctx,
        route.workspace().dupe(),
        child_repo,
        source,
        load,
        mode,
        observations,
    )
    .await
    {
        ControlFlow::Continue(value) => value,
        ControlFlow::Break(outcome) => return ControlFlow::Break(outcome),
    };
    ControlFlow::Continue((
        ResolvedExternalBzlLoad {
            route: HostRepositorySourceRoute::canonical(child_input),
            label,
        },
        observations,
    ))
}

fn finish_external_bzl_child_failure(
    mode: ExternalBzlModuleMode,
    needs: Option<SourcePreparationNeeds>,
    first_failure: Option<ExternalBzlDriverOutcome>,
    failure: ExternalBzlDriverOutcome,
) -> ExternalBzlDriverOutcome {
    if matches!(mode, ExternalBzlModuleMode::Observed)
        && matches!(&failure, SourcePreparationOutcome::Complete(Ok((result, _))) if result.is_err())
    {
        // An unresolved earlier import may itself fail. A later semantic
        // error is not source-order decisive until those inputs are settled.
        if let Some(failure) = first_failure {
            return failure;
        }
        if let Some(need) = needs {
            return SourcePreparationOutcome::Need(need);
        }
    }
    failure
}

async fn compute_external_bzl_children<'a>(
    ctx: &mut DiceComputations<'_>,
    key: &ExternalBzlModuleEvalKey,
    route: &HostRepositorySourceRoute,
    mode: ExternalBzlModuleMode,
    loads: Vec<ExternalBzlChildLoad<'a>>,
    mut observations: PathObservationEpoch,
) -> ControlFlow<
    ExternalBzlDriverOutcome,
    (
        Vec<(&'a str, ExternalBzlModuleCarrier)>,
        PathObservationEpoch,
    ),
> {
    let mut loaded_modules = Vec::with_capacity(loads.len());
    let mut needs: Option<SourcePreparationNeeds> = None;
    let mut first_failure = None;
    for load in loads {
        let (raw_load, resolved, incoming) = match load {
            ExternalBzlChildLoad::Resolved(raw_load, resolved) => {
                (raw_load, resolved, observations)
            }
            ExternalBzlChildLoad::Canonical(raw_load) => {
                let (resolved, incoming) = match resolve_external_bzl_child_route(
                    ctx,
                    route,
                    &key.label.package,
                    key.canonical_label(),
                    mode,
                    raw_load,
                    observations.dupe(),
                )
                .await
                {
                    ControlFlow::Continue(resolved) => resolved,
                    ControlFlow::Break(SourcePreparationOutcome::Need(need)) => {
                        accumulate_external_bzl_need(
                            &mut needs,
                            need,
                            &mut first_failure,
                            key,
                            &observations,
                        );
                        continue;
                    }
                    ControlFlow::Break(outcome) => {
                        return ControlFlow::Break(finish_external_bzl_child_failure(
                            mode,
                            needs,
                            first_failure,
                            outcome,
                        ));
                    }
                };
                (raw_load, resolved, incoming)
            }
        };
        observations = incoming;
        let child_label = resolved.label.canonical_label(&resolved.route);
        let child = match compute_external_bzl_child(
            ctx,
            &resolved.route,
            resolved.label,
            key.context,
            mode,
        )
        .await
        {
            SourcePreparationOutcome::Need(need) => {
                accumulate_external_bzl_need(
                    &mut needs,
                    need,
                    &mut first_failure,
                    key,
                    &observations,
                );
                continue;
            }
            SourcePreparationOutcome::Complete(Err(error)) => {
                return ControlFlow::Break(SourcePreparationOutcome::Complete(Err(error)));
            }
            SourcePreparationOutcome::Complete(Ok(child)) => child,
        };
        let (value, incoming) = match child {
            ExternalBzlRecursiveChild::Value(value, incoming) => (value, incoming),
            ExternalBzlRecursiveChild::Compute(message) => {
                let failure = external_bzl_complete(
                    Err(ExternalBzlModuleError::Child {
                        raw_load: Arc::from(raw_load),
                        canonical_label: child_label.clone(),
                        error: Arc::new(ExternalBzlModuleError::SourceCompute {
                            label: child_label,
                            message,
                        }),
                    }),
                    observations,
                );
                return ControlFlow::Break(finish_external_bzl_child_failure(
                    mode,
                    needs,
                    first_failure,
                    failure,
                ));
            }
            ExternalBzlRecursiveChild::DependencyCycle(cycle) => {
                return ControlFlow::Break(external_bzl_complete(
                    Err(ExternalBzlModuleError::DependencyCycle(cycle)),
                    observations,
                ));
            }
            ExternalBzlRecursiveChild::Cycle(cycle) => match mode {
                ExternalBzlModuleMode::Legacy => {
                    let _unused = ctx.compute(&BzlLoadCyclePoisonKey).await;
                    return ControlFlow::Break(external_bzl_complete(
                        Err(ExternalBzlModuleError::Cycle(cycle)),
                        observations,
                    ));
                }
                ExternalBzlModuleMode::Observed => {
                    match complete_observed_external_bzl_cycle(
                        ctx,
                        &key.cycle_identity(),
                        &cycle,
                        observations.dupe(),
                    )
                    .await
                    {
                        SourcePreparationOutcome::Need(need) => {
                            accumulate_external_bzl_need(
                                &mut needs,
                                need,
                                &mut first_failure,
                                key,
                                &observations,
                            );
                            continue;
                        }
                        outcome => {
                            return ControlFlow::Break(finish_external_bzl_child_failure(
                                mode,
                                needs,
                                first_failure,
                                outcome,
                            ));
                        }
                    }
                }
            },
        };
        observations = match mode {
            ExternalBzlModuleMode::Legacy => {
                debug_assert!(incoming.observations().is_empty());
                observations
            }
            ExternalBzlModuleMode::Observed => {
                match union_host_observations(&observations, &incoming) {
                    Ok(observations) => observations,
                    Err(error) => {
                        return ControlFlow::Break(SourcePreparationOutcome::Complete(Err(error)));
                    }
                }
            }
        };
        match value.as_ref() {
            Ok(_) => loaded_modules.push((raw_load, value)),
            Err(error) => {
                let failure = external_bzl_complete(
                    Err(ExternalBzlModuleError::Child {
                        raw_load: Arc::from(raw_load),
                        canonical_label: child_label,
                        error: Arc::new(error.clone()),
                    }),
                    observations,
                );
                return ControlFlow::Break(finish_external_bzl_child_failure(
                    mode,
                    needs,
                    first_failure,
                    failure,
                ));
            }
        }
    }
    if let Some(failure) = first_failure {
        return ControlFlow::Break(failure);
    }
    if let Some(need) = needs {
        return ControlFlow::Break(SourcePreparationOutcome::Need(need));
    }
    ControlFlow::Continue((loaded_modules, observations))
}

fn prepare_external_bzl_child_loads<'a>(
    key: &ExternalBzlModuleEvalKey,
    effective_route: &HostRepositorySourceRoute,
    loads: &'a [String],
    source: CanonicalLabel,
    observations: &PathObservationEpoch,
) -> Result<Vec<ExternalBzlChildLoad<'a>>, ExternalBzlDriverOutcome> {
    let HostRepositorySourceRoute::Root(route) = effective_route else {
        return Ok(loads
            .iter()
            .map(|load| ExternalBzlChildLoad::Canonical(load.as_str()))
            .collect());
    };
    loads
        .iter()
        .map(|load| {
            resolve_external_bzl_load_label(route, &key.label.package, load)
                .map(|(route, label)| match route {
                    RootRepositoryBzlLoadRoute::Root(route) => ExternalBzlChildLoad::Resolved(
                        load.as_str(),
                        ResolvedExternalBzlLoad {
                            route: HostRepositorySourceRoute::root(route),
                            label,
                        },
                    ),
                    RootRepositoryBzlLoadRoute::Canonical(_) => {
                        ExternalBzlChildLoad::Canonical(load.as_str())
                    }
                })
                .map_err(|error| {
                    external_bzl_complete(
                        Err(ExternalBzlModuleError::LoadLabel {
                            source: source.clone(),
                            error,
                        }),
                        observations.dupe(),
                    )
                })
        })
        .collect()
}

fn successful_external_bzl_module(carrier: &ExternalBzlModuleCarrier) -> &FrozenBzlModule {
    carrier
        .as_ref()
        .as_ref()
        .expect("successful external child prefix contains only Ok carriers")
}

async fn compute_external_bzl_module(
    ctx: &mut DiceComputations<'_>,
    key: &ExternalBzlModuleEvalKey,
    mode: ExternalBzlModuleMode,
    capture_events: bool,
    event_batch: &mut Option<LoadingEventBatch>,
) -> ExternalBzlDriverOutcome {
    let canonical_label = key.canonical_label();
    let source = match compute_external_bzl_source(ctx, key, mode).await {
        SourcePreparationOutcome::Need(need) => return SourcePreparationOutcome::Need(need),
        SourcePreparationOutcome::Complete(Err(error)) => {
            return SourcePreparationOutcome::Complete(Err(error));
        }
        SourcePreparationOutcome::Complete(Ok(child)) => {
            match finish_external_bzl_source(child, canonical_label.clone()) {
                Ok(source) => source,
                Err(value) => return value,
            }
        }
    };
    // Source-first dominance is mandatory: this private key has no module
    // detector identity and only revalidates the already-completed source child.
    let syntax = match ctx
        .compute(&ExternalBzlSyntaxKey {
            module: key.clone(),
            mode,
        })
        .await
    {
        Ok(Ok(syntax)) => syntax,
        Ok(Err(outcome)) => return outcome,
        Err(error) => {
            return external_bzl_complete(
                Err(ExternalBzlModuleError::SourceCompute {
                    label: canonical_label,
                    message: Arc::from(error.to_string()),
                }),
                source.observations,
            );
        }
    };
    debug_assert!(Arc::ptr_eq(&syntax.bytes, &source.bytes) || syntax.bytes == source.bytes);
    debug_assert!(syntax.source_name == source.source_name);
    let loads = match &syntax.result {
        Ok(loads) => loads,
        Err(error) => return external_bzl_complete(Err(error.clone()), source.observations),
    };
    let (effective_route, observations) = match compute_external_bzl_effective_route(
        ctx,
        key,
        canonical_label.clone(),
        mode,
        source.observations.dupe(),
    )
    .await
    {
        ControlFlow::Continue(value) => value,
        ControlFlow::Break(outcome) => return outcome,
    };
    let child_loads = match prepare_external_bzl_child_loads(
        key,
        &effective_route,
        &loads,
        canonical_label.clone(),
        &observations,
    ) {
        Ok(child_loads) => child_loads,
        Err(outcome) => return outcome,
    };
    let (loaded_modules, observations) = match compute_external_bzl_children(
        ctx,
        key,
        &effective_route,
        mode,
        child_loads,
        observations,
    )
    .await
    {
        ControlFlow::Continue(value) => value,
        ControlFlow::Break(value) => return value,
    };

    let repository_mapping = match external_bzl_route::defining_repository_mapping(&effective_route)
    {
        Ok(mapping) => mapping,
        Err(error) => {
            return external_bzl_complete(
                Err(ExternalBzlModuleError::RepositoryMapping {
                    source: canonical_label,
                    error: ExternalBzlRouteError::Admission(error.into()),
                }),
                observations,
            );
        }
    };
    let identity = BzlModuleIdentity {
        label: canonical_label.clone(),
        source: source.origin,
        repository_mapping,
    };
    if let Err(error) = validate_module_bzl_load_visibilities(
        identity.label.package(),
        loaded_modules
            .iter()
            .map(|(_, child)| successful_external_bzl_module(child)),
    ) {
        return external_bzl_complete(
            Err(ExternalBzlModuleError::Evaluation {
                label: canonical_label,
                message: error.to_string().into(),
            }),
            observations,
        );
    }
    let mut observations = observations;
    let environment = match semantic_evaluation::environment::load(
        ctx,
        key.route.workspace(),
        key.context,
        matches!(mode, ExternalBzlModuleMode::Observed),
        &mut observations,
    )
    .await
    {
        SourcePreparationOutcome::Need(need) => return SourcePreparationOutcome::Need(need),
        SourcePreparationOutcome::Complete(Ok(value)) => value,
        SourcePreparationOutcome::Complete(Err(
            semantic_evaluation::environment::EnvironmentFailure::Path(error),
        )) => return SourcePreparationOutcome::Complete(Err(error)),
        SourcePreparationOutcome::Complete(Err(
            semantic_evaluation::environment::EnvironmentFailure::Message(error),
        )) => {
            // Preparation can fail on caller-dependent physical/work admission.
            let _ = ctx.compute(&BzlLoadCyclePoisonKey).await;
            return external_bzl_complete(
                Err(ExternalBzlModuleError::Evaluation {
                    label: canonical_label,
                    message: error.into(),
                }),
                observations,
            );
        }
    };
    let key = match semantic_evaluation::prepare(
        &identity,
        &source.source_name,
        &source.bytes,
        key.context,
        &environment,
        loaded_modules
            .iter()
            .map(|(raw, child)| (*raw, successful_external_bzl_module(child))),
    ) {
        Ok(key) => key,
        Err(error) => {
            let _ = ctx.compute(&BzlLoadCyclePoisonKey).await;
            return external_bzl_complete(
                Err(ExternalBzlModuleError::Evaluation {
                    label: canonical_label,
                    message: error.into(),
                }),
                observations,
            );
        }
    };
    let semantic = match ctx.compute(&key).await {
        Ok(value) => value,
        Err(error) => {
            return external_bzl_complete(
                Err(ExternalBzlModuleError::SourceCompute {
                    label: canonical_label,
                    message: error.to_string().into(),
                }),
                observations,
            );
        }
    };
    if capture_events {
        *event_batch = semantic.captured_loading_events();
    }
    let result = semantic.result().cloned().map_err(|error| {
        use semantic_evaluation::SemanticBzlEvaluationError as Error;
        match error {
            Error::Parse(message) => ExternalBzlModuleError::Parse {
                label: canonical_label.clone(),
                message: message.clone(),
            },
            Error::Freeze(message) => ExternalBzlModuleError::Freeze {
                label: canonical_label.clone(),
                message: message.clone(),
            },
            Error::Evaluation(message) | Error::Resource(message) => {
                ExternalBzlModuleError::Evaluation {
                    label: canonical_label.clone(),
                    message: message.clone(),
                }
            }
        }
    });
    external_bzl_complete(result, observations)
}

fn stores_external_bzl_event_batch(value: &ExternalBzlDriverOutcome) -> bool {
    matches!(value, SourcePreparationOutcome::Complete(Ok(_)))
}

#[async_trait]
impl Key for ExternalBzlModuleEvalKey {
    type Value = SourcePreparationOutcome<ExternalBzlModuleCarrier>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = compute_external_bzl_module(
            ctx,
            self,
            ExternalBzlModuleMode::Legacy,
            capture_events,
            &mut event_batch,
        )
        .await;
        if capture_events && stores_external_bzl_event_batch(&value) {
            store_loading_event_batch(ctx, event_batch);
        }
        match value {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                debug_assert!(observations.observations().is_empty());
                SourcePreparationOutcome::Complete(result)
            }
            SourcePreparationOutcome::Complete(Err(error)) => {
                panic!("legacy external bzl module produced frontier error: {error}")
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

#[async_trait]
impl Key for ExternalBzlModuleObservationKey {
    type Value =
        SourcePreparationOutcome<Result<ObservedExternalBzlModule, ObservedPathFrontierError>>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = compute_external_bzl_module(
            ctx,
            &self.0,
            ExternalBzlModuleMode::Observed,
            capture_events,
            &mut event_batch,
        )
        .await;
        if capture_events && stores_external_bzl_event_batch(&value) {
            store_loading_event_batch(ctx, event_batch);
        }
        match value {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => {
                SourcePreparationOutcome::Complete(Err(error))
            }
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                SourcePreparationOutcome::Complete(Ok(ObservedExternalBzlModule {
                    result,
                    observations,
                }))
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

mod root_package_syntax;
use root_package_syntax::RootPackageSyntaxKey;

type RootPackageLoadCarrier = Arc<Result<LoadedPackage, RootPackageLoadError>>;
type RootPackageLoadDriverOutcome = SourcePreparationOutcome<
    Result<(RootPackageLoadCarrier, PathObservationEpoch), ObservedPathFrontierError>,
>;

fn root_package_driver_complete(
    result: Result<LoadedPackage, RootPackageLoadError>,
    observations: PathObservationEpoch,
) -> RootPackageLoadDriverOutcome {
    SourcePreparationOutcome::Complete(Ok((Arc::new(result), observations)))
}

fn merge_root_package_observations(
    mode: HostPackageLoadMode,
    current: PathObservationEpoch,
    incoming: &PathObservationEpoch,
) -> Result<PathObservationEpoch, ObservedPathFrontierError> {
    match mode {
        HostPackageLoadMode::Legacy => {
            debug_assert!(incoming.observations().is_empty());
            Ok(current)
        }
        HostPackageLoadMode::Observed => union_host_observations(&current, incoming),
    }
}

type RootPackageModuleOutcome = Result<DefinitionBzlModuleCarrier, RootPackageLoadDriverOutcome>;

struct RootPackageChildBreak(RootPackageLoadDriverOutcome);

impl crate::path_need_lookahead::PathNeedBreak for RootPackageChildBreak {
    fn into_need(self) -> Result<SourcePreparationNeeds, Self> {
        match self.0 {
            SourcePreparationOutcome::Need(need) => Ok(need),
            other => Err(Self(other)),
        }
    }

    fn from_need(need: SourcePreparationNeeds) -> Self {
        Self(SourcePreparationOutcome::Need(need))
    }
}

fn root_package_load_terminal(
    error: RootPackageLoadErrorInner,
    observations: &PathObservationEpoch,
) -> RootPackageLoadDriverOutcome {
    root_package_driver_complete(Err(RootPackageLoadError::new(error)), observations.dupe())
}

async fn load_root_package_host_bzl(
    key: &RootPackageLoadKey,
    ctx: &mut DiceComputations<'_>,
    mode: HostPackageLoadMode,
    label: HostRootBzlLabel,
    origin: Arc<str>,
    load: &str,
    observations: &mut PathObservationEpoch,
) -> RootPackageModuleOutcome {
    let child = match mode {
        HostPackageLoadMode::Legacy => host_dice_invariant(
            ctx.compute(&HostBzlModuleEvalKey::new(
                key.workspace.dupe(),
                label.clone(),
            ))
            .await,
        )
        .map(|result| Ok((result, PathObservationEpoch::empty()))),
        HostPackageLoadMode::Observed => host_dice_invariant(
            ctx.compute(&HostBzlModuleObservationKey::new(
                key.workspace.dupe(),
                label.clone(),
            ))
            .await,
        )
        .map(|value| {
            value.map(|observed| (observed.result.dupe(), observed.observations().dupe()))
        }),
    };
    let (child, incoming) = match child {
        SourcePreparationOutcome::Need(need) => {
            return Err(SourcePreparationOutcome::Need(need));
        }
        SourcePreparationOutcome::Complete(Err(error)) => {
            return Err(SourcePreparationOutcome::Complete(Err(error)));
        }
        SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    *observations = merge_root_package_observations(mode, observations.dupe(), &incoming)
        .map_err(|error| SourcePreparationOutcome::Complete(Err(error)))?;
    match child.as_ref() {
        Ok(_) => Ok(DefinitionBzlModuleCarrier::Root(child)),
        Err(error) => Err(root_package_load_terminal(
            RootPackageLoadErrorInner::Bzl {
                origin,
                load: Arc::from(load),
                label,
                error: Arc::new(error.clone()),
            },
            observations,
        )),
    }
}

async fn load_root_package_external_route(
    key: &RootPackageLoadKey,
    ctx: &mut DiceComputations<'_>,
    mode: HostPackageLoadMode,
    apparent_repo: &slug_identity_v2::ApparentRepoName,
    load: &str,
    observations: &mut PathObservationEpoch,
) -> Result<HostRepositorySourceRoute, RootPackageLoadDriverOutcome> {
    let route = match mode {
        HostPackageLoadMode::Legacy => match ctx
            .compute(
                &HostRootRepositoryLoadRouteKey::for_root_build(
                    key.workspace.dupe(),
                    apparent_repo.clone(),
                )
                .expect("root BUILD load has nonroot repo"),
            )
            .await
        {
            Err(error) => {
                return Err(root_package_load_terminal(
                    RootPackageLoadErrorInner::ExternalInfrastructure {
                        load: Arc::from(load),
                        message: Arc::from(error.to_string()),
                    },
                    observations,
                ));
            }
            Ok(SourcePreparationOutcome::Need(need)) => {
                return Err(SourcePreparationOutcome::Need(need));
            }
            Ok(SourcePreparationOutcome::Complete(route)) => route.as_ref().clone(),
        },
        HostPackageLoadMode::Observed => match ctx
            .compute(
                &HostRootRepositoryLoadRouteObservationKey::for_root_build(
                    key.workspace.dupe(),
                    apparent_repo.clone(),
                )
                .expect("root BUILD load has nonroot repo"),
            )
            .await
        {
            Err(error) => {
                return Err(root_package_load_terminal(
                    RootPackageLoadErrorInner::ExternalInfrastructure {
                        load: Arc::from(load),
                        message: Arc::from(error.to_string()),
                    },
                    observations,
                ));
            }
            Ok(SourcePreparationOutcome::Need(need)) => {
                return Err(SourcePreparationOutcome::Need(need));
            }
            Ok(SourcePreparationOutcome::Complete(Err(error))) => {
                return Err(match error.selected_frontier() {
                    HostSelectedObservationFrontier::Path(error) => {
                        SourcePreparationOutcome::Complete(Err(error))
                    }
                    HostSelectedObservationFrontier::Infrastructure(message) => {
                        root_package_load_terminal(
                            RootPackageLoadErrorInner::ExternalInfrastructure {
                                load: Arc::from(load),
                                message,
                            },
                            observations,
                        )
                    }
                });
            }
            Ok(SourcePreparationOutcome::Complete(Ok(observed))) => {
                *observations = merge_root_package_observations(
                    mode,
                    observations.dupe(),
                    observed.observations(),
                )
                .map_err(|error| SourcePreparationOutcome::Complete(Err(error)))?;
                observed.result().as_ref().clone()
            }
        },
    };
    route.map(|route| route.source().clone()).map_err(|error| {
        root_package_load_terminal(
            RootPackageLoadErrorInner::ExternalRoute {
                load: Arc::from(load),
                apparent_repo: apparent_repo.clone(),
                error,
            },
            observations,
        )
    })
}

async fn load_root_package_external_bzl(
    ctx: &mut DiceComputations<'_>,
    mode: HostPackageLoadMode,
    route: HostRepositorySourceRoute,
    label: RepositoryBzlLabel,
    origin: Arc<str>,
    load: &str,
    observations: &mut PathObservationEpoch,
) -> RootPackageModuleOutcome {
    let canonical = label.canonical_label(&route);
    let child = match mode {
        HostPackageLoadMode::Legacy => match ctx
            .compute(&ExternalBzlModuleEvalKey::from_source_route(
                route,
                label,
                BzlModuleContext::Build,
            ))
            .await
        {
            Ok(SourcePreparationOutcome::Need(need)) => {
                return Err(SourcePreparationOutcome::Need(need));
            }
            Ok(SourcePreparationOutcome::Complete(result)) => result,
            Err(error) => {
                return Err(root_package_load_terminal(
                    RootPackageLoadErrorInner::ExternalInfrastructure {
                        load: Arc::from(load),
                        message: Arc::from(error.to_string()),
                    },
                    observations,
                ));
            }
        },
        HostPackageLoadMode::Observed => match ctx
            .compute(&ExternalBzlModuleObservationKey::from_source_route(
                route,
                label,
                BzlModuleContext::Build,
            ))
            .await
        {
            Ok(SourcePreparationOutcome::Need(need)) => {
                return Err(SourcePreparationOutcome::Need(need));
            }
            Ok(SourcePreparationOutcome::Complete(Err(error))) => {
                return Err(SourcePreparationOutcome::Complete(Err(error)));
            }
            Ok(SourcePreparationOutcome::Complete(Ok(observed))) => {
                *observations = merge_root_package_observations(
                    mode,
                    observations.dupe(),
                    observed.observations(),
                )
                .map_err(|error| SourcePreparationOutcome::Complete(Err(error)))?;
                observed.result().dupe()
            }
            Err(error) => {
                return Err(root_package_load_terminal(
                    RootPackageLoadErrorInner::ExternalInfrastructure {
                        load: Arc::from(load),
                        message: Arc::from(error.to_string()),
                    },
                    observations,
                ));
            }
        },
    };
    match child.as_ref() {
        Ok(_) => Ok(DefinitionBzlModuleCarrier::Selected(child)),
        Err(error) => Err(root_package_load_terminal(
            RootPackageLoadErrorInner::ExternalBzl {
                origin,
                load: Arc::from(load),
                label: canonical,
                error: Arc::new(error.clone()),
            },
            observations,
        )),
    }
}

async fn load_root_runfiles_repository_mapping(
    key: &RootPackageLoadKey,
    ctx: &mut DiceComputations<'_>,
    mode: HostPackageLoadMode,
    observations: &mut PathObservationEpoch,
) -> Result<Arc<RunfilesRepositoryMapping>, RootPackageLoadDriverOutcome> {
    let result = match mode {
        HostPackageLoadMode::Legacy => match ctx
            .compute(&HostRootRepositoryMappingKey::new(key.workspace.dupe()))
            .await
        {
            Err(error) => {
                return Err(root_package_load_terminal(
                    RootPackageLoadErrorInner::RepositoryMappingInfrastructure {
                        message: Arc::from(error.to_string()),
                    },
                    observations,
                ));
            }
            Ok(SourcePreparationOutcome::Need(need)) => {
                return Err(SourcePreparationOutcome::Need(need));
            }
            Ok(SourcePreparationOutcome::Complete(result)) => result,
        },
        HostPackageLoadMode::Observed => match ctx
            .compute(&HostRootRepositoryMappingObservationKey::new(
                key.workspace.dupe(),
            ))
            .await
        {
            Err(error) => {
                return Err(root_package_load_terminal(
                    RootPackageLoadErrorInner::RepositoryMappingInfrastructure {
                        message: Arc::from(error.to_string()),
                    },
                    observations,
                ));
            }
            Ok(SourcePreparationOutcome::Need(need)) => {
                return Err(SourcePreparationOutcome::Need(need));
            }
            Ok(SourcePreparationOutcome::Complete(Err(error))) => {
                return Err(match error.selected_frontier() {
                    HostSelectedObservationFrontier::Path(error) => {
                        SourcePreparationOutcome::Complete(Err(error))
                    }
                    HostSelectedObservationFrontier::Infrastructure(message) => {
                        root_package_load_terminal(
                            RootPackageLoadErrorInner::RepositoryMappingInfrastructure { message },
                            observations,
                        )
                    }
                });
            }
            Ok(SourcePreparationOutcome::Complete(Ok(observed))) => {
                *observations = merge_root_package_observations(
                    mode,
                    observations.dupe(),
                    observed.observations(),
                )
                .map_err(|error| SourcePreparationOutcome::Complete(Err(error)))?;
                observed.result().dupe()
            }
        },
    };
    let mapping = result.as_ref().as_ref().map_err(|error| {
        root_package_load_terminal(
            RootPackageLoadErrorInner::RepositoryMapping {
                message: Arc::from(error.to_string()),
            },
            observations,
        )
    })?;
    let view = mapping.view().ok_or_else(|| {
        root_package_load_terminal(
            RootPackageLoadErrorInner::RepositoryMapping {
                message: Arc::from("selected root mapping has no root repository view"),
            },
            observations,
        )
    })?;
    if !view.canonical_repo().is_root() || !view.mapping_context().is_root() {
        return Err(root_package_load_terminal(
            RootPackageLoadErrorInner::RepositoryMapping {
                message: Arc::from("selected root mapping has a nonroot context"),
            },
            observations,
        ));
    }
    Ok(Arc::new(RunfilesRepositoryMapping::new_checked(
        view.checked_ordered_mapping(),
        None,
    )))
}

fn root_package_load_origin(
    cached: &mut Option<Arc<str>>,
    package: &PackagePath,
    relative_build: &[u8],
) -> Arc<str> {
    cached
        .get_or_insert_with(|| {
            let build_name: String = relative_build.iter().copied().map(char::from).collect();
            Arc::from(if package.as_str().is_empty() {
                build_name
            } else {
                format!("{package}/{build_name}")
            })
        })
        .dupe()
}

async fn compute_root_package(
    key: &RootPackageLoadKey,
    ctx: &mut DiceComputations<'_>,
    mode: HostPackageLoadMode,
    capture_events: bool,
    event_batch: &mut package_events::PackageEvents,
) -> CancellableResult<RootPackageLoadDriverOutcome> {
    use crate::query_qualification::LoadingQueryPhase as Phase;
    use crate::query_qualification::LoadingQueryWork as Work;

    let work = Work::from_ctx(ctx);
    let source_timer = Work::timer(work.as_ref(), Phase::RootSource);
    let anchor = match mode {
        HostPackageLoadMode::Legacy => ctx
            .compute_cancellable(&RootModuleLoadingAnchorKey::new(key.workspace.dupe()))
            .await?
            .map(|result| Ok((result.as_ref().clone(), PathObservationEpoch::empty()))),
        HostPackageLoadMode::Observed => ctx
            .compute_cancellable(&RootModuleLoadingAnchorObservationKey::new(
                key.workspace.dupe(),
            ))
            .await?
            .map(|value| {
                value.map(|observed| (observed.result().clone(), observed.observations().dupe()))
            }),
    };
    let (anchor, mut observations) = match anchor {
        SourcePreparationOutcome::Need(need) => return Ok(SourcePreparationOutcome::Need(need)),
        SourcePreparationOutcome::Complete(Err(error)) => {
            return Ok(SourcePreparationOutcome::Complete(Err(error)));
        }
        SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    let anchor = match anchor {
        Ok(anchor) => anchor,
        Err(error) => {
            return Ok(root_package_driver_complete(
                Err(RootPackageLoadError::new(
                    RootPackageLoadErrorInner::RootModule(error),
                )),
                observations,
            ));
        }
    };
    let (module_name, module_version) = anchor.associated_module_metadata();
    let associated_module_metadata = Some((module_name.into(), module_version.into()));

    let source = match mode {
        HostPackageLoadMode::Legacy => ctx
            .compute_cancellable(&RootPackageSourceKey::for_build(
                key.workspace.dupe(),
                key.package.clone(),
            ))
            .await?
            .map(|result| Ok((result.as_ref().clone(), PathObservationEpoch::empty()))),
        HostPackageLoadMode::Observed => ctx
            .compute_cancellable(&RootPackageSourceObservationKey::for_build(
                key.workspace.dupe(),
                key.package.clone(),
            ))
            .await?
            .map(|value| {
                value.map(|observed| (observed.result().clone(), observed.observations().dupe()))
            }),
    };
    let (source, incoming) = match source {
        SourcePreparationOutcome::Need(need) => return Ok(SourcePreparationOutcome::Need(need)),
        SourcePreparationOutcome::Complete(Err(error)) => {
            return Ok(SourcePreparationOutcome::Complete(Err(error)));
        }
        SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    observations = match merge_root_package_observations(mode, observations, &incoming) {
        Ok(observations) => observations,
        Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
    };
    #[cfg(test)]
    if matches!(mode, HostPackageLoadMode::Observed) {
        if let Ok(forced) = ctx
            .per_transaction_data()
            .data
            .get::<ForceRootPackageObservationOuter>()
        {
            return Ok(SourcePreparationOutcome::Complete(Err(forced.0.clone())));
        }
    }
    let source = match source {
        Ok(source) => source,
        Err(error) => {
            return Ok(root_package_driver_complete(
                Err(RootPackageLoadError::new(
                    RootPackageLoadErrorInner::Source(error),
                )),
                observations,
            ));
        }
    };
    let syntax = match ctx
        .compute_cancellable(&RootPackageSyntaxKey {
            package: key.clone(),
            mode,
        })
        .await?
    {
        Ok(syntax) => syntax,
        Err(outcome) => return Ok(outcome),
    };
    debug_assert!(
        Arc::ptr_eq(&syntax.bytes, source.bytes())
            || syntax.bytes.as_ref() == source.bytes().as_ref()
    );
    debug_assert_eq!(&syntax.logical_path, source.logical_path());
    debug_assert_eq!(&syntax.relative_build, source.relative_path());
    let loads = match &syntax.result {
        Ok(loads) => loads,
        Err(error) => {
            return Ok(root_package_driver_complete(
                Err(error.clone()),
                observations,
            ));
        }
    };
    drop(source_timer);
    let loads_timer = Work::timer(work.as_ref(), Phase::RootLoads);
    let mut loaded_modules = Vec::new();
    let mut build_origin = None;
    // Passive loading presents child prints directly. Speculative siblings
    // require captured events so only the settled closure presents them.
    let mut lookahead = (mode == HostPackageLoadMode::Observed && capture_events)
        .then(crate::path_need_lookahead::HomogeneousPathLookahead::new);
    for load in loads.iter().map(String::as_str) {
        if lookahead.as_ref().is_some_and(|window| !window.can_inspect_next()) {
            break;
        }
        let result = async {
            let resolved = resolve_root_package_direct_load(&key.package, load).map_err(|error| {
                root_package_load_terminal(
                    RootPackageLoadErrorInner::LoadLabel {
                        package: key.package.clone(),
                        error,
                    },
                    &observations,
                )
            })?;
            let origin =
                root_package_load_origin(&mut build_origin, &key.package, source.relative_path());
            let module = match resolved {
                RootPackageDirectLoad::Root(label) => {
                    load_root_package_host_bzl(key, ctx, mode, label, origin, load, &mut observations)
                        .await
                }
                RootPackageDirectLoad::External {
                    apparent_repo,
                    label,
                } => match load_root_package_external_route(
                    key,
                    ctx,
                    mode,
                    &apparent_repo,
                    load,
                    &mut observations,
                )
                .await
                {
                    Ok(route) => {
                        load_root_package_external_bzl(
                            ctx,
                            mode,
                            route,
                            label,
                            origin,
                            load,
                            &mut observations,
                        )
                        .await
                    }
                    Err(outcome) => Err(outcome),
                },
            }?;
            loaded_modules.push((load, module));
            Ok(())
        }
        .await;
        if let Some(window) = &mut lookahead {
            let observation = window.observe(ctx, result.map_err(RootPackageChildBreak));
            #[cfg(test)]
            crate::path_need_lookahead::assert_observer_layout(&observation);
            if let ControlFlow::Break(RootPackageChildBreak(outcome)) = observation.await {
                return Ok(outcome);
            }
        } else if let Err(outcome) = result {
            return Ok(outcome);
        }
    }
    if let Some(window) = lookahead
        && let Err(RootPackageChildBreak(outcome)) = window.finish::<RootPackageChildBreak>()
    {
        return Ok(outcome);
    }
    drop(loads_timer);
    let _eval_timer = Work::timer(work.as_ref(), Phase::RootEvaluation);
    let repository_mapping =
        match load_root_runfiles_repository_mapping(key, ctx, mode, &mut observations).await {
            Ok(mapping) => mapping,
            Err(outcome) => return Ok(outcome),
        };
    let package_dir = source.package_root().as_path().join(key.package.as_str());
    let attempts = evaluate_host_package_attempts_driver(
        ctx,
        HostPackageAttemptInput {
            canonical_repository_route: None,
            repository_features: source.repository_features().dupe(),
            associated_module_metadata,
            workspace: key.workspace.dupe(),
            logical_package_root: source.package_root().dupe(),
            package: key.package.clone(),
            package_identifier: PackageIdentifier::new(
                CanonicalRepoName::root(),
                key.package.clone(),
            ),
            package_dir,
            build_file: source.logical_path().as_path().to_path_buf(),
            source: source.bytes().dupe(),
            package_label: CompactString::new(key.package.as_str()),
            loaded_modules: PackageDirectLoads::Root(&loaded_modules),
            capture_events,
        },
        mode,
        repository_mapping,
        HostGlobBoundaryScope::Root,
        capture_events,
        None,
    )
    .await?;
    let HostPackageAttemptCompletion {
        terminal,
        observations: incoming,
        events,
        ..
    } = match attempts {
        SourcePreparationOutcome::Need(need) => return Ok(SourcePreparationOutcome::Need(need)),
        SourcePreparationOutcome::Complete(Err(error)) => {
            return Ok(SourcePreparationOutcome::Complete(Err(error)));
        }
        SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    observations = match merge_root_package_observations(mode, observations, &incoming) {
        Ok(observations) => observations,
        Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
    };
    *event_batch = events;
    Ok(root_package_driver_complete(
        terminal
            .result
            .map_err(|error| RootPackageLoadError::new(RootPackageLoadErrorInner::Attempt(error))),
        observations,
    ))
}

fn stores_root_package_event_batch(value: &RootPackageLoadDriverOutcome) -> bool {
    matches!(value, SourcePreparationOutcome::Complete(Ok(_)))
}

impl Key for RootPackageLoadKey {
    type Value = SourcePreparationOutcome<RootPackageLoadCarrier>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = compute_root_package(
            self,
            ctx,
            HostPackageLoadMode::Legacy,
            capture_events,
            &mut event_batch,
        )
        .await?;
        if capture_events && stores_root_package_event_batch(&value) {
            store_loading_event_batch(ctx, event_batch);
        }
        Ok(match value {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                debug_assert!(observations.observations().is_empty());
                SourcePreparationOutcome::Complete(result)
            }
            SourcePreparationOutcome::Complete(Err(error)) => {
                panic!("legacy root package produced frontier error: {error}")
            }
        })
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

impl Key for RootPackageLoadObservationKey {
    type Value =
        SourcePreparationOutcome<Result<ObservedRootPackageLoad, ObservedPathFrontierError>>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = compute_root_package(
            &self.0,
            ctx,
            HostPackageLoadMode::Observed,
            capture_events,
            &mut event_batch,
        )
        .await?;
        if capture_events && stores_root_package_event_batch(&value) {
            store_loading_event_batch(ctx, event_batch);
        }
        Ok(match value {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => {
                SourcePreparationOutcome::Complete(Err(error))
            }
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                SourcePreparationOutcome::Complete(Ok(ObservedRootPackageLoad {
                    result,
                    observations,
                }))
            }
        })
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

fn loaded_external_target_kind(
    target: &crate::package::PackageTarget,
    targets: &[crate::package::PackageTarget],
    projection: RepositoryPackageProjection,
) -> Option<&'static str> {
    match &target.kind {
        PackageTargetKind::ExportedFile
        | PackageTargetKind::Filegroup { .. }
        | PackageTargetKind::Alias { .. }
        | PackageTargetKind::LabelFlag(_)
        | PackageTargetKind::ConfigSetting { .. } => None,
        // Native toolchain and Java plugin alias targets remain typed native
        // when the external BUILD uses `load()`. The load gate only protects
        // target kinds whose loaded form is not yet represented.
        PackageTargetKind::NativeToolchain(_) | PackageTargetKind::JavaPluginsFlagAlias => None,
        PackageTargetKind::Genrule(_) => None,
        PackageTargetKind::TestSuite { .. } => Some("test_suite"),
        // Ordinary external Query already validates and projects native
        // group contents and includes regardless of BUILD load provenance.
        PackageTargetKind::PackageGroup { .. } => (projection
            != RepositoryPackageProjection::UnconfiguredQuery)
            .then_some("package_group"),
        PackageTargetKind::GeneratedFile {
            generating_rule, ..
        } => (!targets.iter().any(|target| {
            target.name == generating_rule.as_str()
                && matches!(target.kind, PackageTargetKind::Genrule(_))
        }))
        .then_some("generated file"),
        PackageTargetKind::StarlarkRule(_) => None,
    }
}

fn loaded_external_starlark_rule_reason<'a>(
    loaded: &'a LoadedPackage,
    repo: &CanonicalRepoName,
    projection: RepositoryPackageProjection,
) -> Option<(&'a str, LoadedStarlarkRuleReason)> {
    loaded.targets.iter().find_map(|target| {
        let PackageTargetKind::StarlarkRule(implementation) = &target.kind else {
            return None;
        };
        let capability = target
            .rule_capability()
            .expect("Starlark rule retains its exported capability");
        let query = projection == RepositoryPackageProjection::UnconfiguredQuery;
        let supported_visibility = if query {
            target
                .visibility
                .supports_external_starlark_query_rule(&loaded.default_visibility)
        } else {
            target
                .visibility
                .supports_external_starlark_rule(&loaded.default_visibility, repo)
        };
        let reason = if !supported_visibility {
            Some(LoadedStarlarkRuleReason::Visibility)
        } else if !query && capability.test_kind.is_some() {
            Some(LoadedStarlarkRuleReason::Test)
        } else if !query && capability.executable {
            Some(LoadedStarlarkRuleReason::Executable)
        } else if implementation.schema().len() != implementation.values().len()
            || implementation
                .schema()
                .iter()
                .zip(implementation.values())
                .any(|(schema, value)| schema.declaration_name() != value.declaration_name)
        {
            Some(LoadedStarlarkRuleReason::SchemaValues)
        } else {
            implementation
                .schema()
                .iter()
                .zip(implementation.values())
                .find_map(|(schema, value)| {
                    if !schema.dependency_reachable()
                        || (query && value.explicit_output_labels(schema).is_some())
                    {
                        return None;
                    }
                    let mut labels = Vec::new();
                    value.value.labels(&mut labels);
                    if labels.is_empty()
                        || (schema.is_builtin()
                            && matches!(
                                schema.declaration_name(),
                                "visibility" | "transitive_configs"
                            ))
                    {
                        return None;
                    }
                    // Query projects this typed aggregate as selector edges,
                    // separately from ordinary branch label values.
                    ((!query && schema.declaration_name() == "$config_dependencies")
                        || !schema.ordinary_dependency())
                    .then(|| {
                        LoadedStarlarkRuleReason::ReachableLabels(Arc::from(schema.query_name()))
                    })
                })
                .or_else(|| {
                    implementation
                        .configured_dependency_attributes()
                        .find(|attribute| {
                            let ConfiguredDependencyDefault::ConfigurationField(identity) =
                                attribute.default()
                            else {
                                return false;
                            };
                            // Bazel 9.2's CppConfiguration and CoverageConfiguration
                            // StarlarkConfigurationField annotations omit defaultLabel.
                            // The configured option may still have a value. Leave
                            // other fields deferred in the newly admitted capability.
                            let field = identity.field();
                            attribute.is_hidden()
                                || (query
                                    && capability.executable
                                    && field.cpp_field().is_none()
                                    && field.coverage_field().is_none())
                        })
                        .map(|attribute| {
                            LoadedStarlarkRuleReason::HiddenConfigurationField(Arc::from(
                                attribute.name(),
                            ))
                        })
                })
        };
        reason.map(|reason| (target.name.as_str(), reason))
    })
}

#[derive(Clone, Copy)]
enum RepositoryPackageInventoryMode {
    Legacy,
    Observed,
}

type RepositoryPackageInventoryCarrier = Arc<Result<LoadedPackage, RepositoryPackageLoadError>>;
type RepositoryPackageInventoryDriverOutcome = SourcePreparationOutcome<
    Result<(RepositoryPackageInventoryCarrier, PathObservationEpoch), ObservedPathFrontierError>,
>;

fn repository_package_driver_complete(
    result: Result<LoadedPackage, RepositoryPackageLoadError>,
    observations: PathObservationEpoch,
) -> RepositoryPackageInventoryDriverOutcome {
    SourcePreparationOutcome::Complete(Ok((Arc::new(result), observations)))
}

fn finish_repository_package_observed_child<T>(
    outcome: SourcePreparationOutcome<Result<T, ObservedPathFrontierError>>,
) -> ControlFlow<RepositoryPackageInventoryDriverOutcome, T> {
    match outcome {
        SourcePreparationOutcome::Need(need) => {
            ControlFlow::Break(SourcePreparationOutcome::Need(need))
        }
        SourcePreparationOutcome::Complete(Err(error)) => {
            ControlFlow::Break(SourcePreparationOutcome::Complete(Err(error)))
        }
        SourcePreparationOutcome::Complete(Ok(value)) => ControlFlow::Continue(value),
    }
}

fn merge_repository_package_observations(
    current: &PathObservationEpoch,
    incoming: &PathObservationEpoch,
) -> Result<PathObservationEpoch, ObservedPathFrontierError> {
    union_host_observations(current, incoming)
}

async fn compute_repository_package_source(
    ctx: &mut DiceComputations<'_>,
    key: &RepositoryPackageInventoryKey,
    mode: RepositoryPackageInventoryMode,
) -> ControlFlow<
    RepositoryPackageInventoryDriverOutcome,
    (RepositoryPackageSource, PathObservationEpoch),
> {
    let package = PackageIdentifier::new(key.route.canonical_repo().clone(), key.package.clone());
    let mut observations = PathObservationEpoch::empty();
    let result = match mode {
        RepositoryPackageInventoryMode::Legacy => {
            let source = match &key.route {
                HostRepositorySourceRoute::Root(route) => {
                    RepositoryPackageSourceKey::new(route.clone(), package)
                }
                HostRepositorySourceRoute::Canonical(input) => {
                    RepositoryPackageSourceKey::new_canonical(input.clone(), package)
                }
            }
            .expect("repository package load route and package agree");
            match ctx.compute(&source).await {
                Ok(SourcePreparationOutcome::Need(need)) => {
                    return ControlFlow::Break(SourcePreparationOutcome::Need(need));
                }
                Ok(SourcePreparationOutcome::Complete(value)) => value.dupe(),
                Err(error) => {
                    return ControlFlow::Break(repository_package_driver_complete(
                        Err(RepositoryPackageLoadError::new(
                            RepositoryPackageLoadErrorInner::SourceCompute {
                                canonical_repo: CompactString::new(
                                    key.route.canonical_repo().as_str(),
                                ),
                                package: key.package.clone(),
                                message: Arc::from(error.to_string()),
                            },
                        )),
                        observations,
                    ));
                }
            }
        }
        RepositoryPackageInventoryMode::Observed => {
            let source = match &key.route {
                HostRepositorySourceRoute::Root(route) => {
                    RepositoryPackageSourceObservationKey::new(route.clone(), package)
                }
                HostRepositorySourceRoute::Canonical(input) => {
                    RepositoryPackageSourceObservationKey::new_canonical(input.clone(), package)
                }
            }
            .expect("repository package load route and package agree");
            match ctx.compute(&source).await {
                Ok(outcome) => match finish_repository_package_observed_child(outcome) {
                    ControlFlow::Continue(value) => {
                        observations = value.observations().dupe();
                        value.result().dupe()
                    }
                    ControlFlow::Break(outcome) => return ControlFlow::Break(outcome),
                },
                Err(error) => {
                    return ControlFlow::Break(repository_package_driver_complete(
                        Err(RepositoryPackageLoadError::new(
                            RepositoryPackageLoadErrorInner::SourceCompute {
                                canonical_repo: CompactString::new(
                                    key.route.canonical_repo().as_str(),
                                ),
                                package: key.package.clone(),
                                message: Arc::from(error.to_string()),
                            },
                        )),
                        observations,
                    ));
                }
            }
        }
    };
    match result.as_ref() {
        Ok(source) => ControlFlow::Continue((source.dupe(), observations)),
        Err(error) => ControlFlow::Break(repository_package_driver_complete(
            Err(RepositoryPackageLoadError::new(
                RepositoryPackageLoadErrorInner::Source {
                    error: error.clone(),
                },
            )),
            observations,
        )),
    }
}

async fn compute_repository_package_child(
    ctx: &mut DiceComputations<'_>,
    mode: RepositoryPackageInventoryMode,
    resolved: ResolvedExternalBzlLoad,
    raw_load: &str,
    build_origin: &Arc<str>,
    mut observations: PathObservationEpoch,
) -> ControlFlow<
    RepositoryPackageInventoryDriverOutcome,
    (ExternalBzlModuleCarrier, PathObservationEpoch),
> {
    let canonical_label = resolved.label.canonical_label(&resolved.route);
    let child_result = match mode {
        RepositoryPackageInventoryMode::Legacy => {
            let child = ExternalBzlModuleEvalKey::from_source_route(
                resolved.route,
                resolved.label,
                BzlModuleContext::Build,
            );
            match ctx.compute(&child).await {
                Ok(SourcePreparationOutcome::Need(need)) => {
                    return ControlFlow::Break(SourcePreparationOutcome::Need(need));
                }
                Ok(SourcePreparationOutcome::Complete(value)) => value,
                Err(error) => {
                    return ControlFlow::Break(repository_package_driver_complete(
                        Err(RepositoryPackageLoadError::new(
                            RepositoryPackageLoadErrorInner::Bzl {
                                origin: build_origin.dupe(),
                                raw_load: Arc::from(raw_load),
                                canonical_label: canonical_label.clone(),
                                error: Arc::new(ExternalBzlModuleError::SourceCompute {
                                    label: canonical_label,
                                    message: Arc::from(error.to_string()),
                                }),
                            },
                        )),
                        observations,
                    ));
                }
            }
        }
        RepositoryPackageInventoryMode::Observed => {
            let child = ExternalBzlModuleObservationKey::from_source_route(
                resolved.route,
                resolved.label,
                BzlModuleContext::Build,
            );
            match ctx.compute(&child).await {
                Ok(outcome) => match finish_repository_package_observed_child(outcome) {
                    ControlFlow::Continue(value) => {
                        observations = match merge_repository_package_observations(
                            &observations,
                            value.observations(),
                        ) {
                            Ok(observations) => observations,
                            Err(error) => {
                                return ControlFlow::Break(SourcePreparationOutcome::Complete(
                                    Err(error),
                                ));
                            }
                        };
                        value.result().dupe()
                    }
                    ControlFlow::Break(outcome) => return ControlFlow::Break(outcome),
                },
                Err(error) => {
                    return ControlFlow::Break(repository_package_driver_complete(
                        Err(RepositoryPackageLoadError::new(
                            RepositoryPackageLoadErrorInner::Bzl {
                                origin: build_origin.dupe(),
                                raw_load: Arc::from(raw_load),
                                canonical_label: canonical_label.clone(),
                                error: Arc::new(ExternalBzlModuleError::SourceCompute {
                                    label: canonical_label,
                                    message: Arc::from(error.to_string()),
                                }),
                            },
                        )),
                        observations,
                    ));
                }
            }
        }
    };
    match child_result.as_ref() {
        Ok(_) => ControlFlow::Continue((child_result, observations)),
        Err(error) => ControlFlow::Break(repository_package_driver_complete(
            Err(RepositoryPackageLoadError::new(
                RepositoryPackageLoadErrorInner::Bzl {
                    origin: build_origin.dupe(),
                    raw_load: Arc::from(raw_load),
                    canonical_label,
                    error: Arc::new(error.clone()),
                },
            )),
            observations,
        )),
    }
}

enum RepositoryPackageChildLoad {
    Resolved(String, ResolvedExternalBzlLoad),
    Canonical(String),
}

struct RepositoryPackageChildBreak(RepositoryPackageInventoryDriverOutcome);

impl crate::path_need_lookahead::PathNeedBreak for RepositoryPackageChildBreak {
    fn into_need(self) -> Result<SourcePreparationNeeds, Self> {
        match self.0 {
            SourcePreparationOutcome::Need(need) => Ok(need),
            other => Err(Self(other)),
        }
    }

    fn from_need(need: SourcePreparationNeeds) -> Self {
        Self(SourcePreparationOutcome::Need(need))
    }

    #[cfg(feature = "native-probe-observer")]
    fn lookahead_extended(added: usize) {
        repository_package_child_probe::lookahead_extended(added);
    }
}

fn repository_package_child_stop(
    stop: RepositoryPackageChildBreak,
) -> RepositoryPackageInventoryDriverOutcome {
    #[cfg(feature = "native-probe-observer")]
    if let SourcePreparationOutcome::Need(need) = &stop.0 {
        repository_package_child_probe::returned_need(need);
    }
    stop.0
}

async fn compute_repository_package_children(
    ctx: &mut DiceComputations<'_>,
    key: &RepositoryPackageInventoryKey,
    mode: RepositoryPackageInventoryMode,
    loads: Vec<RepositoryPackageChildLoad>,
    source_label: CanonicalLabel,
    build_origin: &Arc<str>,
    mut observations: PathObservationEpoch,
) -> ControlFlow<
    RepositoryPackageInventoryDriverOutcome,
    (
        Vec<(String, ExternalBzlModuleCarrier)>,
        PathObservationEpoch,
    ),
> {
    #[cfg(feature = "native-probe-observer")]
    repository_package_child_probe::entered();
    let mut loaded_modules = Vec::with_capacity(loads.len());
    let mut lookahead = crate::path_need_lookahead::HomogeneousPathLookahead::new();
    for load in loads {
        if !lookahead.can_inspect_next() {
            break;
        }
        // Each source-order row includes both route resolution and module
        // loading. Only a complete row updates evaluator scratch; a pending
        // metadata frontier keeps the prior observation prefix intact.
        let result = async {
            let (raw_load, resolved, incoming) = match load {
                RepositoryPackageChildLoad::Resolved(raw_load, resolved) => {
                    (raw_load, resolved, observations.dupe())
                }
                RepositoryPackageChildLoad::Canonical(raw_load) => {
                    let external_mode = match mode {
                        RepositoryPackageInventoryMode::Legacy => ExternalBzlModuleMode::Legacy,
                        RepositoryPackageInventoryMode::Observed => ExternalBzlModuleMode::Observed,
                    };
                    match resolve_external_bzl_child_route(
                        ctx,
                        &key.route,
                        &key.package,
                        source_label.clone(),
                        external_mode,
                        &raw_load,
                        observations.dupe(),
                    )
                    .await
                    {
                        ControlFlow::Continue((resolved, incoming)) => {
                            (raw_load, resolved, incoming)
                        }
                        ControlFlow::Break(outcome) => {
                            return Err(RepositoryPackageChildBreak(
                                project_repository_load_resolution_error(
                                    outcome,
                                    build_origin,
                                    &raw_load,
                                    source_label.clone(),
                                ),
                            ));
                        }
                    }
                }
            };
            match compute_repository_package_child(
                ctx,
                mode,
                resolved,
                &raw_load,
                build_origin,
                incoming,
            )
            .await
            {
                ControlFlow::Continue((module, incoming)) => {
                    observations = incoming;
                    loaded_modules.push((raw_load, module));
                    Ok(())
                }
                ControlFlow::Break(outcome) => Err(RepositoryPackageChildBreak(outcome)),
            }
        }
        .await;
        let observation = lookahead.observe(ctx, result);
        #[cfg(test)]
        crate::path_need_lookahead::assert_observer_layout(&observation);
        if let ControlFlow::Break(stop) = observation.await {
            return ControlFlow::Break(repository_package_child_stop(stop));
        }
    }
    if let Err(stop) = lookahead.finish::<RepositoryPackageChildBreak>() {
        return ControlFlow::Break(repository_package_child_stop(stop));
    }
    ControlFlow::Continue((loaded_modules, observations))
}

fn project_repository_load_resolution_error(
    outcome: ExternalBzlDriverOutcome,
    build_origin: &Arc<str>,
    raw_load: &str,
    source_label: CanonicalLabel,
) -> RepositoryPackageInventoryDriverOutcome {
    match outcome {
        SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
        SourcePreparationOutcome::Complete(Err(error)) => {
            SourcePreparationOutcome::Complete(Err(error))
        }
        SourcePreparationOutcome::Complete(Ok((result, observations))) => {
            let error = result
                .as_ref()
                .as_ref()
                .err()
                .expect("load resolution break contains an external module error")
                .clone();
            repository_package_driver_complete(
                Err(RepositoryPackageLoadError::new(
                    RepositoryPackageLoadErrorInner::Bzl {
                        origin: build_origin.dupe(),
                        raw_load: Arc::from(raw_load),
                        canonical_label: source_label,
                        error: Arc::new(error),
                    },
                )),
                observations,
            )
        }
    }
}

struct PreparedRepositoryPackageEvaluation {
    repository_features: Arc<[CompactString]>,
    source: Arc<[u8]>,
    glob_source: RepositoryPackageGlobSource,
    logical_package_dir: PathBuf,
    logical_build_file: PathBuf,
    build_label: CanonicalLabel,
    child_loads: Vec<RepositoryPackageChildLoad>,
    build_origin: Arc<str>,
    observations: PathObservationEpoch,
    first_ast: Option<AstModule>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RepositoryPackageGlobSource {
    Host(NormalizedAbsolutePath),
    BuiltinCatalog,
}

fn repository_package_glob_source(
    address: &RepositoryPackageSourceAddress,
    build_file_name: &str,
    package: &PackagePath,
) -> Result<RepositoryPackageGlobSource, PathBuf> {
    let RepositoryPackageSourceAddress::Host(build_file) = address else {
        return Ok(RepositoryPackageGlobSource::BuiltinCatalog);
    };
    let fail = || build_file.as_path().to_path_buf();
    if build_file.as_path().file_name() != Some(std::ffi::OsStr::new(build_file_name)) {
        return Err(fail());
    }
    let mut directory = build_file.as_path().parent().ok_or_else(&fail)?;
    for component in package
        .as_str()
        .split('/')
        .rev()
        .filter(|component| !component.is_empty())
    {
        if directory.file_name() != Some(std::ffi::OsStr::new(component)) {
            return Err(fail());
        }
        directory = directory.parent().ok_or_else(&fail)?;
    }
    NormalizedAbsolutePath::new(directory.to_path_buf())
        .map(RepositoryPackageGlobSource::Host)
        .map_err(|_| fail())
}

fn prepare_repository_package_evaluation(
    key: &RepositoryPackageInventoryKey,
    source: RepositoryPackageSource,
    observations: PathObservationEpoch,
) -> Result<PreparedRepositoryPackageEvaluation, RepositoryPackageInventoryDriverOutcome> {
    let relative_build_file = PathBuf::from(key.package.as_str()).join(source.build_file_name());
    let canonical_repo = CompactString::new(key.route.canonical_repo().as_str());
    let glob_source =
        repository_package_glob_source(source.address(), source.build_file_name(), &key.package)
            .map_err(|build_file| {
                repository_package_driver_complete(
                    Err(RepositoryPackageLoadError::new(
                        RepositoryPackageLoadErrorInner::GlobSourceRoot {
                            canonical_repo: canonical_repo.clone(),
                            package: key.package.clone(),
                            build_file,
                        },
                    )),
                    observations.dupe(),
                )
            })?;
    let source_text = match std::str::from_utf8(source.bytes().as_ref()) {
        Ok(source) => source,
        Err(_) => {
            let path = match source.address() {
                RepositoryPackageSourceAddress::Host(path) => path.as_path().to_path_buf(),
                RepositoryPackageSourceAddress::BuiltinCatalog(path) => {
                    path.as_path().to_path_buf()
                }
            };
            return Err(repository_package_driver_complete(
                Err(RepositoryPackageLoadError::new(
                    RepositoryPackageLoadErrorInner::Encoding { path },
                )),
                observations,
            ));
        }
    };
    let logical_package_dir = PathBuf::from("<output_base>")
        .join("external")
        .join(canonical_repo.as_str())
        .join(key.package.as_str());
    let logical_build_file = logical_package_dir.join(
        relative_build_file
            .file_name()
            .expect("BUILD candidate has a basename"),
    );
    let build_label = CanonicalLabel::parse(&format!(
        "{}//{}:{}",
        key.route.canonical_repo(),
        key.package,
        source.build_file_name()
    ))
    .expect("typed repository BUILD identity is canonical");
    let (source_name, reuse_ast) = match (&key.route, source.address()) {
        (HostRepositorySourceRoute::Root(_), RepositoryPackageSourceAddress::Host(path)) => (
            starlark_source_name(path.as_path())
                .expect("accepted root repository source paths have parser names"),
            false,
        ),
        (HostRepositorySourceRoute::Canonical(_), _) if !key.route.canonical_repo().is_root() => {
            let name = host_package_attempt_source_name(
                key.route.canonical_repo(),
                &key.package,
                &logical_build_file,
            );
            debug_assert_eq!(name, build_label.to_string());
            (name, true)
        }
        (HostRepositorySourceRoute::Canonical(_), _) => (build_label.to_string(), false),
        _ => unreachable!("root repository sources retain Host addresses"),
    };
    let ast = AstModule::parse_with_string_encoding(
        &source_name,
        source_text.to_owned(),
        &Dialect::Bazel,
        StringEncoding::BazelInternal,
    )
    .map_err(|error| {
        repository_package_driver_complete(
            Err(RepositoryPackageLoadError::new(
                RepositoryPackageLoadErrorInner::Parse {
                    canonical_repo: canonical_repo.clone(),
                    package: key.package.clone(),
                    message: Arc::from(error.to_string()),
                },
            )),
            observations.dupe(),
        )
    })?;
    let loads = ast
        .loads()
        .into_iter()
        .map(|load| load.module_id.to_owned())
        .collect::<Vec<_>>();
    let child_loads =
        prepare_repository_package_child_loads(key, loads, &canonical_repo, &observations)?;
    let build_basename = relative_build_file
        .file_name()
        .expect("BUILD candidate has a basename")
        .to_string_lossy();
    let build_origin = Arc::from(format!(
        "@@{canonical_repo}//{}/{}",
        key.package, build_basename
    ));
    Ok(PreparedRepositoryPackageEvaluation {
        repository_features: source.repository_features().dupe(),
        source: source.bytes().dupe(),
        glob_source,
        logical_package_dir,
        logical_build_file,
        build_label,
        child_loads,
        build_origin,
        observations,
        first_ast: reuse_ast.then_some(ast),
    })
}

fn prepare_repository_package_child_loads(
    key: &RepositoryPackageInventoryKey,
    loads: Vec<String>,
    canonical_repo: &CompactString,
    observations: &PathObservationEpoch,
) -> Result<Vec<RepositoryPackageChildLoad>, RepositoryPackageInventoryDriverOutcome> {
    let HostRepositorySourceRoute::Root(route) = &key.route else {
        return Ok(loads
            .into_iter()
            .map(RepositoryPackageChildLoad::Canonical)
            .collect());
    };
    loads
        .into_iter()
        .map(|load| {
            resolve_external_load_label(&key.package, &load)
                .map(|label| {
                    RepositoryPackageChildLoad::Resolved(
                        load,
                        ResolvedExternalBzlLoad {
                            route: HostRepositorySourceRoute::root(route.clone()),
                            label,
                        },
                    )
                })
                .map_err(|error| {
                    repository_package_driver_complete(
                        Err(RepositoryPackageLoadError::new(
                            RepositoryPackageLoadErrorInner::LoadLabel {
                                canonical_repo: canonical_repo.clone(),
                                package: key.package.clone(),
                                error,
                            },
                        )),
                        observations.dupe(),
                    )
                })
        })
        .collect()
}

fn repository_package_attempt_inputs<'a>(
    key: &'a RepositoryPackageInventoryKey,
    prepared: PreparedRepositoryPackageEvaluation,
    loaded_modules: &'a [(String, ExternalBzlModuleCarrier)],
    capture_events: bool,
) -> (
    HostPackageAttemptInput<'a>,
    HostGlobBoundaryScope,
    Option<AstModule>,
) {
    let (logical_package_root, boundary_scope) = match &prepared.glob_source {
        RepositoryPackageGlobSource::Host(root) => (
            root.dupe(),
            HostGlobBoundaryScope::External(Arc::new(key.route.clone())),
        ),
        RepositoryPackageGlobSource::BuiltinCatalog => (
            key.route.workspace().dupe(),
            HostGlobBoundaryScope::BuiltinCatalog(key.route.clone()),
        ),
    };
    let input = HostPackageAttemptInput {
        canonical_repository_route: match &key.route {
            HostRepositorySourceRoute::Canonical(input) => Some(input.view().route()),
            HostRepositorySourceRoute::Root(_) => None,
        },
        repository_features: prepared.repository_features,
        associated_module_metadata: match &key.route {
            HostRepositorySourceRoute::Root(route) => route.associated_module_metadata(),
            HostRepositorySourceRoute::Canonical(input) => {
                input.view().route().view().associated_module_metadata()
            }
        }
        .map(|(name, version)| (name.into(), version.into())),
        workspace: key.route.workspace().dupe(),
        logical_package_root,
        package: key.package.clone(),
        package_identifier: PackageIdentifier::new(
            key.route.canonical_repo().clone(),
            key.package.clone(),
        ),
        package_dir: prepared.logical_package_dir,
        build_file: prepared.logical_build_file,
        source: prepared.source,
        package_label: CompactString::new(key.package.as_str()),
        loaded_modules: PackageDirectLoads::Repository(loaded_modules),
        capture_events,
    };
    (input, boundary_scope, prepared.first_ast)
}

async fn evaluate_repository_package(
    ctx: &mut DiceComputations<'_>,
    key: &RepositoryPackageInventoryKey,
    prepared: PreparedRepositoryPackageEvaluation,
    loaded_modules: &[(String, ExternalBzlModuleCarrier)],
    mode: RepositoryPackageInventoryMode,
    observations: PathObservationEpoch,
    capture_events: bool,
    event_batch: &mut package_events::PackageEvents,
) -> CancellableResult<RepositoryPackageInventoryDriverOutcome> {
    let (input, boundary_scope, first_ast) =
        repository_package_attempt_inputs(key, prepared, loaded_modules, capture_events);
    let host_mode = match mode {
        RepositoryPackageInventoryMode::Legacy => HostPackageLoadMode::Legacy,
        RepositoryPackageInventoryMode::Observed => HostPackageLoadMode::Observed,
    };
    let attempts = evaluate_host_package_attempts_driver(
        ctx,
        input,
        host_mode,
        external_runfiles_repository_mapping(&key.route),
        boundary_scope,
        capture_events,
        first_ast,
    )
    .await?;
    let HostPackageAttemptCompletion {
        terminal,
        observations: incoming,
        events,
        ..
    } = match attempts {
        SourcePreparationOutcome::Need(need) => return Ok(SourcePreparationOutcome::Need(need)),
        SourcePreparationOutcome::Complete(Err(error)) => {
            return Ok(SourcePreparationOutcome::Complete(Err(error)));
        }
        SourcePreparationOutcome::Complete(Ok(value)) => value,
    };
    let observations = match merge_repository_package_observations(&observations, &incoming) {
        Ok(observations) => observations,
        Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
    };
    *event_batch = events;
    let result = terminal.result.map_err(|error| {
        RepositoryPackageLoadError::new(RepositoryPackageLoadErrorInner::Attempt(error))
    });
    Ok(repository_package_driver_complete(result, observations))
}

fn validate_loaded_repository_package(
    key: &RepositoryPackageLoadKey,
    loaded: &LoadedPackage,
) -> Result<(), RepositoryPackageLoadError> {
    let inventory = &key.inventory;
    // Package evaluation retains one direct root for every first-seen BUILD
    // load, so emptiness preserves the former syntactic `has_loads` gate.
    if loaded.direct_load_roots.is_empty() {
        return Ok(());
    }
    if let Some((target, reason)) = loaded_external_starlark_rule_reason(
        loaded,
        inventory.route.canonical_repo(),
        key.projection,
    ) {
        return Err(RepositoryPackageLoadError::new(
            RepositoryPackageLoadErrorInner::LoadedStarlarkRule {
                canonical_repo: CompactString::new(inventory.route.canonical_repo().as_str()),
                package: inventory.package.clone(),
                target: Arc::from(target),
                reason,
            },
        ));
    }
    let explicit_outputs = (key.projection == RepositoryPackageProjection::UnconfiguredQuery)
        .then(|| ExplicitStarlarkQueryOutputs::new(&loaded.targets))
        .flatten();
    if let Some((target, kind)) = loaded.targets.iter().find_map(|target| {
        if explicit_outputs.as_ref().is_some_and(|outputs| {
            outputs
                .producer(target, inventory.route.canonical_repo(), &inventory.package)
                .is_some()
        }) {
            return None;
        }
        loaded_external_target_kind(target, &loaded.targets, key.projection)
            .map(|kind| (target.name.as_str(), kind))
    }) {
        return Err(RepositoryPackageLoadError::new(
            RepositoryPackageLoadErrorInner::LoadedTargetKind {
                canonical_repo: CompactString::new(inventory.route.canonical_repo().as_str()),
                package: inventory.package.clone(),
                target: Arc::from(target),
                kind: Arc::from(kind),
            },
        ));
    }
    Ok(())
}

struct PreparedRepositoryPackageTerminal {
    evaluation: PreparedRepositoryPackageEvaluation,
    loaded_modules: Vec<(String, ExternalBzlModuleCarrier)>,
    observations: PathObservationEpoch,
}

impl RepositoryPackageInventoryKey {
    async fn prepare_terminal(
        &self,
        ctx: &mut DiceComputations<'_>,
        mode: RepositoryPackageInventoryMode,
        work: Option<&Arc<crate::LoadingQueryWork>>,
    ) -> ControlFlow<RepositoryPackageInventoryDriverOutcome, PreparedRepositoryPackageTerminal>
    {
        use crate::query_qualification::LoadingQueryPhase as Phase;
        use crate::query_qualification::LoadingQueryWork as Work;

        let source_timer = Work::timer(work, Phase::ExternalSource);
        let (source, observations) = match compute_repository_package_source(ctx, self, mode).await
        {
            ControlFlow::Continue(value) => value,
            ControlFlow::Break(value) => return ControlFlow::Break(value),
        };
        let mut prepared = match prepare_repository_package_evaluation(self, source, observations) {
            Ok(prepared) => prepared,
            Err(outcome) => return ControlFlow::Break(outcome),
        };
        drop(source_timer);
        let loads_timer = Work::timer(work, Phase::ExternalLoads);
        let child_loads = std::mem::take(&mut prepared.child_loads);
        let children = {
            let mut children = std::pin::pin!(compute_repository_package_children(
                ctx,
                self,
                mode,
                child_loads,
                prepared.build_label.clone(),
                &prepared.build_origin,
                prepared.observations.dupe(),
            ));
            let first_ast = &mut prepared.first_ast;
            std::future::poll_fn(|cx| {
                let result = std::future::Future::poll(children.as_mut(), cx);
                // The syntax tree is only an optimization for a ready child
                // frontier. Never carry its uncharged storage across a wait.
                if result.is_pending() {
                    *first_ast = None;
                }
                result
            })
            .await
        };
        let (loaded_modules, observations) = match children {
            ControlFlow::Continue(value) => value,
            ControlFlow::Break(value) => return ControlFlow::Break(value),
        };
        drop(loads_timer);
        ControlFlow::Continue(PreparedRepositoryPackageTerminal {
            evaluation: prepared,
            loaded_modules,
            observations,
        })
    }

    async fn compute_mode(
        &self,
        ctx: &mut DiceComputations<'_>,
        mode: RepositoryPackageInventoryMode,
        capture_events: bool,
        event_batch: &mut package_events::PackageEvents,
    ) -> CancellableResult<RepositoryPackageInventoryDriverOutcome> {
        use crate::query_qualification::LoadingQueryPhase as Phase;
        use crate::query_qualification::LoadingQueryWork as Work;

        let work = Work::from_ctx(ctx);
        let PreparedRepositoryPackageTerminal {
            evaluation,
            loaded_modules,
            observations,
        } = match self.prepare_terminal(ctx, mode, work.as_ref()).await {
            ControlFlow::Continue(value) => value,
            ControlFlow::Break(outcome) => return Ok(outcome),
        };
        let _eval_timer = Work::timer(work.as_ref(), Phase::ExternalEvaluation);
        evaluate_repository_package(
            ctx,
            self,
            evaluation,
            &loaded_modules,
            mode,
            observations,
            capture_events,
            event_batch,
        )
        .await
    }
}

#[doc(hidden)]
pub type ObservedQueryPackageProjection<T, E> = SourcePreparationOutcome<
    Result<(Result<Arc<T>, E>, PathObservationEpoch), ObservedPathFrontierError>,
>;

/// A pure, stateless data projection with a separate memo identity per codec.
#[doc(hidden)]
pub trait RepositoryQueryGraphProjector: 'static {
    type Graph: Allocative + fmt::Debug + Send + Sync + 'static;
    type Error;

    fn project(
        canonical_repo: &CanonicalRepoName,
        apparent: Option<&ApparentRepoName>,
        package: &PackagePath,
        loaded: Result<&LoadedPackage, &RepositoryPackageLoadError>,
    ) -> Result<Arc<Self::Graph>, Self::Error>;
}

impl RepositoryPackageLoadObservationKey {
    /// Walk current source and load dependencies before consulting the optional
    /// graph body. Only the caller's pure Query projection crosses the budget.
    #[doc(hidden)]
    pub async fn project_query_graph<P: RepositoryQueryGraphProjector>(
        &self,
        ctx: &mut DiceComputations<'_>,
        apparent: Option<&ApparentRepoName>,
    ) -> CancellableResult<Option<ObservedQueryPackageProjection<P::Graph, P::Error>>> {
        use crate::query_qualification::LoadingQueryPhase as Phase;
        use crate::query_qualification::LoadingQueryWork as Work;

        if self.0.projection != RepositoryPackageProjection::UnconfiguredQuery
            || ctx
                .per_transaction_data()
                .data
                .get::<CaptureEvaluationEvents>()
                .is_err()
        {
            return Ok(None);
        }
        let Some(owner) = ctx
            .per_transaction_data()
            .data
            .get::<crate::SelectedExtensionReplayMemo>()
            .ok()
            .cloned()
        else {
            return Ok(None);
        };
        let Some(memo) = owner.build_glob_prefix() else {
            return Ok(None);
        };
        let key = &self.0.inventory;
        let projector = TypeId::of::<P>();
        let work = Work::from_ctx(ctx);
        let prepared = match key
            .prepare_terminal(ctx, RepositoryPackageInventoryMode::Observed, work.as_ref())
            .await
        {
            ControlFlow::Continue(value) => value,
            ControlFlow::Break(outcome) => {
                return Ok(Some(outcome.map(|result| {
                    result.map(|(loaded, observations)| {
                        store_loading_event_batch(ctx, None);
                        let graph = P::project(
                            key.route.canonical_repo(),
                            apparent,
                            &key.package,
                            loaded.as_ref().as_ref(),
                        );
                        (graph, observations)
                    })
                })));
            }
        };
        let (input, boundary, ast) = repository_package_attempt_inputs(
            key,
            prepared.evaluation,
            &prepared.loaded_modules,
            true,
        );
        let repository_mapping = external_runfiles_repository_mapping(&key.route);
        let _timer = Work::timer(work.as_ref(), Phase::ExternalEvaluation);
        let result = evaluate_query_projectable_package::<P::Graph>(
            ctx,
            &input,
            HostPackageLoadMode::Observed,
            &repository_mapping,
            boundary,
            true,
            ast,
            Some((projector, apparent)),
        )
        .await?;
        // Nonempty terminal events must still belong to the normal Loading
        // key. Multiple apparent graph routes can share that event owner.
        if matches!(
            &result,
            SourcePreparationOutcome::Complete(Ok(ProjectedHostPackageAttempt::Evaluated(value)))
                if !value.terminal.event_batch.events().is_empty()
        ) {
            return Ok(None);
        }
        Ok(Some(result.map(|result| {
            let (graph, observations) = match result? {
                ProjectedHostPackageAttempt::Reused {
                    graph,
                    observations,
                } => (Ok(graph), observations),
                ProjectedHostPackageAttempt::Evaluated(value) => {
                    let remember_bare = |globs: &QuietQueryGlobs| {
                        if globs.remember_bare {
                            let outcome =
                                memo.remember(&input, &repository_mapping, &globs.prepared);
                            if let Some(work) = &work {
                                work.record_glob_prefix_admission(outcome);
                            }
                        }
                    };
                    let observations = match merge_repository_package_observations(
                        &prepared.observations,
                        &value.observations,
                    ) {
                        Ok(observations) => observations,
                        Err(error) => {
                            if let Some(globs) = &value.quiet_query_globs {
                                remember_bare(globs);
                            }
                            return Err(error);
                        }
                    };
                    store_loading_event_batch(ctx, value.events);
                    let loaded = value
                        .terminal
                        .result
                        .map_err(|error| {
                            RepositoryPackageLoadError::new(
                                RepositoryPackageLoadErrorInner::Attempt(error),
                            )
                        })
                        .and_then(|loaded| {
                            validate_loaded_repository_package(&self.0, &loaded)?;
                            Ok(loaded)
                        });
                    let eligible = loaded.is_ok();
                    let graph = P::project(
                        key.route.canonical_repo(),
                        apparent,
                        &key.package,
                        loaded.as_ref(),
                    );
                    if let Some(globs) = value.quiet_query_globs {
                        if eligible && let Ok(graph) = &graph {
                            let outcome = memo.remember_query_graph(
                                &input,
                                &repository_mapping,
                                &globs.prepared,
                                projector,
                                apparent,
                                graph.dupe(),
                                globs.remember_bare,
                                |measurement| {
                                    if let Some(work) = &work {
                                        work.record_query_graph_measurement(measurement);
                                    }
                                },
                            );
                            if let Some(work) = &work {
                                work.record_detached_query_admission(outcome);
                                if globs.remember_bare {
                                    work.record_glob_prefix_admission(outcome.map(|_| ()));
                                }
                            }
                        } else {
                            remember_bare(&globs);
                        }
                    }
                    return Ok((graph, observations));
                }
            };
            let observations =
                merge_repository_package_observations(&prepared.observations, &observations)?;
            store_loading_event_batch(ctx, None);
            Ok((graph, observations))
        })))
    }
}

fn project_legacy_repository_package_inventory(
    value: RepositoryPackageInventoryDriverOutcome,
) -> SourcePreparationOutcome<RepositoryPackageInventoryCarrier> {
    match value {
        SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
        SourcePreparationOutcome::Complete(Ok((result, observations))) => {
            debug_assert!(observations.observations().is_empty());
            SourcePreparationOutcome::Complete(result)
        }
        SourcePreparationOutcome::Complete(Err(error)) => {
            panic!("legacy repository package inventory produced frontier error: {error}")
        }
    }
}

impl Key for RepositoryPackageInventoryKey {
    type Value = SourcePreparationOutcome<RepositoryPackageInventoryCarrier>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = self
            .compute_mode(
                ctx,
                RepositoryPackageInventoryMode::Legacy,
                capture_events,
                &mut event_batch,
            )
            .await?;
        if capture_events && matches!(value, SourcePreparationOutcome::Complete(Ok(_))) {
            store_loading_event_batch(ctx, event_batch);
        }
        Ok(project_legacy_repository_package_inventory(value))
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

impl Key for RepositoryPackageLoadObservationKey {
    type Value =
        SourcePreparationOutcome<Result<ObservedRepositoryPackageLoad, ObservedPathFrontierError>>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let value = ctx
            .compute_cancellable(&RepositoryPackageInventoryObservationKey(
                self.0.inventory.clone(),
            ))
            .await?;
        Ok(match value {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => {
                SourcePreparationOutcome::Complete(Err(error))
            }
            SourcePreparationOutcome::Complete(Ok(inventory)) => {
                SourcePreparationOutcome::Complete(Ok(ObservedRepositoryPackageLoad {
                    result: project_repository_package_policy(&self.0, inventory.result),
                    observations: inventory.observations,
                }))
            }
        })
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

impl Key for RepositoryPackageInventoryObservationKey {
    fn allow_batched_verified_match(&self) -> bool {
        true
    }

    type Value = SourcePreparationOutcome<
        Result<ObservedRepositoryPackageInventory, ObservedPathFrontierError>,
    >;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = self
            .0
            .compute_mode(
                ctx,
                RepositoryPackageInventoryMode::Observed,
                capture_events,
                &mut event_batch,
            )
            .await?;
        if capture_events && matches!(value, SourcePreparationOutcome::Complete(Ok(_))) {
            store_loading_event_batch(ctx, event_batch);
        }
        Ok(match value {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => {
                SourcePreparationOutcome::Complete(Err(error))
            }
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                SourcePreparationOutcome::Complete(Ok(ObservedRepositoryPackageInventory {
                    result,
                    observations,
                }))
            }
        })
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

fn project_repository_package_policy(
    key: &RepositoryPackageLoadKey,
    result: RepositoryPackageInventoryCarrier,
) -> RepositoryPackageInventoryCarrier {
    let policy_error = result
        .as_ref()
        .as_ref()
        .ok()
        .and_then(|loaded| validate_loaded_repository_package(key, loaded).err());
    policy_error.map_or(result, |error| Arc::new(Err(error)))
}

impl Key for RepositoryPackageLoadKey {
    type Value = SourcePreparationOutcome<RepositoryPackageInventoryCarrier>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        Ok(match ctx.compute_cancellable(&self.inventory).await? {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(result) => {
                SourcePreparationOutcome::Complete(project_repository_package_policy(self, result))
            }
        })
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

impl BzlModuleEvaluator {
    pub fn new(workspace: impl Into<PathBuf>) -> anyhow::Result<Self> {
        let workspace = workspace.into();
        let original_workspace = workspace.clone();
        let workspace = workspace.canonicalize().map_err(|error| {
            anyhow::anyhow!(
                "canonicalizing workspace for .bzl loading: {}: {error}",
                original_workspace.display()
            )
        })?;
        Ok(Self { workspace })
    }

    /// Evaluate a Bazel local load label from one package directory.
    ///
    pub async fn evaluate_load(
        &self,
        transaction: &mut DiceTransaction,
        requesting_package: impl AsRef<Path>,
        load: impl AsRef<str>,
    ) -> anyhow::Result<EvaluatedBzlModule> {
        let requesting_package = requesting_package.as_ref().to_path_buf();
        self.ensure_package(&requesting_package)?;
        let workspace = self.workspace.clone();
        let load = load.as_ref().to_owned();
        let path = transaction
            .compute(&LoadLabelResolutionKey {
                workspace: workspace.clone(),
                requesting_package,
                load,
            })
            .await
            .map_err(|error| anyhow::anyhow!("resolving local .bzl load through DICE: {error}"))?;
        let path = path
            .as_ref()
            .as_ref()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let load_label = bzl_source_label(&workspace, path)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        let module = transaction
            .compute(&BzlModuleEvalKey {
                workspace,
                path: path.clone(),
            })
            .await
            .map_err(|error| anyhow::anyhow!("evaluating local .bzl load through DICE: {error}"))?;
        let module = module
            .as_ref()
            .as_ref()
            .map_err(|error| anyhow::anyhow!(load_error(&load_label, error).to_string()))?;
        Ok(EvaluatedBzlModule {
            path: module
                .manifest
                .root
                .source
                .workspace_path()
                .ok_or_else(|| {
                    anyhow::anyhow!("legacy filesystem module has a non-workspace origin")
                })?
                .to_path_buf(),
            loads: module.loads.clone(),
            manifest: module.manifest.clone(),
        })
    }

    /// Evaluate a package BUILD file with the currently supported Bazel globals
    /// and the same DICE-backed local `.bzl` graph used by [`Self::evaluate_load`].
    pub async fn evaluate_package(
        &self,
        transaction: &mut DiceTransaction,
        package: impl AsRef<Path>,
    ) -> anyhow::Result<LegacyLoadedPackage> {
        let package = package.as_ref().to_path_buf();
        self.ensure_package(&package)?;
        let workspace = self.workspace.clone();
        let package = transaction
            .compute(&PackageLoadKey { workspace, package })
            .await
            .map_err(|error| anyhow::anyhow!("loading BUILD package through DICE: {error}"))?;
        package
            .as_ref()
            .as_ref()
            .map(Clone::clone)
            .map_err(|error| anyhow::anyhow!(error.to_string()))
    }

    /// Return the active BUILD companion for `package` using only its injected
    /// direct-directory observation. This is deliberately parse-independent:
    /// a broken companion BUILD file is still discoverable and no package load
    /// is computed as a side effect.
    pub async fn discover_build_file_companion(
        &self,
        transaction: &mut DiceTransaction,
        package: impl AsRef<Path>,
    ) -> anyhow::Result<Option<BuildFileCompanion>> {
        let package = package.as_ref().to_path_buf();
        self.ensure_package(&package)?;
        let value = transaction
            .compute(&WorkspaceDirectoryKey {
                workspace: self.workspace.clone(),
                directory: package.clone(),
            })
            .await
            .map_err(|error| anyhow::anyhow!("reading package directory through DICE: {error}"))?;
        companion_from_directory_value(&self.workspace, &package, &value)
            .map_err(|error| anyhow::anyhow!(error.to_string()))
    }

    fn ensure_package(&self, package: &Path) -> anyhow::Result<()> {
        validate_normalized_workspace_package(&self.workspace, package)
            .map_err(|error| anyhow::anyhow!(error.to_string()))
    }
}

/// Discover a package's active BUILD companion using the existing
/// `WorkspaceDirectoryKey` only. Missing directories and missing BUILD files
/// are not errors for a load-label package, while observation read failures
/// remain errors.
pub async fn discover_build_file_companion(
    ctx: &mut DiceComputations<'_>,
    workspace: &Path,
    package: &Path,
) -> Result<Option<BuildFileCompanion>, LoadingError> {
    validate_normalized_workspace_package(workspace, package)?;
    let value = ctx
        .compute(&WorkspaceDirectoryKey {
            workspace: workspace.to_path_buf(),
            directory: package.to_path_buf(),
        })
        .await
        .map_err(|error| {
            LoadingError::new(format!("reading package directory through DICE: {error}"))
        })?;
    companion_from_directory_value(workspace, package, &value)
}

fn companion_from_directory_value(
    workspace: &Path,
    package: &Path,
    value: &WorkspaceDirectoryValue,
) -> Result<Option<BuildFileCompanion>, LoadingError> {
    let entries = match value {
        WorkspaceDirectoryValue::Present(entries) => entries,
        WorkspaceDirectoryValue::Absent => return Ok(None),
        WorkspaceDirectoryValue::ReadError(error) => {
            return Err(LoadingError::new(format!(
                "reading package directory {}: {error}",
                package.display()
            )));
        }
    };
    let Some(basename) = ["BUILD.bazel", "BUILD"].into_iter().find(|name| {
        entries.iter().any(|entry| {
            entry.name.as_str() == *name
                && matches!(
                    entry.kind,
                    WorkspaceDirectoryEntryKind::RegularFile | WorkspaceDirectoryEntryKind::Symlink
                )
        })
    }) else {
        return Ok(None);
    };
    let path = package.join(basename);
    Ok(Some(BuildFileCompanion {
        label: canonical_root_label(&build_source_label(workspace, &path)?)?,
        path,
    }))
}

#[async_trait]
impl Key for BzlParseKey {
    type Value = LoadResult<ParsedBzl>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let source = match observed_file(ctx, &self.workspace, &self.path).await {
            Ok(source) => source,
            Err(error) => return Arc::new(Err(error)),
        };
        Arc::new((|| {
            let ast = AstModule::parse(
                &starlark_source_name(&self.path)
                    .ok_or_else(|| LoadingError::new("invalid .bzl source path"))?,
                source.as_ref().clone(),
                &Dialect::Bazel,
            )
            .map_err(|error| {
                let module = self
                    .path
                    .strip_prefix(&self.workspace)
                    .unwrap_or(&self.path)
                    .to_string_lossy()
                    .replace('\\', "/");
                LoadingError::new(format!("{error}\ncompilation of module '{module}' failed"))
            })?;
            Ok(ParsedBzl {
                source_digest: digest(&source),
                source,
                loads: ast
                    .loads()
                    .into_iter()
                    .map(|load| load.module_id.to_owned())
                    .collect(),
            })
        })())
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

#[async_trait]
impl Key for LoadLabelResolutionKey {
    type Value = LoadResult<PathBuf>;

    async fn compute(
        &self,
        _ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        Arc::new(resolve_local_load(
            &self.workspace,
            &self.requesting_package,
            &self.load,
        ))
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

#[async_trait]
impl Key for BzlModuleEvalKey {
    type Value = LoadResult<FrozenBzlModule>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = async {
            let parsed = match ctx
                .compute(&BzlParseKey {
                    workspace: self.workspace.clone(),
                    path: self.path.clone(),
                })
                .await
            {
                Ok(value) => match value.as_ref() {
                    Ok(parsed) => parsed.clone(),
                    Err(error) => return Arc::new(Err(error.clone())),
                },
                Err(error) => return Arc::new(Err(LoadingError::new(error.to_string()))),
            };

            let mut loaded_modules = Vec::with_capacity(parsed.loads.len());
            for load in &parsed.loads {
                let resolved = match ctx
                    .compute(&LoadLabelResolutionKey {
                        workspace: self.workspace.clone(),
                        requesting_package: self
                            .path
                            .parent()
                            .unwrap_or(&self.workspace)
                            .to_path_buf(),
                        load: load.clone(),
                    })
                    .await
                {
                    Ok(value) => match value.as_ref() {
                        Ok(path) => path.clone(),
                        Err(error) => return Arc::new(Err(error.clone())),
                    },
                    Err(error) => return Arc::new(Err(LoadingError::new(error.to_string()))),
                };
                let load_label = match bzl_source_label(&self.workspace, &resolved) {
                    Ok(label) => label,
                    Err(error) => return Arc::new(Err(error)),
                };
                let child = BzlModuleEvalKey {
                    workspace: self.workspace.clone(),
                    path: resolved,
                };
                let cycle_guard = match ctx.cycle_guard::<BzlLoadCycleGuard>() {
                    Ok(guard) => guard,
                    Err(error) => return Arc::new(Err(LoadingError::new(error.to_string()))),
                };
                let result = match cycle_guard {
                    Some(guard) => match guard.guard_this(ctx.compute(&child)).await {
                        Ok(result) => result,
                        Err(cycle) => {
                            let _unused = ctx.compute(&BzlLoadCyclePoisonKey).await;
                            return Arc::new(Err(LoadingError::load_cycle(cycle)));
                        }
                    },
                    None => ctx.compute(&child).await,
                };
                let module = match result {
                    Ok(value) => match value.as_ref() {
                        Ok(module) => module.clone(),
                        Err(error) => return Arc::new(Err(load_error(&load_label, error))),
                    },
                    Err(error) => return Arc::new(Err(LoadingError::new(error.to_string()))),
                };
                loaded_modules.push((load.clone(), module));
            }

            Arc::new((|| {
                let ast = AstModule::parse(
                    &starlark_source_name(&self.path)
                        .ok_or_else(|| LoadingError::new("invalid .bzl source path"))?,
                    parsed.source.as_ref().clone(),
                    &Dialect::Bazel,
                )
                .map_err(|error| LoadingError::new(error.to_string()))?;
                let module = Module::new();
                let manifest = BzlLoadManifest::new(
                    bzl_module_identity(&self.workspace, &self.path)?,
                    parsed.source_digest,
                    loaded_modules.iter().map(|(_, module)| module),
                );
                validate_direct_bzl_load_visibilities(
                    manifest.root.label.package(),
                    &loaded_modules,
                )
                .map_err(|error| LoadingError::new(error.to_string()))?;
                let loader = LocalBzlLoader {
                    modules: loaded_modules
                        .iter()
                        .map(|(load, module)| (load.as_str(), &module.module)),
                };
                let environment = crate::bzl_environment::PreparedBzlEnvironment::uninjected(
                    crate::bzl_environment::BzlEnvironmentMode::BzlmodBootstrap,
                ).map_err(LoadingError::new)?;
                let source_context = crate::bzl_environment::BzlModuleSourceContext::new(
                    &manifest, &environment, std::iter::empty(),
                ).map_err(LoadingError::new)?;
                let metadata = crate::starlark_label::PreparedDefiningModuleMetadata::RawManifest {
                    manifest: &manifest,
                    transient_context: &source_context,
                };
                let function_owner = crate::function_owner::bzl_evaluation_owner(
                    metadata,
                    ast.file_span(ast.statement().span).file,
                    &environment,
                    false,
                    loaded_modules.iter().map(|(_, child)| {
                        child
                            .module
                            .client_data()
                            .and_then(|data| {
                                crate::starlark_label::defining_module_function_owner(
                                    data.to_value(),
                                )
                            })
                            .cloned()
                            .ok_or_else(|| anyhow::anyhow!("original loaded .bzl module has no admitted structural function owner"))
                    }),
                )
                .map_err(|error| LoadingError::new(error.to_string()))?;
                metadata.attach(&module, function_owner.clone())
                .expect("a new .bzl module has no defining client data");
                let evaluation_context = BzlEvaluationContext::from_manifest(&manifest);
                let print_capture = capture_events.then(LoadingPrintCapture::default);
                let globals = loading_globals_for_source(&manifest.root.label);
                {
                    let mut evaluator = Evaluator::new(&module);
                    evaluator
                        .set_function_symbol_session(
                            crate::function_owner::function_symbol_session(function_owner),
                        )
                        .expect("fresh evaluator");
                    evaluator
                        .set_function_export_mode(
                            starlark::eval::FunctionExportMode::TopLevelAssignments,
                        )
                        .expect("fresh evaluator");
                    evaluator.extra = Some(&evaluation_context);
                    evaluator.set_loader(&loader);
                    if let Some(print_capture) = print_capture.as_ref() {
                        evaluator.set_print_handler(print_capture);
                    }
                    let evaluation = evaluator.eval_module(ast, &globals).map(|_| ());
                    drop(evaluator);
                    event_batch = print_capture.map(LoadingPrintCapture::into_batch);
                    evaluation.map_err(|error| LoadingError::new(error.to_string()))?;
                }
                let module = module
                    .freeze()
                    .map_err(|error| LoadingError::new(format!("{error:?}")))?;
                Ok(FrozenBzlModule {
                    semantic_inputs: None,
                    module,
                    path: self.path.clone(),
                    loads: parsed.loads.clone(),
                    retained_bzl_modules: retained_module_closure(&loaded_modules),
                    bzl_load_visibility: evaluation_context.bzl_load_visibility(),
                    manifest,
                })
            })())
        }
        .await;
        if capture_events {
            ctx.store_evaluation_data(event_batch.unwrap_or_else(EventBatch::empty))
                .expect("BzlModuleEvalKey stores exactly one local event batch");
        }
        value
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

#[async_trait]
impl Key for PackageLoadKey {
    type Value = LoadResult<LegacyLoadedPackage>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        let capture_events = ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok();
        let mut event_batch = None;
        let value = async {
            let (listing, build_file, source) = match legacy_package_preflight(self, ctx).await {
                Ok(value) => value,
                Err(error) => return Arc::new(Err(error)),
            };
            let ast = match AstModule::parse(
                &build_file.display().to_string(),
                source.as_ref().clone(),
                &Dialect::Bazel,
            ) {
                Ok(ast) => ast,
                Err(error) => return Arc::new(Err(LoadingError::new(error.to_string()))),
            };

            let mut loaded_modules = Vec::new();
            for load in ast.loads() {
                let load = load.module_id.to_owned();
                let resolved = match ctx
                    .compute(&LoadLabelResolutionKey {
                        workspace: self.workspace.clone(),
                        requesting_package: self.package.clone(),
                        load: load.clone(),
                    })
                    .await
                {
                    Ok(value) => match value.as_ref() {
                        Ok(path) => path.clone(),
                        Err(error) => return Arc::new(Err(error.clone())),
                    },
                    Err(error) => return Arc::new(Err(LoadingError::new(error.to_string()))),
                };
                let load_label = match bzl_source_label(&self.workspace, &resolved) {
                    Ok(label) => label,
                    Err(error) => return Arc::new(Err(error)),
                };
                let module = match ctx
                    .compute(&BzlModuleEvalKey {
                        workspace: self.workspace.clone(),
                        path: resolved,
                    })
                    .await
                {
                    Ok(value) => match value.as_ref() {
                        Ok(module) => module.clone(),
                        Err(error) => {
                            return Arc::new(Err(load_error(&load_label, error)
                                .with_package_cycle_origin(&self.workspace, &self.package)));
                        }
                    },
                    Err(error) => return Arc::new(Err(LoadingError::new(error.to_string()))),
                };
                loaded_modules.push((load, module));
            }

            Arc::new((|| {
                let ast = AstModule::parse(
                    &build_file.display().to_string(),
                    source.as_ref().clone(),
                    &Dialect::Bazel,
                )
                .map_err(|error| LoadingError::new(error.to_string()))?;
                let package_label = self
                    .package
                    .strip_prefix(&self.workspace)
                    .map_err(|_| {
                        LoadingError::new(format!(
                            "package is outside workspace: {}",
                            self.package.display()
                        ))
                    })?
                    .to_string_lossy()
                    .replace('\\', "/");
                let package_identifier = PackageIdentifier::new(
                    CanonicalRepoName::root(),
                    PackagePath::parse(&package_label).map_err(LoadingError::new)?,
                );
                validate_direct_bzl_load_visibilities(&package_identifier, &loaded_modules)
                    .map_err(|error| LoadingError::new(error.to_string()))?;
                let print_capture = capture_events.then(|| Rc::new(LoadingPrintCapture::default()));
                let recorder = PackageRecorder::new(listing, package_label)
                    .with_bzl_call_sources(package_bzl_call_sources(PackageDirectLoads::Modules(
                        &loaded_modules,
                    )))
                    .with_print_capture(print_capture.clone());
                let module = Module::new();
                let loader = LocalBzlLoader {
                    modules: loaded_modules
                        .iter()
                        .map(|(load, module)| (load.as_str(), &module.module)),
                };
                let globals = build_file_loading_globals();
                {
                    let mut evaluator = Evaluator::new(&module);
                    evaluator.extra = Some(&recorder);
                    evaluator.set_loader(&loader);
                    if let Some(print_capture) = print_capture.as_deref() {
                        evaluator.set_print_handler(print_capture);
                    }
                    let evaluation = evaluator.eval_module(ast, &globals).map(|_| ());
                    drop(evaluator);
                    event_batch = print_capture
                        .as_deref()
                        .map(LoadingPrintCapture::drain_batch);
                    evaluation.map_err(|error| LoadingError::new(error.to_string()))?;
                }
                let direct_load_roots =
                    first_seen_direct_roots(PackageDirectLoads::Modules(&loaded_modules));
                let reachable_loads =
                    package_load_provenance(PackageDirectLoads::Modules(&loaded_modules))
                        .map(|source| source.identity.clone())
                        .collect();
                let retained_bzl_modules =
                    flattened_lifetime_closure(PackageDirectLoads::Modules(&loaded_modules));
                let load_fingerprint =
                    package_load_fingerprint(PackageDirectLoads::Modules(&loaded_modules));
                Ok(recorder.finish_legacy(
                    self.package.clone(),
                    build_file,
                    direct_load_roots.into(),
                    reachable_loads,
                    load_fingerprint,
                    retained_bzl_modules.into(),
                ))
            })())
        }
        .await;
        if capture_events {
            ctx.store_evaluation_data(event_batch.unwrap_or_else(EventBatch::empty))
                .expect("PackageLoadKey stores exactly one local event batch");
        }
        value
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

async fn legacy_package_preflight(
    key: &PackageLoadKey,
    ctx: &mut DiceComputations<'_>,
) -> Result<(PackageListing, PathBuf, Arc<String>), LoadingError> {
    ctx.compute(&RootModuleGraphKey {
        workspace: key.workspace.clone(),
    })
    .await
    .map_err(|error| LoadingError::new(error.to_string()))?
    .as_ref()
    .as_ref()
    .map_err(|error| LoadingError::new(error.to_string()))?;
    let listing = ctx
        .compute(&PackageListingKey {
            workspace: key.workspace.clone(),
            package: key.package.clone(),
        })
        .await
        .map_err(|error| LoadingError::new(error.to_string()))?;
    let listing = listing.as_ref().as_ref().map_err(Clone::clone)?.dupe();
    let primary = key.package.join("BUILD.bazel");
    let fallback = key.package.join("BUILD");
    let (build_file, source) = match observed_file(ctx, &key.workspace, &primary).await {
        Ok(source) => (primary, source),
        Err(error) if error.is_absent() => {
            match observed_file(ctx, &key.workspace, &fallback).await {
                Ok(source) => (fallback, source),
                Err(error) if error.is_absent() => {
                    return Err(LoadingError::new(format!(
                        "no BUILD.bazel or BUILD file in package {}",
                        key.package.display()
                    )));
                }
                Err(error) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    };
    Ok((listing, build_file, source))
}

struct LocalBzlLoader<I> {
    modules: I,
}

impl<'a, I> starlark::eval::FileLoader for LocalBzlLoader<I>
where
    I: Clone + Iterator<Item = (&'a str, &'a FrozenModule)>,
{
    fn load(&self, path: &str) -> starlark::Result<FrozenModule> {
        self.modules
            .clone()
            .find(|(load, _)| *load == path)
            .map(|(_, module)| module.dupe())
            .ok_or_else(|| {
                starlark::Error::new_other(anyhow::anyhow!(
                    "local .bzl loader does not know module `{path}`"
                ))
            })
    }
}

fn resolve_local_load(
    workspace: &Path,
    requesting_package: &Path,
    load: &str,
) -> Result<PathBuf, LoadingError> {
    let label = if let Some(relative) = load.strip_prefix(':') {
        let relative_label =
            LoadLabel::parse(&format!("//:{relative}")).map_err(LoadingError::new)?;
        let path = requesting_package.join(relative_label.label().target().as_str());
        return ensure_within_workspace(workspace, path, load);
    } else {
        LoadLabel::parse(load).map_err(LoadingError::new)?
    };
    if !label.label().repo().is_root() {
        return Err(LoadingError::new(format!(
            "external repository load is not available in the local Stage 4 loader: {load}"
        )));
    }
    let package = label.label().package().as_str();
    let path = workspace
        .join(package)
        .join(label.label().target().as_str());
    ensure_within_workspace(workspace, path, load)
}

fn bzl_source_label(workspace: &Path, path: &Path) -> Result<String, LoadingError> {
    let relative = path.strip_prefix(workspace).map_err(|_| {
        LoadingError::new(format!(
            ".bzl source is outside workspace {}: {}",
            workspace.display(),
            path.display()
        ))
    })?;
    let target = relative
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            LoadingError::new(format!("invalid .bzl source path: {}", path.display()))
        })?;
    let package = relative
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .to_string_lossy()
        .replace('\\', "/");
    Ok(format!("//{package}:{target}"))
}

fn build_source_label(workspace: &Path, path: &Path) -> Result<String, LoadingError> {
    bzl_source_label(workspace, path)
}

fn bzl_module_identity(workspace: &Path, path: &Path) -> Result<BzlModuleIdentity, LoadingError> {
    Ok(BzlModuleIdentity {
        label: canonical_root_label(&bzl_source_label(workspace, path)?)?,
        source: slug_build_api_v2::ModuleSourceOrigin::Workspace(path.to_path_buf()),
        repository_mapping: Arc::from([]),
    })
}

fn validate_normalized_workspace_package(
    workspace: &Path,
    package: &Path,
) -> Result<(), LoadingError> {
    if !workspace.is_absolute()
        || !package.is_absolute()
        || !package.starts_with(workspace)
        || workspace.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
        || has_cur_or_parent_component(workspace)
        || package.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        })
        || has_cur_or_parent_component(package)
    {
        return Err(LoadingError::new(format!(
            "package must be a normalized absolute path inside workspace {}: {}",
            workspace.display(),
            package.display()
        )));
    }
    Ok(())
}

fn has_cur_or_parent_component(path: &Path) -> bool {
    path.as_os_str()
        .as_encoded_bytes()
        .split(|byte| *byte == b'/')
        .any(|component| matches!(component, b"." | b".."))
}

fn canonical_root_label(label: &str) -> Result<CanonicalLabel, LoadingError> {
    CanonicalLabel::parse(&format!("@@{label}")).map_err(LoadingError::new)
}

fn ensure_within_workspace(
    workspace: &Path,
    path: PathBuf,
    load: &str,
) -> Result<PathBuf, LoadingError> {
    if !path.starts_with(workspace) {
        return Err(LoadingError::new(format!(
            "load label escapes workspace: {load}"
        )));
    }
    Ok(path)
}

fn digest(source: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(source.as_bytes());
    hasher.finalize().into()
}

fn manifest_fingerprint(
    source_digest: [u8; 32],
    direct_modules: impl IntoIterator<Item = impl std::borrow::Borrow<FrozenBzlModule>>,
) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"slug-v2-bzl-load-manifest\0");
    hasher.update(source_digest);
    for module in direct_modules {
        let module = module.borrow();
        fingerprint_identity(&mut hasher, &module.manifest.root);
        hasher.update(module.manifest.fingerprint);
    }
    hasher.finalize().into()
}

fn package_load_fingerprint(direct_loads: PackageDirectLoads<'_>) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"slug-v2-package-load-manifest\0");
    let mut seen_labels = SmallSet::with_capacity(direct_loads.len());
    for module in direct_loads.modules() {
        if seen_labels.insert(&module.manifest.root.label) {
            fingerprint_identity(&mut hasher, &module.manifest.root);
            hasher.update(module.manifest.fingerprint);
        }
    }
    hasher.finalize().into()
}

/// Preserve the raw workspace manifest's existing label/path/mapping projection.
/// Complete source authorities use the separately framed writer below.
pub(crate) fn fingerprint_identity(hasher: &mut Sha256, identity: &BzlModuleIdentity) {
    if let Some(path) = identity.source.workspace_path() {
        let label = identity.label.to_string();
        let path = path.as_os_str().as_encoded_bytes();
        hasher.update((label.len() as u64).to_be_bytes());
        hasher.update(label.as_bytes());
        hasher.update((path.len() as u64).to_be_bytes());
        hasher.update(path);
        hasher.update((identity.repository_mapping.len() as u64).to_be_bytes());
        for (apparent, canonical) in identity.repository_mapping.iter() {
            let apparent = apparent.as_str().as_bytes();
            let canonical = canonical.as_str().as_bytes();
            hasher.update((apparent.len() as u64).to_be_bytes());
            hasher.update(apparent);
            hasher.update((canonical.len() as u64).to_be_bytes());
            hasher.update(canonical);
        }
    } else {
        fingerprint_complete_identity(hasher, identity);
    }
}

pub(crate) fn fingerprint_complete_identity(hasher: &mut Sha256, identity: &BzlModuleIdentity) {
    let label = identity.label.to_string();
    let label = label.as_bytes();
    let path = identity.source.diagnostic_path();
    let path = path.as_os_str().as_encoded_bytes();
    let repository_file = identity
        .source
        .archive_coordinate()
        .map(|coordinate| (2u8, coordinate))
        .or_else(|| {
            identity
                .source
                .generated_file_coordinate()
                .map(|coordinate| (4, coordinate))
        });
    if let Some((tag, (repository, relative))) = repository_file {
        hasher.update([tag]);
        let repository = repository.as_str().as_bytes();
        hasher.update((repository.len() as u64).to_be_bytes());
        hasher.update(repository);
        let relative = relative.as_os_str().as_encoded_bytes();
        hasher.update((relative.len() as u64).to_be_bytes());
        hasher.update(relative);
    } else if let Some((catalog, relative, _)) = identity.source.builtin_repository_coordinate() {
        hasher.update([3]);
        hasher.update((catalog.len() as u64).to_be_bytes());
        hasher.update(catalog.as_bytes());
        hasher.update((relative.len() as u64).to_be_bytes());
        hasher.update(relative.as_bytes());
    } else {
        match identity.source.builtin_catalog() {
            Some(catalog) => {
                hasher.update([1]);
                hasher.update((catalog.len() as u64).to_be_bytes());
                hasher.update(catalog.as_bytes());
            }
            None => hasher.update([0]),
        }
    }
    hasher.update((label.len() as u64).to_be_bytes());
    hasher.update(label);
    match identity.label.mapping_id() {
        Some(id) => {
            hasher.update([1]);
            hasher.update((id.as_str().len() as u64).to_be_bytes());
            hasher.update(id.as_str().as_bytes());
        }
        None => hasher.update([0]),
    }
    hasher.update((path.len() as u64).to_be_bytes());
    hasher.update(path);
    hasher.update((identity.repository_mapping.len() as u64).to_be_bytes());
    for (apparent, canonical) in identity.repository_mapping.iter() {
        let apparent = apparent.as_str().as_bytes();
        let canonical = canonical.as_str().as_bytes();
        hasher.update((apparent.len() as u64).to_be_bytes());
        hasher.update(apparent);
        hasher.update((canonical.len() as u64).to_be_bytes());
        hasher.update(canonical);
    }
}

fn first_seen_direct_roots(loaded_modules: PackageDirectLoads<'_>) -> Vec<BzlModuleIdentity> {
    let mut seen_labels = SmallSet::with_capacity(loaded_modules.len());
    loaded_modules
        .modules()
        .filter_map(|module| {
            seen_labels
                .insert(&module.manifest.root.label)
                .then(|| module.manifest.root.clone())
        })
        .collect()
}

// Each direct module's raw manifest is already in lexical DFS order.
fn package_load_provenance(
    loaded_modules: PackageDirectLoads<'_>,
) -> impl Iterator<Item = &BzlModuleSourceProvenance> {
    let mut seen_labels = SmallSet::new();
    loaded_modules
        .modules()
        .flat_map(|module| module.manifest.reachable.iter())
        .filter(move |&source| seen_labels.insert(&source.identity.label))
}

fn package_bzl_call_sources(
    loaded_modules: PackageDirectLoads<'_>,
) -> Option<Arc<[(CompactString, BzlModuleSourceProvenance)]>> {
    let sources = package_load_provenance(loaded_modules)
        .map(|identity| {
            let source = origin_starlark_source_name(&identity.identity.source);
            (source.into(), identity.clone())
        })
        .collect::<Vec<_>>();
    (!sources.is_empty()).then(|| sources.into())
}

fn retained_module_closure<K>(
    loaded_modules: &[(K, FrozenBzlModule)],
) -> Arc<[FrozenBzlLifetimeEntry]> {
    flattened_module_lifetime_closure(loaded_modules.iter().map(|(_, module)| module)).into()
}

fn flattened_lifetime_closure(
    loaded_modules: PackageDirectLoads<'_>,
) -> Vec<FrozenBzlLifetimeEntry> {
    flattened_module_lifetime_closure(loaded_modules.modules())
}

fn flattened_module_lifetime_closure<'a>(
    loaded_modules: impl IntoIterator<Item = &'a FrozenBzlModule>,
) -> Vec<FrozenBzlLifetimeEntry> {
    let mut seen_labels = SmallSet::new();
    let mut entries = Vec::new();
    for loaded_module in loaded_modules {
        for (identity, module) in loaded_module.lifetime_modules() {
            if seen_labels.insert(&identity.label) {
                entries.push(FrozenBzlLifetimeEntry {
                    identity: identity.clone(),
                    module,
                });
            }
        }
    }
    entries
}

#[cfg(test)]
pub(crate) mod test_source;

#[cfg(test)]
#[path = "repository_child_load_memory_tests.rs"]
mod repository_child_load_memory_tests;

#[cfg(test)]
#[path = "manifest_label_memory_tests.rs"]
mod manifest_label_memory_tests;

#[cfg(test)]
#[path = "bzl_source_memory_tests.rs"]
mod bzl_source_memory_tests;

#[cfg(all(test, unix))]
#[path = "host_package_attempt_tests.rs"]
mod host_package_attempt_tests;

#[cfg(all(test, unix))]
#[path = "host_package_load_tests.rs"]
mod host_package_load_tests;

#[cfg(test)]
#[path = "bzl_module/local_extension_definition_tests.rs"]
pub(crate) mod local_extension_definition_tests;

#[cfg(test)]
mod module_extension_definition_loading_tests {
    mod semantic_cohort_tests {
        include!("bzl_module/semantic_evaluation/cohort_tests.rs");
    }
    mod frontier_tests;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hash;
    use std::hash::Hasher;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    use bv::RepositoryMaterializationResult as MaterializationResult;
    use bv::RepositoryMaterializationSuccess as MaterializationSuccess;
    use dice::ActivationData;
    use dice::ActivationKind;
    use dice::ActivationTracker;
    use dice::DetectCycles;
    use dice::Dice;
    use dice::DynKey;
    use dice::RichActivation;
    use dice::UserComputationData;
    use slug_bzlmod_v2 as bv;
    use slug_bzlmod_v2::BzlmodCommandPolicyKey;
    use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
    use slug_bzlmod_v2::LockfileMode;
    use slug_bzlmod_v2::RegistryRequestGeneration;
    use slug_bzlmod_v2::RegistryUrls;
    use slug_bzlmod_v2::RepositoryMaterializationResultEpoch;
    use slug_bzlmod_v2::RepositoryMaterializationResultEpochKey;
    use slug_bzlmod_v2::RootModuleCommandPolicyKey;
    use slug_bzlmod_v2::RootModuleEnvironmentPolicyKey;
    use slug_bzlmod_v2::RootPackagePolicyInputs;
    use slug_events_v2::EventBatch;
    use slug_workspace_v2::NeedPathObservations;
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
    use slug_workspace_v2::WorkspaceFileValue;
    use slug_workspace_v2::WorkspaceRawFileValue;
    use starlark_map::sorted_map::SortedMap;

    use super::*;
    use crate::module_extension::HostPureModuleExtensionInvocationError;
    use crate::module_extension::HostPureModuleExtensionInvocationsError;
    use crate::module_extension::HostPureModuleExtensionInvocationsKey;
    use crate::module_extension::test_support::InvocationConsumerKey;
    use crate::module_extension::test_support::InvokePreparedKey;

    const WORKSPACE: &str = "/extension-definition-loading";

    // Build-context probes require the genuine implicit builtin source graph;
    // RegistryIo supplies actual MODULE text through ordinary discovery.
    fn builtin_environment_dice() -> Arc<Dice> {
        crate::canonical_repository_route_tests::tests::builtin_graph_dice()
    }

    #[test]
    fn external_bzl_child_frontier_accumulates_sibling_path_needs() {
        let demand = |name: &str| {
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(format!("{WORKSPACE}/{name}")).unwrap(),
                PathObservationOperation::FileBytes,
            )
        };
        let first = demand("first.bzl");
        let second = demand("second.bzl");
        let mut needs = None;
        for path in [first.clone(), second.clone(), first.clone()] {
            try_accumulate_external_bzl_need(
                &mut needs,
                SourcePreparationNeeds::path(NeedPathObservations::singleton(path)),
            )
            .unwrap();
        }
        let paths = needs.unwrap();
        let paths = paths.path_observations().unwrap().demands();
        assert_eq!(paths.len(), 2);
        assert!(paths.contains(&first));
        assert!(paths.contains(&second));
    }

    #[test]
    fn pre_host_package_key_cannot_publish_complete_metadata() {
        fn assert_legacy_value<K: Key<Value = LoadResult<LegacyLoadedPackage>>>() {}
        fn assert_allocative<T: allocative::Allocative>() {}
        assert_legacy_value::<PackageLoadKey>();
        assert_allocative::<crate::PackageEvaluation>();
        assert_allocative::<LegacyLoadedPackage>();
        assert_allocative::<LoadedPackage>();
        assert_eq!(
            std::mem::size_of::<LegacyLoadedPackage>(),
            std::mem::size_of::<crate::PackageEvaluation>()
        );
        assert_eq!(
            std::mem::size_of::<LoadedPackage>(),
            std::mem::size_of::<crate::PackageEvaluation>()
                + std::mem::size_of::<slug_build_api_v2::RunfilesPackageDepset>()
        );
    }

    #[derive(Debug, Clone)]
    struct BzlActivation {
        label: CanonicalLabel,
        kind: ActivationKind,
        batch: Option<EventBatch>,
        has_loading_origin: bool,
        observed: bool,
    }

    #[derive(Debug, Clone)]
    struct BzlActivationRow {
        key: String,
        family: BzlTrackerFamily,
        kind: ActivationKind,
        batch: Option<EventBatch>,
    }

    #[derive(Debug, Clone)]
    struct BzlDependencyRow {
        key: String,
        family: BzlTrackerFamily,
        dependencies: Vec<String>,
        dependency_families: Vec<BzlTrackerFamily>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum BzlTrackerFamily {
        Other,
        BzlmodCommandPolicy,
        BzlmodEnvironmentPolicy,
    }

    fn tracker_family(key: &DynKey) -> BzlTrackerFamily {
        if key.downcast_ref::<RootModuleCommandPolicyKey>().is_some() {
            BzlTrackerFamily::BzlmodCommandPolicy
        } else if key
            .downcast_ref::<RootModuleEnvironmentPolicyKey>()
            .is_some()
        {
            BzlTrackerFamily::BzlmodEnvironmentPolicy
        } else {
            BzlTrackerFamily::Other
        }
    }
    #[derive(Default)]
    struct BzlEventTracker {
        events: Mutex<Vec<BzlActivation>>,
        activation_rows: Mutex<Vec<BzlActivationRow>>,
        dependency_rows: Mutex<Vec<BzlDependencyRow>>,
        legacy_modules: AtomicUsize,
        observed_modules: AtomicUsize,
        legacy_sources: AtomicUsize,
        observed_sources: AtomicUsize,
    }

    impl BzlEventTracker {
        fn take(&self) -> Vec<BzlActivation> {
            std::mem::take(&mut *self.events.lock().unwrap())
        }

        fn take_rows(&self) -> (Vec<BzlActivationRow>, Vec<BzlDependencyRow>) {
            (
                std::mem::take(&mut *self.activation_rows.lock().unwrap()),
                std::mem::take(&mut *self.dependency_rows.lock().unwrap()),
            )
        }

        fn assert_reused_loaded_bzl_result_arcs(
            rows: &[BzlActivationRow],
            before: &ObservedLoadedHandles,
            after: &ObservedLoadedHandles,
        ) {
            for (name, previous, current) in [
                ("ext.bzl", &before.ext, &after.ext),
                ("child.bzl", &before.child, &after.child),
                ("other.bzl", &before.other, &after.other),
            ] {
                let key = HostBzlModuleObservationKey::new_bzlmod(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    observed_test_label(name),
                )
                .to_string();
                if rows
                    .iter()
                    .any(|row| row.key == key && row.kind == ActivationKind::Reused)
                {
                    assert!(Arc::ptr_eq(previous, current));
                }
            }
        }

        fn take_empty_observed_batches(&self, only: Option<&CanonicalLabel>) -> bool {
            let activations = self.take();
            only.is_none_or(|name| {
                matches!(
                    activations.as_slice(),
                    [activation] if activation.observed && &activation.label == name
                )
            }) && activations.into_iter().all(|activation| {
                !activation.observed
                    || matches!(activation.batch, Some(batch) if batch.events().is_empty())
            })
        }
    }

    impl ActivationTracker for BzlEventTracker {
        fn key_activated(
            &self,
            key: &DynKey,
            dependencies: &mut dyn Iterator<Item = &DynKey>,
            _: ActivationData,
        ) {
            let dependencies = dependencies
                .map(|dependency| (dependency.to_string(), tracker_family(dependency)))
                .collect::<Vec<_>>();
            self.dependency_rows.lock().unwrap().push(BzlDependencyRow {
                key: key.to_string(),
                family: tracker_family(key),
                dependencies: dependencies.iter().map(|(key, _)| key.clone()).collect(),
                dependency_families: dependencies.iter().map(|(_, family)| *family).collect(),
            });
        }

        fn tracks_rich_activations(&self) -> bool {
            true
        }

        fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
            let batch = || {
                activation
                    .evaluation_data()
                    .and_then(LoadingEventBatch::batch_from_evaluation_data)
                    .map(Dupe::dupe)
            };
            let has_loading_origin = activation
                .evaluation_data()
                .is_some_and(|data| data.is::<Arc<LoadingEventBatch>>());
            self.activation_rows.lock().unwrap().push(BzlActivationRow {
                key: key.to_string(),
                family: tracker_family(key),
                kind: activation.kind(),
                batch: batch(),
            });
            if let Some(key) = key.downcast_ref::<HostBzlModuleEvalKey>() {
                self.legacy_modules.fetch_add(1, Ordering::SeqCst);
                self.events.lock().unwrap().push(BzlActivation {
                    label: key.label.canonical_label(),
                    kind: activation.kind(),
                    batch: batch(),
                    has_loading_origin,
                    observed: false,
                });
            } else if let Some(key) = key.downcast_ref::<HostBzlModuleObservationKey>() {
                self.observed_modules.fetch_add(1, Ordering::SeqCst);
                self.events.lock().unwrap().push(BzlActivation {
                    label: key.label.canonical_label(),
                    kind: activation.kind(),
                    batch: batch(),
                    has_loading_origin,
                    observed: true,
                });
            } else if key.downcast_ref::<RootPackageSourceKey>().is_some() {
                self.legacy_sources.fetch_add(1, Ordering::SeqCst);
            } else if key
                .downcast_ref::<RootPackageSourceObservationKey>()
                .is_some()
            {
                self.observed_sources.fetch_add(1, Ordering::SeqCst);
            } else if key
                .downcast_ref::<HostPureModuleExtensionInvocationsKey>()
                .is_some()
            {
                self.events.lock().unwrap().push(BzlActivation {
                    label: CanonicalLabel::parse("@@//:module_extension_invocation").unwrap(),
                    kind: activation.kind(),
                    batch: batch(),
                    has_loading_origin,
                    observed: false,
                });
            }
        }
    }

    fn host_bzl_user_data(
        detector: Arc<dyn dice::UserCycleDetector>,
        tracker: Option<Arc<BzlEventTracker>>,
    ) -> UserComputationData {
        let mut data = UserComputationData {
            cycle_detector: Some(detector),
            activation_tracker: tracker.map(|tracker| tracker as Arc<dyn ActivationTracker>),
            ..Default::default()
        };
        data.data.set(CaptureEvaluationEvents);
        data
    }

    async fn host_bzl_transaction(
        dice: &Arc<Dice>,
        detector: Arc<dyn dice::UserCycleDetector>,
        tracker: Arc<BzlEventTracker>,
    ) -> DiceTransaction {
        dice.updater_with_data(host_bzl_user_data(detector, Some(tracker)))
            .commit()
            .await
    }

    async fn compute(
        dice: &Arc<Dice>,
        extension_source: &str,
    ) -> HostLoadedModuleExtensionDefinitionsOutcome {
        compute_case(
            dice,
            "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\n",
            extension_source,
            "def implementation(ctx):\n    pass\n",
            true,
            None,
        )
        .await
    }

    async fn compute_case(
        dice: &Arc<Dice>,
        module_source: &str,
        extension_source: &str,
        child_source: &str,
        child_present: bool,
        tracker: Option<Arc<BzlEventTracker>>,
    ) -> HostLoadedModuleExtensionDefinitionsOutcome {
        case_transaction(
            dice,
            module_source,
            extension_source,
            child_source,
            child_present,
            tracker,
        )
        .await
        .compute(&HostLoadedModuleExtensionDefinitionsKey::new_with_scope(
            NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        ))
        .await
        .unwrap()
    }

    async fn compute_prepared_case(
        dice: &Arc<Dice>,
        module_source: &str,
        extension_source: &str,
        tracker: Option<Arc<BzlEventTracker>>,
    ) -> HostPreparedModuleExtensionInputsOutcome {
        case_transaction(dice, module_source, extension_source, "", true, tracker)
            .await
            .compute(&HostPreparedModuleExtensionInputsKey::new_with_scope(
                NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
            ))
            .await
            .unwrap()
    }

    async fn compute_invocation_case(
        dice: &Arc<Dice>,
        module_source: &str,
        extension_source: &str,
        tracker: Option<Arc<BzlEventTracker>>,
    ) -> crate::module_extension::HostPureModuleExtensionInvocationsOutcome {
        case_transaction(dice, module_source, extension_source, "", true, tracker)
            .await
            .compute(&HostPureModuleExtensionInvocationsKey::new_with_scope(
                NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
            ))
            .await
            .unwrap()
    }

    async fn case_transaction(
        dice: &Arc<Dice>,
        module_source: &str,
        extension_source: &str,
        child_source: &str,
        child_present: bool,
        tracker: Option<Arc<BzlEventTracker>>,
    ) -> DiceTransaction {
        case_transaction_with_other(
            dice,
            module_source,
            extension_source,
            child_source,
            "def implementation(ctx):\n    pass\nother=module_extension(implementation=implementation)\n",
            child_present,
            tracker,
        )
        .await
    }

    #[tokio::test]
    async fn host_bzl_context_is_recursive_and_structural_for_legacy_and_observed_keys() {
        let dice = builtin_environment_dice();
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let label = HostRootBzlLabel::new(
            PackagePath::root(),
            RootPackageBzlTarget::parse("ext.bzl").unwrap(),
        );
        let mut transaction = case_transaction(
            &dice,
            "module(name='consumer')\n",
            "load('//:child.bzl', 'version')\ncaptured = version\n",
            "version = native.bazel_version\n",
            true,
            None,
        )
        .await;

        let build_key = HostBzlModuleEvalKey::new(workspace.dupe(), label.clone());
        let bzlmod_key = HostBzlModuleEvalKey::new_bzlmod(workspace.dupe(), label.clone());
        let build = transaction.compute(&build_key).await.unwrap();
        let bzlmod = transaction.compute(&bzlmod_key).await.unwrap();
        let restored = transaction.compute(&build_key).await.unwrap();
        assert!(HostBzlModuleEvalKey::equality(&build, &restored));
        assert!(matches!(build, SourcePreparationOutcome::Complete(value) if value.is_err()));
        let SourcePreparationOutcome::Complete(value) = bzlmod else {
            panic!("Bzlmod load unexpectedly requested preparation")
        };
        assert_eq!(
            value
                .as_ref()
                .as_ref()
                .unwrap()
                .module
                .get("captured")
                .unwrap()
                .unpack_str(),
            Some("9.2.0")
        );

        let build_key = HostBzlModuleObservationKey::new(workspace.dupe(), label.clone());
        let bzlmod_key = HostBzlModuleObservationKey::new_bzlmod(workspace, label);
        assert_ne!(build_key, bzlmod_key);
        assert_ne!(build_key.cycle_identity(), bzlmod_key.cycle_identity());
        let build = transaction.compute(&build_key).await.unwrap();
        let bzlmod = transaction.compute(&bzlmod_key).await.unwrap();
        let restored = transaction.compute(&build_key).await.unwrap();
        assert!(HostBzlModuleObservationKey::equality(&build, &restored));
        assert!(matches!(
            build,
            SourcePreparationOutcome::Complete(Ok(value)) if value.result().is_err()
        ));
        let SourcePreparationOutcome::Complete(Ok(value)) = bzlmod else {
            panic!("observed Bzlmod load did not complete")
        };
        assert_eq!(
            value
                .result()
                .as_ref()
                .unwrap()
                .module
                .get("captured")
                .unwrap()
                .unpack_str(),
            Some("9.2.0")
        );
    }

    #[tokio::test]
    async fn external_bzl_context_is_recursive_for_root_and_mapped_canonical_children() {
        let dice = builtin_environment_dice();
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let mut transaction = case_transaction(
            &dice,
            "# external context proof\nmodule(name='consumer')\nbazel_dep(name='dep',version='1.0')\nlocal_path_override(module_name='dep',path='dep')\n",
            "",
            "",
            true,
            None,
        )
        .await;
        let route_key = slug_bzlmod_v2::RootRepositoryRouteKey::new(
            workspace.dupe(),
            ApparentRepoName::new("dep").unwrap(),
        )
        .unwrap();
        let SourcePreparationOutcome::Complete(route) =
            transaction.compute(&route_key).await.unwrap()
        else {
            panic!("direct-local route unexpectedly requested preparation")
        };
        let route = route.as_ref().as_ref().unwrap().clone();
        let label = |name| {
            RepositoryBzlLabel::new(
                PackagePath::root(),
                RootPackageBzlTarget::parse(name).unwrap(),
            )
            .unwrap()
        };
        let build_key = ExternalBzlModuleEvalKey::new(route.clone(), label("parent.bzl"));
        let bzlmod_key = ExternalBzlModuleEvalKey::new_bzlmod(route, label("parent.bzl"));
        let build = transaction.compute(&build_key).await.unwrap();
        let bzlmod = transaction.compute(&bzlmod_key).await.unwrap();
        let restored = transaction.compute(&build_key).await.unwrap();
        assert!(ExternalBzlModuleEvalKey::equality(&build, &restored));
        assert!(matches!(build, SourcePreparationOutcome::Complete(value) if value.is_err()));
        assert!(matches!(
            &bzlmod,
            SourcePreparationOutcome::Complete(value)
                if value.as_ref().as_ref().unwrap().module.get("captured").unwrap().unpack_str()
                    == Some("9.2.0")
        ));
        let canonical_key = HostCanonicalRepositoryLoadRouteKey::new(
            workspace,
            CanonicalRepoName::new("dep+").unwrap(),
        );
        let SourcePreparationOutcome::Complete(canonical) =
            transaction.compute(&canonical_key).await.unwrap()
        else {
            panic!("canonical route unexpectedly requested preparation")
        };
        let input = canonical.as_ref().as_ref().unwrap().input().clone();
        let build_key = ExternalBzlModuleObservationKey::new_canonical(
            input.clone(),
            label("mapped_parent.bzl"),
        );
        let bzlmod_key = ExternalBzlModuleObservationKey::new_canonical_bzlmod(
            input,
            label("mapped_parent.bzl"),
        );
        let build = transaction.compute(&build_key).await.unwrap();
        let bzlmod = transaction.compute(&bzlmod_key).await.unwrap();
        let restored = transaction.compute(&build_key).await.unwrap();
        assert!(ExternalBzlModuleObservationKey::equality(&build, &restored));
        assert!(matches!(
            build,
            SourcePreparationOutcome::Complete(Ok(value)) if value.result().is_err()
        ));
        assert!(matches!(
            &bzlmod,
            SourcePreparationOutcome::Complete(Ok(value))
                if value.result().as_ref().as_ref().unwrap().module.get("captured").unwrap()
                    .unpack_str() == Some("9.2.0")
        ));
    }

    async fn case_transaction_with_other(
        dice: &Arc<Dice>,
        module_source: &str,
        extension_source: &str,
        child_source: &str,
        other_source: &str,
        child_present: bool,
        tracker: Option<Arc<BzlEventTracker>>,
    ) -> DiceTransaction {
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let dep_sources = [
            ("dep/MODULE.bazel", "module(name='dep',version='1.0')\n"),
            (
                "dep/parent.bzl",
                "load(':child.bzl','version')\ncaptured=version\n",
            ),
            (
                "dep/mapped_parent.bzl",
                "load('@dep//:child.bzl','version')\ncaptured=version\n",
            ),
            ("dep/child.bzl", "version=native.bazel_version\n"),
            ("dep/BUILD.bazel", ""),
        ];
        let mut updater = dice.updater_with_data(host_bzl_user_data(
            crate::cycle_detector::bzl_load_cycle_detector(),
            tracker,
        ));
        updater
            .changed_to(vec![(
                slug_workspace_v2::WorkspaceSnapshotKey {
                    workspace: workspace.as_path().to_owned(),
                },
                Arc::new(slug_workspace_v2::WorkspaceSnapshot {
                    files: Arc::new(SortedMap::from_iter(
                        [
                            (
                                workspace.as_path().join("MODULE.bazel"),
                                WorkspaceFileValue::Present(Arc::new(module_source.to_owned())),
                            ),
                            (
                                workspace.as_path().join("ext.bzl"),
                                WorkspaceFileValue::Present(Arc::new(extension_source.to_owned())),
                            ),
                            (
                                workspace.as_path().join("child.bzl"),
                                if child_present {
                                    WorkspaceFileValue::Present(Arc::new(child_source.to_owned()))
                                } else {
                                    WorkspaceFileValue::Absent
                                },
                            ),
                            (
                                workspace.as_path().join("other.bzl"),
                                WorkspaceFileValue::Present(Arc::new(other_source.to_owned())),
                            ),
                            (
                                workspace.as_path().join("BUILD.bazel"),
                                WorkspaceFileValue::Present(Arc::new(String::new())),
                            ),
                        ]
                        .into_iter()
                        .chain(dep_sources.into_iter().map(
                            |(name, source)| {
                                (
                                    workspace.as_path().join(name),
                                    WorkspaceFileValue::Present(Arc::new(source.to_owned())),
                                )
                            },
                        )),
                    )),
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
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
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
        let mut attributes = SmallMap::new();
        attributes.insert(
            "path".into(),
            bv::OverrideAttributeValue::String("dep".into()),
        );
        let request = Arc::new(bv::RepositoryMaterializationRequest {
            id: bv::RepositoryMaterializationRequestId {
                workspace: workspace.dupe(),
                canonical_repo: CanonicalRepoName::new("dep+").unwrap(),
            },
            repo_spec: bv::RepoSpec {
                rule_id: bv::RepoRuleId {
                    bzl_file: CanonicalLabel::parse(
                        "@@bazel_tools//tools/build_defs/repo:local.bzl",
                    )
                    .unwrap(),
                    rule_name: "local_repository".into(),
                },
                attributes: Arc::new(attributes),
            },
            kind: bv::RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new(format!("{WORKSPACE}/dep")).unwrap(),
            },
        });
        updater
            .changed_to(vec![(
                RepositoryMaterializationResultEpochKey {
                    workspace: workspace.dupe(),
                },
                RepositoryMaterializationResultEpoch::new(
                    workspace.dupe(),
                    [bv::RepositoryMaterializationEpochEntry {
                        request,
                        result: MaterializationResult::Success(MaterializationSuccess::Local),
                    }]
                    .into_iter()
                    .filter(|_| module_source.contains("external context proof")),
                )
                .unwrap(),
            )])
            .unwrap();
        let path_epoch = PathObservationEpoch::new(
            [
                ("/", 1),
                (WORKSPACE, 2),
                ("/extension-definition-loading/dep", 25),
            ]
            .into_iter()
            .map(|(path, stamp)| {
                (
                    PathObservationDemand::new(
                        PathObservationNamespace::Host,
                        NormalizedAbsolutePath::new(path).unwrap(),
                        PathObservationOperation::Lstat,
                    ),
                    PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
                        PathNodeKind::Directory,
                        stamp,
                        1,
                        1,
                        1,
                        0o755,
                    ))),
                )
            })
            .chain(
                [
                    "REPO.bazel",
                    ".bazelignore",
                    "BUILD",
                    "MODULE.bazel.lock",
                    "dep/REPO.bazel",
                    "dep/.bazelignore",
                    "dep/BUILD",
                    "dep/MODULE.bazel.lock",
                ]
                .into_iter()
                .map(|name| {
                    (
                        PathObservationDemand::new(
                            PathObservationNamespace::Host,
                            NormalizedAbsolutePath::new(format!("{WORKSPACE}/{name}")).unwrap(),
                            PathObservationOperation::Lstat,
                        ),
                        PathObservationResult::Lstat(PathOperationResult::Missing),
                    )
                }),
            )
            .chain(std::iter::once((
                PathObservationDemand::new(
                    PathObservationNamespace::Host,
                    NormalizedAbsolutePath::new(format!("{WORKSPACE}/BUILD.bazel")).unwrap(),
                    PathObservationOperation::Lstat,
                ),
                PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
                    PathNodeKind::RegularFile,
                    20,
                    1,
                    1,
                    1,
                    0o644,
                ))),
            )))
            .chain(
                ["MODULE.bazel", "ext.bzl", "child.bzl", "other.bzl"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| {
                        (
                            PathObservationDemand::new(
                                PathObservationNamespace::Host,
                                NormalizedAbsolutePath::new(format!("{WORKSPACE}/{name}")).unwrap(),
                                PathObservationOperation::Lstat,
                            ),
                            PathObservationResult::Lstat(
                                if name == "child.bzl" && !child_present {
                                    PathOperationResult::Missing
                                } else {
                                    PathOperationResult::Present(PathLstat::new(
                                        PathNodeKind::RegularFile,
                                        index as i64 + 30,
                                        1,
                                        1,
                                        1,
                                        0o644,
                                    ))
                                },
                            ),
                        )
                    }),
            )
            .chain(
                dep_sources
                    .into_iter()
                    .enumerate()
                    .map(|(index, (name, _))| {
                        (
                            PathObservationDemand::new(
                                PathObservationNamespace::Host,
                                NormalizedAbsolutePath::new(format!("{WORKSPACE}/{name}")).unwrap(),
                                PathObservationOperation::Lstat,
                            ),
                            PathObservationResult::Lstat(PathOperationResult::Present(
                                PathLstat::new(
                                    PathNodeKind::RegularFile,
                                    index as i64 + 40,
                                    1,
                                    1,
                                    1,
                                    0o644,
                                ),
                            )),
                        )
                    }),
            )
            .chain(
                [
                    ("MODULE.bazel", module_source.as_bytes()),
                    ("ext.bzl", extension_source.as_bytes()),
                    ("child.bzl", child_source.as_bytes()),
                    ("other.bzl", other_source.as_bytes()),
                ]
                .into_iter()
                .map(|(name, bytes)| {
                    (
                        PathObservationDemand::new(
                            PathObservationNamespace::Host,
                            NormalizedAbsolutePath::new(format!("{WORKSPACE}/{name}")).unwrap(),
                            PathObservationOperation::FileBytes,
                        ),
                        PathObservationResult::FileBytes(
                            if name == "child.bzl" && !child_present {
                                PathOperationResult::Missing
                            } else {
                                PathOperationResult::Present(Arc::from(bytes))
                            },
                        ),
                    )
                }),
            )
            .chain(dep_sources.into_iter().map(|(name, source)| {
                (
                    PathObservationDemand::new(
                        PathObservationNamespace::Host,
                        NormalizedAbsolutePath::new(format!("{WORKSPACE}/{name}")).unwrap(),
                        PathObservationOperation::FileBytes,
                    ),
                    PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                        source.as_bytes(),
                    ))),
                )
            })),
        )
        .unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, path_epoch)])
            .unwrap();
        updater.commit().await
    }

    fn source(environment: &str, facts: i32) -> String {
        format!(
            "print('extension')\n\
             load('//:child.bzl','implementation')\n\
             tag=tag_class(attrs={{'value':attr.string(mandatory=True)}})\n\
             ext=module_extension(implementation=implementation,tag_classes={{'tag':tag}},environ=['{environment}'],facts_version={facts})\n"
        )
    }

    #[tokio::test]
    async fn real_definition_loading_changes_reuses_restores_and_types_errors() {
        let dice = builtin_environment_dice();
        let a = compute(&dice, &source("A", 1)).await;
        let warm = compute(&dice, &source("A", 1)).await;
        assert!(
            HostLoadedModuleExtensionDefinitionsKey::validity(&a),
            "{a:?}"
        );
        assert!(HostLoadedModuleExtensionDefinitionsKey::equality(&a, &warm));
        let SourcePreparationOutcome::Complete(value) = &a else {
            panic!("definition loading must complete")
        };
        let value = value.as_ref().as_ref().unwrap();
        assert_eq!(value.requests.parts().1.len(), 1);
        assert_eq!(value.definitions[0].definition.environment.as_ref(), ["A"]);
        assert_eq!(value.definitions[0].manifest.direct_children.len(), 1);
        let b = compute(&dice, &source("B", 2)).await;
        assert!(!HostLoadedModuleExtensionDefinitionsKey::equality(&a, &b));
        let restored = compute(&dice, &source("A", 1)).await;
        assert!(HostLoadedModuleExtensionDefinitionsKey::equality(
            &a, &restored
        ));
        let wrong = compute(&dice, "ext=1\n").await;
        assert!(matches!(
            wrong,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(HostLoadedModuleExtensionDefinitionsError::Request {
                        error: HostLoadedModuleExtensionDefinitionError::WrongKind { .. },
                        ..
                    })
                )
        ));
    }

    #[tokio::test]
    async fn module_extension_selection_uses_assigned_globals_at_either_visibility() {
        let dice = builtin_environment_dice();
        let implementation = "def implementation(ctx):\n    pass\n";
        for (requested, extension) in [
            (
                "_private",
                format!(
                    "{implementation}_private=module_extension(implementation=implementation)\n"
                ),
            ),
            (
                "public_alias",
                format!(
                    "{implementation}_private=module_extension(implementation=implementation)\npublic_alias=_private\n"
                ),
            ),
        ] {
            let outcome = compute_case(
                &dice,
                &format!("module(name='consumer')\ne=use_extension('//:ext.bzl','{requested}')\n"),
                &extension,
                "",
                true,
                None,
            )
            .await;
            assert!(
                matches!(&outcome, SourcePreparationOutcome::Complete(value) if value.as_ref().is_ok()),
                "assigned extension `{requested}` must load: {outcome:?}"
            );
        }

        let reexported = compute_case(
            &dice,
            "module(name='consumer')\ne=use_extension('//:ext.bzl','reexported')\n",
            "load('//:child.bzl','child')\nreexported=child\n",
            &format!("{implementation}child=module_extension(implementation=implementation)\n"),
            true,
            None,
        )
        .await;
        assert!(
            matches!(&reexported, SourcePreparationOutcome::Complete(value) if value.as_ref().is_ok()),
            "assigned reexport must load: {reexported:?}"
        );

        for requested in ["child", "_loaded"] {
            let load = if requested == "child" {
                "load('//:child.bzl','child')\n"
            } else {
                "load('//:child.bzl',_loaded='child')\n"
            };
            let outcome = compute_case(
                &dice,
                &format!("module(name='consumer')\ne=use_extension('//:ext.bzl','{requested}')\n"),
                load,
                &format!("{implementation}child=module_extension(implementation=implementation)\n"),
                true,
                None,
            )
            .await;
            assert!(
                matches!(
                    &outcome,
                    SourcePreparationOutcome::Complete(value)
                        if matches!(
                            value.as_ref(),
                            Err(HostLoadedModuleExtensionDefinitionsError::Request {
                                error: HostLoadedModuleExtensionDefinitionError::Export { .. },
                                ..
                            })
                        )
                ),
                "raw load `{requested}` must not be a selectable module global: {outcome:?}"
            );
        }
    }

    #[tokio::test]
    async fn real_aggregate_orders_requests_and_stops_before_bzl_on_predecessor_terminal() {
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let absent = compute_case(
            &dice,
            "module(name='consumer')\n",
            &source("A", 1),
            "",
            true,
            Some(tracker.clone()),
        )
        .await;
        let SourcePreparationOutcome::Complete(absent) = absent else {
            panic!("absence is complete")
        };
        assert!(absent.as_ref().as_ref().unwrap().definitions.is_empty());
        assert!(tracker.take().iter().all(|activation| {
            !activation.observed
                || activation.kind == ActivationKind::Reused && activation.batch.is_none()
        }));

        let module = "module(name='consumer')\n\
            b=use_extension('//:other.bzl','other')\n\
            a=use_extension('//:ext.bzl','ext')\n";
        let ordered = compute_case(
            &dice,
            module,
            &source("A", 1),
            "def implementation(ctx):\n    pass\n",
            true,
            None,
        )
        .await;
        let SourcePreparationOutcome::Complete(ordered) = ordered else {
            panic!("multiple requests complete")
        };
        let labels = ordered
            .as_ref()
            .as_ref()
            .unwrap()
            .definitions
            .iter()
            .map(|definition| definition.request.parts().0.target().as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, ["other.bzl", "ext.bzl"]);

        let need = compute_case(
            &dice,
            "module(name='consumer')\n\
             bazel_dep(name='dep',version='1.0')\n\
             local_path_override(module_name='dep',path='dep')\n\
             e=use_extension('//:ext.bzl','ext')\n",
            &source("A", 1),
            "",
            true,
            Some(tracker.clone()),
        )
        .await;
        assert!(matches!(need, SourcePreparationOutcome::Need(_)));
        assert!(!HostLoadedModuleExtensionDefinitionsKey::validity(&need));
        assert!(!HostLoadedModuleExtensionDefinitionsKey::equality(
            &need, &need
        ));
        assert!(tracker.take().is_empty());
        let error = compute_case(
            &dice,
            "module(",
            &source("A", 1),
            "",
            true,
            Some(tracker.clone()),
        )
        .await;
        assert!(matches!(
            error,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(HostLoadedModuleExtensionDefinitionsError::Requests(_))
                )
        ));
        assert!(tracker.take().is_empty());
    }

    #[tokio::test]
    async fn real_aggregate_retains_error_context_child_identity_and_event_replay() {
        let dice = builtin_environment_dice();
        let wrong = |repo: &str| {
            format!(
                "module(name='consumer',repo_name='{repo}')\n\
                 e=use_extension('//:ext.bzl','ext')\n"
            )
        };
        let wrong_a = compute_case(&dice, &wrong("a"), "ext=1\n", "", true, None).await;
        let wrong_b = compute_case(&dice, &wrong("b"), "ext=1\n", "", true, None).await;
        let wrong_restored = compute_case(&dice, &wrong("a"), "ext=1\n", "", true, None).await;
        assert!(!HostLoadedModuleExtensionDefinitionsKey::equality(
            &wrong_a, &wrong_b
        ));
        assert!(HostLoadedModuleExtensionDefinitionsKey::equality(
            &wrong_a,
            &wrong_restored
        ));

        let module = "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\n";
        let child_a = "print('child')\ndef implementation(ctx):\n    pass\n";
        let child_b = "print('child')\nx=1\ndef implementation(ctx):\n    pass\n";
        let tracker = Arc::new(BzlEventTracker::default());
        let a = compute_case(
            &dice,
            module,
            &source("A", 1),
            child_a,
            true,
            Some(tracker.clone()),
        )
        .await;
        let first_events = tracker.take();
        let context_changed = compute_case(
            &dice,
            "module(name='consumer',repo_name='replay')\n\
             e=use_extension('//:ext.bzl','ext')\n",
            &source("A", 1),
            child_a,
            true,
            Some(tracker.clone()),
        )
        .await;
        let replay_events = tracker.take();
        assert!(!HostLoadedModuleExtensionDefinitionsKey::equality(
            &a,
            &context_changed
        ));
        assert!(first_events.iter().any(|event| {
            event.label.target().as_str() == "child.bzl"
                && event.kind == ActivationKind::Evaluated
                && event.batch.is_some()
        }));
        assert!(replay_events.iter().any(|event| {
            event.label.target().as_str() == "ext.bzl" && event.kind == ActivationKind::Reused
        }));
        let changed = compute_case(&dice, module, &source("A", 1), child_b, true, None).await;
        let restored = compute_case(&dice, module, &source("A", 1), child_a, true, None).await;
        assert!(!HostLoadedModuleExtensionDefinitionsKey::equality(
            &a, &changed
        ));
        assert!(HostLoadedModuleExtensionDefinitionsKey::equality(
            &a, &restored
        ));

        for (child, present) in [("def broken(\n", true), ("", false)] {
            let outcome = compute_case(&dice, module, &source("A", 1), child, present, None).await;
            assert!(matches!(
                outcome,
                SourcePreparationOutcome::Complete(value)
                    if matches!(
                        value.as_ref(),
                        Err(HostLoadedModuleExtensionDefinitionsError::Request {
                            error: HostLoadedModuleExtensionDefinitionError::Bzl {
                                error: HostBzlModuleError::Child { .. },
                                ..
                            },
                            ..
                        })
                    )
            ));
        }
    }

    fn prepared_source(default: &str) -> String {
        format!(
            "print('extension')\n\
             def implementation(ctx):\n    pass\n\
             tag=tag_class(attrs={{\n\
               'text':attr.string(default='{default}'),\n\
               'flag':attr.bool(default=False),\n\
               'count':attr.int(default=0),\n\
               'target':attr.label(),\n\
             }})\n\
             ext=module_extension(implementation=implementation,tag_classes={{'tag':tag}})\n"
        )
    }

    fn prepared_module(text: Option<&str>) -> String {
        prepared_module_for_root("consumer", text)
    }

    fn prepared_module_for_root(root: &str, text: Option<&str>) -> String {
        let text = text
            .map(|text| format!(",text='{text}'"))
            .unwrap_or_default();
        format!(
            "module(name='{root}')\n\
             e=use_extension('//:ext.bzl','ext')\n\
             e.tag(flag=True,count=7,target='//:item'{text})\n\
             e.tag(flag=False,count=8,target='//:second',text='second')\n"
        )
    }

    #[tokio::test]
    async fn real_prepared_inputs_order_type_default_restore_and_event_boundary() {
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let a = compute_prepared_case(
            &dice,
            &prepared_module(Some("A")),
            &prepared_source("default-a"),
            Some(tracker.clone()),
        )
        .await;
        let warm = compute_prepared_case(
            &dice,
            &prepared_module(Some("A")),
            &prepared_source("default-a"),
            Some(tracker.clone()),
        )
        .await;
        assert!(HostPreparedModuleExtensionInputsKey::validity(&a), "{a:?}");
        assert!(HostPreparedModuleExtensionInputsKey::equality(&a, &warm));
        let SourcePreparationOutcome::Complete(value) = &a else {
            panic!("prepared input must complete")
        };
        let value = value.as_ref().as_ref().unwrap();
        assert_eq!(value.inputs.len(), 1);
        let tags = &value.inputs[0].tags;
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].module_index, 0);
        assert_eq!(tags[0].tag_index, 0);
        assert_eq!(tags[1].tag_index, 1);
        assert_eq!(tags[0].attributes[0].0, "text");
        assert_eq!(
            tags[0].attributes[0].1,
            crate::attrs::CoercedAttributeValue::String("A".into())
        );
        assert!(matches!(
            &tags[0].attributes[3].1,
            crate::attrs::CoercedAttributeValue::Label(label)
                if label.as_ref() == &CanonicalLabel::parse("@@//:item").unwrap()
        ));
        let activations = tracker.take();
        assert!(activations.iter().any(|event| {
            event.label.target().as_str() == "ext.bzl"
                && event.kind == ActivationKind::Evaluated
                && event.batch.is_some()
        }));
        let changed = compute_prepared_case(
            &dice,
            &prepared_module(Some("B")),
            &prepared_source("default-a"),
            Some(tracker.clone()),
        )
        .await;
        assert!(tracker.take().iter().any(|event| {
            event.label.target().as_str() == "ext.bzl" && event.kind == ActivationKind::Reused
        }));
        let restored = compute_prepared_case(
            &dice,
            &prepared_module(Some("A")),
            &prepared_source("default-a"),
            None,
        )
        .await;
        assert!(!HostPreparedModuleExtensionInputsKey::equality(
            &a, &changed
        ));
        assert!(HostPreparedModuleExtensionInputsKey::equality(
            &a, &restored
        ));

        let dev_module = prepared_module(Some("A")).replace(
            "use_extension('//:ext.bzl','ext')",
            "use_extension('//:ext.bzl','ext',dev_dependency=True)",
        );
        let dev =
            compute_prepared_case(&dice, &dev_module, &prepared_source("default-a"), None).await;
        let shifted = compute_prepared_case(
            &dice,
            &format!("\n{}", prepared_module(Some("A"))),
            &prepared_source("default-a"),
            None,
        )
        .await;
        assert!(!HostPreparedModuleExtensionInputsKey::equality(&a, &dev));
        assert!(!HostPreparedModuleExtensionInputsKey::equality(
            &a, &shifted
        ));
        let SourcePreparationOutcome::Complete(dev) = dev else {
            panic!("dev input completes")
        };
        assert!(dev.as_ref().as_ref().unwrap().inputs[0].tags[0].dev_dependency);
        let SourcePreparationOutcome::Complete(shifted) = shifted else {
            panic!("shifted input completes")
        };
        assert_ne!(
            value.inputs[0].tags[0].location,
            shifted.as_ref().as_ref().unwrap().inputs[0].tags[0].location
        );

        let default_a = compute_prepared_case(
            &dice,
            &prepared_module(None),
            &prepared_source("default-a"),
            None,
        )
        .await;
        let default_b = compute_prepared_case(
            &dice,
            &prepared_module(None),
            &prepared_source("default-b"),
            None,
        )
        .await;
        let default_restored = compute_prepared_case(
            &dice,
            &prepared_module(None),
            &prepared_source("default-a"),
            None,
        )
        .await;
        assert!(!HostPreparedModuleExtensionInputsKey::equality(
            &default_a, &default_b
        ));
        assert!(HostPreparedModuleExtensionInputsKey::equality(
            &default_a,
            &default_restored
        ));
    }

    #[tokio::test]
    async fn real_prepared_inputs_preserve_raw_first_and_contextual_errors() {
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let raw_error = compute_prepared_case(
            &dice,
            "module(",
            &prepared_source("default"),
            Some(tracker.clone()),
        )
        .await;
        assert!(matches!(
            raw_error,
            SourcePreparationOutcome::Complete(value)
                if matches!(value.as_ref(), Err(HostPreparedModuleExtensionInputsError::Raw(_)))
        ));
        assert!(tracker.take().is_empty());

        let raw_need = compute_prepared_case(
            &dice,
            "module(name='consumer')\n\
             bazel_dep(name='dep',version='1.0')\n\
             local_path_override(module_name='dep',path='dep')\n\
             e=use_extension('//:ext.bzl','ext')\n",
            &prepared_source("default"),
            Some(tracker.clone()),
        )
        .await;
        assert!(matches!(raw_need, SourcePreparationOutcome::Need(_)));
        assert!(!HostPreparedModuleExtensionInputsKey::validity(&raw_need));
        assert!(!HostPreparedModuleExtensionInputsKey::equality(
            &raw_need, &raw_need
        ));
        assert!(tracker.take().is_empty());

        let definition_error =
            compute_prepared_case(&dice, &prepared_module(Some("A")), "ext=1\n", None).await;
        assert!(matches!(
            definition_error,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(HostPreparedModuleExtensionInputsError::Definitions { .. })
                )
        ));
        let unknown_tag = compute_prepared_case(
            &dice,
            &prepared_module(Some("A")),
            "def implementation(ctx):\n    pass\next=module_extension(implementation=implementation)\n",
            None,
        )
        .await;
        assert!(matches!(
            unknown_tag,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(HostPreparedModuleExtensionInputsError::AfterInputs {
                        request: Some(_),
                        error: HostPreparedModuleExtensionInputError::UnknownTagClass(_),
                        ..
                    })
                )
        ));
        let unused_collection_schema = compute_prepared_case(
            &dice,
            "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\n",
            "def implementation(ctx):\n    pass\n\
             tag=tag_class(attrs={'values':attr.string_list()})\n\
             ext=module_extension(implementation=implementation,tag_classes={'tag':tag})\n",
            None,
        )
        .await;
        assert!(matches!(
            unused_collection_schema,
            SourcePreparationOutcome::Complete(value)
                if value.as_ref().is_ok()
        ));
    }

    #[test]
    fn observed_observation_union_reuses_no_op_left_owner() {
        use slug_workspace_v2::ImageChargedPath;
        use slug_workspace_v2::ImageDescriptorBudget;
        use slug_workspace_v2::ImageObservationData;
        use slug_workspace_v2::ImageObservationOperation;
        use slug_workspace_v2::ImageObservationRequest;
        use slug_workspace_v2::ImageObservationResult;
        use slug_workspace_v2::PathObservationInstanceId;
        let demand = |namespace, operation, path: &str| {
            PathObservationDemand::new(
                namespace,
                NormalizedAbsolutePath::new(path).unwrap(),
                operation,
            )
        };
        let a = demand(
            PathObservationNamespace::Host,
            PathObservationOperation::Lstat,
            "/union/a",
        );
        let z = demand(
            PathObservationNamespace::Host,
            PathObservationOperation::Lstat,
            "/union/z",
        );
        let first = Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing));
        let equal = Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing));
        assert!(!Arc::ptr_eq(&first, &equal));
        let left =
            PathObservationEpoch::from_shared([(a.dupe(), first.dupe()), (z.dupe(), first.dupe())])
                .unwrap();
        let same =
            PathObservationEpoch::from_shared([(a.dupe(), first.dupe()), (z.dupe(), first.dupe())])
                .unwrap();
        let subset = PathObservationEpoch::from_shared([(a.dupe(), equal.dupe())]).unwrap();
        let empty = PathObservationEpoch::empty();
        let counts = (Arc::strong_count(&first), Arc::strong_count(&equal));
        for right in [&empty, &left, &same, &subset] {
            let merged = union_host_observations(&left, right).unwrap();
            assert!(std::ptr::eq(merged.observations(), left.observations()));
            assert!(Arc::ptr_eq(merged.get(&a).unwrap(), &first));
            assert_eq!(
                (Arc::strong_count(&first), Arc::strong_count(&equal)),
                counts
            );
        }
        let merged = union_host_observations(&empty, &subset).unwrap();
        assert!(std::ptr::eq(merged.observations(), subset.observations()));
        drop(merged);
        let file = demand(
            PathObservationNamespace::Host,
            PathObservationOperation::FileBytes,
            "/union/a",
        );
        let materialized = |instance| {
            demand(
                PathObservationNamespace::Materialization(PathObservationInstanceId::new(instance)),
                PathObservationOperation::Lstat,
                "/union/a",
            )
        };
        let additions = PathObservationEpoch::from_shared([
            (materialized(2), first.dupe()),
            (
                file.dupe(),
                Arc::new(PathObservationResult::FileBytes(
                    PathOperationResult::Present(Arc::from(b"tiny".as_slice())),
                )),
            ),
            (materialized(1), first.dupe()),
            (a.dupe(), equal.dupe()),
            (z.dupe(), equal.dupe()),
        ])
        .unwrap();
        let union = union_host_observations(&left, &additions).unwrap();
        assert!(!std::ptr::eq(union.observations(), left.observations()));
        let mut expected = vec![a.dupe(), z.dupe(), file, materialized(1), materialized(2)];
        expected.sort();
        assert_eq!(
            union.observations().keys().cloned().collect::<Vec<_>>(),
            expected
        );
        assert!(Arc::ptr_eq(union.get(&a).unwrap(), &first));
        assert!(Arc::ptr_eq(union.get(&z).unwrap(), &first));
        // Unequal full metadata takes the unchanged fallback, with earliest sorted conflict.
        let changed = Arc::new(PathObservationResult::Lstat(PathOperationResult::Present(
            PathLstat::new(PathNodeKind::RegularFile, 1, 1, 1, 1, 0o644),
        )));
        let conflicts = PathObservationEpoch::from_shared([
            (z.dupe(), changed.dupe()),
            (materialized(3), first.dupe()),
            (a.dupe(), changed),
        ])
        .unwrap();
        let fallback = PathObservationEpoch::from_shared(
            left.observations()
                .iter()
                .chain(conflicts.observations().iter())
                .map(|(d, r)| (d.dupe(), r.dupe())),
        )
        .unwrap_err();
        assert_eq!(fallback, PathObservationEpochError::ConflictingDemand(a));
        assert_eq!(
            union_host_observations(&left, &conflicts).unwrap_err(),
            ObservedPathFrontierError::from(fallback)
        );

        // Equal semantic images can belong to independent credit banks; preserve left.
        let image = |bank: &ImageDescriptorBudget, anchor: &str, data| {
            let root =
                ImageChargedPath::pin_existing(NormalizedAbsolutePath::new(anchor).unwrap(), bank)
                    .unwrap();
            let issued = ImageChargedPath::pin_existing(
                NormalizedAbsolutePath::new("/union/image").unwrap(),
                bank,
            )
            .unwrap();
            Arc::new(PathObservationResult::InputImage(
                ImageObservationResult::new(
                    issued,
                    ImageObservationRequest::new(root, ImageObservationOperation::Lstat),
                    data,
                    bank.try_reserve(64).unwrap(),
                )
                .unwrap(),
            ))
        };
        let missing = || ImageObservationData::Lstat(PathOperationResult::Missing);
        let left_bank = ImageDescriptorBudget::new(4096);
        let right_bank = ImageDescriptorBudget::new(4096);
        assert!(!left_bank.same_instance(&right_bank));
        let left_image = image(&left_bank, "/union", missing());
        let right_image = image(&right_bank, "/union", missing());
        assert!(!Arc::ptr_eq(&left_image, &right_image));
        assert_eq!(left_image.as_ref(), right_image.as_ref());
        let image_demand = |value: &Arc<PathObservationResult>| {
            let PathObservationResult::InputImage(image) = value.as_ref() else {
                panic!("image row")
            };
            PathObservationDemand::input_image(
                PathObservationNamespace::Host,
                image.issued_path().dupe(),
                image.request().dupe(),
            )
            .unwrap()
        };
        let image_key = image_demand(&left_image);
        let left_epoch =
            PathObservationEpoch::from_shared([(image_key.dupe(), left_image.dupe())]).unwrap();
        let right_epoch =
            PathObservationEpoch::from_shared([(image_key.dupe(), right_image.dupe())]).unwrap();
        let used = (left_bank.used_bytes(), right_bank.used_bytes());
        let counts = (
            Arc::strong_count(&left_image),
            Arc::strong_count(&right_image),
        );
        let merged = union_host_observations(&left_epoch, &right_epoch).unwrap();
        assert!(std::ptr::eq(
            merged.observations(),
            left_epoch.observations()
        ));
        assert!(Arc::ptr_eq(merged.get(&image_key).unwrap(), &left_image));
        assert_eq!((left_bank.used_bytes(), right_bank.used_bytes()), used);
        assert_eq!(
            (
                Arc::strong_count(&left_image),
                Arc::strong_count(&right_image)
            ),
            counts
        );
        let unequal = image(
            &right_bank,
            "/union",
            ImageObservationData::Lstat(PathOperationResult::Present(PathLstat::new(
                PathNodeKind::RegularFile,
                1,
                1,
                1,
                1,
                0o600,
            ))),
        );
        let conflicting =
            PathObservationEpoch::from_shared([(image_key.dupe(), unequal.dupe())]).unwrap();
        assert_eq!(
            union_host_observations(&left_epoch, &conflicting).unwrap_err(),
            ObservedPathFrontierError::from(PathObservationEpochError::ConflictingDemand(
                image_key.dupe()
            ))
        );
        let other_anchor = image(&right_bank, "/", missing());
        assert_ne!(left_image.as_ref(), other_anchor.as_ref());
        let other_key = image_demand(&other_anchor);
        let other =
            PathObservationEpoch::from_shared([(other_key.dupe(), other_anchor.dupe())]).unwrap();
        let both = union_host_observations(&left_epoch, &other).unwrap();
        assert_eq!(both.observations().len(), 2);
        assert!(Arc::ptr_eq(both.get(&image_key).unwrap(), &left_image));
        assert!(Arc::ptr_eq(both.get(&other_key).unwrap(), &other_anchor));
        drop((conflicting, unequal, other, other_anchor, other_key, both));
        let left_weak = Arc::downgrade(&left_image);
        let right_weak = Arc::downgrade(&right_image);
        drop((right_epoch, right_image));
        assert!(right_weak.upgrade().is_none());
        assert_eq!(right_bank.used_bytes(), 0);
        drop((left_epoch, left_image, image_key));
        assert!(left_weak.upgrade().is_some());
        assert!(left_bank.used_bytes() > 0);
        drop(merged);
        assert!(left_weak.upgrade().is_none());
        assert_eq!(left_bank.used_bytes(), 0);
        eprintln!(
            "WP1094_UNION_LAYOUT epoch={}/{} row={}/{} budget={}/{}",
            std::mem::size_of::<PathObservationEpoch>(),
            std::mem::align_of::<PathObservationEpoch>(),
            std::mem::size_of::<(PathObservationDemand, Arc<PathObservationResult>)>(),
            std::mem::align_of::<(PathObservationDemand, Arc<PathObservationResult>)>(),
            std::mem::size_of::<ImageDescriptorBudget>(),
            std::mem::align_of::<ImageDescriptorBudget>()
        );
    }

    #[tokio::test]
    async fn observed_prepared_identity_and_finisher_algebra() {
        let dice = builtin_environment_dice();
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let key = HostPreparedModuleExtensionInputsObservationKey::new_with_scope(
            workspace.dupe(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let other = HostPreparedModuleExtensionInputsObservationKey::new_with_scope(
            NormalizedAbsolutePath::new("/other").unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let mut left_hash = DefaultHasher::new();
        let mut right_hash = DefaultHasher::new();
        key.hash(&mut left_hash);
        other.hash(&mut right_hash);
        assert_eq!(
            key.to_string(),
            "observed-host-prepared-module-extension-inputs:\"/extension-definition-loading\":root-usages"
        );
        assert_ne!(key, other);
        assert_ne!(left_hash.finish(), right_hash.finish());

        let module = prepared_module(Some("A"));
        let extension = prepared_source("default");
        let mut transaction = case_transaction(&dice, &module, &extension, "", true, None).await;
        let raw_child = transaction
            .compute(
                &HostSelectedExtensionEvaluationInputRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap();
        let SourcePreparationOutcome::Complete(Ok(raw_child)) = raw_child else {
            panic!("raw observation must complete")
        };
        let raw = Arc::new(raw_child.result().as_ref().as_ref().unwrap().clone());
        let definitions_child = transaction
            .compute(
                &HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                    workspace.dupe(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap();
        let SourcePreparationOutcome::Complete(Ok(definitions_child)) = definitions_child else {
            panic!("definition observation must complete")
        };
        let definition_result = definitions_child.result().dupe();

        let demand = PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new("/observed-prepared").unwrap(),
            PathObservationOperation::Lstat,
        );
        let first = Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing));
        let current = PathObservationEpoch::from_shared([(demand.dupe(), first.dupe())]).unwrap();
        let duplicate = PathObservationEpoch::from_shared([(demand.dupe(), first.dupe())]).unwrap();
        let (_, merged) = finish_prepared_module_extension_definitions(
            &raw,
            current.dupe(),
            SourcePreparationOutcome::Complete(Ok((definition_result.dupe(), duplicate))),
        )
        .unwrap();
        assert!(Arc::ptr_eq(merged.get(&demand).unwrap(), &first));
        assert!(std::ptr::eq(merged.observations(), current.observations()));

        let conflicting = PathObservationEpoch::from_shared([(
            demand.dupe(),
            Arc::new(PathObservationResult::Lstat(PathOperationResult::Present(
                PathLstat::new(PathNodeKind::RegularFile, 1, 1, 1, 1, 0o644),
            ))),
        )])
        .unwrap();
        let merge = finish_prepared_module_extension_definitions(
            &raw,
            current.dupe(),
            SourcePreparationOutcome::Complete(Ok((definition_result.dupe(), conflicting.dupe()))),
        )
        .unwrap_err();
        let outer: <HostPreparedModuleExtensionInputsObservationKey as Key>::Value = match &merge {
            SourcePreparationOutcome::Complete(Err(error)) => {
                SourcePreparationOutcome::Complete(Err(
                    HostPreparedModuleExtensionInputsObservationError(error.dupe()),
                ))
            }
            _ => panic!("prepared merge must be a typed outer"),
        };
        assert!(HostPreparedModuleExtensionInputsObservationKey::validity(
            &outer
        ));
        assert!(HostPreparedModuleExtensionInputsObservationKey::equality(
            &outer, &outer
        ));
        assert!(matches!(merge, SourcePreparationOutcome::Complete(Err(
            PreparedModuleExtensionInputsObservationError::Merge { raw: actual, .. }
        )) if Arc::ptr_eq(&actual, &raw)));

        let definitions = definition_result.as_ref().as_ref().unwrap();
        let request = definitions.definitions[0].request.clone();
        let requests = definitions.requests.dupe();
        let conflict = union_host_observations(&current, &conflicting).unwrap_err();
        let operation =
            ObservedPathFrontierError::from(PathObservationEpochError::OperationMismatch {
                demand,
                result_operation: PathObservationOperation::FileBytes,
            });
        for error in [conflict, operation] {
            let outer = finish_prepared_module_extension_definitions(
                &raw,
                current.dupe(),
                SourcePreparationOutcome::Complete(Err(
                    LoadedModuleExtensionDefinitionsObservationError::Request {
                        requests: requests.dupe(),
                        request: request.clone(),
                        stage: LoadedModuleExtensionDefinitionsObservationStage::Bzl,
                        error,
                    },
                )),
            )
            .unwrap_err();
            assert!(matches!(outer, SourcePreparationOutcome::Complete(Err(
                PreparedModuleExtensionInputsObservationError::Definitions {
                    raw: actual,
                    error: LoadedModuleExtensionDefinitionsObservationError::Request {
                        stage: LoadedModuleExtensionDefinitionsObservationStage::Bzl,
                        ..
                    },
                }
            )) if Arc::ptr_eq(&actual, &raw)));
        }

        let parent = transaction.compute(&key).await.unwrap();
        assert!(HostPreparedModuleExtensionInputsObservationKey::validity(
            &parent
        ));
        assert!(HostPreparedModuleExtensionInputsObservationKey::equality(
            &parent, &parent
        ));
        let SourcePreparationOutcome::Complete(Ok(parent)) = &parent else {
            panic!("prepared observation must complete")
        };
        assert!(parent.result().as_ref().is_ok());
        assert!(!parent.observations().observations().is_empty());
        for (case_module, case_extension, expected) in [
            ("module(".to_owned(), extension.clone(), "raw"),
            (module.clone(), "ext=1\n".to_owned(), "definitions"),
            (
                module.clone(),
                "def implementation(ctx):\n    pass\next=module_extension(implementation=implementation)\n".to_owned(),
                "local",
            ),
        ] {
            let case_dice = builtin_environment_dice();
            let legacy = compute_prepared_case(
                &case_dice,
                &case_module,
                &case_extension,
                None,
            )
            .await;
            let mut observed_tx =
                case_transaction(&case_dice, &case_module, &case_extension, "", true, None).await;
            let observed = observed_tx.compute(&key).await.unwrap();
            let SourcePreparationOutcome::Complete(legacy) = legacy else {
                panic!("{expected} legacy result must complete")
            };
            let SourcePreparationOutcome::Complete(Ok(observed)) = observed else {
                panic!("{expected} observed result must retain a carrier")
            };
            assert_eq!(legacy.as_ref(), observed.result().as_ref());
            assert!(match (expected, observed.result().as_ref()) {
                ("raw", Err(HostPreparedModuleExtensionInputsError::Raw(_))) => true,
                ("definitions", Err(HostPreparedModuleExtensionInputsError::Definitions { .. })) => true,
                ("local", Err(HostPreparedModuleExtensionInputsError::AfterInputs { .. })) => true,
                _ => false,
            });
        }
        let source = include_str!("bzl_module.rs");
        assert!(source.contains("PreparedModuleExtensionInputsObservationError::Raw(error)"));
        assert!(source.contains("PreparedModuleExtensionInputsObservationError::Definitions"));
    }

    #[tokio::test]
    async fn observed_prepared_real_order_terminals_events_and_parity() {
        let module = prepared_module(Some("A"));
        let extension = prepared_source("default");
        let legacy_dice = builtin_environment_dice();
        let legacy = compute_prepared_case(&legacy_dice, &module, &extension, None).await;
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let key = HostPreparedModuleExtensionInputsObservationKey::new_with_scope(
            workspace.dupe(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let mut transaction =
            case_transaction(&dice, &module, &extension, "", true, Some(tracker.clone())).await;
        let observed = transaction.compute(&key).await.unwrap();
        let SourcePreparationOutcome::Complete(legacy) = legacy else {
            panic!("legacy prepared inputs must complete")
        };
        let SourcePreparationOutcome::Complete(Ok(observed_value)) = &observed else {
            panic!("observed prepared inputs must complete")
        };
        assert_eq!(legacy.as_ref(), observed_value.result().as_ref());
        let raw = transaction
            .compute(
                &HostSelectedExtensionEvaluationInputRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap();
        let SourcePreparationOutcome::Complete(Ok(raw)) = raw else {
            panic!("raw carrier must complete")
        };
        let definitions = transaction
            .compute(
                &HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                    workspace.dupe(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap();
        let SourcePreparationOutcome::Complete(Ok(definitions)) = definitions else {
            panic!("definitions carrier must complete")
        };
        for epoch in [raw.observations(), definitions.observations()] {
            for (demand, result) in epoch.observations() {
                assert_eq!(
                    observed_value.observations().get(demand).unwrap().as_ref(),
                    result.as_ref()
                );
            }
        }
        let (rows, dependencies) = tracker.take_rows();
        let parent = dependencies
            .iter()
            .find(|row| row.key == key.to_string())
            .unwrap();
        assert_eq!(
            parent.dependencies,
            [
                HostSelectedExtensionEvaluationInputRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages
                )
                .to_string(),
                HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                    workspace.dupe(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages
                )
                .to_string(),
            ]
        );
        assert!(rows.iter().any(|row| {
            row.key == key.to_string()
                && row.kind == ActivationKind::Evaluated
                && row.batch.is_none()
        }));
        let batches = rows
            .iter()
            .filter(|row| row.batch.is_some())
            .collect::<Vec<_>>();
        // Genuine source preparation owns the graph/module metadata batches
        // and six original builtin semantic evaluations independently of this
        // fixture's original MODULE/REPO/extension event boundary.
        let builtin_prefix = "semantic-bzl-evaluation:@@_builtins//:";
        let builtins = batches
            .iter()
            .filter(|row| row.key.starts_with(builtin_prefix))
            .collect::<Vec<_>>();
        assert_eq!(
            builtins
                .iter()
                .map(|row| row.key.as_str())
                .collect::<Vec<_>>(),
            [
                "common/objc/apple_env.bzl",
                "common/objc/apple_platform.bzl",
                "common/objc/apple_toolchain.bzl",
                "common/objc/objc_info.bzl",
                "common/xcode/providers.bzl",
                "common/objc/apple_common.bzl",
            ]
            .map(|path| format!("{builtin_prefix}{path}"))
        );
        assert!(
            builtins
                .iter()
                .all(|row| row.kind == ActivationKind::Evaluated
                    && matches!(row.batch.as_ref().map(EventBatch::events), Some([])))
        );
        let discovery_prefix = "observed-host-discovered-module:";
        let discovery = batches
            .iter()
            .filter(|row| row.key.starts_with(discovery_prefix))
            .collect::<Vec<_>>();
        let mut discovered_keys = discovery
            .iter()
            .map(|row| row.key.clone())
            .collect::<Vec<_>>();
        discovered_keys.sort();
        let mut expected_discovered_keys = [
            "rules_license@1.0.0",
            "buildozer@8.5.1",
            "platforms@1.0.0",
            "zlib@1.3.1.bcr.5",
            "protobuf@33.4",
            "rules_java@9.1.0",
            "rules_cc@0.2.17",
            "rules_python@1.7.0",
            "rules_shell@0.6.1",
            "apple_support@1.24.2",
        ]
        .map(|module| format!("{discovery_prefix}{workspace}:{module}"));
        expected_discovered_keys.sort();
        assert_eq!(discovered_keys, expected_discovered_keys);
        assert!(
            discovery
                .iter()
                .all(|row| row.kind == ActivationKind::Evaluated
                    && matches!(row.batch.as_ref().map(EventBatch::events), Some([])))
        );
        let batches = batches
            .into_iter()
            .filter(|row| {
                !row.key.starts_with(builtin_prefix) && !row.key.starts_with(discovery_prefix)
            })
            .collect::<Vec<_>>();
        assert!(
            matches!(batches.as_slice(), [root, repo, bzl]
            if root.key.starts_with("bzlmod-observed-host-root-module-file:")
                && repo.key.starts_with("bzlmod-observed-host-repo-file:")
                && [root, repo].iter().all(|row|
                    row.kind == ActivationKind::Evaluated
                        && matches!(row.batch.as_ref().map(EventBatch::events), Some([])))
                && bzl.key.ends_with("//:ext.bzl")
                && bzl.kind == ActivationKind::Evaluated
                && matches!(bzl.batch.as_ref().map(EventBatch::events),
                    Some([slug_events_v2::EvaluationEvent::StarlarkPrint { text, .. }])
                        if text == "extension")),
            "{batches:?}"
        );

        tracker.take();
        tracker.take_rows();
        let mut warm_tx =
            case_transaction(&dice, &module, &extension, "", true, Some(tracker.clone())).await;
        let warm = warm_tx.compute(&key).await.unwrap();
        assert!(HostPreparedModuleExtensionInputsObservationKey::equality(
            &observed, &warm
        ));
        assert!(tracker.take().is_empty());
        let (warm_rows, _) = tracker.take_rows();
        let warm_parent = warm_rows
            .iter()
            .filter(|row| row.key == key.to_string())
            .collect::<Vec<_>>();
        assert!(matches!(warm_parent.as_slice(), [row]
            if row.kind == ActivationKind::Reused && row.batch.is_none()));
        assert!(warm_rows.iter().all(|row| row.batch.is_none()));

        let mut changed_tx = case_transaction(
            &dice,
            &prepared_module(Some("B")),
            &extension,
            "",
            true,
            Some(tracker.clone()),
        )
        .await;
        let changed = changed_tx.compute(&key).await.unwrap();
        assert!(!HostPreparedModuleExtensionInputsObservationKey::equality(
            &observed, &changed
        ));
        let changed_raw = changed_tx
            .compute(
                &HostSelectedExtensionEvaluationInputRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap();
        let SourcePreparationOutcome::Complete(Ok(changed_raw)) = changed_raw else {
            panic!("changed raw child must complete")
        };
        assert_ne!(raw.result(), changed_raw.result());
        let (changed_rows, _) = tracker.take_rows();
        // The changed MODULE observation invalidates the observed carrier,
        // while the unchanged Starlark program reuses its original semantics.
        let semantic = changed_rows
            .iter()
            .filter(|row| row.key == "semantic-bzl-evaluation:@@//:ext.bzl")
            .collect::<Vec<_>>();
        assert!(
            matches!(semantic.as_slice(), [row]
            if row.kind == ActivationKind::Reused && row.batch.is_none()),
            "{semantic:?}"
        );
        let replayed = changed_rows
            .iter()
            .filter(|row| row.key.starts_with("observed-bzlmod-host-bzl-module:"))
            .collect::<Vec<_>>();
        assert!(
            matches!(replayed.as_slice(), [row]
            if row.key == batches[2].key
                && row.kind == ActivationKind::Evaluated
                && row.batch == batches[2].batch),
            "{replayed:?}"
        );
        let environment = changed_rows
            .iter()
            .filter(|row| row.key == "builtin-source-environment")
            .collect::<Vec<_>>();
        assert!(
            matches!(environment.as_slice(), [row]
                if row.kind == ActivationKind::Reused && row.batch.is_none()),
            "{environment:?}"
        );
        assert!(
            !changed_rows
                .iter()
                .any(|row| row.key.starts_with(builtin_prefix))
        );

        tracker.take();
        tracker.take_rows();
        let mut raw_error_tx = case_transaction(
            &dice,
            "module(",
            &extension,
            "",
            true,
            Some(tracker.clone()),
        )
        .await;
        let raw_error = raw_error_tx.compute(&key).await.unwrap();
        assert!(
            matches!(raw_error, SourcePreparationOutcome::Complete(Ok(value))
            if matches!(value.result().as_ref(), Err(HostPreparedModuleExtensionInputsError::Raw(_))))
        );
        assert!(tracker.take().is_empty());
        let (_, raw_dependencies) = tracker.take_rows();
        let parent = raw_dependencies
            .iter()
            .find(|row| row.key == key.to_string())
            .unwrap();
        assert_eq!(parent.dependencies.len(), 1);

        let need_module = "module(name='consumer')\nbazel_dep(name='dep',version='1.0')\nlocal_path_override(module_name='dep',path='dep')\ne=use_extension('//:ext.bzl','ext')\n";
        let need_dice = builtin_environment_dice();
        let mut need_tx =
            case_transaction(&need_dice, need_module, &extension, "", true, None).await;
        let need = need_tx.compute(&key).await.unwrap();
        assert!(matches!(need, SourcePreparationOutcome::Need(_)));
        assert!(!HostPreparedModuleExtensionInputsObservationKey::validity(
            &need
        ));
        assert!(!HostPreparedModuleExtensionInputsObservationKey::equality(
            &need, &need
        ));
    }

    #[tokio::test]
    async fn observed_prepared_lifecycle_cancellation_and_nonactivation() {
        macro_rules! carrier {
            ($value:expr) => {
                match $value {
                    SourcePreparationOutcome::Complete(Ok(value)) => value,
                    value => panic!("expected observation carrier: {value:?}"),
                }
            };
        }
        macro_rules! snapshot {
            ($transaction:ident, $workspace:ident, $key:ident) => {{
                let global = $transaction
                    .compute(&PathObservationEpochKey)
                    .await
                    .unwrap();
                let parent = carrier!($transaction.compute(&$key).await.unwrap());
                let raw = carrier!(
                    $transaction
                        .compute(
                            &HostSelectedExtensionEvaluationInputRequestsObservationKey::new_with_scope(
                                $workspace.dupe(),
                             slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages),
                        )
                        .await
                        .unwrap()
                );
                let definitions = carrier!(
                    $transaction
                        .compute(&HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                            $workspace.dupe()
                        , slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages),)
                        .await
                        .unwrap()
                );
                for epoch in [
                    parent.observations(),
                    raw.observations(),
                    definitions.observations(),
                ] {
                    for (demand, result) in epoch.observations() {
                        assert_eq!(result.as_ref(), global.get(demand).unwrap().as_ref());
                    }
                }
                (parent.dupe(), raw.dupe(), definitions.dupe())
            }};
        }
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let key = HostPreparedModuleExtensionInputsObservationKey::new_with_scope(
            workspace.dupe(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let root_a = prepared_module_for_root("consumer", None);
        let root_b = root_a.replace("//:item", "//:changed");
        let ext_a = prepared_source("default-a");
        let ext_b = prepared_source("default-b");

        let mut first_tx =
            case_transaction(&dice, &root_a, &ext_a, "", true, Some(tracker.clone())).await;
        let first = snapshot!(first_tx, workspace, key);
        let retained = first.clone();

        let mut raw_b_tx =
            case_transaction(&dice, &root_b, &ext_a, "", true, Some(tracker.clone())).await;
        let raw_b = snapshot!(raw_b_tx, workspace, key);
        assert_ne!(first.0.result(), raw_b.0.result());
        assert_ne!(first.1.result(), raw_b.1.result());
        assert_ne!(first.2.result(), raw_b.2.result());

        let mut raw_a_tx =
            case_transaction(&dice, &root_a, &ext_a, "", true, Some(tracker.clone())).await;
        let raw_a = snapshot!(raw_a_tx, workspace, key);
        assert_eq!(first.0.result(), raw_a.0.result());
        assert_eq!(first.1.result(), raw_a.1.result());
        assert_eq!(first.2.result(), raw_a.2.result());

        let mut definitions_b_tx =
            case_transaction(&dice, &root_a, &ext_b, "", true, Some(tracker.clone())).await;
        let definitions_b = snapshot!(definitions_b_tx, workspace, key);
        assert_ne!(first.0.result(), definitions_b.0.result());
        assert_eq!(first.1.result(), definitions_b.1.result());
        assert_ne!(first.2.result(), definitions_b.2.result());

        let mut definitions_a_tx =
            case_transaction(&dice, &root_a, &ext_a, "", true, Some(tracker.clone())).await;
        let definitions_a = snapshot!(definitions_a_tx, workspace, key);
        assert_eq!(first.0.result(), definitions_a.0.result());
        assert_eq!(first.1.result(), definitions_a.1.result());
        assert_eq!(first.2.result(), definitions_a.2.result());
        assert!(Arc::ptr_eq(first.0.result(), retained.0.result()));
        assert!(Arc::ptr_eq(first.1.result(), retained.1.result()));
        assert!(Arc::ptr_eq(first.2.result(), retained.2.result()));
        assert_eq!(first.0.observations(), retained.0.observations());
        assert_eq!(first.1.observations(), retained.1.observations());
        assert_eq!(first.2.observations(), retained.2.observations());

        let (rows, dependencies) = tracker.take_rows();
        for active in rows
            .iter()
            .map(|row| row.key.as_str())
            .chain(dependencies.iter().flat_map(|row| {
                std::iter::once(row.key.as_str()).chain(row.dependencies.iter().map(String::as_str))
            }))
        {
            assert!(
                ![
                    "host-selected-extension-evaluation-input-requests:",
                    "host-loaded-module-extension-definitions:",
                    "host-prepared-module-extension-inputs:",
                    "host-pure-module-extension-invocations:",
                    "host-instantiated-module-extension-repositories:",
                    "host-validated-module-extension-repositories:",
                    "host-root-repository-mapping:",
                    "host-canonical-selected-module-definition:",
                    "host-generated-repository-definition:",
                    "slug-command:",
                ]
                .iter()
                .any(|prefix| active.starts_with(prefix)),
                "unexpected activation: {active}"
            );
        }

        tracker.take();
        tracker.take_rows();
        let cancel_dice = builtin_environment_dice();
        let mut cancelled = case_transaction(
            &cancel_dice,
            &root_a,
            &ext_a,
            "",
            true,
            Some(tracker.clone()),
        )
        .await;
        let mut future = Box::pin(cancelled.compute(&key));
        std::future::poll_fn(|context| {
            assert!(std::future::Future::poll(future.as_mut(), context).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(future);
        assert!(tracker.take().is_empty());
        let (cancelled_rows, cancelled_dependencies) = tracker.take_rows();
        assert!(cancelled_rows.is_empty() && cancelled_dependencies.is_empty());
        let mut recovered_tx = case_transaction(
            &cancel_dice,
            &root_a,
            &ext_a,
            "",
            true,
            Some(tracker.clone()),
        )
        .await;
        let recovered = snapshot!(recovered_tx, workspace, key);
        assert_eq!(first.0.result(), recovered.0.result());
        assert_eq!(first.1.result(), recovered.1.result());
        assert_eq!(first.2.result(), recovered.2.result());
        let source = include_str!("bzl_module.rs");
        let start = source
            .find("type HostPreparedModuleExtensionInputsOutcome")
            .unwrap();
        let end = source.find("type ExternalBzlModuleCarrier").unwrap();
        let slice = &source[start..end];
        for upper in [
            "HostPureModuleExtensionInvocationsKey",
            "HostInstantiatedModuleExtensionRepositoriesKey",
            "HostValidatedModuleExtensionRepositoriesKey",
            "HostRootRepositoryMappingKey",
            "HostCanonicalSelectedModuleDefinitionKey",
            "HostGeneratedRepositoryDefinitionKey",
            "slug-command:",
        ] {
            assert!(!slice.contains(upper), "unexpected upper owner: {upper}");
        }
    }

    #[tokio::test]
    async fn real_pure_invocation_publishes_prints_and_reuses_semantics() {
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let module = "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\ne.tag(text='A',target='//:item')\n";
        let extension = "def implementation(ctx):\n    m=ctx.modules[0]\n    t=m.tags.tag[0]\n    print('%s|%s|%s|%s|%s|%s' % (m.name,m.version,m.is_root,t.text,t.target,ctx.is_dev_dependency(t)))\ntag=tag_class(attrs={'text':attr.string(),'target':attr.label()})\next=module_extension(implementation=implementation,tag_classes={'tag':tag})\n";
        let first = compute_invocation_case(&dice, module, extension, Some(tracker.clone())).await;
        assert!(matches!(first, SourcePreparationOutcome::Complete(ref value) if value.is_ok()));
        let first_events = tracker.take();
        assert!(first_events.iter().any(|event| {
            event.label.target().as_str() == "module_extension_invocation"
                && event
                    .batch
                    .as_ref()
                    .is_some_and(|batch| matches!(batch.events(), [slug_events_v2::EvaluationEvent::StarlarkPrint { text, .. }] if text.contains("@@//:item")))
        }));
        let warm = compute_invocation_case(&dice, module, extension, Some(tracker.clone())).await;
        assert!(HostPureModuleExtensionInvocationsKey::equality(
            &first, &warm
        ));
        tracker.take();
        let mut transaction =
            case_transaction(&dice, module, extension, "", true, Some(tracker.clone())).await;
        let replay = transaction
            .compute(&InvocationConsumerKey {
                workspace: NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                id: 1,
            })
            .await
            .unwrap();
        assert!(HostPureModuleExtensionInvocationsKey::equality(
            &first, &replay
        ));
        let activations = tracker.take();
        assert!(
            activations.iter().any(|event| {
                event.label.target().as_str() == "module_extension_invocation"
                    && event.kind == ActivationKind::Reused
                    && event.batch.is_none()
            }),
            "{activations:#?}"
        );
    }

    #[tokio::test]
    async fn invocation_preflights_every_request_before_running_user_code() {
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let prepared_need = compute_invocation_case(
            &dice,
            "module(name='consumer')\nbazel_dep(name='dep',version='1.0')\nlocal_path_override(module_name='dep',path='dep')\ne=use_extension('//:ext.bzl','ext')\n",
            "def implementation(ctx):\n    fail('must not run')\next=module_extension(implementation=implementation)\n",
            Some(tracker.clone()),
        )
        .await;
        assert!(matches!(prepared_need, SourcePreparationOutcome::Need(_)));
        assert!(!HostPureModuleExtensionInvocationsKey::validity(
            &prepared_need
        ));
        assert!(!HostPureModuleExtensionInvocationsKey::equality(
            &prepared_need,
            &prepared_need
        ));
        assert!(tracker.take().iter().all(|event| {
            event.label.target().as_str() == "module_extension_invocation" && event.batch.is_none()
        }));

        let module = "module(name='consumer')\na=use_extension('//:ext.bzl','ext')\nb=use_extension('//:child.bzl','other')\n";
        let extension = "def implementation(ctx):\n    print('first')\next=module_extension(implementation=implementation)\n";
        let child = "def implementation(ctx):\n    print('second')\nother=module_extension(implementation=implementation)\n";
        let mut initial = case_transaction(&dice, module, extension, child, true, None).await;
        let prepared = initial
            .compute(&HostPreparedModuleExtensionInputsKey::new_with_scope(
                NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
            ))
            .await
            .unwrap();
        let prepared = match prepared {
            SourcePreparationOutcome::Complete(value) => {
                Arc::new(value.as_ref().as_ref().unwrap().clone())
            }
            SourcePreparationOutcome::Need(need) => panic!("unexpected Need: {need:?}"),
        };

        let mut missing = case_transaction(&dice, module, extension, child, false, None).await;
        let missing = missing
            .compute(&InvokePreparedKey {
                workspace: NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                prepared: prepared.clone(),
                id: 1,
            })
            .await
            .unwrap();
        assert!(matches!(
            missing.outcome,
            SourcePreparationOutcome::Complete(ref value)
                if matches!(value.as_ref(), Err(HostPureModuleExtensionInvocationsError::AfterPrepared {
                    error: HostPureModuleExtensionInvocationError::Bzl(_),
                    ..
                }))
        ));
        assert!(missing.prints.is_empty());

        let mut restored = case_transaction(&dice, module, extension, child, true, None).await;
        let restored = restored
            .compute(&InvokePreparedKey {
                workspace: NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                prepared,
                id: 2,
            })
            .await
            .unwrap();
        assert!(matches!(
            restored.outcome,
            SourcePreparationOutcome::Complete(ref value) if value.is_ok()
        ));
        assert_eq!(restored.prints.as_ref(), ["first", "second"]);
    }

    #[tokio::test]
    async fn invocation_preserves_definition_terminals_and_loaded_callable_abi() {
        let dice = builtin_environment_dice();
        let module = "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\n";
        for source in ["ext=1\n", "def broken(\n"] {
            let tracker = Arc::new(BzlEventTracker::default());
            let outcome =
                compute_invocation_case(&dice, module, source, Some(tracker.clone())).await;
            assert!(matches!(
                outcome,
                SourcePreparationOutcome::Complete(value)
                    if matches!(value.as_ref(), Err(HostPureModuleExtensionInvocationsError::Prepared(_)))
            ));
            assert!(tracker.take().iter().all(|event| {
                event.label.target().as_str() != "module_extension_invocation"
                    || event.batch.is_none()
            }));
        }

        let tracker = Arc::new(BzlEventTracker::default());
        let mut transaction = case_transaction(
            &dice,
            module,
            "load('//:child.bzl','captured')\next=module_extension(implementation=captured)\n",
            "def captured(ctx):\n    return ctx.execute(['forbidden'])\n",
            true,
            Some(tracker.clone()),
        )
        .await;
        let outcome = transaction
            .compute(&HostPureModuleExtensionInvocationsKey::new_with_scope(
                NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
            ))
            .await
            .unwrap();
        assert!(matches!(
            outcome,
            SourcePreparationOutcome::Complete(value)
                if matches!(value.as_ref(), Err(HostPureModuleExtensionInvocationsError::AfterPrepared {
                    error: HostPureModuleExtensionInvocationError::Invocation(_),
                    ..
                }))
        ));
        let invocation = tracker
            .take()
            .into_iter()
            .find(|event| event.label.target().as_str() == "module_extension_invocation")
            .unwrap();
        assert!(
            invocation
                .batch
                .is_some_and(|batch| batch.events().is_empty())
        );
    }

    #[tokio::test]
    async fn invocation_rejects_factors_results_and_preserves_print_before_throw() {
        let dice = builtin_environment_dice();
        let module = "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\n";
        for options in [
            "environ=['X']",
            "os_dependent=True",
            "arch_dependent=True",
            "facts_version=1",
        ] {
            let factors = compute_invocation_case(
                &dice,
                module,
                &format!(
                    "def implementation(ctx):\n    fail('must not run')\next=module_extension(implementation=implementation,{options})\n"
                ),
                None,
            )
            .await;
            assert!(matches!(
                factors,
                SourcePreparationOutcome::Complete(value)
                    if matches!(value.as_ref(), Err(HostPureModuleExtensionInvocationsError::AfterPrepared {
                        error: HostPureModuleExtensionInvocationError::UnsupportedFactors,
                        ..
                    }))
            ));
        }

        let wrong = compute_invocation_case(
            &dice,
            module,
            "def implementation(ctx):\n    return 1\next=module_extension(implementation=implementation)\n",
            None,
        )
        .await;
        assert!(matches!(
            wrong,
            SourcePreparationOutcome::Complete(value)
                if matches!(value.as_ref(), Err(HostPureModuleExtensionInvocationsError::AfterPrepared {
                    error: HostPureModuleExtensionInvocationError::Result(_),
                    ..
                }))
        ));

        let tracker = Arc::new(BzlEventTracker::default());
        let thrown = compute_invocation_case(
            &dice,
            module,
            "def implementation(ctx):\n    print('before')\n    fail('boom')\next=module_extension(implementation=implementation)\n",
            Some(tracker.clone()),
        )
        .await;
        assert!(matches!(
            thrown,
            SourcePreparationOutcome::Complete(value)
                if matches!(value.as_ref(), Err(HostPureModuleExtensionInvocationsError::AfterPrepared {
                    error: HostPureModuleExtensionInvocationError::Invocation(_),
                    ..
                }))
        ));
        let invocation = tracker
            .take()
            .into_iter()
            .find(|event| event.label.target().as_str() == "module_extension_invocation")
            .unwrap();
        let events = invocation.batch.unwrap();
        assert_eq!(events.events().len(), 1);
        assert!(matches!(
            &events.events()[0],
            slug_events_v2::EvaluationEvent::StarlarkPrint { text, .. } if text == "before"
        ));
    }

    #[tokio::test]
    async fn root_usage_aggregate_scope_is_explicit_and_reaches_every_observed_child() {
        use crate::module_extension::HostPureModuleExtensionInvocationsObservationKey;
        use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepositoriesKey;
        use crate::module_extension_repository_instantiation::HostInstantiatedModuleExtensionRepositoriesObservationKey;
        use crate::module_extension_repository_validation::HostValidatedModuleExtensionRepositoriesKey;
        use crate::module_extension_repository_validation::HostValidatedModuleExtensionRepositoriesObservationKey;
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let scope = HostModuleExtensionUsageScope::RootUsages;
        macro_rules! distinct {
            ($key:ty) => {{
                let default = <$key>::new(workspace.dupe());
                let root = <$key>::new_with_scope(workspace.dupe(), scope);
                assert_ne!(default, root);
                assert_eq!(
                    default,
                    <$key>::new_with_scope(
                        workspace.dupe(),
                        HostModuleExtensionUsageScope::AllSelected
                    )
                );
                assert_eq!(root.to_string(), format!("{default}:root-usages"));
            }};
        }
        distinct!(HostSelectedExtensionDefinitionLoadRequestsKey);
        distinct!(HostSelectedExtensionDefinitionLoadRequestsObservationKey);
        distinct!(HostSelectedExtensionEvaluationInputRequestsKey);
        distinct!(HostSelectedExtensionEvaluationInputRequestsObservationKey);
        distinct!(HostLoadedModuleExtensionDefinitionsKey);
        distinct!(HostLoadedModuleExtensionDefinitionsObservationKey);
        distinct!(HostPreparedModuleExtensionInputsKey);
        distinct!(HostPreparedModuleExtensionInputsObservationKey);
        distinct!(HostPureModuleExtensionInvocationsKey);
        distinct!(HostPureModuleExtensionInvocationsObservationKey);
        distinct!(HostInstantiatedModuleExtensionRepositoriesKey);
        distinct!(HostInstantiatedModuleExtensionRepositoriesObservationKey);
        distinct!(HostValidatedModuleExtensionRepositoriesKey);
        distinct!(HostValidatedModuleExtensionRepositoriesObservationKey);

        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let module = "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\n";
        let source = "def implementation(ctx):\n    print('root-only')\next=module_extension(implementation=implementation)\n";
        let mut tx = case_transaction(&dice, module, source, "", true, Some(tracker.clone())).await;
        let SourcePreparationOutcome::Complete(default) = tx
            .compute(&HostLoadedModuleExtensionDefinitionsKey::new(
                workspace.dupe(),
            ))
            .await
            .unwrap()
        else {
            panic!("default refusal completes")
        };
        let Err(HostLoadedModuleExtensionDefinitionsError::Requests(error)) = default.as_ref()
        else {
            panic!("default must preserve the nonroot request refusal: {default:?}")
        };
        assert_eq!(
            error.to_string(),
            "Unsupported { owner: Module { name: \"bazel_tools\", version: BazelModuleVersion { canonical: \"\", release: EmptySentinel, prerelease: None } }, id: HostSelectedExtensionId { bzl_file: CanonicalLabel { package: PackageIdentifier { repo: CanonicalRepoName(\"bazel_tools\"), package: PackagePath(\"tools/osx\") }, target: TargetName(\"xcode_configure.bzl\"), mapping_id: None }, extension_name: \"xcode_configure_extension\", isolation: None, kind: ModuleExtension } }"
        );
        let observed_key = HostValidatedModuleExtensionRepositoriesObservationKey::new_with_scope(
            workspace.dupe(),
            scope,
        );
        let SourcePreparationOutcome::Complete(Ok(observed)) =
            tx.compute(&observed_key).await.unwrap()
        else {
            panic!("root aggregate completes")
        };
        assert!(observed.result().is_ok());
        let SourcePreparationOutcome::Complete(legacy) = tx
            .compute(
                &HostValidatedModuleExtensionRepositoriesKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                ),
            )
            .await
            .unwrap()
        else {
            panic!("legacy root aggregate completes")
        };
        assert_eq!(&legacy, observed.result());
        let SourcePreparationOutcome::Complete(prepared) = tx
            .compute(&HostPreparedModuleExtensionInputsKey::new_with_scope(
                workspace.dupe(),
                scope,
            ))
            .await
            .unwrap()
        else {
            panic!("genuine prepared root aggregate")
        };
        assert_eq!(
            prepared.as_ref().as_ref().unwrap().raw.parts().0.scope(),
            scope
        );
        let (activations, dependencies) = tracker.take_rows();
        for (parent, child) in [
            (
                observed_key.to_string(),
                HostInstantiatedModuleExtensionRepositoriesObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
            ),
            (
                HostInstantiatedModuleExtensionRepositoriesObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
                HostPureModuleExtensionInvocationsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
            ),
            (
                HostPureModuleExtensionInvocationsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
                HostPreparedModuleExtensionInputsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
            ),
            (
                HostPreparedModuleExtensionInputsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
                HostSelectedExtensionEvaluationInputRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
            ),
            (
                HostPreparedModuleExtensionInputsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
                HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
            ),
            (
                HostSelectedExtensionEvaluationInputRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
                HostSelectedExtensionDefinitionLoadRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
            ),
            (
                HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
                HostSelectedExtensionDefinitionLoadRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    scope,
                )
                .to_string(),
            ),
        ] {
            assert!(
                dependencies
                    .iter()
                    .any(|row| row.key == parent && row.dependencies.contains(&child)),
                "missing scoped edge {parent} -> {child}"
            );
        }
        assert!(
            dependencies
                .iter()
                .all(|row| !row.key.contains("xcode_configure.bzl")),
            "unselected extension implementation must not load"
        );
        let prints = activations.iter().filter_map(|event| event.batch.as_ref()).flat_map(|batch| batch.events()).filter(|event| matches!(event, slug_events_v2::EvaluationEvent::StarlarkPrint { text, .. } if text == "root-only")).count();
        assert_eq!(
            prints, 2,
            "one actual invocation in each explicit legacy/observed owner"
        );
    }

    #[tokio::test]
    async fn invocation_identity_and_reacquisition_drift_are_structural() {
        let dice = builtin_environment_dice();
        let module_a =
            "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\ne.tag(text='A')\n";
        let module_b =
            "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\ne.tag(text='B')\n";
        let source_a = "def implementation(ctx):\n    print('A')\ntag=tag_class(attrs={'text':attr.string()})\next=module_extension(implementation=implementation,tag_classes={'tag':tag})\n";
        let source_b = "def implementation(ctx):\n    print('B')\ntag=tag_class(attrs={'text':attr.string()})\next=module_extension(implementation=implementation,tag_classes={'tag':tag})\n";
        let a = compute_invocation_case(&dice, module_a, source_a, None).await;
        let tag_changed = compute_invocation_case(&dice, module_b, source_a, None).await;
        let tag_restored = compute_invocation_case(&dice, module_a, source_a, None).await;
        let callable_changed = compute_invocation_case(&dice, module_a, source_b, None).await;
        let callable_restored = compute_invocation_case(&dice, module_a, source_a, None).await;
        for outcome in [
            &a,
            &tag_changed,
            &tag_restored,
            &callable_changed,
            &callable_restored,
        ] {
            assert!(
                matches!(outcome, SourcePreparationOutcome::Complete(value) if value.is_ok()),
                "the identity discriminator must compare successful genuine invocations"
            );
        }
        assert!(!HostPureModuleExtensionInvocationsKey::equality(
            &a,
            &tag_changed
        ));
        assert!(HostPureModuleExtensionInvocationsKey::equality(
            &a,
            &tag_restored
        ));
        assert!(!HostPureModuleExtensionInvocationsKey::equality(
            &a,
            &callable_changed
        ));
        assert!(HostPureModuleExtensionInvocationsKey::equality(
            &a,
            &callable_restored
        ));

        let prepared = compute_prepared_case(&dice, module_a, source_a, None).await;
        let prepared = match prepared {
            SourcePreparationOutcome::Complete(value) => {
                Arc::new(value.as_ref().as_ref().unwrap().clone())
            }
            SourcePreparationOutcome::Need(need) => panic!("unexpected Need: {need:?}"),
        };
        let mut changed = case_transaction(&dice, module_a, source_b, "", true, None).await;
        let changed = changed
            .compute(&InvokePreparedKey {
                workspace: NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                prepared: prepared.clone(),
                id: 20,
            })
            .await
            .unwrap();
        assert!(matches!(
            changed.outcome,
            SourcePreparationOutcome::Complete(ref value)
                if matches!(value.as_ref(), Err(HostPureModuleExtensionInvocationsError::AfterPrepared {
                    error: HostPureModuleExtensionInvocationError::Drift(_),
                    ..
                }))
        ));
        assert!(changed.prints.is_empty());
        let mut restored = case_transaction(&dice, module_a, source_a, "", true, None).await;
        let restored = restored
            .compute(&InvokePreparedKey {
                workspace: NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                prepared: prepared.clone(),
                id: 21,
            })
            .await
            .unwrap();
        assert!(matches!(
            restored.outcome,
            SourcePreparationOutcome::Complete(ref value) if value.is_ok()
        ));
        assert_eq!(restored.prints.as_ref(), ["A"]);

        let mut altered = prepared.as_ref().clone();
        let mut aggregate = altered.definitions.as_ref().clone();
        let mut definitions = aggregate.definitions.to_vec();
        definitions[0].definition.tag_classes = Arc::from([]);
        aggregate.definitions = definitions.into();
        altered.definitions = Arc::new(aggregate);
        let mut transaction = case_transaction(&dice, module_a, source_a, "", true, None).await;
        let definition_drift = transaction
            .compute(&InvokePreparedKey {
                workspace: NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                prepared: Arc::new(altered),
                id: 22,
            })
            .await
            .unwrap();
        assert!(matches!(
            definition_drift.outcome,
            SourcePreparationOutcome::Complete(ref value)
                if matches!(value.as_ref(), Err(HostPureModuleExtensionInvocationsError::AfterPrepared {
                    error: HostPureModuleExtensionInvocationError::Drift(_),
                    ..
                }))
        ));
        assert!(definition_drift.prints.is_empty());

        let wrong_kind = "ext=1\n";
        let mut transaction = case_transaction(&dice, module_a, wrong_kind, "", true, None).await;
        let request = prepared.inputs[0].input.parts().0;
        let label = request.parts().0;
        let target = RootPackageBzlTarget::parse(label.target().as_str()).unwrap();
        let module = transaction
            .compute(&HostBzlModuleEvalKey::new_bzlmod(
                NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                HostRootBzlLabel::new(label.package().package().clone(), target),
            ))
            .await
            .unwrap();
        let manifest = match module {
            SourcePreparationOutcome::Complete(value) => {
                value.as_ref().as_ref().unwrap().manifest.clone()
            }
            SourcePreparationOutcome::Need(need) => panic!("unexpected Need: {need:?}"),
        };
        let mut altered = prepared.as_ref().clone();
        let mut aggregate = altered.definitions.as_ref().clone();
        let mut definitions = aggregate.definitions.to_vec();
        definitions[0].manifest = manifest;
        aggregate.definitions = definitions.into();
        altered.definitions = Arc::new(aggregate);
        let export_drift = transaction
            .compute(&InvokePreparedKey {
                workspace: NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                prepared: Arc::new(altered),
                id: 23,
            })
            .await
            .unwrap();
        assert!(matches!(
            export_drift.outcome,
            SourcePreparationOutcome::Complete(ref value)
                if matches!(value.as_ref(), Err(HostPureModuleExtensionInvocationsError::AfterPrepared {
                    error: HostPureModuleExtensionInvocationError::Drift(_),
                    ..
                }))
        ));
        assert!(export_drift.prints.is_empty());
    }
    fn observed_test_label(name: &str) -> HostRootBzlLabel {
        HostRootBzlLabel::new(
            PackagePath::parse("").unwrap(),
            RootPackageBzlTarget::parse(name).unwrap(),
        )
    }

    async fn compute_observed_module(
        transaction: &mut DiceTransaction,
        name: &str,
    ) -> <HostBzlModuleObservationKey as Key>::Value {
        transaction
            .compute(&HostBzlModuleObservationKey::new(
                NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                observed_test_label(name),
            ))
            .await
            .unwrap()
    }

    async fn compute_observed_bzlmod_module(
        transaction: &mut DiceTransaction,
        name: &str,
    ) -> <HostBzlModuleObservationKey as Key>::Value {
        transaction
            .compute(&HostBzlModuleObservationKey::new_bzlmod(
                NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                observed_test_label(name),
            ))
            .await
            .unwrap()
    }

    fn observed_module(
        outcome: &<HostBzlModuleObservationKey as Key>::Value,
    ) -> &ObservedHostBzlModule {
        let SourcePreparationOutcome::Complete(Ok(value)) = outcome else {
            panic!("observed Host bzl module did not complete with a carrier: {outcome:?}");
        };
        value
    }

    fn assert_observed_frontier(
        value: &ObservedHostBzlModule,
        epoch: &PathObservationEpoch,
        required_files: &[&str],
        excluded_files: &[&str],
    ) {
        for (demand, result) in value.observations().observations() {
            let expected = epoch
                .get(demand)
                .unwrap_or_else(|| panic!("missing {demand:?}"));
            assert!(Arc::ptr_eq(result, expected), "changed Arc for {demand:?}");
        }
        let has_file = |name: &str| {
            value.observations().observations().keys().any(|demand| {
                demand.operation() == PathObservationOperation::FileBytes
                    && demand.path().as_path().ends_with(name)
            })
        };
        assert!(required_files.iter().all(|name| has_file(name)));
        assert!(excluded_files.iter().all(|name| !has_file(name)));
    }

    async fn transaction_with_epoch(
        dice: &Arc<Dice>,
        epoch: PathObservationEpoch,
        tracker: Arc<BzlEventTracker>,
        force_freeze: bool,
    ) -> DiceTransaction {
        let mut data = host_bzl_user_data(
            crate::cycle_detector::bzl_load_cycle_detector(),
            Some(tracker.clone()),
        );
        if force_freeze {
            data.data.set(ForceHostBzlFreezeFailure);
        }
        let mut updater = dice.updater_with_data(data);
        updater
            .changed_to(vec![(PathObservationEpochKey, epoch)])
            .unwrap();
        updater.commit().await
    }

    #[tokio::test]
    async fn observed_bzl_module_retains_recursive_arcs_events_and_a_b_a_identity() {
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let parent = "print('parent')\nload('//:child.bzl','child')\nvalue=child\n";
        let child_a = "print('child-a')\nchild=1\n";
        let child_b = "print('child-b')\nchild=2\n";
        let mut first_transaction = case_transaction(
            &dice,
            "module(name='root')\n",
            parent,
            child_a,
            true,
            Some(tracker.clone()),
        )
        .await;
        let epoch = first_transaction
            .compute(&PathObservationEpochKey)
            .await
            .unwrap();
        let first = compute_observed_module(&mut first_transaction, "ext.bzl").await;
        assert!(HostBzlModuleObservationKey::validity(&first));
        assert!(HostBzlModuleObservationKey::equality(&first, &first));
        let value = observed_module(&first);
        if let Err(error) = value.result() {
            panic!("observed module fixture: {error}");
        }
        assert_observed_frontier(value, &epoch, &["ext.bzl", "child.bzl"], &[]);
        assert_eq!(tracker.legacy_modules.load(Ordering::SeqCst), 0);
        assert_eq!(tracker.legacy_sources.load(Ordering::SeqCst), 0);
        assert_eq!(tracker.observed_modules.load(Ordering::SeqCst), 2);
        assert_eq!(tracker.observed_sources.load(Ordering::SeqCst), 2);
        let activations = tracker.take();
        assert!(activations.iter().all(|activation| {
            activation.observed
                && activation
                    .batch
                    .as_ref()
                    .is_some_and(|batch| !batch.events().is_empty())
        }));
        let mut warm_transaction = case_transaction(
            &dice,
            "module(name='root')\n",
            parent,
            child_a,
            true,
            Some(tracker.clone()),
        )
        .await;
        let warm = compute_observed_module(&mut warm_transaction, "ext.bzl").await;
        assert!(HostBzlModuleObservationKey::equality(&first, &warm));
        assert!(tracker.take().iter().all(|activation| {
            !activation.observed
                || activation.kind == ActivationKind::Reused && activation.batch.is_none()
        }));
        let mut changed_transaction =
            case_transaction(&dice, "module(name='root')\n", parent, child_b, true, None).await;
        let changed = compute_observed_module(&mut changed_transaction, "ext.bzl").await;
        assert!(!HostBzlModuleObservationKey::equality(&first, &changed));
        let mut restored_transaction =
            case_transaction(&dice, "module(name='root')\n", parent, child_a, true, None).await;
        let restored = compute_observed_module(&mut restored_transaction, "ext.bzl").await;
        assert!(HostBzlModuleObservationKey::equality(&first, &restored));
    }

    #[tokio::test]
    async fn observed_bzl_module_preserves_decisive_terminals_need_and_outer_polarity() {
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let mut seed =
            case_transaction(&dice, "module(name='root')\n", "x=1\n", "", true, None).await;
        let epoch = seed.compute(&PathObservationEpochKey).await.unwrap();

        let mut need_transaction =
            transaction_with_epoch(&dice, PathObservationEpoch::empty(), tracker.clone(), false)
                .await;
        let need = compute_observed_module(&mut need_transaction, "ext.bzl").await;
        assert!(matches!(need, SourcePreparationOutcome::Need(_)));
        assert!(!HostBzlModuleObservationKey::validity(&need));
        assert!(!HostBzlModuleObservationKey::equality(&need, &need));
        assert!(
            tracker
                .take()
                .iter()
                .all(|activation| activation.batch.is_none())
        );

        let sources = [
            ("parse", "def broken(\n", "", true),
            (
                "load-label",
                "load('@outside//:child.bzl','child')\n",
                "",
                true,
            ),
            (
                "child",
                "load('//:child.bzl','child')\nx=child\n",
                "",
                false,
            ),
            ("evaluation", "print('before')\nfail('boom')\n", "", true),
        ];
        for (name, source, child, child_present) in sources {
            let case_dice = builtin_environment_dice();
            let tracker = Arc::new(BzlEventTracker::default());
            let mut transaction = case_transaction(
                &case_dice,
                "module(name='root')\n",
                source,
                child,
                child_present,
                Some(tracker.clone()),
            )
            .await;
            let injected = transaction.compute(&PathObservationEpochKey).await.unwrap();
            let outcome = compute_observed_module(&mut transaction, "ext.bzl").await;
            let value = observed_module(&outcome);
            assert_observed_frontier(
                value,
                &injected,
                &["ext.bzl"],
                if name == "child" { &[] } else { &["child.bzl"] },
            );
            if name == "child" {
                assert!(
                    value
                        .observations()
                        .observations()
                        .keys()
                        .any(|demand| demand.path().as_path().ends_with("child.bzl"))
                );
            }
            assert!(matches!(
                (name, value.result()),
                ("parse", Err(HostBzlModuleError::Parse { .. }))
                    | ("load-label", Err(HostBzlModuleError::LoadLabel { .. }))
                    | ("child", Err(HostBzlModuleError::Child { .. }))
                    | ("evaluation", Err(HostBzlModuleError::Evaluation(_)))
            ));
            assert_eq!(tracker.legacy_modules.load(Ordering::SeqCst), 0);
            assert_eq!(tracker.legacy_sources.load(Ordering::SeqCst), 0);
            assert!(
                tracker
                    .take()
                    .iter()
                    .all(|activation| !activation.observed || activation.batch.is_some())
            );
        }

        let bytes = PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(format!("{WORKSPACE}/ext.bzl")).unwrap(),
            PathObservationOperation::FileBytes,
        );
        let bad = Arc::new(PathObservationResult::FileBytes(
            PathOperationResult::Present(Arc::<[u8]>::from([0xff])),
        ));
        let invalid_epoch = PathObservationEpoch::from_shared(epoch.observations().iter().map(
            |(demand, result)| {
                (
                    demand.dupe(),
                    if demand == &bytes {
                        bad.dupe()
                    } else {
                        result.dupe()
                    },
                )
            },
        ))
        .unwrap();
        let terminal_label = observed_test_label("ext.bzl").canonical_label();
        let terminal_tracker = Arc::new(BzlEventTracker::default());
        let mut input_tx =
            transaction_with_epoch(&dice, invalid_epoch.dupe(), terminal_tracker.clone(), false)
                .await;
        let input = compute_observed_module(&mut input_tx, "ext.bzl").await;
        let input = observed_module(&input);
        assert!(matches!(input.result(), Err(HostBzlModuleError::Input(_))));
        assert!(Arc::ptr_eq(input.observations().get(&bytes).unwrap(), &bad));
        assert!(terminal_tracker.take_empty_observed_batches(Some(&terminal_label)));
        let mut freeze_tx =
            transaction_with_epoch(&dice, epoch.dupe(), terminal_tracker.clone(), true).await;
        let freeze = compute_observed_module(&mut freeze_tx, "ext.bzl").await;
        let freeze = observed_module(&freeze);
        assert!(
            matches!(freeze.result(), Err(HostBzlModuleError::Freeze { .. })),
            "{}",
            freeze
                .result()
                .as_ref()
                .err()
                .map(ToString::to_string)
                .unwrap_or_else(|| "successful module".into())
        );
        assert_observed_frontier(freeze, &epoch, &["ext.bzl"], &["child.bzl"]);
        assert!(terminal_tracker.take_empty_observed_batches(Some(&terminal_label)));
        let source_dice = builtin_environment_dice();
        let mut source_tx =
            case_transaction(&source_dice, "module(name='root')\n", "", "", false, None).await;
        let source_epoch = source_tx.compute(&PathObservationEpochKey).await.unwrap();
        let source = compute_observed_module(&mut source_tx, "child.bzl").await;
        let source = observed_module(&source);
        assert!(matches!(
            source.result(),
            Err(HostBzlModuleError::Source(_))
        ));
        assert_observed_frontier(source, &source_epoch, &[], &["ext.bzl"]);

        let error = PathObservationEpoch::from_shared([(
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new("/mismatch").unwrap(),
                PathObservationOperation::Lstat,
            ),
            Arc::new(PathObservationResult::FileBytes(
                PathOperationResult::Missing,
            )),
        )])
        .unwrap_err()
        .into();
        let outer: <HostBzlModuleObservationKey as Key>::Value =
            SourcePreparationOutcome::Complete(Err(error));
        assert!(HostBzlModuleObservationKey::validity(&outer));
        assert!(HostBzlModuleObservationKey::equality(&outer, &outer));
    }

    #[tokio::test]
    async fn observed_bzl_cycles_retain_only_cycle_keys_then_parent_prefix() {
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let tracker = Arc::new(BzlEventTracker::default());
        let parent = "load('//:child.bzl','child')\na=child\n";
        let child = "load('//:other.bzl','other')\nchild=other\n";
        let other = "load('//:child.bzl','child')\nother=child\n";

        let mut parent_transaction = case_transaction_with_other(
            &dice,
            "",
            parent,
            child,
            other,
            true,
            Some(tracker.clone()),
        )
        .await;
        let epoch = parent_transaction
            .compute(&PathObservationEpochKey)
            .await
            .unwrap();
        let parent_value = compute_observed_module(&mut parent_transaction, "ext.bzl").await;
        let parent_value = observed_module(&parent_value);
        assert!(matches!(
            parent_value.result(),
            Err(HostBzlModuleError::Child { error, .. }) if error.cycle().is_some()
        ));
        assert_observed_frontier(
            parent_value,
            &epoch,
            &["ext.bzl", "child.bzl", "other.bzl"],
            &[],
        );

        for (current, required) in [
            ("child.bzl", ["child.bzl", "other.bzl"]),
            ("other.bzl", ["other.bzl", "child.bzl"]),
        ] {
            let case_dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
            let mut transaction =
                case_transaction_with_other(&case_dice, "", parent, child, other, true, None).await;
            let current_epoch = transaction.compute(&PathObservationEpochKey).await.unwrap();
            let value = compute_observed_module(&mut transaction, current).await;
            let value = observed_module(&value);
            assert!(value.result().as_ref().unwrap_err().cycle().is_some());
            assert_observed_frontier(value, &current_epoch, &required, &["ext.bzl"]);
        }

        assert_eq!(tracker.legacy_modules.load(Ordering::SeqCst), 0);
        assert_eq!(tracker.legacy_sources.load(Ordering::SeqCst), 0);
        assert!(tracker.take_empty_observed_batches(None));

        assert!(!BzlLoadCyclePoisonKey::validity(&()));
        let family_dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let self_source = "load('//:ext.bzl','x')\nx=1\n";
        let mut seed = case_transaction(&family_dice, "", self_source, "", true, None).await;
        let self_epoch = seed.compute(&PathObservationEpochKey).await.unwrap();
        drop(seed);
        let detector = crate::cycle_detector::bzl_load_cycle_detector();
        let family_tracker = Arc::new(BzlEventTracker::default());
        let mut legacy_tx =
            host_bzl_transaction(&family_dice, detector.clone(), family_tracker.clone()).await;
        let mut observed_tx =
            host_bzl_transaction(&family_dice, detector, family_tracker.clone()).await;
        let label = observed_test_label("ext.bzl");
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let (legacy, observed) = tokio::join!(
            legacy_tx.compute(&HostBzlModuleEvalKey::new(workspace.dupe(), label.clone())),
            observed_tx.compute(&HostBzlModuleObservationKey::new(workspace, label)),
        );
        drop(legacy_tx);
        drop(observed_tx);
        assert!(
            matches!(legacy.unwrap(), SourcePreparationOutcome::Complete(value) if matches!(value.as_ref(), Err(HostBzlModuleError::Cycle(_))))
        );
        let observed = observed.unwrap();
        let self_value = observed_module(&observed);
        assert!(self_value.result().as_ref().unwrap_err().cycle().is_some());
        assert_observed_frontier(self_value, &self_epoch, &["ext.bzl"], &["child.bzl"]);
        assert!(family_tracker.legacy_modules.load(Ordering::SeqCst) > 0);
        assert!(family_tracker.observed_modules.load(Ordering::SeqCst) > 0);
        family_tracker.take();
        let module_activations = family_tracker.observed_modules.load(Ordering::SeqCst);
        let source_activations = family_tracker.observed_sources.load(Ordering::SeqCst);
        let mut repeated = host_bzl_transaction(
            &family_dice,
            crate::cycle_detector::bzl_load_cycle_detector(),
            family_tracker.clone(),
        )
        .await;
        let repeated = compute_observed_module(&mut repeated, "ext.bzl").await;
        assert!(HostBzlModuleObservationKey::equality(&observed, &repeated));
        assert!(family_tracker.observed_modules.load(Ordering::SeqCst) > module_activations);
        assert!(family_tracker.observed_sources.load(Ordering::SeqCst) > source_activations);
        let activations = family_tracker.take();
        let evaluated = activations
            .iter()
            .any(|a| a.kind == ActivationKind::Evaluated);
        assert!(evaluated);
    }

    #[tokio::test]
    async fn observed_bzl_cancellation_publishes_no_parent_and_recovers() {
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let tracker = Arc::new(BzlEventTracker::default());
        let source = "load('//:ext.bzl','x')\nx=1\n";
        let mut cancelled =
            case_transaction(&dice, "", source, "", true, Some(tracker.clone())).await;
        let key = HostBzlModuleObservationKey::new(
            NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
            observed_test_label("ext.bzl"),
        );
        let mut future = Box::pin(cancelled.compute(&key));
        std::future::poll_fn(|context| {
            assert!(std::future::Future::poll(future.as_mut(), context).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(future);
        assert!(tracker.take().is_empty());
        let mut successor = case_transaction(&dice, "", source, "", true, Some(tracker)).await;
        let recovered = compute_observed_module(&mut successor, "ext.bzl").await;
        assert!(matches!(
            observed_module(&recovered).result(),
            Err(error) if error.cycle().is_some()
        ));
    }
    async fn compute_observed_loaded(
        dice: &Arc<Dice>,
        module_source: &str,
        extension_source: &str,
        child_source: &str,
        child_present: bool,
        tracker: Option<Arc<BzlEventTracker>>,
    ) -> <HostLoadedModuleExtensionDefinitionsObservationKey as Key>::Value {
        case_transaction(
            dice,
            module_source,
            extension_source,
            child_source,
            child_present,
            tracker,
        )
        .await
        .compute(
            &HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
            ),
        )
        .await
        .unwrap()
    }

    fn observed_loaded(
        value: &<HostLoadedModuleExtensionDefinitionsObservationKey as Key>::Value,
    ) -> &ObservedHostLoadedModuleExtensionDefinitions {
        let SourcePreparationOutcome::Complete(Ok(value)) = value else {
            panic!("observed loaded definitions must complete with a carrier: {value:?}");
        };
        value
    }

    #[derive(Clone)]
    struct ObservedLoadedHandles {
        parent: LoadedModuleExtensionDefinitionsResult,
        parent_epoch: PathObservationEpoch,
        request: Arc<
            Result<
                HostSelectedExtensionDefinitionLoadRequests,
                HostSelectedExtensionDefinitionLoadRequestsError,
            >,
        >,
        request_epoch: PathObservationEpoch,
        ext: Arc<Result<FrozenBzlModule, HostBzlModuleError>>,
        ext_epoch: PathObservationEpoch,
        child: Arc<Result<FrozenBzlModule, HostBzlModuleError>>,
        child_epoch: PathObservationEpoch,
        other: Arc<Result<FrozenBzlModule, HostBzlModuleError>>,
        other_epoch: PathObservationEpoch,
        projection: Arc<[(BzlLoadManifest, ModuleExtensionDefinitionProjection)]>,
        global_epoch: PathObservationEpoch,
    }

    async fn observed_loaded_handles(
        dice: &Arc<Dice>,
        module: &str,
        ext: &str,
        child: &str,
        other: &str,
        tracker: Option<Arc<BzlEventTracker>>,
    ) -> ObservedLoadedHandles {
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let mut transaction =
            case_transaction_with_other(dice, module, ext, child, other, true, tracker).await;
        let global_epoch = transaction.compute(&PathObservationEpochKey).await.unwrap();
        let parent = observed_loaded(
            &transaction
                .compute(
                    &HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                        workspace.dupe(),
                        slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                    ),
                )
                .await
                .unwrap(),
        )
        .dupe();
        let request = transaction
            .compute(
                &HostSelectedExtensionDefinitionLoadRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap();
        let SourcePreparationOutcome::Complete(Ok(request)) = request else {
            panic!("observed definition requests must complete: {request:?}");
        };
        let ext = compute_observed_bzlmod_module(&mut transaction, "ext.bzl").await;
        let ext_value = observed_module(&ext).dupe();
        let child = compute_observed_bzlmod_module(&mut transaction, "child.bzl").await;
        let child_value = observed_module(&child).dupe();
        let other = compute_observed_bzlmod_module(&mut transaction, "other.bzl").await;
        let other_value = observed_module(&other).dupe();
        let projection = Arc::from(
            parent
                .result()
                .as_ref()
                .as_ref()
                .unwrap()
                .definitions
                .iter()
                .map(|definition| (definition.manifest.clone(), definition.definition.clone()))
                .collect::<Vec<_>>(),
        );
        ObservedLoadedHandles {
            parent: parent.result().dupe(),
            parent_epoch: parent.observations().dupe(),
            request: request.result().dupe(),
            request_epoch: request.observations().dupe(),
            ext: ext_value.result.dupe(),
            ext_epoch: ext_value.observations().dupe(),
            child: child_value.result.dupe(),
            child_epoch: child_value.observations().dupe(),
            other: other_value.result.dupe(),
            other_epoch: other_value.observations().dupe(),
            projection,
            global_epoch,
        }
    }

    fn assert_held_observed_loaded_handles(
        handles: &ObservedLoadedHandles,
        retained: &ObservedLoadedHandles,
    ) {
        assert!(handles.parent.as_ref().is_ok() && retained.parent.as_ref().is_ok());
        assert!(handles.request.as_ref().is_ok() && retained.request.as_ref().is_ok());
        assert!(handles.ext.as_ref().is_ok() && retained.ext.as_ref().is_ok());
        assert!(handles.child.as_ref().is_ok() && retained.child.as_ref().is_ok());
        assert!(handles.other.as_ref().is_ok() && retained.other.as_ref().is_ok());
        assert!(Arc::ptr_eq(&handles.parent, &retained.parent));
        assert!(Arc::ptr_eq(&handles.request, &retained.request));
        assert!(Arc::ptr_eq(&handles.ext, &retained.ext));
        assert!(Arc::ptr_eq(&handles.child, &retained.child));
        assert!(Arc::ptr_eq(&handles.other, &retained.other));
        assert_eq!(
            handles.projection.as_ref(),
            handles
                .parent
                .as_ref()
                .as_ref()
                .unwrap()
                .definitions
                .iter()
                .map(|definition| (definition.manifest.clone(), definition.definition.clone()))
                .collect::<Vec<_>>()
        );
        assert_eq!(handles.parent_epoch, retained.parent_epoch);
        assert_eq!(handles.request_epoch, retained.request_epoch);
        assert_eq!(handles.ext_epoch, retained.ext_epoch);
        assert_eq!(handles.child_epoch, retained.child_epoch);
        assert_eq!(handles.other_epoch, retained.other_epoch);
    }

    fn assert_transaction_epoch_subsets(handles: &ObservedLoadedHandles) {
        for epoch in [
            &handles.parent_epoch,
            &handles.request_epoch,
            &handles.ext_epoch,
            &handles.child_epoch,
            &handles.other_epoch,
        ] {
            for (demand, result) in epoch.observations() {
                assert_eq!(
                    result.as_ref(),
                    handles.global_epoch.get(demand).unwrap().as_ref()
                );
            }
        }
    }

    async fn assert_loaded_warm(
        dice: &Arc<Dice>,
        root: &str,
        ext: &str,
        child: &str,
        other: &str,
        tracker: &Arc<BzlEventTracker>,
        recovered: &ObservedLoadedHandles,
    ) {
        tracker.take();
        tracker.take_rows();
        let warm_parent =
            compute_observed_loaded(dice, root, ext, child, true, Some(tracker.clone())).await;
        assert_eq!(
            recovered.parent.as_ref(),
            observed_loaded(&warm_parent).result().as_ref()
        );
        assert!(tracker.take().is_empty());
        let (parent_rows, _) = tracker.take_rows();
        assert!(
            !parent_rows
                .iter()
                .any(|row| row.key.starts_with("observed-bzlmod-host-bzl-module:"))
        );
        let warm =
            observed_loaded_handles(dice, root, ext, child, other, Some(tracker.clone())).await;
        assert_eq!(recovered.parent, warm.parent);
        assert_eq!(recovered.request, warm.request);
        assert_eq!(recovered.ext, warm.ext);
        assert_eq!(recovered.child, warm.child);
        assert_eq!(recovered.other, warm.other);
        assert_eq!(recovered.projection, warm.projection);
        assert_transaction_epoch_subsets(&warm);
        assert!(tracker.take().iter().all(|activation| {
            activation.observed
                && activation.kind == ActivationKind::Reused
                && activation.batch.is_none()
        }));
        let (activations, dependencies) = tracker.take_rows();
        assert!(
            activations
                .iter()
                .all(|row| row.kind == ActivationKind::Reused && row.batch.is_none())
        );
        assert!(dependencies.is_empty());
        BzlEventTracker::assert_reused_loaded_bzl_result_arcs(&activations, recovered, &warm);
    }

    fn loaded_test_source(name: &str) -> String {
        format!(
            "{}def implementation(ctx):\n    pass\next=module_extension(implementation=implementation,environ=['{name}'])\n",
            if name.is_empty() {
                String::new()
            } else {
                format!("print('{name}')\n")
            }
        )
    }

    async fn assert_observed_bzl_batches(
        key: &HostLoadedModuleExtensionDefinitionsObservationKey,
        labels: &[&str; 3],
        module: impl Fn(&[&str], Option<&str>) -> String,
        rows: &[BzlActivationRow],
        dependencies: &[BzlDependencyRow],
    ) {
        let admitted = |key: &str, family: BzlTrackerFamily| {
            matches!(family, BzlTrackerFamily::BzlmodCommandPolicy | BzlTrackerFamily::BzlmodEnvironmentPolicy)
            || "root-module-command-policy: root-module-environment-policy: root-module-lockfile-mode: visible-lockfile: host-visible-lockfile:".split_whitespace().any(|prefix| key.starts_with(prefix))
            || !"host-selected-extension-definition-load-requests: bzlmod-host-bzl-module: host-loaded-module-extension-definitions: host-prepared-module-extension-inputs: host-pure-module-extension-invocations: host-instantiated-module-extension-repositories: host-validated-module-extension-repositories: host-root-repository-mapping: host-canonical-selected-module-definition: host-generated-repository-definition: slug-command:".split_whitespace().any(|prefix| key.starts_with(prefix))
        };
        let bzl = rows
            .iter()
            .filter(|row| row.key.starts_with("observed-bzlmod-host-bzl-module:"))
            .collect::<Vec<_>>();
        assert_eq!(bzl.len(), labels.len(), "{bzl:?}");
        for ((row, label), print) in bzl
            .iter()
            .zip(labels)
            .zip([Some("A"), Some("B"), Some("C")])
        {
            assert!(
                row.key.ends_with(&format!("//:{label}")) && row.kind == ActivationKind::Evaluated,
                "{row:?}"
            );
            assert!(matches!(
                row.batch.as_ref().map(EventBatch::events),
                Some([slug_events_v2::EvaluationEvent::StarlarkPrint { text: actual, .. }])
                    if actual == print.unwrap()
            ));
        }
        let parent = dependencies
            .iter()
            .find(|row| row.key == key.to_string())
            .unwrap();
        assert!(
            rows.iter()
                .filter(|row| row.key == key.to_string()
                    || row
                        .key
                        .starts_with("observed-host-selected-extension-definition-load-requests:"))
                .all(|row| row.batch.is_none())
        );
        assert!(!rows.iter().any(|row| {
            row.key
                .starts_with("host-selected-extension-definition-load-requests:")
                || row.key.starts_with("bzlmod-host-bzl-module:")
        }));
        assert!(
            parent.dependencies[0]
                .starts_with("observed-host-selected-extension-definition-load-requests")
        );
        assert_eq!(
            parent
                .dependencies
                .iter()
                .filter(|row| row.starts_with("observed-bzlmod-host-bzl-module"))
                .map(|row| row.rsplit(':').next().unwrap())
                .collect::<Vec<_>>(),
            labels
        );
        assert!(rows.iter().all(|row| admitted(&row.key, row.family)));
        assert!(dependencies.iter().all(|row| {
            admitted(&row.key, row.family)
                && row
                    .dependencies
                    .iter()
                    .zip(&row.dependency_families)
                    .all(|(key, family)| admitted(key, *family))
        }));
        for position in 0..3 {
            for (kind, source) in [
                ("Bzl", "print('before')\nfail('boom')\n".to_owned()),
                ("Export", loaded_test_source("")),
                ("WrongKind", "ext=1\n".to_owned()),
            ] {
                let order = [
                    [labels[0], labels[1], labels[2]],
                    [labels[2], labels[1], labels[0]],
                    [labels[1], labels[0], labels[2]],
                ][position];
                let mut inputs = [
                    loaded_test_source(""),
                    loaded_test_source(""),
                    loaded_test_source(""),
                ];
                inputs[position] = source;
                let dice = builtin_environment_dice();
                let tracker = Arc::new(BzlEventTracker::default());
                let mut transaction = case_transaction_with_other(
                    &dice,
                    &module(&order, (kind == "Export").then_some(labels[position])),
                    &inputs[0],
                    &inputs[2],
                    &inputs[1],
                    true,
                    Some(tracker.clone()),
                )
                .await;
                let epoch = transaction.compute(&PathObservationEpochKey).await.unwrap();
                let outcome = transaction.compute(key).await.unwrap();
                let result = observed_loaded(&outcome);
                let error = result.result().as_ref().as_ref().unwrap_err();
                let HostLoadedModuleExtensionDefinitionsError::Request { request, .. } = error
                else {
                    panic!("wrong terminal: {error:?}")
                };
                assert_eq!(request.parts().0.target().as_str(), labels[position]);
                match (kind, error) {
                    (
                        "Bzl",
                        HostLoadedModuleExtensionDefinitionsError::Request {
                            error: HostLoadedModuleExtensionDefinitionError::Bzl { label, .. },
                            ..
                        },
                    ) => assert_eq!(label.target().as_str(), labels[position]),
                    (
                        "Export",
                        HostLoadedModuleExtensionDefinitionsError::Request {
                            error:
                                HostLoadedModuleExtensionDefinitionError::Export { label, name, .. },
                            ..
                        },
                    ) => assert_eq!(
                        (label.target().as_str(), name.as_str()),
                        (labels[position], "missing")
                    ),
                    (
                        "WrongKind",
                        HostLoadedModuleExtensionDefinitionsError::Request {
                            error:
                                HostLoadedModuleExtensionDefinitionError::WrongKind { label, name },
                            ..
                        },
                    ) => assert_eq!(
                        (label.target().as_str(), name.as_str()),
                        (labels[position], "ext")
                    ),
                    _ => panic!("wrong terminal: {error:?}"),
                }
                for (expected, targets) in
                    [(true, &order[..=position]), (false, &order[position + 1..])]
                {
                    assert!(targets.iter().all(|label| {
                        result.observations().observations().keys().any(|demand| {
                            demand.operation() == PathObservationOperation::FileBytes
                                && demand.path().as_path().ends_with(label)
                        }) == expected
                    }));
                }
                assert!(result.observations().observations().iter().all(
                    |(demand, observation)| Arc::ptr_eq(observation, epoch.get(demand).unwrap())
                ));
                let (rows, dependencies) = tracker.take_rows();
                let bzl = rows
                    .iter()
                    .filter(|row| row.key.starts_with("observed-bzlmod-host-bzl-module:"))
                    .collect::<Vec<_>>();
                assert_eq!(bzl.len(), position + 1);
                for (index, row) in bzl.iter().enumerate() {
                    assert!(
                        row.key.ends_with(&format!("//:{}", order[index]))
                            && row.kind == ActivationKind::Evaluated
                    );
                    if kind == "Bzl" && index == position {
                        assert!(
                            matches!(row.batch.as_ref().map(EventBatch::events), Some([slug_events_v2::EvaluationEvent::StarlarkPrint { text, .. }]) if text == "before")
                        );
                    } else {
                        assert!(
                            row.batch
                                .as_ref()
                                .is_none_or(|batch| batch.events().is_empty())
                        );
                    }
                }
                assert!(
                    rows.iter()
                        .filter(|row| row.key == key.to_string()
                            || row.key.starts_with(
                                "observed-host-selected-extension-definition-load-requests:"
                            ))
                        .all(|row| row.batch.is_none())
                );
                assert!(rows.iter().all(|row| admitted(&row.key, row.family)));
                assert!(dependencies.iter().all(|row| {
                    admitted(&row.key, row.family)
                        && row
                            .dependencies
                            .iter()
                            .zip(&row.dependency_families)
                            .all(|(key, family)| admitted(key, *family))
                }));
            }
        }
    }

    async fn compute_observed_loaded_with_other(
        dice: &Arc<Dice>,
        module: &str,
        ext: &str,
        child: &str,
        other: &str,
        tracker: Arc<BzlEventTracker>,
    ) -> <HostLoadedModuleExtensionDefinitionsObservationKey as Key>::Value {
        case_transaction_with_other(dice, module, ext, child, other, true, Some(tracker))
            .await
            .compute(
                &HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                    NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
                ),
            )
            .await
            .unwrap()
    }

    fn assert_loaded_definition_production_slice_has_no_upper_keys() {
        let source = include_str!("bzl_module.rs");
        let start = source
            .find("type HostLoadedModuleExtensionDefinitionsOutcome")
            .unwrap();
        let end = source
            .find("pub(crate) struct HostPreparedModuleExtensionInputsKey")
            .unwrap();
        let slice = &source[start..end];
        for key in [
            "HostPreparedModuleExtensionInputsKey",
            "HostPureModuleExtensionInvocationsKey",
            "HostInstantiatedModuleExtensionRepositoriesKey",
            "HostValidatedModuleExtensionRepositoriesKey",
            "HostRootRepositoryMappingKey",
            "HostCanonicalSelectedModuleDefinitionKey",
            "HostGeneratedRepositoryDefinitionKey",
        ] {
            assert!(!slice.contains(key), "unexpected upper key: {key}");
        }
    }

    #[tokio::test]
    async fn observed_loaded_real_order_terminals_events_and_parity() {
        let labels = ["ext.bzl", "other.bzl", "child.bzl"];
        let module = |order: &[&str], missing: Option<&str>| {
            format!(
                "module(name='consumer')\n{}",
                order
                    .iter()
                    .enumerate()
                    .map(|(i, label)| format!(
                        "e{i}=use_extension('//:{label}','{}')\n",
                        if missing == Some(*label) {
                            "missing"
                        } else {
                            "ext"
                        }
                    ))
                    .collect::<String>()
            )
        };
        let sources = [
            loaded_test_source("A"),
            loaded_test_source("B"),
            loaded_test_source("C"),
        ];
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        let key = HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
            workspace.dupe(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        assert_eq!(
            key.to_string(),
            "observed-host-loaded-module-extension-definitions:\"/extension-definition-loading\":root-usages"
        );
        assert_ne!(
            key,
            HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
                NormalizedAbsolutePath::new("/other").unwrap(),
                slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages
            )
        );

        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let request_module = module(&labels, None);
        let legacy_dice = builtin_environment_dice();
        let legacy_tracker = Arc::new(BzlEventTracker::default());
        let mut legacy_transaction = case_transaction_with_other(
            &legacy_dice,
            &request_module,
            &sources[0],
            &sources[2],
            &sources[1],
            true,
            Some(legacy_tracker.clone()),
        )
        .await;
        let legacy = legacy_transaction
            .compute(&HostLoadedModuleExtensionDefinitionsKey::new_with_scope(
                workspace.dupe(),
                slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
            ))
            .await
            .unwrap();
        let SourcePreparationOutcome::Complete(legacy) = legacy else {
            panic!("legacy definition loading did not complete")
        };
        let (legacy_rows, _) = legacy_tracker.take_rows();
        assert!(legacy_rows.iter().any(|row| {
            row.key
                .starts_with("host-selected-extension-definition-load-requests:")
        }));
        assert_eq!(
            legacy_rows
                .iter()
                .filter(|row| row.key.starts_with("bzlmod-host-bzl-module:"))
                .count(),
            3
        );
        assert!(!legacy_rows.iter().any(|row| {
            row.key
                .starts_with("observed-host-selected-extension-definition-load-requests:")
                || row.key.starts_with("observed-bzlmod-host-bzl-module:")
        }));
        let mut first_transaction = case_transaction_with_other(
            &dice,
            &request_module,
            &sources[0],
            &sources[2],
            &sources[1],
            true,
            Some(tracker.clone()),
        )
        .await;
        let epoch = first_transaction
            .compute(&PathObservationEpochKey)
            .await
            .unwrap();
        let first = first_transaction.compute(&key).await.unwrap();
        assert!(
            HostLoadedModuleExtensionDefinitionsObservationKey::validity(&first),
            "{first:?}"
        );
        let first_value = observed_loaded(&first);
        assert_eq!(legacy.as_ref(), first_value.result().as_ref());
        let definitions = first_value.result().as_ref().as_ref().unwrap();
        assert_eq!(definitions.definitions.len(), 3);
        assert_eq!(
            definitions
                .definitions
                .iter()
                .map(|definition| definition.request.parts().0.target().as_str())
                .collect::<Vec<_>>(),
            labels
        );
        assert!(
            definitions
                .definitions
                .iter()
                .enumerate()
                .all(|(index, definition)| definition.manifest
                    == legacy.as_ref().as_ref().unwrap().definitions[index].manifest
                    && definition.definition
                        == legacy.as_ref().as_ref().unwrap().definitions[index].definition)
        );
        for (demand, result) in first_value.observations().observations() {
            assert!(Arc::ptr_eq(result, epoch.get(demand).unwrap()));
        }
        assert_eq!(tracker.legacy_modules.load(Ordering::SeqCst), 0);
        assert_eq!(tracker.legacy_sources.load(Ordering::SeqCst), 0);
        let (fresh_rows, fresh_dependencies) = tracker.take_rows();
        assert!(
            fresh_rows
                .iter()
                .any(|row| row.family == BzlTrackerFamily::BzlmodCommandPolicy)
                || fresh_dependencies.iter().any(|row| {
                    row.family == BzlTrackerFamily::BzlmodCommandPolicy
                        || row
                            .dependency_families
                            .contains(&BzlTrackerFamily::BzlmodCommandPolicy)
                })
        );
        assert_observed_bzl_batches(&key, &labels, module, &fresh_rows, &fresh_dependencies).await;

        let warm = compute_observed_loaded_with_other(
            &dice,
            &request_module,
            &sources[0],
            &sources[2],
            &sources[1],
            tracker.clone(),
        )
        .await;
        assert!(HostLoadedModuleExtensionDefinitionsObservationKey::equality(&first, &warm));
        let (warm_rows, _) = tracker.take_rows();
        assert!(
            !warm_rows
                .iter()
                .any(|row| row.key.starts_with("observed-bzlmod-host-bzl-module"))
        );

        let changed = compute_observed_loaded_with_other(
            &dice,
            &request_module,
            &loaded_test_source("changed"),
            &sources[2],
            &sources[1],
            tracker.clone(),
        )
        .await;
        let (changed_rows, _) = tracker.take_rows();
        assert!(
            changed_rows
                .iter()
                .any(|row| row.key.ends_with("//:other.bzl")
                    && row.kind == ActivationKind::Reused
                    && row.batch.is_none())
        );
        assert!(
            !changed_rows
                .iter()
                .any(|row| row.key.ends_with("//:other.bzl")
                    && row.kind == ActivationKind::Evaluated)
        );
        let restored = compute_observed_loaded_with_other(
            &dice,
            &request_module,
            &sources[0],
            &sources[2],
            &sources[1],
            tracker.clone(),
        )
        .await;
        assert!(!HostLoadedModuleExtensionDefinitionsObservationKey::equality(&first, &changed));
        assert!(HostLoadedModuleExtensionDefinitionsObservationKey::equality(&first, &restored));
    }
    #[tokio::test]
    async fn observed_loaded_identity_and_finisher_algebra() {
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let module = "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\n";
        let extension = source("finisher", 1);
        let key = HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
            NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let other = HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
            NormalizedAbsolutePath::new("/other").unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let mut left_hash = DefaultHasher::new();
        let mut right_hash = DefaultHasher::new();
        key.hash(&mut left_hash);
        other.hash(&mut right_hash);
        assert_eq!(
            key.to_string(),
            "observed-host-loaded-module-extension-definitions:\"/extension-definition-loading\":root-usages"
        );
        assert_ne!(key, other);
        assert_ne!(left_hash.finish(), right_hash.finish());
        let parent = compute_observed_loaded(
            &dice,
            module,
            &extension,
            "def implementation(ctx):\n    pass\n",
            true,
            Some(tracker.clone()),
        )
        .await;
        assert!(HostLoadedModuleExtensionDefinitionsObservationKey::validity(&parent));
        assert!(HostLoadedModuleExtensionDefinitionsObservationKey::equality(&parent, &parent));
        let (activations, dependencies) = tracker.take_rows();
        let parent_dependencies = dependencies
            .iter()
            .find(|row| row.key == key.to_string())
            .unwrap();
        assert!(parent_dependencies.dependencies.iter().any(|dependency| {
            dependency.starts_with("observed-host-selected-extension-definition-load-requests")
        }));
        assert!(
            parent_dependencies
                .dependencies
                .iter()
                .any(|dependency| dependency.starts_with("observed-bzlmod-host-bzl-module"))
        );
        assert!(activations.iter().any(|row| {
            row.key == key.to_string()
                && row.batch.is_none()
                && row.kind == ActivationKind::Evaluated
        }));
        let source = include_str!("bzl_module.rs");
        assert!(source.contains("Ok((observed.result().dupe(), observed.observations().dupe()))"));
        assert!(
            source.contains("LoadedModuleExtensionDefinitionsObservationError::Requests(error)")
        );
        let loaded = observed_loaded(&parent);
        let requests = loaded.result().as_ref().as_ref().unwrap().requests.dupe();
        let request_context = requests.parts().1[0].clone();
        let mut transaction = case_transaction(
            &dice,
            module,
            &extension,
            "def implementation(ctx):\n    pass\n",
            true,
            None,
        )
        .await;
        let child = compute_observed_bzlmod_module(&mut transaction, "ext.bzl").await;
        let child = observed_module(&child);
        let carrier = child.result.dupe();
        let incoming = child.observations().dupe();
        let (_, prior) = finish_loaded_extension_definition_observed_child(
            &requests,
            &request_context,
            PathObservationEpoch::empty(),
            SourcePreparationOutcome::Complete(Ok((
                DefinitionBzlModuleCarrier::Root(carrier.dupe()),
                incoming,
            ))),
        )
        .unwrap();
        let (_, current) = finish_loaded_extension_definition_observed_child(
            &requests,
            &request_context,
            prior.dupe(),
            SourcePreparationOutcome::Complete(Ok((
                DefinitionBzlModuleCarrier::Root(carrier.dupe()),
                prior.dupe(),
            ))),
        )
        .unwrap();
        assert_eq!(current, prior);
        let demand = PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new("/observed-loaded").unwrap(),
            PathObservationOperation::Lstat,
        );
        let first = Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing));
        let request = PathObservationEpoch::from_shared([(demand.dupe(), first.dupe())]).unwrap();
        let duplicate = PathObservationEpoch::from_shared([(demand.dupe(), first.dupe())]).unwrap();
        let (_, duplicate) = finish_loaded_extension_definition_observed_child(
            &requests,
            &request_context,
            request.dupe(),
            SourcePreparationOutcome::Complete(Ok((
                DefinitionBzlModuleCarrier::Root(carrier.dupe()),
                duplicate,
            ))),
        )
        .unwrap();
        assert!(Arc::ptr_eq(duplicate.get(&demand).unwrap(), &first));

        let conflicting = PathObservationEpoch::from_shared([(
            demand.dupe(),
            Arc::new(PathObservationResult::Lstat(PathOperationResult::Present(
                PathLstat::new(PathNodeKind::RegularFile, 1, 1, 1, 1, 0o644),
            ))),
        )])
        .unwrap();
        let merge = finish_loaded_extension_definition_observed_child(
            &requests,
            &request_context,
            request.dupe(),
            SourcePreparationOutcome::Complete(Ok((
                DefinitionBzlModuleCarrier::Root(carrier.dupe()),
                conflicting.dupe(),
            ))),
        )
        .unwrap_err();
        assert!(matches!(
            merge,
            SourcePreparationOutcome::Complete(Err(
                LoadedModuleExtensionDefinitionsObservationError::Request {
                    requests: actual,
                    request: actual_request,
                    stage: LoadedModuleExtensionDefinitionsObservationStage::Merge,
                    ..
                }
            )) if Arc::ptr_eq(&actual, &requests) && actual_request == request_context
        ));

        let conflict = union_host_observations(&request, &conflicting).unwrap_err();
        let operation =
            ObservedPathFrontierError::from(PathObservationEpochError::OperationMismatch {
                demand,
                result_operation: PathObservationOperation::FileBytes,
            });
        for error in [conflict, operation] {
            let outer = finish_loaded_extension_definition_observed_child(
                &requests,
                &request_context,
                PathObservationEpoch::empty(),
                SourcePreparationOutcome::Complete(Err(error)),
            )
            .unwrap_err();
            assert!(outer.is_complete());
            assert!(outer.complete_eq(&outer));
            assert!(matches!(
                outer,
                SourcePreparationOutcome::Complete(Err(
                    LoadedModuleExtensionDefinitionsObservationError::Request {
                        requests: actual,
                        request: actual_request,
                        stage: LoadedModuleExtensionDefinitionsObservationStage::Bzl,
                        ..
                    }
                )) if Arc::ptr_eq(&actual, &requests) && actual_request == request_context
            ));
        }
        let request_error =
            compute_observed_loaded(&dice, "module(", &extension, "", true, None).await;
        assert!(HostLoadedModuleExtensionDefinitionsObservationKey::validity(&request_error));
        assert!(
            HostLoadedModuleExtensionDefinitionsObservationKey::equality(
                &request_error,
                &request_error
            )
        );
        assert!(matches!(
            request_error,
            SourcePreparationOutcome::Complete(Ok(value))
                if matches!(value.result().as_ref(), Err(HostLoadedModuleExtensionDefinitionsError::Requests(_)))
        ));
        let need = compute_observed_loaded(
            &dice,
            "module(name='consumer')\nbazel_dep(name='dep',version='1.0')\nlocal_path_override(module_name='dep',path='dep')\ne=use_extension('//:ext.bzl','ext')\n",
            &extension,
            "",
            true,
            None,
        )
        .await;
        assert!(!HostLoadedModuleExtensionDefinitionsObservationKey::validity(&need));
        assert!(!HostLoadedModuleExtensionDefinitionsObservationKey::equality(&need, &need));
    }
    #[tokio::test]
    async fn observed_loaded_lifecycle_cancellation_and_nonactivation() {
        assert_loaded_definition_production_slice_has_no_upper_keys();
        let dice = builtin_environment_dice();
        let tracker = Arc::new(BzlEventTracker::default());
        let root = "module(name='consumer')\ne=use_extension('//:ext.bzl','ext')\no=use_extension('//:other.bzl','other')\n";
        let reordered = "module(name='consumer')\no=use_extension('//:other.bzl','other')\ne=use_extension('//:ext.bzl','ext')\n";
        let alternate = "module(name='consumer')\ne=use_extension('//:ext.bzl','alternate')\no=use_extension('//:other.bzl','other')\n";
        let ext_a = "load('//:child.bzl','child')\ndef implementation(ctx):\n    pass\next=module_extension(implementation=implementation,environ=[child])\nalternate=module_extension(implementation=implementation,environ=['alternate'])\n";
        let ext_b = "load('//:child.bzl','child')\ndef implementation(ctx):\n    pass\next=module_extension(implementation=implementation,environ=['direct'])\nalternate=module_extension(implementation=implementation,environ=['alternate'])\n";
        let child_a = "child='child-a'\n";
        let child_b = "child='child-b'\n";
        let other = "def implementation(ctx):\n    pass\nother=module_extension(implementation=implementation)\n";
        let first =
            observed_loaded_handles(&dice, root, ext_a, child_a, other, Some(tracker.clone()))
                .await;
        assert_transaction_epoch_subsets(&first);
        let retained = first.clone();
        let request_b = observed_loaded_handles(
            &dice,
            reordered,
            ext_a,
            child_a,
            other,
            Some(tracker.clone()),
        )
        .await;
        let request_a =
            observed_loaded_handles(&dice, root, ext_a, child_a, other, Some(tracker.clone()))
                .await;
        assert_transaction_epoch_subsets(&request_b);
        assert_transaction_epoch_subsets(&request_a);
        assert_ne!(first.parent, request_b.parent);
        assert_eq!(first.parent, request_a.parent);
        assert_ne!(first.request, request_b.request);
        assert_eq!(first.ext, request_b.ext);
        assert_eq!(first.child, request_b.child);
        assert_eq!(first.other, request_b.other);
        assert_held_observed_loaded_handles(&first, &retained);

        let direct_b =
            observed_loaded_handles(&dice, root, ext_b, child_a, other, Some(tracker.clone()))
                .await;
        let direct_a =
            observed_loaded_handles(&dice, root, ext_a, child_a, other, Some(tracker.clone()))
                .await;
        assert_transaction_epoch_subsets(&direct_b);
        assert_transaction_epoch_subsets(&direct_a);
        assert_ne!(first.parent, direct_b.parent);
        assert_eq!(first.parent, direct_a.parent);
        assert_ne!(first.ext, direct_b.ext);
        assert_ne!(first.ext_epoch, direct_b.ext_epoch);
        assert_eq!(first.request, direct_b.request);
        assert_eq!(first.child, direct_b.child);
        assert_eq!(first.other, direct_b.other);
        assert_held_observed_loaded_handles(&first, &retained);

        let recursive_b =
            observed_loaded_handles(&dice, root, ext_a, child_b, other, Some(tracker.clone()))
                .await;
        let recursive_a =
            observed_loaded_handles(&dice, root, ext_a, child_a, other, Some(tracker.clone()))
                .await;
        assert_transaction_epoch_subsets(&recursive_b);
        assert_transaction_epoch_subsets(&recursive_a);
        assert_ne!(first.parent, recursive_b.parent);
        assert_eq!(first.parent, recursive_a.parent);
        assert_ne!(first.ext, recursive_b.ext);
        assert_ne!(first.ext_epoch, recursive_b.ext_epoch);
        assert_ne!(first.child, recursive_b.child);
        assert_ne!(first.child_epoch, recursive_b.child_epoch);
        assert_eq!(first.request, recursive_b.request);
        assert_eq!(first.other, recursive_b.other);
        assert_held_observed_loaded_handles(&first, &retained);

        let export_b = observed_loaded_handles(
            &dice,
            alternate,
            ext_a,
            child_a,
            other,
            Some(tracker.clone()),
        )
        .await;
        let export_a =
            observed_loaded_handles(&dice, root, ext_a, child_a, other, Some(tracker.clone()))
                .await;
        assert_transaction_epoch_subsets(&export_b);
        assert_transaction_epoch_subsets(&export_a);
        assert_ne!(first.parent, export_b.parent);
        assert_ne!(first.projection, export_b.projection);
        assert_eq!(first.parent, export_a.parent);
        assert_ne!(first.request, export_b.request);
        assert_eq!(first.ext, export_b.ext);
        assert_eq!(first.child, export_b.child);
        assert_eq!(first.other, export_b.other);
        assert_held_observed_loaded_handles(&first, &retained);

        let (activations, dependencies) = tracker.take_rows();
        let parent = HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
            NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        )
        .to_string();
        let parent_row = dependencies.iter().find(|row| row.key == parent).unwrap();
        let workspace = NormalizedAbsolutePath::new(WORKSPACE).unwrap();
        assert_eq!(
            parent_row.dependencies,
            [
                HostSelectedExtensionDefinitionLoadRequestsObservationKey::new_with_scope(
                    workspace.dupe(),
                    slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages
                )
                .to_string(),
                HostBzlModuleObservationKey::new_bzlmod(
                    workspace.dupe(),
                    observed_test_label("ext.bzl"),
                )
                .to_string(),
                HostBzlModuleObservationKey::new_bzlmod(
                    workspace,
                    observed_test_label("other.bzl"),
                )
                .to_string(),
            ]
        );
        for key in
            activations
                .iter()
                .map(|row| row.key.as_str())
                .chain(dependencies.iter().flat_map(|row| {
                    std::iter::once(row.key.as_str())
                        .chain(row.dependencies.iter().map(String::as_str))
                }))
        {
            assert!(
                ![
                    "host-selected-extension-definition-load-requests:",
                    "host-bzl-module:",
                    "host-loaded-module-extension-definitions:",
                    "host-prepared-module-extension-inputs:",
                    "host-pure-module-extension-invocations:",
                    "host-instantiated-module-extension-repositories:",
                    "host-validated-module-extension-repositories:",
                    "host-root-repository-mapping:",
                    "host-canonical-selected-module-definition:",
                    "host-generated-repository-definition:",
                    "slug-command:",
                ]
                .iter()
                .any(|prefix| key.starts_with(prefix)),
                "unexpected activation: {key}"
            );
        }
        tracker.take();
        let key = HostLoadedModuleExtensionDefinitionsObservationKey::new_with_scope(
            NormalizedAbsolutePath::new(WORKSPACE).unwrap(),
            slug_bzlmod_v2::HostModuleExtensionUsageScope::RootUsages,
        );
        let mut cancelled = case_transaction_with_other(
            &dice,
            root,
            ext_a,
            child_a,
            other,
            true,
            Some(tracker.clone()),
        )
        .await;
        let mut future = Box::pin(cancelled.compute(&key));
        std::future::poll_fn(|context| {
            assert!(std::future::Future::poll(future.as_mut(), context).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        drop(future);
        assert!(tracker.take().is_empty());
        let (activations, dependencies) = tracker.take_rows();
        assert!(activations.is_empty() && dependencies.is_empty());
        let recovered =
            observed_loaded_handles(&dice, root, ext_a, child_a, other, Some(tracker.clone()))
                .await;
        let clean_dice = builtin_environment_dice();
        let clean = observed_loaded_handles(&clean_dice, root, ext_a, child_a, other, None).await;
        assert_eq!(recovered.parent, clean.parent);
        assert_eq!(recovered.request, clean.request);
        assert_eq!(recovered.ext, clean.ext);
        assert_eq!(recovered.child, clean.child);
        assert_eq!(recovered.other, clean.other);
        assert_eq!(recovered.projection, clean.projection);
        assert_transaction_epoch_subsets(&recovered);
        assert_transaction_epoch_subsets(&clean);
        let recovered_retained = recovered.clone();
        assert_held_observed_loaded_handles(&recovered, &recovered_retained);
        assert_loaded_warm(&dice, root, ext_a, child_a, other, &tracker, &recovered).await;
    }

    #[test]
    fn selected_external_dispatch_uses_each_resolved_child_route() {
        let source = include_str!("bzl_module.rs");
        let production = &source[..source
            .find("mod module_extension_definition_loading_tests")
            .unwrap()];
        let definition_start = production
            .find("async fn loaded_extension_definition_bzl")
            .unwrap();
        let definition_end = production[definition_start..]
            .find("fn finish_loaded_extension_definition_observed_child")
            .unwrap()
            + definition_start;
        let definition = &production[definition_start..definition_end];
        assert!(
            definition.contains(
                "selected_extension_definition_route(workspace.dupe(), request.source())"
            )
        );
        let dispatch = &production[production
            .find("pub(crate) fn selected_extension_definition_route")
            .unwrap()..definition_start];
        assert!(dispatch.contains("HostSelectedExtensionDefinitionSource::Root => Ok(None)"));
        assert!(dispatch.contains("RootRepositoryRoute::for_selected_extension_definition"));
        assert!(dispatch.contains(
            ".ok_or(\"selected extension definition source has no supported external route\")"
        ));
        assert!(definition.contains("ExternalBzlModuleEvalKey::new_bzlmod"));
        assert!(definition.contains("ExternalBzlModuleObservationKey::new_bzlmod"));
        let resolver = &production[production
            .find("fn resolve_external_bzl_load_label")
            .unwrap()..];
        assert!(resolver.contains("selected_bzl_load_route(label.repo())"));
        let driver = &production[production
            .find("async fn compute_external_bzl_module(")
            .unwrap()..];
        let parse = driver.find(".compute(&ExternalBzlSyntaxKey {").unwrap();
        let promote = driver
            .find("compute_external_bzl_effective_route(")
            .unwrap();
        assert!(parse < promote);
        let children_start = production
            .find("async fn compute_external_bzl_children")
            .unwrap();
        let children_end = production
            .find("fn successful_external_bzl_module")
            .unwrap();
        let children = &production[children_start..children_end];
        assert!(children.contains("resolved.label.canonical_label(&resolved.route)"));
        assert!(children.contains("compute_external_bzl_child("));
        assert!(children.contains("key.context"));
    }
}

#[cfg(all(test, windows))]
mod external_bzl_windows_tests {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;

    use slug_workspace_v2::NormalizedAbsolutePath;

    use super::external_source_name;

    #[test]
    fn external_bzl_module_non_unicode_parser_path_is_a_typed_encoding_input() {
        let raw = OsString::from_wide(&[b'C'.into(), b':'.into(), b'\\'.into(), 0xd800]);
        let path = NormalizedAbsolutePath::new(PathBuf::from(raw)).unwrap();
        assert!(external_source_name(&path).is_err());
    }
}
