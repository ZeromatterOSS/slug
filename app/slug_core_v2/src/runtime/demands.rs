#![allow(dead_code)] // Selected snapshots are consumed by the later shared command driver.

/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::fmt;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::Weak;

use allocative::Allocative;
use dice::ActivationClosure;
use dice::ActivationClosureNode;
use dice::ActivationData;
use dice::ActivationTracker;
use dice::Dice;
use dice::DiceNodeId;
use dice::DynKey;
use dice::RichActivation;
use dice::RootActivation;
use dice::UserComputationData;
use dupe::Dupe;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
use slug_bzlmod_v2::RepositoryMaterializationRequestId;
use slug_bzlmod_v2::RepositorySourceSnapshotEpoch;
use slug_bzlmod_v2::SelectedExtensionDownloadRequest;
use slug_bzlmod_v2::SelectedScratchElfMetadataEpochKey;
use slug_bzlmod_v2::source_preparation::RepositorySourceScope;
use slug_events_v2::CaptureEvaluationEvents;
use slug_identity_v2::CanonicalRepoName;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationNamespace;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

use super::events::AttemptEffectTracker;
use super::events::CommandEffectError;

#[derive(Clone, Debug, Eq, PartialEq, Allocative)]
enum DemandNodeMetadata {
    Path(PathObservationDemand),
    Repository(Arc<RepositoryMaterializationRequest>),
    Source(RepositorySourceScope),
    Download(Arc<SelectedExtensionDownloadRequest>),
    ScratchElf(SelectedScratchElfMetadataEpochKey),
}

fn provided_metadata(key: &DynKey) -> impl Iterator<Item = DemandNodeMetadata> {
    [
        key.request_value::<PathObservationDemand>()
            .map(DemandNodeMetadata::Path),
        key.request_value::<Arc<RepositoryMaterializationRequest>>()
            .map(DemandNodeMetadata::Repository),
        key.request_value::<RepositorySourceScope>()
            .map(DemandNodeMetadata::Source),
        key.request_value::<Arc<SelectedExtensionDownloadRequest>>()
            .map(DemandNodeMetadata::Download),
        key.request_value::<SelectedScratchElfMetadataEpochKey>()
            .map(DemandNodeMetadata::ScratchElf),
    ]
    .into_iter()
    .flatten()
}

#[derive(Debug)]
struct WorkspaceDemandState {
    catalogue: SmallMap<DiceNodeId, DemandNodeMetadata>,
    failure: Option<DemandProvenanceError>,
}

/// Sparse key-static demand metadata for the lifetime of one retained engine.
pub(super) struct WorkspaceDemandOwner {
    dice: Weak<Dice>,
    workspace: NormalizedAbsolutePath,
    state: Mutex<WorkspaceDemandState>,
}

/// The sole activation tracker installed by a retained workspace runtime.
struct RuntimeActivationTracker {
    demands: Arc<WorkspaceDemandOwner>,
    effects: Option<Arc<AttemptEffectTracker>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum DemandProvenanceError {
    TooManyScratchElfCells,
    MultipleKeyMetadata {
        node: DiceNodeId,
    },
    ConflictingNodeMetadata {
        node: DiceNodeId,
    },
    MetadataWorkspaceMismatch {
        node: DiceNodeId,
    },
    RepositoryRequestConflict {
        id: RepositoryMaterializationRequestId,
    },
    DownloadRequestConflict {
        owner: CanonicalRepoName,
    },
    ClosureNodeMissing {
        node: DiceNodeId,
    },
    SourceRequestMissing {
        node: DiceNodeId,
        scope: RepositorySourceScope,
    },
    SourceRequestConflict {
        node: DiceNodeId,
        scope: RepositorySourceScope,
    },
    SourceWorkspaceMismatch {
        node: DiceNodeId,
        scope: RepositorySourceScope,
        request_workspace: slug_workspace_v2::NormalizedAbsolutePath,
    },
}

impl fmt::Display for DemandProvenanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyScratchElfCells => {
                f.write_str("selected closure has too many scratch ELF cells")
            }
            Self::MultipleKeyMetadata { node } => {
                write!(f, "DICE node {node:?} provided multiple demand descriptors")
            }
            Self::ConflictingNodeMetadata { node } => {
                write!(f, "DICE node {node:?} changed its demand descriptor")
            }
            Self::MetadataWorkspaceMismatch { node } => {
                write!(
                    f,
                    "DICE node {node:?} provided demand metadata for another workspace"
                )
            }
            Self::RepositoryRequestConflict { id } => write!(
                f,
                "repository {} has conflicting exact materialization requests",
                id.canonical_repo
            ),
            Self::DownloadRequestConflict { owner } => write!(
                f,
                "selected extension {owner} has conflicting download requests"
            ),
            Self::ClosureNodeMissing { node } => {
                write!(f, "activation closure omitted dependency node {node:?}")
            }
            Self::SourceRequestMissing { node, scope } => write!(
                f,
                "repository source node {node:?} for module {} has no exact request descendant",
                scope.module_name
            ),
            Self::SourceRequestConflict { node, scope } => write!(
                f,
                "repository source node {node:?} for module {} has conflicting request descendants",
                scope.module_name
            ),
            Self::SourceWorkspaceMismatch {
                node,
                scope,
                request_workspace,
            } => write!(
                f,
                "repository source node {node:?} for module {} belongs to workspace {} but its request belongs to {}",
                scope.module_name,
                scope.workspace.as_path().display(),
                request_workspace.as_path().display()
            ),
        }
    }
}

impl std::error::Error for DemandProvenanceError {}

#[derive(Clone, Debug, Eq, PartialEq, Allocative)]
pub(super) struct SelectedRepositoryValidation {
    scope: RepositorySourceScope,
    request: Arc<RepositoryMaterializationRequest>,
    paths: Arc<[PathObservationDemand]>,
}

impl SelectedRepositoryValidation {
    pub(super) fn scope(&self) -> &RepositorySourceScope {
        &self.scope
    }

    pub(super) fn request(&self) -> &Arc<RepositoryMaterializationRequest> {
        &self.request
    }

    pub(super) fn paths(&self) -> &[PathObservationDemand] {
        &self.paths
    }
}

#[cfg(any(test, target_os = "linux"))]
fn selection_scope_name_bytes(scope: &RepositorySourceScope) -> usize {
    if scope.module_name.is_heap_allocated() {
        scope.module_name.capacity()
    } else {
        0
    }
}

#[cfg(any(test, target_os = "linux"))]
fn selection_path_backing_bytes<'a, const SLOTS: usize>(
    mut paths: impl Iterator<Item = &'a NormalizedAbsolutePath> + Clone,
) -> Option<usize> {
    let identity = |path: &NormalizedAbsolutePath| {
        // Each live PathBuf owns its nonempty byte buffer. Cloning the
        // normalized path clones its Arc and preserves this allocation.
        let bytes = path.as_path().as_os_str().as_encoded_bytes();
        (!bytes.is_empty()).then(|| {
            let address = bytes.as_ptr().addr();
            let slot =
                starlark_map::StarlarkHashValue::hash_64(address as u64).get() as usize % SLOTS;
            (address, slot)
        })
    };

    // Select one exact owner per slot independently of traversal order. A
    // surviving winner cannot become a loser as partitioning removes owners.
    // Charge every occurrence of other owners conservatively.
    let mut owners = [0; SLOTS];
    for (address, slot) in paths.clone().filter_map(identity) {
        if owners[slot] == 0 || address < owners[slot] {
            owners[slot] = address;
        }
    }
    let mut paid = [false; SLOTS];
    paths.try_fold(0usize, |total, path| {
        if let Some((address, slot)) = identity(path)
            && owners[slot] == address
            && std::mem::replace(&mut paid[slot], true)
        {
            return Some(total);
        }
        total.checked_add(path.retained_storage_bytes()?)
    })
}

#[cfg(any(test, target_os = "linux"))]
fn selection_slice_bytes<T>(len: usize) -> Option<usize> {
    let (layout, _) = std::alloc::Layout::new::<[usize; 2]>()
        .extend(std::alloc::Layout::array::<T>(len).ok()?)
        .ok()?;
    Some(layout.pad_to_align().size())
}

#[cfg(any(test, target_os = "linux"))]
pub(super) struct SourceSelectionSizing {
    pub(super) partition_peak: usize,
    pub(super) retained_upper: usize,
    pub(super) path_count: usize,
    pub(super) validation_scope_count: usize,
    pub(super) validation_path_count: usize,
}

fn is_command_source(
    epoch: &RepositorySourceSnapshotEpoch,
    demand: &PathObservationDemand,
) -> bool {
    let PathObservationNamespace::Materialization(instance) = demand.namespace() else {
        return false;
    };
    epoch.states().is_some_and(|states| {
        states
            .iter()
            .any(|state| state.reservation().instance() == instance)
    })
}

fn command_source_count(
    epoch: &RepositorySourceSnapshotEpoch,
    paths: &[PathObservationDemand],
) -> usize {
    paths
        .iter()
        .filter(|demand| is_command_source(epoch, demand))
        .count()
}

#[derive(Clone, Debug, Eq, PartialEq, Allocative)]
pub(super) struct SelectedWorkspaceDemands {
    repository_requests: Arc<[Arc<RepositoryMaterializationRequest>]>,
    repository_validations: Arc<[SelectedRepositoryValidation]>,
    unscoped_paths: Arc<[PathObservationDemand]>,
    command_paths: Arc<[PathObservationDemand]>,
    download_requests: Arc<[Arc<SelectedExtensionDownloadRequest>]>,
    scratch_elf_cells: [Option<SelectedScratchElfMetadataEpochKey>; 3],
    scratch_elf_cell_count: usize,
}

impl SelectedWorkspaceDemands {
    pub(super) fn empty() -> Self {
        Self {
            repository_requests: Arc::from([]),
            repository_validations: Arc::from([]),
            unscoped_paths: Arc::from([]),
            command_paths: Arc::from([]),
            download_requests: Arc::from([]),
            scratch_elf_cells: std::array::from_fn(|_| None),
            scratch_elf_cell_count: 0,
        }
    }

    pub(super) fn with_additional_unscoped_paths(
        mut self,
        paths: impl IntoIterator<Item = PathObservationDemand>,
    ) -> Self {
        let mut unscoped_paths = self.unscoped_paths.to_vec();
        unscoped_paths.extend(paths);
        unscoped_paths.sort_unstable();
        unscoped_paths.dedup();
        self.unscoped_paths = unscoped_paths.into();
        self
    }

    #[cfg(any(
        test,
        all(
            target_os = "linux",
            target_arch = "x86_64",
            target_pointer_width = "64"
        )
    ))]
    pub(super) fn source_selection_sizing(
        &self,
        epoch: &RepositorySourceSnapshotEpoch,
    ) -> Option<SourceSelectionSizing> {
        type Demand = PathObservationDemand;
        let original = self.retained_source_selection_storage_bytes()?;
        let unscoped_moved = command_source_count(epoch, &self.unscoped_paths);
        let mut command_paths = self.command_paths.len().checked_add(unscoped_moved)?;
        let unscoped_paths = self.unscoped_paths.len() - unscoped_moved;
        let mut validation_paths = 0usize;
        let mut changed_validations = false;
        let mut old_slices = 0usize;
        let mut new_slices = 0usize;
        let mut name_bytes = 0usize;
        let mut largest_demand_vec = 0usize;
        let mut replace_paths = |old, retained| {
            old_slices = old_slices.checked_add(selection_slice_bytes::<Demand>(old)?)?;
            new_slices = new_slices.checked_add(selection_slice_bytes::<Demand>(retained)?)?;
            largest_demand_vec =
                largest_demand_vec.max(retained.checked_mul(std::mem::size_of::<Demand>())?);
            Some(())
        };
        if unscoped_moved != 0 {
            replace_paths(self.unscoped_paths.len(), unscoped_paths)?;
        }
        for row in self.repository_validations.iter() {
            let moved = command_source_count(epoch, row.paths());
            let retained = row.paths().len() - moved;
            command_paths = command_paths.checked_add(moved)?;
            validation_paths = validation_paths.checked_add(retained)?;
            if moved != 0 {
                changed_validations = true;
                replace_paths(row.paths().len(), retained)?;
            }
            name_bytes = name_bytes.checked_add(selection_scope_name_bytes(row.scope()))?;
        }

        // Cloning descriptors keeps their normalized backing. The original's
        // backing charge still covers those owners during and after partition.
        let mut scratch = 0usize;
        if command_paths != self.command_paths.len() {
            old_slices = old_slices
                .checked_add(selection_slice_bytes::<Demand>(self.command_paths.len())?)?;
            new_slices = new_slices.checked_add(selection_slice_bytes::<Demand>(command_paths)?)?;
            scratch = command_paths.checked_mul(std::mem::size_of::<Demand>())?;
        }
        if changed_validations {
            let cells = self.repository_validations.len();
            let row_table = selection_slice_bytes::<SelectedRepositoryValidation>(cells)?;
            old_slices = old_slices.checked_add(row_table)?;
            new_slices = new_slices.checked_add(row_table)?;
            scratch = scratch
                .checked_add(
                    cells.checked_mul(std::mem::size_of::<SelectedRepositoryValidation>())?,
                )?
                .checked_add(name_bytes)?;
        }

        // While a slice is being replaced, its old table, new Arc and staging
        // Vec can coexist. Scoped and unscoped path Vecs are built one at a
        // time while the command Vec and parent validation Vec stay live.
        Some(SourceSelectionSizing {
            partition_peak: original
                .checked_add(new_slices)?
                .checked_add(scratch)?
                .checked_add(largest_demand_vec)?,
            retained_upper: original.checked_sub(old_slices)?.checked_add(new_slices)?,
            path_count: unscoped_paths
                .checked_add(command_paths)?
                .checked_add(validation_paths)?,
            validation_scope_count: self.repository_validations.len(),
            validation_path_count: validation_paths,
        })
    }

    #[cfg(any(test, target_os = "linux"))]
    pub(super) fn retained_source_selection_storage_bytes(&self) -> Option<usize> {
        let bytes = selection_slice_bytes::<Arc<RepositoryMaterializationRequest>>(
            self.repository_requests.len(),
        )?
        .checked_add(selection_slice_bytes::<SelectedRepositoryValidation>(
            self.repository_validations.len(),
        )?)?
        .checked_add(selection_slice_bytes::<
            Arc<SelectedExtensionDownloadRequest>,
        >(self.download_requests.len())?)?
        .checked_add(selection_slice_bytes::<PathObservationDemand>(
            self.unscoped_paths.len(),
        )?)?
        .checked_add(selection_slice_bytes::<PathObservationDemand>(
            self.command_paths.len(),
        )?)?;
        let inline_and_names =
            self.repository_validations
                .iter()
                .try_fold(bytes, |bytes, row| {
                    bytes
                        .checked_add(selection_slice_bytes::<PathObservationDemand>(
                            row.paths.len(),
                        )?)?
                        .checked_add(selection_scope_name_bytes(row.scope()))
                })?;
        let paths = self
            .unscoped_paths
            .iter()
            .chain(self.command_paths.iter())
            .map(PathObservationDemand::path)
            .chain(self.repository_validations.iter().flat_map(|row| {
                std::iter::once(&row.scope.workspace)
                    .chain(row.paths.iter().map(PathObservationDemand::path))
            }));
        inline_and_names.checked_add(selection_path_backing_bytes::<2048>(paths)?)
    }

    /// Images are immutable facts of this command. Their producer namespaces
    /// never become reusable IO demands under another command's later clock.
    pub(super) fn partition_command_sources(
        mut self,
        epoch: &RepositorySourceSnapshotEpoch,
    ) -> Self {
        if epoch.states().is_none_or(|states| states.is_empty()) {
            return self;
        }
        let unscoped_moved = command_source_count(epoch, &self.unscoped_paths);
        let scoped_moved = self
            .repository_validations
            .iter()
            .map(|row| command_source_count(epoch, row.paths()))
            .sum::<usize>();
        if unscoped_moved == 0 && scoped_moved == 0 {
            return self;
        }
        let mut command_paths =
            Vec::with_capacity(self.command_paths.len() + unscoped_moved + scoped_moved);
        command_paths.extend_from_slice(&self.command_paths);
        let mut split = |paths: &[PathObservationDemand], moved| {
            let mut retained = Vec::with_capacity(paths.len() - moved);
            for path in paths {
                if is_command_source(epoch, path) {
                    command_paths.push(path.clone());
                } else {
                    retained.push(path.clone());
                }
            }
            Arc::from(retained)
        };
        if unscoped_moved != 0 {
            self.unscoped_paths = split(&self.unscoped_paths, unscoped_moved);
        }
        if scoped_moved != 0 {
            let mut validations = Vec::with_capacity(self.repository_validations.len());
            for validation in self.repository_validations.iter() {
                let mut row = validation.clone();
                let moved = command_source_count(epoch, row.paths());
                if moved != 0 {
                    row.paths = split(row.paths(), moved);
                }
                validations.push(row);
            }
            self.repository_validations = validations.into();
        }
        command_paths.sort_unstable();
        command_paths.dedup();
        self.command_paths = command_paths.into();
        self
    }
    pub(super) fn command_paths(&self) -> &[PathObservationDemand] {
        &self.command_paths
    }

    #[cfg(test)]
    pub(super) fn for_test(
        repository_requests: impl Into<Arc<[Arc<RepositoryMaterializationRequest>]>>,
        unscoped_paths: impl Into<Arc<[PathObservationDemand]>>,
    ) -> Self {
        let unscoped_paths = unscoped_paths.into();
        let unscoped_paths = if unscoped_paths.windows(2).all(|pair| pair[0] < pair[1]) {
            unscoped_paths
        } else {
            let mut sorted = unscoped_paths.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            sorted.into()
        };
        Self {
            repository_requests: repository_requests.into(),
            repository_validations: Arc::from([]),
            unscoped_paths,
            command_paths: Arc::from([]),
            download_requests: Arc::from([]),
            scratch_elf_cells: std::array::from_fn(|_| None),
            scratch_elf_cell_count: 0,
        }
    }

    #[cfg(test)]
    pub(super) fn for_test_with_validation(
        repository_requests: impl Into<Arc<[Arc<RepositoryMaterializationRequest>]>>,
        validation_request: Arc<RepositoryMaterializationRequest>,
        validation_path: PathObservationDemand,
    ) -> Self {
        Self {
            repository_requests: repository_requests.into(),
            repository_validations: Arc::from([SelectedRepositoryValidation {
                scope: RepositorySourceScope {
                    workspace: validation_request.id.workspace.clone(),
                    module_name: "test_validation".into(),
                },
                request: validation_request,
                paths: Arc::from([validation_path]),
            }]),
            unscoped_paths: Arc::from([]),
            command_paths: Arc::from([]),
            download_requests: Arc::from([]),
            scratch_elf_cells: std::array::from_fn(|_| None),
            scratch_elf_cell_count: 0,
        }
    }

    pub(super) fn repository_requests(&self) -> &[Arc<RepositoryMaterializationRequest>] {
        &self.repository_requests
    }

    pub(super) fn repository_validations(&self) -> &[SelectedRepositoryValidation] {
        &self.repository_validations
    }

    pub(super) fn unscoped_paths(&self) -> &[PathObservationDemand] {
        &self.unscoped_paths
    }

    pub(super) fn scratch_elf_cells(
        &self,
    ) -> impl ExactSizeIterator<Item = &SelectedScratchElfMetadataEpochKey> {
        self.scratch_elf_cells[..self.scratch_elf_cell_count]
            .iter()
            .map(|cell| cell.as_ref().expect("filled cell"))
    }

    pub(super) fn download_requests(&self) -> &[Arc<SelectedExtensionDownloadRequest>] {
        &self.download_requests
    }
}

#[derive(Debug)]
struct AnchorSelection {
    scope: RepositorySourceScope,
    requests: SmallMap<RepositoryMaterializationRequestId, Arc<RepositoryMaterializationRequest>>,
    paths: SmallSet<PathObservationDemand>,
}

#[derive(Debug)]
struct ScopeSelection {
    request: Arc<RepositoryMaterializationRequest>,
    paths: SmallSet<PathObservationDemand>,
}

impl WorkspaceDemandOwner {
    pub(super) fn new(dice: &Arc<Dice>, workspace: NormalizedAbsolutePath) -> Arc<Self> {
        Arc::new(Self {
            dice: Arc::downgrade(dice),
            workspace,
            state: Mutex::new(WorkspaceDemandState {
                catalogue: SmallMap::new(),
                failure: None,
            }),
        })
    }

    pub(super) fn install(
        self: &Arc<Self>,
        dice: &Arc<Dice>,
        data: &mut UserComputationData,
        effects: Option<Arc<AttemptEffectTracker>>,
    ) -> Result<(), CommandEffectError> {
        if data.activation_tracker.is_some() {
            return Err(CommandEffectError::ActivationTrackerAlreadyInstalled);
        }
        if !self.belongs_to(dice) {
            return Err(CommandEffectError::ForeignDemandOwner);
        }
        let tracker: Arc<dyn ActivationTracker> = Arc::new(RuntimeActivationTracker {
            demands: self.dupe(),
            effects: effects.dupe(),
        });
        if let Some(effects) = effects {
            effects.reserve_install(self)?;
            data.data.set(CaptureEvaluationEvents);
        }
        data.activation_tracker = Some(tracker);
        Ok(())
    }

    pub(super) fn belongs_to(&self, dice: &Arc<Dice>) -> bool {
        self.dice
            .upgrade()
            .is_some_and(|owner_dice| Arc::ptr_eq(&owner_dice, dice))
    }

    fn metadata(
        &self,
        node: DiceNodeId,
        key: &DynKey,
    ) -> Result<Option<DemandNodeMetadata>, DemandProvenanceError> {
        let mut supplied = provided_metadata(key);
        let metadata = supplied.next();
        if supplied.next().is_some() {
            return Err(DemandProvenanceError::MultipleKeyMetadata { node });
        }
        match &metadata {
            Some(DemandNodeMetadata::ScratchElf(cell))
                if cell.selector().workspace().as_path() != self.workspace.as_path() =>
            {
                Err(DemandProvenanceError::MetadataWorkspaceMismatch { node })
            }
            Some(DemandNodeMetadata::Repository(request))
                if request.id.workspace != self.workspace =>
            {
                Err(DemandProvenanceError::MetadataWorkspaceMismatch { node })
            }
            Some(DemandNodeMetadata::Source(scope)) if scope.workspace != self.workspace => {
                Err(DemandProvenanceError::MetadataWorkspaceMismatch { node })
            }
            Some(DemandNodeMetadata::Download(request))
                if request.workspace() != &self.workspace =>
            {
                Err(DemandProvenanceError::MetadataWorkspaceMismatch { node })
            }
            _ => Ok(metadata),
        }
    }

    fn record_key(&self, node: DiceNodeId, key: &DynKey) {
        let metadata = match self.metadata(node, key) {
            Ok(Some(metadata)) => metadata,
            Ok(None) => return,
            Err(error) => {
                self.latch(error);
                return;
            }
        };
        let mut state = self
            .state
            .lock()
            .expect("workspace demand owner mutex poisoned");
        if state.failure.is_some() {
            return;
        }
        match state.catalogue.get(&node) {
            Some(existing) if existing != &metadata => {
                state.failure = Some(DemandProvenanceError::ConflictingNodeMetadata { node });
            }
            Some(_) => {}
            None => {
                state.catalogue.insert(node, metadata);
            }
        }
    }

    fn latch(&self, error: DemandProvenanceError) {
        let mut state = self
            .state
            .lock()
            .expect("workspace demand owner mutex poisoned");
        if state.failure.is_none() {
            state.failure = Some(error);
        }
    }

    pub(super) fn select(
        &self,
        closure: &ActivationClosure,
    ) -> Result<SelectedWorkspaceDemands, DemandProvenanceError> {
        let catalogue = {
            let state = self
                .state
                .lock()
                .expect("workspace demand owner mutex poisoned");
            if let Some(error) = &state.failure {
                return Err(error.clone());
            }
            let mut subset = SmallMap::new();
            for node in closure.nodes() {
                if let Some(metadata) = state.catalogue.get(&node.node()) {
                    subset.insert(node.node(), metadata.clone());
                }
            }
            subset
        };
        select_demands(closure, &catalogue)
    }

    #[cfg(test)]
    fn only_catalogued_node(&self) -> DiceNodeId {
        let state = self
            .state
            .lock()
            .expect("workspace demand owner mutex poisoned");
        assert_eq!(state.catalogue.len(), 1);
        *state.catalogue.keys().next().expect("one catalogued node")
    }
}

impl ActivationTracker for RuntimeActivationTracker {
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

    fn tracks_cached_rich_activation(&self, key: &DynKey) -> bool {
        // Reused keys carry no event batch. Only typed demand metadata is
        // consumed by this tracker on a ready cache hit.
        provided_metadata(key).next().is_some()
    }

    fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
        self.demands.record_key(activation.node(), key);
        if let Some(effects) = &self.effects {
            effects.record_activation(activation);
        }
    }

    fn root_activated(&self, key: &DynKey, activation: RootActivation) {
        if let Some(effects) = &self.effects {
            effects.record_root(activation, key.key_type_name());
        }
    }

    fn root_completed(&self, _key: &DynKey, activation: RootActivation, is_transient: bool) {
        if let Some(effects) = &self.effects {
            effects.record_root_completion(activation, is_transient);
        }
    }
}

fn select_demands(
    closure: &ActivationClosure,
    catalogue: &SmallMap<DiceNodeId, DemandNodeMetadata>,
) -> Result<SelectedWorkspaceDemands, DemandProvenanceError> {
    let mut nodes: SmallMap<DiceNodeId, &ActivationClosureNode> =
        SmallMap::with_capacity(closure.nodes().len());
    let mut requests = SmallMap::new();
    let mut downloads = SmallMap::<CanonicalRepoName, Arc<SelectedExtensionDownloadRequest>>::new();
    let mut scratch_elf_cells: [Option<SelectedScratchElfMetadataEpochKey>; 3] =
        std::array::from_fn(|_| None);
    let mut scratch_elf_cell_count = 0;
    for node in closure.nodes() {
        if let Some(DemandNodeMetadata::ScratchElf(cell)) = catalogue.get(&node.node()) {
            if !scratch_elf_cells[..scratch_elf_cell_count]
                .iter()
                .any(|existing| existing.as_ref() == Some(cell))
            {
                if scratch_elf_cell_count == 3 {
                    return Err(DemandProvenanceError::TooManyScratchElfCells);
                }
                scratch_elf_cells[scratch_elf_cell_count] = Some(cell.dupe());
                scratch_elf_cell_count += 1;
            }
        }
        nodes.insert(node.node(), node);
        if let Some(DemandNodeMetadata::Repository(request)) = catalogue.get(&node.node()) {
            match requests.get(&request.id) {
                Some(existing) if existing != request => {
                    return Err(DemandProvenanceError::RepositoryRequestConflict {
                        id: request.id.clone(),
                    });
                }
                Some(_) => {}
                None => {
                    requests.insert(request.id.clone(), request.dupe());
                }
            }
        }
        if let Some(DemandNodeMetadata::Download(request)) = catalogue.get(&node.node()) {
            let owner = request.owner().unique_name();
            match downloads.get(owner) {
                Some(existing) if existing != request => {
                    return Err(DemandProvenanceError::DownloadRequestConflict {
                        owner: owner.clone(),
                    });
                }
                Some(_) => {}
                None => {
                    downloads.insert(owner.clone(), request.dupe());
                }
            }
        }
    }

    let mut anchors = SmallMap::<DiceNodeId, AnchorSelection>::new();
    let mut unscoped_paths = SmallSet::new();
    let mut visited = SmallSet::new();
    let mut pending = closure
        .roots()
        .iter()
        .rev()
        .map(|node| (*node, None))
        .collect::<Vec<_>>();
    while let Some((node, inherited_anchor)) = pending.pop() {
        let metadata = catalogue.get(&node);
        let active_anchor = match metadata {
            Some(DemandNodeMetadata::Source(scope)) => {
                if !anchors.contains_key(&node) {
                    anchors.insert(
                        node,
                        AnchorSelection {
                            scope: scope.clone(),
                            requests: SmallMap::new(),
                            paths: SmallSet::new(),
                        },
                    );
                }
                Some(node)
            }
            _ => inherited_anchor,
        };
        if !visited.insert((node, active_anchor)) {
            continue;
        }
        match metadata {
            Some(DemandNodeMetadata::Path(path)) => match active_anchor {
                Some(anchor) => {
                    anchors
                        .get_mut(&anchor)
                        .expect("active source anchor was inserted")
                        .paths
                        .insert(path.clone());
                }
                None => {
                    unscoped_paths.insert(path.clone());
                }
            },
            Some(DemandNodeMetadata::Repository(request)) => {
                if let Some(anchor) = active_anchor {
                    let anchor = anchors
                        .get_mut(&anchor)
                        .expect("active source anchor was inserted");
                    anchor.requests.insert(request.id.clone(), request.dupe());
                }
            }
            Some(DemandNodeMetadata::Source(_))
            | Some(DemandNodeMetadata::Download(_))
            | Some(DemandNodeMetadata::ScratchElf(_))
            | None => {}
        }
        let closure_node = nodes
            .get(&node)
            .ok_or(DemandProvenanceError::ClosureNodeMissing { node })?;
        for dependency in closure_node.dependencies().iter().rev() {
            pending.push((*dependency, active_anchor));
        }
    }

    let mut scopes = SmallMap::<
        (RepositorySourceScope, RepositoryMaterializationRequestId),
        ScopeSelection,
    >::new();
    for (node, anchor) in anchors {
        if anchor.paths.is_empty() {
            continue;
        }
        let mut requests = anchor.requests.into_iter();
        let Some((_, request)) = requests.next() else {
            return Err(DemandProvenanceError::SourceRequestMissing {
                node,
                scope: anchor.scope,
            });
        };
        if requests.next().is_some() {
            return Err(DemandProvenanceError::SourceRequestConflict {
                node,
                scope: anchor.scope,
            });
        }
        if request.id.workspace != anchor.scope.workspace {
            return Err(DemandProvenanceError::SourceWorkspaceMismatch {
                node,
                scope: anchor.scope,
                request_workspace: request.id.workspace.dupe(),
            });
        }
        // Distinct canonical requests may share a module's source scope. The
        // global request map above already rejects one ID with differing specs.
        let scope_request = (anchor.scope, request.id.clone());
        match scopes.get_mut(&scope_request) {
            Some(existing) => existing.paths.extend(anchor.paths),
            None => {
                scopes.insert(
                    scope_request,
                    ScopeSelection {
                        request,
                        paths: anchor.paths,
                    },
                );
            }
        }
    }

    let mut repository_requests = requests.into_values().collect::<Vec<_>>();
    repository_requests.sort_by(|left, right| {
        left.id
            .workspace
            .cmp(&right.id.workspace)
            .then_with(|| left.id.canonical_repo.cmp(&right.id.canonical_repo))
    });
    let mut repository_validations = scopes
        .into_iter()
        .map(|((scope, _), selection)| {
            let mut paths = selection.paths.into_iter().collect::<Vec<_>>();
            paths.sort_unstable();
            paths.dedup();
            SelectedRepositoryValidation {
                scope,
                request: selection.request,
                paths: paths.into(),
            }
        })
        .collect::<Vec<_>>();
    repository_validations.sort_by(|left, right| {
        left.scope
            .workspace
            .cmp(&right.scope.workspace)
            .then_with(|| left.scope.module_name.cmp(&right.scope.module_name))
            .then_with(|| {
                left.request
                    .id
                    .canonical_repo
                    .cmp(&right.request.id.canonical_repo)
            })
    });
    let mut unscoped_paths = unscoped_paths.into_iter().collect::<Vec<_>>();
    unscoped_paths.sort_unstable();
    unscoped_paths.dedup();
    let mut download_requests = downloads.into_values().collect::<Vec<_>>();
    download_requests.sort_by(|left, right| {
        left.workspace()
            .cmp(right.workspace())
            .then_with(|| left.owner().unique_name().cmp(right.owner().unique_name()))
    });
    Ok(SelectedWorkspaceDemands {
        repository_requests: repository_requests.into(),
        repository_validations: repository_validations.into(),
        unscoped_paths: unscoped_paths.into(),
        command_paths: Arc::from([]),
        download_requests: download_requests.into(),
        scratch_elf_cells,
        scratch_elf_cell_count,
    })
}

#[cfg(test)]
mod tests {
    mod source_image_tests {
        include!("demands_source_image_tests.rs");
    }
    use std::fmt;
    use std::hash::Hash;
    use std::hash::Hasher;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    use allocative::Allocative;
    use async_trait::async_trait;
    use compact_str::CompactString;
    use dice::CancellationContext;
    use dice::DetectCycles;
    use dice::Dice;
    use dice::DiceComputations;
    use dice::DynKey;
    use dice::Key;
    use dice::UserComputationData;
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::RepositoryMaterializationKind;
    use slug_bzlmod_v2::RepositoryMaterializationRequest;
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::source_preparation::RepositorySourceScope;
    use slug_events_v2::CaptureEvaluationEvents;
    use slug_events_v2::EvaluationEvent;
    use slug_events_v2::EventBatch;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::CanonicalRepoName;
    use slug_workspace_v2::NormalizedAbsolutePath;
    use slug_workspace_v2::PathObservationDemand;
    use slug_workspace_v2::PathObservationNamespace;
    use slug_workspace_v2::PathObservationOperation;
    use tokio::sync::Notify;

    use super::DemandProvenanceError;
    use super::SelectedWorkspaceDemands;
    use super::WorkspaceDemandOwner;
    use crate::runtime::events::CommandEffectError;
    use crate::runtime::events::CommandEffectOwner;

    #[derive(Clone, Debug, Allocative)]
    enum TestDescriptor {
        None,
        Path(PathObservationDemand),
        Request(Arc<RepositoryMaterializationRequest>),
        Scope(RepositorySourceScope),
    }

    #[derive(Clone, Debug, Allocative)]
    struct DemandTestKey {
        id: u64,
        descriptor: TestDescriptor,
        dependencies: Arc<[DemandTestKey]>,
        event: Option<&'static str>,
        #[allocative(skip)]
        probes: Option<Arc<AtomicUsize>>,
        #[allocative(skip)]
        gate: Option<Arc<TestGate>>,
    }

    #[derive(Debug)]
    struct TestGate {
        entered: Notify,
        release: Notify,
    }

    impl PartialEq for DemandTestKey {
        fn eq(&self, other: &Self) -> bool {
            self.id == other.id
        }
    }

    impl Eq for DemandTestKey {}

    impl Hash for DemandTestKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.id.hash(state);
        }
    }

    impl fmt::Display for DemandTestKey {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "demand-test-{}", self.id)
        }
    }

    #[async_trait]
    impl Key for DemandTestKey {
        type Value = ();

        async fn compute(
            &self,
            ctx: &mut DiceComputations,
            _cancellations: &CancellationContext,
        ) -> Self::Value {
            if let Some(gate) = &self.gate {
                gate.entered.notify_one();
                gate.release.notified().await;
            }
            for dependency in self.dependencies.iter() {
                ctx.compute(dependency).await.unwrap();
            }
            if let Some(event) = self.event {
                ctx.store_evaluation_data(batch(event)).unwrap();
            }
        }

        fn equality(_left: &Self::Value, _right: &Self::Value) -> bool {
            true
        }

        fn provide<'a>(&'a self, demand: &mut dice::Demand<'a>) {
            match &self.descriptor {
                TestDescriptor::None => {}
                TestDescriptor::Path(path) => {
                    demand.provide_value_with(|| {
                        if let Some(probes) = &self.probes {
                            probes.fetch_add(1, Ordering::Relaxed);
                        }
                        path.clone()
                    });
                }
                TestDescriptor::Request(request) => {
                    demand.provide_value_with(|| {
                        if let Some(probes) = &self.probes {
                            probes.fetch_add(1, Ordering::Relaxed);
                        }
                        request.clone()
                    });
                }
                TestDescriptor::Scope(scope) => {
                    demand.provide_value_with(|| {
                        if let Some(probes) = &self.probes {
                            probes.fetch_add(1, Ordering::Relaxed);
                        }
                        scope.clone()
                    });
                }
            }
        }
    }

    fn key(id: u64, descriptor: TestDescriptor, dependencies: Vec<DemandTestKey>) -> DemandTestKey {
        DemandTestKey {
            id,
            descriptor,
            dependencies: dependencies.into(),
            event: None,
            probes: None,
            gate: None,
        }
    }

    fn instrumented_key(
        id: u64,
        descriptor: TestDescriptor,
        dependencies: Vec<DemandTestKey>,
        event: Option<&'static str>,
        probes: Option<Arc<AtomicUsize>>,
        gate: Option<Arc<TestGate>>,
    ) -> DemandTestKey {
        DemandTestKey {
            id,
            descriptor,
            dependencies: dependencies.into(),
            event,
            probes,
            gate,
        }
    }

    fn plain(id: u64, dependencies: Vec<DemandTestKey>) -> DemandTestKey {
        key(id, TestDescriptor::None, dependencies)
    }

    fn path(value: &str) -> PathObservationDemand {
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(value).unwrap(),
            PathObservationOperation::FileBytes,
        )
    }

    fn scope(module_name: &str) -> RepositorySourceScope {
        RepositorySourceScope {
            workspace: NormalizedAbsolutePath::new("/workspace").unwrap(),
            module_name: module_name.into(),
        }
    }

    fn request(repo: &str, rule_name: &str) -> Arc<RepositoryMaterializationRequest> {
        Arc::new(RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: NormalizedAbsolutePath::new("/workspace").unwrap(),
                canonical_repo: CanonicalRepoName::new(repo).unwrap(),
            },
            repo_spec: RepoSpec {
                rule_id: RepoRuleId {
                    bzl_file: CanonicalLabel::parse(
                        "@@bazel_tools//tools/build_defs/repo:http.bzl",
                    )
                    .unwrap(),
                    rule_name: rule_name.into(),
                },
                attributes: Arc::default(),
            },
            kind: RepositoryMaterializationKind::Immutable,
        })
    }

    fn batch(text: &str) -> EventBatch {
        EventBatch::from_events([EvaluationEvent::StarlarkPrint {
            location: slug_events_v2::StarlarkSourceLocation::new(Arc::from("synthetic.bzl"), 1, 6),
            text: CompactString::new(text),
        }])
    }

    fn demand_owner(dice: &Arc<Dice>) -> Arc<WorkspaceDemandOwner> {
        WorkspaceDemandOwner::new(dice, NormalizedAbsolutePath::new("/workspace").unwrap())
    }

    async fn selected(
        dice: &Arc<Dice>,
        owner: &Arc<WorkspaceDemandOwner>,
        root: &DemandTestKey,
    ) -> Result<SelectedWorkspaceDemands, CommandEffectError> {
        let effects = CommandEffectOwner::new();
        let attempt = effects.begin_attempt()?;
        let mut data = UserComputationData::default();
        owner.install(dice, &mut data, Some(attempt.clone()))?;
        let mut transaction = dice.updater_with_data(data).commit().await;
        transaction
            .compute(root)
            .await
            .expect("synthetic demand graph computes");
        let sealed = attempt.seal_terminal()?;
        Ok(sealed.select(&transaction).await?.demands().clone())
    }

    fn paths(selected: &SelectedWorkspaceDemands, module: &str) -> Vec<PathObservationDemand> {
        selected
            .repository_validations()
            .iter()
            .find(|validation| validation.scope().module_name == module)
            .expect("selected repository validation")
            .paths()
            .to_vec()
    }

    #[tokio::test]
    async fn catalogue_records_evaluated_and_reused_metadata_and_latches_conflicts()
    -> anyhow::Result<()> {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let expected = path("/shared");
        let root = key(1, TestDescriptor::Path(expected.clone()), Vec::new());

        let evaluated_owner = demand_owner(&dice);
        assert_eq!(
            selected(&dice, &evaluated_owner, &root)
                .await?
                .unscoped_paths(),
            &[expected.clone()]
        );

        let reused_owner = demand_owner(&dice);
        assert_eq!(
            selected(&dice, &reused_owner, &root)
                .await?
                .unscoped_paths(),
            &[expected]
        );

        let node = reused_owner.only_catalogued_node();
        let conflicting =
            DynKey::from_key(key(1, TestDescriptor::Path(path("/other")), Vec::new()));
        reused_owner.record_key(node, &conflicting);
        assert_eq!(
            selected(&dice, &reused_owner, &root).await,
            Err(CommandEffectError::Demand(
                DemandProvenanceError::ConflictingNodeMetadata { node }
            ))
        );
        Ok(())
    }

    #[test]
    fn foreign_and_expired_demand_owner_installs_are_atomic_and_do_not_reserve_attempts() {
        let first_dice = Dice::builder().build(DetectCycles::Enabled);
        let second_dice = Dice::builder().build(DetectCycles::Enabled);
        let first_owner = demand_owner(&first_dice);
        let second_owner = demand_owner(&second_dice);

        let effects = CommandEffectOwner::new();
        let attempt = effects.begin_attempt().unwrap();
        let mut foreign_data = UserComputationData::default();
        assert_eq!(
            first_owner.install(&second_dice, &mut foreign_data, Some(attempt.clone())),
            Err(CommandEffectError::ForeignDemandOwner)
        );
        assert!(foreign_data.activation_tracker.is_none());
        assert!(foreign_data.data.get::<CaptureEvaluationEvents>().is_err());
        let mut recovered_data = UserComputationData::default();
        second_owner
            .install(&second_dice, &mut recovered_data, Some(attempt.clone()))
            .unwrap();
        assert!(recovered_data.activation_tracker.is_some());
        assert!(recovered_data.data.get::<CaptureEvaluationEvents>().is_ok());
        attempt.finish_suppressed().unwrap();

        let expired_owner = {
            let expired_dice = Dice::builder().build(DetectCycles::Enabled);
            demand_owner(&expired_dice)
        };
        let effects = CommandEffectOwner::new();
        let attempt = effects.begin_attempt().unwrap();
        let mut expired_data = UserComputationData::default();
        assert_eq!(
            expired_owner.install(&second_dice, &mut expired_data, Some(attempt.clone())),
            Err(CommandEffectError::ForeignDemandOwner)
        );
        assert!(expired_data.activation_tracker.is_none());
        assert!(expired_data.data.get::<CaptureEvaluationEvents>().is_err());
        let mut recovered_data = UserComputationData::default();
        second_owner
            .install(&second_dice, &mut recovered_data, Some(attempt.clone()))
            .unwrap();
        assert!(recovered_data.activation_tracker.is_some());
        assert!(recovered_data.data.get::<CaptureEvaluationEvents>().is_ok());
        attempt.finish_suppressed().unwrap();
    }

    #[tokio::test]
    async fn retained_owner_selects_untouched_and_late_demands_without_replaying_events()
    -> anyhow::Result<()> {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let owner = demand_owner(&dice);
        let effects = CommandEffectOwner::new();
        let reachable_probes = Arc::new(AtomicUsize::new(0));
        let sibling_probes = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(TestGate {
            entered: Notify::new(),
            release: Notify::new(),
        });
        let reachable = instrumented_key(
            100,
            TestDescriptor::Path(path("/reachable")),
            Vec::new(),
            Some("late-reachable"),
            Some(reachable_probes.clone()),
            Some(gate.clone()),
        );
        let sibling = instrumented_key(
            101,
            TestDescriptor::Path(path("/unreachable")),
            Vec::new(),
            Some("unreachable"),
            Some(sibling_probes.clone()),
            None,
        );
        let parent = instrumented_key(
            102,
            TestDescriptor::None,
            vec![reachable],
            Some("late-parent"),
            None,
            None,
        );

        let abandoned = effects.begin_attempt()?;
        let mut abandoned_data = UserComputationData::default();
        owner.install(&dice, &mut abandoned_data, Some(abandoned.clone()))?;
        let mut abandoned_transaction = dice.updater_with_data(abandoned_data).commit().await;
        abandoned_transaction.compute(&sibling).await?;
        let pending = abandoned_transaction.compute(&parent);
        tokio::pin!(pending);
        tokio::select! {
            result = &mut pending => panic!("gated demand completed before retry seal: {result:?}"),
            () = gate.entered.notified() => {}
        }
        abandoned.seal_retry()?;
        gate.release.notify_one();
        pending.await?;
        assert_eq!(reachable_probes.load(Ordering::Relaxed), 1);
        assert_eq!(sibling_probes.load(Ordering::Relaxed), 1);

        let terminal = effects.begin_attempt()?;
        let mut terminal_data = UserComputationData::default();
        owner.install(&dice, &mut terminal_data, Some(terminal.clone()))?;
        let mut terminal_transaction = dice.updater_with_data(terminal_data).commit().await;
        terminal_transaction.compute(&parent).await?;
        assert_eq!(
            reachable_probes.load(Ordering::Relaxed),
            1,
            "untouched descendant must not need a later rich callback"
        );
        let sealed = terminal.seal_terminal()?;
        let selected = sealed.select(&terminal_transaction).await?;

        assert_eq!(selected.demands().unscoped_paths(), &[path("/reachable")]);
        let events = selected
            .events()
            .batches()
            .iter()
            .flat_map(EventBatch::events)
            .map(|event| match event {
                EvaluationEvent::StarlarkPrint { text, .. } => text.as_str(),
                EvaluationEvent::Diagnostic { .. } => {
                    unreachable!("diagnostic events are not produced by this packet")
                }
                EvaluationEvent::RepositoryExecuteOutput { .. } => {
                    unreachable!("process output is not produced by this fixture")
                }
            })
            .collect::<Vec<_>>();
        assert!(events.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn terminal_selection_uses_the_exact_owner_bound_at_install() -> anyhow::Result<()> {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let owner = demand_owner(&dice);
        let effects = CommandEffectOwner::new();
        let attempt = effects.begin_attempt()?;
        let mut data = UserComputationData::default();
        owner.install(&dice, &mut data, Some(attempt.clone()))?;
        let mut transaction = dice.updater_with_data(data).commit().await;
        transaction
            .compute(&key(
                200,
                TestDescriptor::Path(path("/selected")),
                Vec::new(),
            ))
            .await?;
        let sealed = attempt.seal_terminal()?;
        assert_eq!(
            sealed
                .select(&transaction)
                .await?
                .demands()
                .unscoped_paths(),
            &[path("/selected")]
        );
        Ok(())
    }

    #[tokio::test]
    async fn semantic_selector_tracks_nested_equal_shared_and_unscoped_reachability()
    -> anyhow::Result<()> {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let owner = demand_owner(&dice);
        let request_a = request("a+", "http_archive");
        let request_b = request("b+", "http_archive");
        let shared = key(1, TestDescriptor::Path(path("/shared")), Vec::new());
        let path_a = key(2, TestDescriptor::Path(path("/a")), Vec::new());
        let path_b = key(3, TestDescriptor::Path(path("/b")), Vec::new());
        let request_a_key = key(4, TestDescriptor::Request(request_a.clone()), Vec::new());
        let request_b_key = key(5, TestDescriptor::Request(request_b.clone()), Vec::new());
        let source_b = key(
            6,
            TestDescriptor::Scope(scope("b")),
            vec![request_b_key, path_b, shared.clone()],
        );
        let source_a = key(
            7,
            TestDescriptor::Scope(scope("a")),
            vec![request_a_key.clone(), path_a, shared.clone(), source_b],
        );
        let equal_source_a = key(
            8,
            TestDescriptor::Scope(scope("a")),
            vec![request_a_key, shared.clone()],
        );
        let request_pathless = request("pathless+", "http_archive");
        let pathless = key(
            9,
            TestDescriptor::Scope(scope("pathless")),
            vec![key(
                10,
                TestDescriptor::Request(request_pathless.clone()),
                Vec::new(),
            )],
        );
        let root = plain(11, vec![shared, source_a, equal_source_a, pathless]);

        let selected = selected(&dice, &owner, &root).await?;

        assert_eq!(
            selected.repository_requests(),
            &[
                request_a.clone(),
                request_b.clone(),
                request_pathless.clone()
            ]
        );
        assert_eq!(paths(&selected, "a"), [path("/a"), path("/shared")]);
        assert_eq!(paths(&selected, "b"), [path("/b"), path("/shared")]);
        assert_eq!(selected.unscoped_paths(), &[path("/shared")]);
        assert!(
            selected
                .repository_validations()
                .iter()
                .all(|validation| validation.scope().module_name != "pathless")
        );
        assert_eq!(
            selected
                .repository_validations()
                .iter()
                .find(|validation| validation.scope().module_name == "a")
                .unwrap()
                .request(),
            &request_a
        );
        Ok(())
    }

    #[tokio::test]
    async fn equal_source_scopes_keep_distinct_exact_requests_and_paths_across_reselection()
    -> anyhow::Result<()> {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let owner = demand_owner(&dice);
        let request_a = request("a+", "http_archive");
        let request_b = request("b+", "http_archive");
        let shared = key(1, TestDescriptor::Path(path("/shared")), Vec::new());
        let request_a_key = key(2, TestDescriptor::Request(request_a.clone()), Vec::new());
        let request_b_key = key(3, TestDescriptor::Request(request_b.clone()), Vec::new());
        let source_a = key(
            4,
            TestDescriptor::Scope(scope("same_module")),
            vec![
                request_a_key.clone(),
                key(5, TestDescriptor::Path(path("/a")), Vec::new()),
                shared.clone(),
            ],
        );
        let another_source_a = key(
            6,
            TestDescriptor::Scope(scope("same_module")),
            vec![
                request_a_key,
                key(7, TestDescriptor::Path(path("/a-extra")), Vec::new()),
                shared.clone(),
            ],
        );
        let source_b = key(
            8,
            TestDescriptor::Scope(scope("same_module")),
            vec![
                request_b_key,
                key(9, TestDescriptor::Path(path("/b")), Vec::new()),
                shared.clone(),
            ],
        );
        // Visit b first: canonical request ID, not encounter order, determines
        // validation order after equal source scopes have been separated.
        let root = plain(
            10,
            vec![source_b.clone(), another_source_a.clone(), source_a.clone()],
        );
        let first = selected(&dice, &owner, &root).await?;
        assert_eq!(
            first.repository_requests(),
            &[request_a.clone(), request_b.clone()]
        );
        let validations = first.repository_validations();
        assert_eq!(validations.len(), 2);
        assert_eq!(validations[0].scope(), &scope("same_module"));
        assert_eq!(validations[1].scope(), &scope("same_module"));
        assert!(Arc::ptr_eq(validations[0].request(), &request_a));
        assert!(Arc::ptr_eq(validations[1].request(), &request_b));
        assert_eq!(
            validations[0].paths(),
            &[path("/a"), path("/a-extra"), path("/shared")]
        );
        assert_eq!(validations[1].paths(), &[path("/b"), path("/shared")]);
        assert!(first.unscoped_paths().is_empty());
        assert_eq!(selected(&dice, &owner, &root).await?, first);

        let reordered = plain(11, vec![source_a.clone(), another_source_a, source_b]);
        assert_eq!(selected(&dice, &owner, &reordered).await?, first);
        // Selecting one previously visited anchor cannot borrow either the
        // other canonical request or its separately owned paths from catalogue.
        let isolated = selected(&dice, &owner, &source_a).await?;
        assert_eq!(isolated.repository_requests(), &[request_a]);
        assert_eq!(isolated.repository_validations().len(), 1);
        assert_eq!(
            isolated.repository_validations()[0].paths(),
            &[path("/a"), path("/shared")]
        );
        assert_eq!(selected(&dice, &owner, &root).await?, first);
        Ok(())
    }

    #[tokio::test]
    async fn selector_rejects_request_identity_and_source_scope_conflicts() -> anyhow::Result<()> {
        let request_a = request("a+", "http_archive");
        let conflicting_a = request("a+", "git_repository");
        let request_b = request("b+", "http_archive");

        let dice = Dice::builder().build(DetectCycles::Enabled);
        let owner = demand_owner(&dice);
        let root = plain(
            3,
            vec![
                key(1, TestDescriptor::Request(request_a.clone()), Vec::new()),
                key(
                    2,
                    TestDescriptor::Request(conflicting_a.clone()),
                    Vec::new(),
                ),
            ],
        );
        assert_eq!(
            selected(&dice, &owner, &root).await,
            Err(CommandEffectError::Demand(
                DemandProvenanceError::RepositoryRequestConflict {
                    id: request_a.id.clone()
                }
            ))
        );

        let dice = Dice::builder().build(DetectCycles::Enabled);
        let owner = demand_owner(&dice);
        let missing = key(
            2,
            TestDescriptor::Scope(scope("missing")),
            vec![key(1, TestDescriptor::Path(path("/missing")), Vec::new())],
        );
        assert!(matches!(
            selected(&dice, &owner, &missing).await,
            Err(CommandEffectError::Demand(
                DemandProvenanceError::SourceRequestMissing {
                    scope: actual_scope,
                    ..
                }
            )) if actual_scope == scope("missing")
        ));

        let dice = Dice::builder().build(DetectCycles::Enabled);
        let owner = demand_owner(&dice);
        let conflicting = key(
            4,
            TestDescriptor::Scope(scope("conflicting")),
            vec![
                key(1, TestDescriptor::Request(request_a), Vec::new()),
                key(2, TestDescriptor::Request(request_b), Vec::new()),
                key(3, TestDescriptor::Path(path("/conflicting")), Vec::new()),
            ],
        );
        assert!(matches!(
            selected(&dice, &owner, &conflicting).await,
            Err(CommandEffectError::Demand(
                DemandProvenanceError::SourceRequestConflict {
                    scope: actual_scope,
                    ..
                }
            )) if actual_scope == scope("conflicting")
        ));
        Ok(())
    }

    #[tokio::test]
    async fn nested_equal_scope_anchor_cannot_borrow_its_outer_request() -> anyhow::Result<()> {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let owner = demand_owner(&dice);
        let nested = key(
            3,
            TestDescriptor::Scope(scope("equal")),
            vec![key(2, TestDescriptor::Path(path("/nested")), Vec::new())],
        );
        let outer = key(
            5,
            TestDescriptor::Scope(scope("equal")),
            vec![
                key(
                    1,
                    TestDescriptor::Request(request("equal+", "http_archive")),
                    Vec::new(),
                ),
                key(4, TestDescriptor::Path(path("/outer")), Vec::new()),
                nested,
            ],
        );

        assert!(matches!(
            selected(&dice, &owner, &outer).await,
            Err(CommandEffectError::Demand(
                DemandProvenanceError::SourceRequestMissing {
                    scope: actual_scope,
                    ..
                }
            )) if actual_scope == scope("equal")
        ));
        Ok(())
    }
}
