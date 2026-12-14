//! Inactive command-owned installation and assembly of a certified runtime.
use std::ffi::CStr;
use std::ffi::CString;
use std::os::fd::AsFd;
use std::os::fd::BorrowedFd;
use std::sync::Mutex;

use dupe::Dupe;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_bzlmod_v2::SelectedScratchProcessCall;
use slug_bzlmod_v2::SelectedScratchProcessResult;
use slug_bzlmod_v2::SelectedScratchResources;
use slug_bzlmod_v2::SelectedToolRole;
use slug_loading_v2::GuestNamespaceBinding;
use slug_loading_v2::GuestNamespaceNodeKind;
use slug_loading_v2::GuestNamespaceOperation;
use slug_loading_v2::ObservedGuestNamespaceFacts;
use slug_loading_v2::ObservedSelectedExtensionScratchPrefix;
use slug_loading_v2::ObservedSelectedToolSource;
use slug_loading_v2::SelectedExtensionProcessInput;
use slug_workspace_v2::ElfMetadataOutcome;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::super::process_owner::ProcessLaunch;
use super::super::process_owner::ReapedCapture;
use super::super::progress::command::RepositoryWorkspaceRetirementGuard;
use super::batch::MountedToolViews;
use super::batch::NativeViewBatch;
use super::batch::RestoredProcessViews;
use super::domain::NativeMountDomain;
use super::launch::attest_successor;
use super::launch::attest_successor_mount;
use super::resources::SelectedLayerRole;
use super::selected_scratch_volume::ScratchAdmission;
use super::selected_scratch_volume::ScratchTree;
use super::selected_scratch_volume::SelectedScratchVolume;
use super::*;
use crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease;
use crate::runtime::repository_process_wire::RunMode;
use crate::runtime::repository_process_wire::SELECTED_RUNTIME_QUOTA;
use crate::runtime::repository_process_wire::SELECTED_RUNTIME_ROOT;

#[path = "selected_runtime_open.rs"]
mod read_open;
pub(in crate::runtime) use read_open::OPEN_PATH_BYTES;
pub(in crate::runtime) use read_open::OpenChannel;
pub(in crate::runtime) use read_open::OpenError;
pub(in crate::runtime) use read_open::OpenResult;
pub(in crate::runtime) use read_open::PathUse;
pub(in crate::runtime) use read_open::SealedPath;
pub(in crate::runtime) use read_open::read_sealed_link;

pub(in crate::runtime) const THP_SETTING_PATH: &CStr =
    c"/sys/kernel/mm/transparent_hugepage/enabled";

/// The retained facts travel with the installed image. Scratch writes live
/// in the separately owned scratch volume.
#[allow(dead_code)]
pub(in crate::runtime) struct SelectedRuntimeVolume {
    facts: ObservedGuestNamespaceFacts,
    lower_facts: Option<ObservedGuestNamespaceFacts>,
    volume: Volume,
}

#[derive(Debug)]
struct Root {
    file: File,
    mount: AttachedMountClone,
}

struct Volume {
    archive_lower_usage: Option<quota::QuotaFacts>,
    root: Root,
    scratch: Option<SelectedScratchVolume>,
    lower: Option<SealedLower>,
    scope: Arc<SourceServiceScope>,
    credit: Arc<resources::ResourceCredit>,
    retirement: RepositoryWorkspaceRetirementGuard,
    capture: Option<ReapedCapture>,
    post_scratch: Option<ScratchTree>,
    restored_views: Option<RestoredProcessViews>,
    tool_mounts: Option<MountedToolViews>,
    tool_layout: ToolLayout,
}

struct SealedLower {
    root: Root,
    scope: Arc<SourceServiceScope>,
    _credit: Arc<resources::ResourceCredit>,
    _root_credit: Option<resources::ResourceCredit>,
    _retirement: RepositoryWorkspaceRetirementGuard,
}

struct RuntimeBase {
    layer: SealedLower,
    facts: ObservedGuestNamespaceFacts,
    tool_layout: ToolLayout,
}

/// Only the originating writer retains the detachable base. Replay receipts
/// can outlive it without keeping native retirement open.
#[derive(Default)]
pub(in crate::runtime::repository_physical_root) struct SelectedRuntimeBaseSlot(
    Mutex<Option<(SelectedScratchProcessResult, RuntimeBase)>>,
);

impl SelectedRuntimeBaseSlot {
    fn take(&self) -> Option<(SelectedScratchProcessResult, RuntimeBase)> {
        self.0
            .lock()
            .expect("selected runtime base mutex poisoned")
            .take()
    }

    pub(in crate::runtime::repository_physical_root) fn clear(&self) {
        drop(self.take());
    }

    fn take_for(&self, predecessor: Option<&SelectedScratchProcessResult>) -> Option<RuntimeBase> {
        let retained = self.take();
        retained.and_then(|(result, base)| {
            predecessor
                .is_some_and(|predecessor| predecessor.same_instance(&result))
                .then_some(base)
        })
    }

    fn store(&self, result: &SelectedScratchProcessResult, base: RuntimeBase) {
        let replaced = self
            .0
            .lock()
            .expect("selected runtime base mutex poisoned")
            .replace((result.dupe(), base));
        drop(replaced);
    }
}

type ToolLayout = [Option<u64>; wire::MAX_SELECTED_TOOL_VIEWS];

struct LayeredPlacementAdmission {
    scratch: ScratchAdmission,
    runtime: Arc<resources::ResourceCredit>,
}

impl LayeredPlacementAdmission {
    fn reserve(
        scope: &Arc<SourceServiceScope>,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Self, PhysicalRootError> {
        let scratch = ScratchAdmission::reserve(scope, resources)?;
        let runtime = Arc::new(resources.reserve_optional(
            runtime_control_bytes()?,
            1,
            SELECTED_RUNTIME_QUOTA.0,
        )?);
        Ok(Self { scratch, runtime })
    }
}

fn admit_layered_placement<T>(
    base: Option<T>,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
) -> Result<(Option<T>, Option<LayeredPlacementAdmission>), PhysicalRootError> {
    let Some(base) = base else {
        return Ok((None, None));
    };
    match LayeredPlacementAdmission::reserve(scope, resources) {
        Ok(admission) => Ok((Some(base), Some(admission))),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::BackingBytes | NativeResourceBank::NativeDescriptors,
            ..
        }) => {
            // Retire the optional mount before a full installation can reclaim
            // archive replay. The authenticated current view can seed it alone.
            drop(base);
            Ok((None, None))
        }
        Err(error) => Err(error),
    }
}

pub(in crate::runtime::repository_physical_root) async fn execute_view(
    view: PreparedGuestNamespaceViewLease,
    replay: Option<&SelectedProcessReplay>,
    base_slot: &SelectedRuntimeBaseSlot,
    keep_base: bool,
    inputs: Option<SelectedViewInputs>,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<(SelectedProcessObservation, Option<RestoredProcessViews>), PhysicalRootError> {
    check(scope, active)?;
    check_bank(scope, resources)?;
    if !view.authorizes_command_scope(scope) {
        return Err(PhysicalRootError::Reservation);
    }
    let tool_layout = tool_layout(inputs.as_ref())?;
    let prefix = view.facts().profile().tool_sources().prefix();
    match replay {
        Some(replay) => replay.verify_next(scope, prefix, active)?,
        None if prefix.prefix().process_index() != 0 => return Err(PhysicalRootError::Reservation),
        None => {}
    }
    let base = match base_slot.take_for(prefix.prefix().predecessor()) {
        Some(base)
            if base.tool_layout == tool_layout
                && view.extends_runtime(&base.facts, &|| check(scope, active).is_ok())? =>
        {
            Some(base)
        }
        _ => None,
    };
    let (base, admission) = admit_layered_placement(base, scope, resources)?;
    let (scratch, runtime) = prepare_placement(
        view,
        base,
        admission,
        inputs.as_ref(),
        scope,
        resources,
        retirement.clone(),
        launcher,
        active,
    )
    .await?;
    let mode = if runtime.volume.lower.is_some() {
        RunMode::ExecuteSelectedLayeredWorkspace
    } else if keep_base {
        RunMode::ExecuteSelectedWorkspaceWithBase
    } else {
        RunMode::ExecuteSelectedWorkspace
    };
    let mut attached = attach(
        mode, scratch, runtime, inputs, scope, resources, retirement, launcher, active,
    )
    .await?;
    let restored = attached.take_restored_views();
    let result =
        attached.into_process_observation(scope, active, keep_base.then_some(base_slot))?;
    Ok((result, restored))
}

pub(in crate::runtime::repository_physical_root) async fn install(
    scratch: &SelectedScratchVolume,
    view: PreparedGuestNamespaceViewLease,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<SelectedRuntimeVolume, PhysicalRootError> {
    install_with_base(
        scratch,
        view,
        None,
        None,
        &[],
        scope,
        resources,
        retirement,
        launcher,
        active,
    )
    .await
}

async fn install_with_base(
    scratch: &SelectedScratchVolume,
    view: PreparedGuestNamespaceViewLease,
    base: Option<RuntimeBase>,
    admission: Option<Arc<resources::ResourceCredit>>,
    native_roots: &[&Path],
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<SelectedRuntimeVolume, PhysicalRootError> {
    check(scope, active)?;
    check_bank(scope, resources)?;
    if !view.authorizes_command_scope(scope)
        || view
            .facts()
            .profile()
            .requests()
            .policy()
            .workspace()
            .normalized_ref()
            != scope.workspace()
    {
        return Err(PhysicalRootError::Reservation);
    }
    // Dedicated process observations cannot collide with catalogue paths.
    // A declared proc descendant would also create /proc.
    for path in ["/proc", "/dev/null", THP_SETTING_PATH.to_str().unwrap()] {
        if !matches!(
            view.facts().lookup(path, GuestNamespaceOperation::Lstat),
            Err(slug_loading_v2::GuestLookupError::Unowned)
        ) {
            return Err(PhysicalRootError::Mode);
        }
    }
    let namespace =
        scratch.runtime_namespace(view.facts().profile().tool_sources().prefix(), scope)?;
    let volume = seal_layer_admitted(
        namespace,
        if base.is_some() {
            SelectedLayerRole::RuntimeDelta
        } else {
            SelectedLayerRole::FullRuntime
        },
        scope,
        resources,
        retirement.clone(),
        launcher,
        active,
        admission,
        |seed| {
            view.seed_runtime(
                seed.root,
                scope,
                base.as_ref().map(|base| &base.facts),
                native_roots,
                &|| check(scope, active).is_ok(),
            )
        },
    )
    .await?;
    let (volume, lower_facts) = match base {
        Some(base) => (
            compose_layers(
                base.layer, volume, scope, resources, retirement, launcher, active,
            )
            .await?,
            Some(base.facts),
        ),
        None => (volume, None),
    };
    Ok(SelectedRuntimeVolume {
        volume,
        facts: view.facts().clone(),
        lower_facts,
    })
}

async fn seal_layer(
    namespace: impl AsFd,
    role: SelectedLayerRole,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
    seed: impl FnOnce(&LayerSeedIo<'_>) -> Result<(), PhysicalRootError>,
) -> Result<Volume, PhysicalRootError> {
    seal_layer_admitted(
        namespace, role, scope, resources, retirement, launcher, active, None, seed,
    )
    .await
}

fn runtime_control_bytes() -> Result<usize, PhysicalRootError> {
    add(
        std::mem::size_of::<Setup>() + SELECTED_RUNTIME_ROOT.len(),
        arc_bytes::<resources::ResourceCredit>()?,
    )
}

async fn seal_layer_admitted(
    namespace: impl AsFd,
    role: SelectedLayerRole,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
    admission: Option<Arc<resources::ResourceCredit>>,
    seed: impl FnOnce(&LayerSeedIo<'_>) -> Result<(), PhysicalRootError>,
) -> Result<Volume, PhysicalRootError> {
    let namespace = PinnedNamespace::new(namespace, resources)?;
    let display =
        NormalizedAbsolutePath::new(SELECTED_RUNTIME_ROOT).expect("fixed selected runtime root");
    // The next root returned while the previous root is held is covered by
    // the runner's temporary descriptor allowance. Both share this backing.
    let credit = match admission {
        Some(credit) if role == SelectedLayerRole::RuntimeDelta => credit,
        Some(_) => return Err(PhysicalRootError::Reservation),
        None => Arc::new(resources.reserve_selected_layer(
            runtime_control_bytes()?,
            1,
            SELECTED_RUNTIME_QUOTA.0,
            role,
        )?),
    };
    let setup = Setup {
        archive_lower_before: None,
        mode: RunMode::InitializeSelectedRuntime,
        prior: None,
        initial_namespace: Some(namespace),
        candidate: None,
        scratch: None,
        lower: None,
        received_base: false,
        views: None,
        tool_mounts: None,
        tool_layout: Default::default(),
        overlays: Vec::new(),
        interpreters: None,
        _plan_paths_credit: None,
        display: display.clone(),
        scope: scope.clone(),
        resources: resources.clone(),
        retirement: retirement.clone(),
        guard: retirement.worker_guard(),
        credit,
    };
    let volume = process_owner::run(setup, launcher.platform()?, active).await?;
    {
        let io = LayerSeedIo::admit(&volume.root.file, resources, scope, role)?;
        seed(&io)?;
    }
    let compact_archive_lower = role == SelectedLayerRole::ProjectedArchiveLower;
    let archive_lower_before = compact_archive_lower
        .then(|| quota::facts_for_quota(&volume.root.file, SELECTED_RUNTIME_QUOTA))
        .transpose()?;
    let setup = Setup {
        archive_lower_before,
        mode: if compact_archive_lower {
            RunMode::FinalizeProjectedArchiveLower
        } else {
            RunMode::FinalizeSelectedRuntime
        },
        prior: Some(volume.root),
        initial_namespace: None,
        candidate: None,
        scratch: None,
        lower: None,
        received_base: false,
        views: None,
        tool_mounts: None,
        tool_layout: Default::default(),
        overlays: Vec::new(),
        interpreters: None,
        _plan_paths_credit: None,
        display,
        scope: scope.clone(),
        resources: resources.clone(),
        retirement,
        guard: volume.retirement,
        credit: volume.credit,
    };
    process_owner::run(setup, launcher.platform()?, active).await
}

async fn compose_layers(
    base: SealedLower,
    delta: Volume,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<Volume, PhysicalRootError> {
    check(scope, active)?;
    check_bank(scope, resources)?;
    require_selected_scope(&base.scope, scope, active)?;
    require_selected_scope(&delta.scope, scope, active)?;
    if delta.scratch.is_some()
        || delta.lower.is_some()
        || base.root.mount.namespace != delta.root.mount.namespace
        || !Arc::ptr_eq(resources, &base.root.mount.resources)
        || !Arc::ptr_eq(resources, &delta.root.mount.resources)
    {
        return Err(PhysicalRootError::Reservation);
    }
    let setup = Setup {
        archive_lower_before: None,
        mode: RunMode::ComposeSelectedRuntime,
        prior: Some(delta.root),
        initial_namespace: None,
        candidate: None,
        scratch: None,
        lower: Some(base),
        received_base: false,
        views: None,
        tool_mounts: None,
        tool_layout: Default::default(),
        overlays: Vec::new(),
        interpreters: None,
        _plan_paths_credit: None,
        display: NormalizedAbsolutePath::new(SELECTED_RUNTIME_ROOT)
            .expect("fixed selected runtime root"),
        scope: scope.clone(),
        resources: resources.clone(),
        retirement,
        guard: delta.retirement,
        credit: delta.credit,
    };
    process_owner::run(setup, launcher.platform()?, active).await
}

impl SelectedRuntimeVolume {
    #[cfg(test)]
    pub(in crate::runtime) fn root_for_test(&self) -> &File {
        &self.volume.root.file
    }

    #[cfg(test)]
    pub(in crate::runtime) fn mount_for_test(&self) -> &File {
        &self.volume.root.mount.token
    }
}

/// The same linear mount owner retains both backings through the paired lease.
#[allow(dead_code)]// Kept private until execution and output capture qualify.
pub(in crate::runtime) struct SelectedWorkspace {
    volume: Volume,
    _facts: ObservedGuestNamespaceFacts,
    _scope: Arc<SourceServiceScope>,
    lower_facts: Option<ObservedGuestNamespaceFacts>,
}

/// The command's native evidence travels with the retained result. Only the
/// reaped selected workspace can create this observation.
#[allow(dead_code)]// Sequential Loading injection is inactive.
pub(in crate::runtime) struct SelectedProcessObservation {
    facts: ObservedGuestNamespaceFacts,
    scope: Arc<SourceServiceScope>,
    result: SelectedScratchProcessResult,
}

/// Carries replay authority for its live native scope.
#[allow(dead_code)]
pub(in crate::runtime) struct SelectedProcessReplay {
    scope: Arc<SourceServiceScope>,
    records: slug_loading_v2::SelectedExtensionReplay,
}

#[allow(dead_code)]
impl SelectedProcessReplay {
    /// Bind the command's immutable predecessor receipt to the current writer scope.
    pub(in crate::runtime) fn for_ordinary_checkpoint(
        scope: &Arc<SourceServiceScope>,
        input: &SelectedExtensionProcessInput,
        observed: &ObservedSelectedExtensionScratchPrefix,
        resources: &SelectedScratchResources,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<Self>, PhysicalRootError> {
        check(scope, active)?;
        if scope.command_resources().is_none()
            || observed.prefix().workspace().normalized_ref() != scope.workspace()
        {
            return Err(PhysicalRootError::Reservation);
        }
        let predecessor = input
            .ordinary_predecessor(observed, resources)
            .map_err(|_| PhysicalRootError::Reservation)?;
        let Some(records) = predecessor else {
            check(scope, active)?;
            return Ok(None);
        };
        let replay = Self {
            scope: scope.dupe(),
            records: records.dupe(),
        };
        replay.verify_next(scope, observed, active)?;
        Ok(Some(replay))
    }

    pub(in crate::runtime) fn records(
        &self,
    ) -> Result<&slug_loading_v2::SelectedExtensionReplay, PhysicalRootError> {
        self.scope.check()?;
        Ok(&self.records)
    }

    pub(in crate::runtime) fn command_scope(&self) -> &Arc<SourceServiceScope> {
        &self.scope
    }

    pub(in crate::runtime::repository_physical_root) fn verify_next(
        &self,
        scope: &Arc<SourceServiceScope>,
        prefix: &ObservedSelectedExtensionScratchPrefix,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        require_selected_scope(&self.scope, scope, active)?;
        if prefix.prefix().process_index() != self.records.completed()
            || !prefix
                .prefix()
                .predecessor()
                .is_some_and(|prior| prior.same_instance(self.records.result()))
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
}

#[allow(dead_code)]
impl SelectedProcessObservation {
    pub(in crate::runtime) fn facts(&self) -> &ObservedGuestNamespaceFacts {
        &self.facts
    }

    pub(in crate::runtime) fn result(&self) -> &SelectedScratchProcessResult {
        &self.result
    }

    pub(in crate::runtime) fn check_scope(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        require_selected_scope(&self.scope, scope, active)
    }
    pub(in crate::runtime::repository_physical_root) fn authorize_replay(
        &mut self,
        scope: &Arc<SourceServiceScope>,
        previous: Option<&SelectedProcessReplay>,
        resources: &SelectedScratchResources,
        active: &dyn Fn() -> bool,
    ) -> Result<SelectedProcessReplay, PhysicalRootError> {
        self.check_scope(scope, active)?;
        if let Some(prior) = previous {
            require_selected_scope(&prior.scope, scope, active)?;
        }
        let records = slug_loading_v2::SelectedExtensionReplay::append(
            previous.map(|prior| &prior.records),
            self.facts.dupe(),
            self.result.dupe(),
            resources,
        )
        .map_err(|_| PhysicalRootError::Reservation)?;
        check(scope, active)?;
        Ok(SelectedProcessReplay {
            scope: scope.clone(),
            records,
        })
    }
}

fn require_selected_scope(
    owner: &Arc<SourceServiceScope>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(), PhysicalRootError> {
    crate::runtime::repository_io::source_service::check_identity(Some(owner), Some(scope))?;
    check(scope, active)
}

impl SelectedWorkspace {
    pub(in crate::runtime::repository_physical_root) fn take_restored_views(
        &mut self,
    ) -> Option<RestoredProcessViews> {
        self.volume.restored_views.take()
    }

    pub(in crate::runtime::repository_physical_root) fn into_process_observation(
        mut self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        base_slot: Option<&SelectedRuntimeBaseSlot>,
    ) -> Result<SelectedProcessObservation, PhysicalRootError> {
        require_selected_scope(&self._scope, scope, active)?;
        let capture = self
            .volume
            .capture
            .as_ref()
            .ok_or(PhysicalRootError::Mode)?;
        let tree = self
            .volume
            .post_scratch
            .take()
            .ok_or(PhysicalRootError::Snapshot)?;
        let prefix = self
            ._facts
            .profile()
            .tool_sources()
            .prefix()
            .prefix()
            .dupe();
        let result = tree.into_result(prefix, capture)?;
        let base = match (self.volume.lower.take(), self.lower_facts) {
            (Some(layer), Some(facts)) => Some(RuntimeBase {
                layer,
                facts,
                tool_layout: self.volume.tool_layout,
            }),
            (None, None) => None,
            _ => return Err(PhysicalRootError::Mode),
        };
        check(scope, active)?;
        if let (Some(slot), Some(base)) = (base_slot, base) {
            slot.store(&result, base);
        }
        Ok(SelectedProcessObservation {
            facts: self._facts,
            scope: self._scope,
            result,
        })
    }
}

#[cfg(test)]
impl SelectedWorkspace {
    pub(in crate::runtime) fn mount_for_test(&self) -> &File {
        &self.volume.root.mount.token
    }

    pub(in crate::runtime) fn scratch_for_test(&self) -> &SelectedScratchVolume {
        self.volume.scratch.as_ref().expect("paired scratch owner")
    }
}

pub(in crate::runtime::repository_physical_root) async fn attach(
    mode: RunMode,
    scratch: SelectedScratchVolume,
    runtime: SelectedRuntimeVolume,
    view_inputs: Option<SelectedViewInputs>,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<SelectedWorkspace, PhysicalRootError> {
    if !mode.selected_workspace() {
        return Err(PhysicalRootError::Mode);
    }
    let lower_facts = match mode {
        RunMode::ExecuteSelectedWorkspaceWithBase if runtime.volume.lower.is_none() => {
            Some(runtime.facts.dupe())
        }
        RunMode::ExecuteSelectedLayeredWorkspace if runtime.volume.lower.is_some() => {
            runtime.lower_facts
        }
        RunMode::AttachSelectedWorkspace | RunMode::ExecuteSelectedWorkspace
            if runtime.volume.lower.is_none() =>
        {
            None
        }
        _ => return Err(PhysicalRootError::Mode),
    };
    check(scope, active)?;
    check_bank(scope, resources)?;
    if !Arc::ptr_eq(scope, &runtime.volume.scope) || runtime.volume.scratch.is_some() {
        return Err(PhysicalRootError::Reservation);
    }
    let tools = runtime.facts.profile().tool_sources();
    let owner = scratch.runtime_namespace(tools.prefix(), scope)?;
    if namespace_identity(owner).map_err(PhysicalRootError::mount)?
        != runtime.volume.root.mount.namespace
    {
        return Err(PhysicalRootError::Reservation);
    }
    let tool_layout = tool_layout(view_inputs.as_ref())?;
    let views = view_inputs
        .map(|input| {
            input
                .domain
                .check_clone(&runtime.volume.root.mount, scope, active)
                .map_err(PhysicalRootError::mount)?;
            NativeViewBatch::selected(
                input.pairs,
                mode,
                runtime.volume.root.mount.attached,
                input.domain,
                scope.clone(),
                resources.clone(),
            )
        })
        .transpose()?;
    let program = tools
        .sources()
        .find(|source| source.operand().role == SelectedToolRole::Generator)
        .ok_or(PhysicalRootError::Mode)?;
    if program.label_selection().is_some() {
        check_label_executable(&runtime.facts, program)?;
    }
    let overlay_paths = runtime.facts.nodes().iter().filter(|node| {
        node.read_only() && matches!(node.binding(), GuestNamespaceBinding::ScratchEntry { .. })
    });
    let mut count = 0;
    let mut bytes = 0;
    for node in overlay_paths.clone() {
        if !matches!(node.kind(), GuestNamespaceNodeKind::RegularFile(_))
            || node.mode() & 0o111 == 0
        {
            return Err(PhysicalRootError::Snapshot);
        }
        count += 1;
        if count > wire::MAX_SELECTED_OVERLAYS {
            return Err(PhysicalRootError::Snapshot);
        }
        bytes = add(
            bytes,
            node.path().len() + 1 + std::mem::size_of::<CString>(),
        )?;
    }
    let mut interpreters = [&[][..]; wire::MAX_SELECTED_INTERPRETERS];
    let mut interpreter_count = 0;
    for tool in tools.sources() {
        let ElfMetadataOutcome::Parsed(facts) = tool.metadata().outcome() else {
            return Err(PhysicalRootError::Snapshot);
        };
        let Some(path) = facts.interpreter() else {
            continue;
        };
        if interpreters[..interpreter_count].contains(&path) {
            continue;
        }
        if path.len() >= wire::SELECTED_READ_PATH_BYTES {
            return Err(PhysicalRootError::Snapshot);
        }
        *interpreters
            .get_mut(interpreter_count)
            .ok_or(PhysicalRootError::Snapshot)? = path;
        interpreter_count += 1;
        bytes = add(bytes, path.len() + 1 + std::mem::size_of::<CString>())?;
    }
    let plan_paths_credit = resources.reserve(bytes, 0, 0)?;
    let mut overlays = Vec::new();
    overlays
        .try_reserve_exact(count)
        .map_err(|_| PhysicalRootError::Resource)?;
    for node in overlay_paths {
        overlays.push(CString::new(node.path()).map_err(|_| PhysicalRootError::Snapshot)?);
    }
    let mut paths: Vec<CString> = Vec::new();
    paths
        .try_reserve_exact(interpreter_count)
        .map_err(|_| PhysicalRootError::Resource)?;
    for &path in &interpreters[..interpreter_count] {
        paths.push(CString::new(path).map_err(|_| PhysicalRootError::Snapshot)?);
    }
    let setup = Setup {
        archive_lower_before: None,
        mode,
        prior: Some(runtime.volume.root),
        initial_namespace: None,
        candidate: None,
        scratch: Some(scratch),
        lower: runtime.volume.lower,
        received_base: false,
        views,
        tool_mounts: None,
        tool_layout,
        overlays,
        interpreters: Some(InterpreterChecks {
            paths,
            facts: runtime.facts.clone(),
        }),
        _plan_paths_credit: Some(plan_paths_credit),
        display: NormalizedAbsolutePath::new(SELECTED_RUNTIME_ROOT)
            .expect("fixed selected runtime root"),
        scope: scope.clone(),
        resources: resources.clone(),
        retirement,
        guard: runtime.volume.retirement,
        credit: runtime.volume.credit,
    };
    let volume = process_owner::run(setup, launcher.platform()?, active).await?;
    Ok(SelectedWorkspace {
        volume,
        _facts: runtime.facts,
        _scope: scope.clone(),
        lower_facts,
    })
}

pub(in crate::runtime::repository_physical_root) struct SelectedViewInputs {
    pub(in crate::runtime::repository_physical_root) pairs:
        Vec<(readonly::FinalizedRepositoryView, Arc<NativeReadViewData>)>,
    pub(in crate::runtime::repository_physical_root) domain: Arc<NativeMountDomain>,
    pub(in crate::runtime::repository_physical_root) _credit: resources::ResourceCredit,
}

fn tool_layout(inputs: Option<&SelectedViewInputs>) -> Result<ToolLayout, PhysicalRootError> {
    let mut layout: ToolLayout = Default::default();
    if let Some(inputs) = inputs {
        let slots = layout
            .get_mut(..inputs.pairs.len())
            .ok_or(PhysicalRootError::Resource)?;
        for (slot, (view, _)) in slots.iter_mut().zip(&inputs.pairs) {
            *slot = Some(view.instance().value());
        }
        layout.sort_unstable();
    }
    Ok(layout)
}

async fn prepare_placement(
    view: PreparedGuestNamespaceViewLease,
    base: Option<RuntimeBase>,
    admission: Option<LayeredPlacementAdmission>,
    inputs: Option<&SelectedViewInputs>,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<(SelectedScratchVolume, SelectedRuntimeVolume), PhysicalRootError> {
    let mut paths = [Path::new(""); wire::MAX_SELECTED_TOOL_VIEWS];
    let mut count = 0;
    if let Some(inputs) = inputs {
        count = inputs.pairs.len();
        let slots = paths.get_mut(..count).ok_or(PhysicalRootError::Resource)?;
        for (slot, (controller, _)) in slots.iter_mut().zip(&inputs.pairs) {
            *slot = controller.display().as_path();
        }
    }
    let (scratch_admission, runtime_admission) = match admission {
        Some(admission) if admission.scratch.belongs_to(scope, resources) => {
            (Some(admission.scratch), Some(admission.runtime))
        }
        Some(_) => return Err(PhysicalRootError::Reservation),
        None => (None, None),
    };
    let scratch = {
        let (_credit, namespace) = match (base.as_ref(), inputs) {
            (None, Some(inputs)) => {
                let credit = resources.reserve(0, 1, 0)?;
                let namespace = inputs
                    .domain
                    .duplicate_namespace()
                    .map_err(PhysicalRootError::mount)?;
                (Some(credit), Some(namespace))
            }
            _ => (None, None),
        };
        let owner = base
            .as_ref()
            .map(|base| &base.layer.root.mount.owner.file)
            .or(namespace.as_ref());
        super::selected_scratch_volume::initialize_admitted(
            view.facts().profile().tool_sources().prefix().dupe(),
            owner,
            scope,
            resources,
            retirement.clone(),
            launcher,
            active,
            scratch_admission,
        )
        .await?
    };
    let runtime = install_with_base(
        &scratch,
        view,
        base,
        runtime_admission,
        &paths[..count],
        scope,
        resources,
        retirement,
        launcher,
        active,
    )
    .await?;
    Ok((scratch, runtime))
}

pub(in crate::runtime::repository_physical_root) async fn attach_native_tool_trees(
    view: PreparedGuestNamespaceViewLease,
    inputs: SelectedViewInputs,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<SelectedWorkspace, PhysicalRootError> {
    let (scratch, runtime) = prepare_placement(
        view,
        None,
        None,
        Some(&inputs),
        scope,
        resources,
        retirement.clone(),
        launcher,
        active,
    )
    .await?;
    attach(
        RunMode::AttachSelectedWorkspace,
        scratch,
        runtime,
        Some(inputs),
        scope,
        resources,
        retirement,
        launcher,
        active,
    )
    .await
}

fn check_label_executable(
    facts: &ObservedGuestNamespaceFacts,
    program: &ObservedSelectedToolSource,
) -> Result<(), PhysicalRootError> {
    let selected = program.label_selection().ok_or(PhysicalRootError::Mode)?;
    let spelling = program.selection().spelling();
    let node = facts
        .lookup(spelling, GuestNamespaceOperation::ReadRegular)
        .map_err(|_| PhysicalRootError::Snapshot)?;
    if selected.selected_file().as_path() != Path::new(spelling)
        || node.path() != spelling
        || !node.read_only()
        || node.mode() & 0o111 == 0
        || !matches!(node.binding(), GuestNamespaceBinding::ToolImage { .. })
        || node.kind() != GuestNamespaceNodeKind::RegularFile(program.metadata().digest().digest())
    {
        return Err(PhysicalRootError::Snapshot);
    }
    Ok(())
}

struct Setup {
    archive_lower_before: Option<quota::QuotaFacts>,
    mode: RunMode,
    prior: Option<Root>,
    initial_namespace: Option<PinnedNamespace>,
    candidate: Option<Root>,
    scratch: Option<SelectedScratchVolume>,
    lower: Option<SealedLower>,
    received_base: bool,
    views: Option<NativeViewBatch>,
    tool_mounts: Option<MountedToolViews>,
    tool_layout: ToolLayout,
    overlays: Vec<CString>,
    interpreters: Option<InterpreterChecks>,
    _plan_paths_credit: Option<resources::ResourceCredit>,
    display: NormalizedAbsolutePath,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    credit: Arc<resources::ResourceCredit>,
    guard: RepositoryWorkspaceRetirementGuard,
}

struct InterpreterChecks {
    paths: Vec<CString>,
    facts: ObservedGuestNamespaceFacts,
}

pub(super) struct PinnedNamespace {
    file: File,
    _credit: resources::ResourceCredit,
}
impl PinnedNamespace {
    pub(super) fn new(
        file: impl AsFd,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Self, PhysicalRootError> {
        let credit = resources.reserve(std::mem::size_of::<Self>(), 1, 0)?;
        Ok(Self {
            file: File::from(file.as_fd().try_clone_to_owned()?),
            _credit: credit,
        })
    }
    pub(super) fn file(&self) -> &File {
        &self.file
    }
}

impl ProcessLaunch for Setup {
    type Output = Volume;

    fn mode(&self) -> RunMode {
        self.mode
    }

    fn views(&self) -> &[wire::ViewEntry] {
        self.views.as_ref().map_or(&[], NativeViewBatch::entries)
    }

    fn bind_attempt(&mut self, nonce: &[u8; 16]) -> Result<(), PhysicalRootError> {
        if let Some(views) = &mut self.views {
            views.bind_attempt(nonce)?;
        }
        Ok(())
    }

    fn transfer_view(
        &mut self,
        slot: usize,
        socket: BorrowedFd<'_>,
        _nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        self.views
            .as_mut()
            .ok_or(PhysicalRootError::Mode)?
            .transfer(slot, socket)
    }

    fn verify_view_successor(
        &mut self,
        slot: usize,
        attached: File,
        token: File,
        words: [u64; 8],
    ) -> Result<(), PhysicalRootError> {
        self.views
            .as_mut()
            .ok_or(PhysicalRootError::Mode)?
            .stage(slot, attached, token, words)
    }

    fn workspace(&self) -> &NormalizedAbsolutePath {
        self.scope.workspace()
    }

    fn display_root(&self) -> &NormalizedAbsolutePath {
        &self.display
    }

    fn request(&self) -> Option<&RepositoryWorkspaceRequest> {
        None
    }

    fn covered_request_owner(&self) -> Option<Arc<CoveredWorkspaceRequest>> {
        None
    }

    fn root_identity(&self) -> Option<RootIdentity> {
        let root = if self.mode == RunMode::ComposeSelectedRuntime {
            self.candidate.as_ref()
        } else {
            self.prior.as_ref().or(self.candidate.as_ref())
        };
        root.map(|root| root.mount.attached)
    }

    fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.scope
    }

    fn resources(&self) -> &Arc<RepositoryRootResources> {
        &self.resources
    }

    fn retirement_observer(&self) -> Option<RepositoryWorkspaceRetirementObserver> {
        Some(self.retirement.clone())
    }

    fn selected_overlays(&self) -> &[CString] {
        &self.overlays
    }

    fn selected_interpreters(&self) -> &[CString] {
        self.interpreters
            .as_ref()
            .map_or(&[], |checks| &checks.paths)
    }

    fn selected_process(&self) -> Option<&SelectedScratchProcessCall> {
        if !self.mode.selected_execution() {
            return None;
        }
        Some(
            self.interpreters
                .as_ref()?
                .facts
                .profile()
                .tool_sources()
                .prefix()
                .prefix()
                .process(),
        )
    }

    fn selected_read(
        &self,
        path: &CStr,
        purpose: PathUse,
        active: &dyn Fn() -> bool,
    ) -> Result<(OpenResult<SealedPath<'_>>, Option<SelectedToolRole>), PhysicalRootError> {
        let checked = self.interpreters.as_ref().ok_or(PhysicalRootError::Mode)?;
        let root = self.candidate.as_ref().ok_or(PhysicalRootError::Mode)?;
        let role = if purpose == PathUse::Execute {
            let mut matches = checked
                .facts
                .profile()
                .tool_sources()
                .sources()
                .filter(|source| source.selection().spelling().as_bytes() == path.to_bytes());
            let program = matches.next().ok_or(PhysicalRootError::Mode)?;
            if program.operand().role == SelectedToolRole::Generator || matches.next().is_some() {
                return Err(PhysicalRootError::Mode);
            }
            check_label_executable(&checked.facts, program)?;
            Some(program.operand().role)
        } else {
            None
        };
        let result = read_open::open_runtime(
            &root.mount,
            self.tool_mounts.as_ref(),
            &checked.facts,
            &self.scope,
            path,
            purpose,
            active,
        )?;
        Ok((result, role))
    }

    fn namespace(&self) -> Result<Option<BorrowedFd<'_>>, PhysicalRootError> {
        Ok(self
            .prior
            .as_ref()
            .map(|root| root.mount.owner.as_fd())
            .or_else(|| self.initial_namespace.as_ref().map(|pin| pin.file.as_fd())))
    }

    fn transfer(
        &mut self,
        socket: BorrowedFd<'_>,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        let prior = self.prior.as_ref().ok_or(PhysicalRootError::Mode)?;
        if self.mode == RunMode::ComposeSelectedRuntime {
            let lower = self.lower.as_ref().ok_or(PhysicalRootError::Mode)?;
            send_mount_attachment(
                socket,
                [
                    &lower.root.file,
                    &lower.root.mount.token,
                    &lower.root.mount.owner,
                ],
                wire::Kind::SelectedLowerIncoming,
                nonce,
                0,
            )
            .map_err(PhysicalRootError::mount)?;
        }
        send_incoming(
            socket,
            &prior.file,
            &prior.mount.token,
            &prior.mount.owner,
            nonce,
            0,
        )
        .map_err(PhysicalRootError::mount)?;
        if let Some(scratch) = &self.scratch {
            scratch.transfer_to_workspace(socket, nonce)?;
        }
        Ok(())
    }

    fn verify_successor(
        &mut self,
        file: File,
        token: File,
        owner: File,
        words: [u64; 8],
        quota: Option<[u64; 8]>,
    ) -> Result<(), PhysicalRootError> {
        let compact = self
            .archive_lower_before
            .map(|before| (before, FrozenArchiveQuota::compact_facts(before)));
        if self.candidate.is_some()
            || quota != compact.map(|(before, after)| before.transition_words(after))
            || self.received_base != self.mode.returns_selected_base()
        {
            return Err(PhysicalRootError::Mode);
        }
        if self.mode == RunMode::ComposeSelectedRuntime {
            let lower = self.lower.as_ref().ok_or(PhysicalRootError::Mode)?;
            let delta = self.prior.as_ref().ok_or(PhysicalRootError::Mode)?;
            let mount = attest_successor_mount(
                &file,
                token,
                owner,
                words,
                &self.resources,
                MountRootKind::SelectedOverlay,
                None,
            )?;
            if mount.namespace != lower.root.mount.namespace
                || mount.namespace != delta.mount.namespace
                || mount.attached.device == lower.root.mount.attached.device
                || mount.attached.device == delta.mount.attached.device
            {
                return Err(PhysicalRootError::Backing);
            }
            self.candidate = Some(Root { file, mount });
            return Ok(());
        }
        if self.mode == RunMode::ExecuteSelectedLayeredWorkspace {
            let prior = self.prior.as_ref().ok_or(PhysicalRootError::Mode)?;
            let mount = attest_successor_mount(
                &file,
                token,
                owner,
                words,
                &self.resources,
                MountRootKind::SelectedOverlay,
                None,
            )?;
            if !same_backing(prior.mount.attached, mount.attached)
                || prior.mount.namespace != mount.namespace
            {
                return Err(PhysicalRootError::Backing);
            }
            self.tool_mounts = self
                .views
                .as_ref()
                .map(|views| views.verify_selected_runtime(&mount.token))
                .transpose()?;
            self.candidate = Some(Root { file, mount });
            return Ok(());
        }
        let mount = attest_successor(&file, token, owner, words, &self.resources)?;
        let expected = compact.map_or(SELECTED_RUNTIME_QUOTA, |(_, after)| {
            (after.bytes, after.inodes)
        });
        let (identity, flags) = backing_identity_and_flags_for_quota(&file, expected)?;
        let required = (libc::ST_NOSUID | libc::ST_NODEV) as u64;
        if identity != mount.attached || flags & (required | libc::ST_NOEXEC as u64) != required {
            return Err(PhysicalRootError::Backing);
        }
        if let Some(prior) = &self.prior {
            if !same_backing(prior.mount.attached, identity)
                || prior.mount.namespace != mount.namespace
            {
                return Err(PhysicalRootError::Backing);
            }
            if let Some((_, after)) = compact {
                if backing_identity_for_quota(&prior.file, expected)? != prior.mount.attached {
                    return Err(PhysicalRootError::Backing);
                }
                for descriptor in [&prior.file, &file, &mount.token] {
                    if quota::facts_for_quota(descriptor, expected)? != after {
                        return Err(PhysicalRootError::Backing);
                    }
                }
            }
            // The prior root FD still names its original mount. Its readonly
            // transition discriminates a filesystem seal from a readonly clone.
            for descriptor in [&prior.file, &file, &mount.token] {
                readonly::check_readonly(descriptor).map_err(PhysicalRootError::mount)?;
            }
        } else {
            let pin = self
                .initial_namespace
                .as_ref()
                .ok_or(PhysicalRootError::Mode)?;
            let expected = namespace_identity(&pin.file).map_err(PhysicalRootError::mount)?;
            if flags & libc::ST_RDONLY as u64 != 0 || mount.namespace != expected {
                return Err(PhysicalRootError::Backing);
            }
        }
        self.tool_mounts = self
            .views
            .as_ref()
            .map(|views| views.verify_selected_runtime(&mount.token))
            .transpose()?;
        self.candidate = Some(Root { file, mount });
        Ok(())
    }

    fn verify_selected_base(
        &mut self,
        file: File,
        token: File,
        owner: File,
        words: [u64; 8],
    ) -> Result<(), PhysicalRootError> {
        if self.received_base || self.candidate.is_some() || !self.mode.returns_selected_base() {
            return Err(PhysicalRootError::Mode);
        }
        let original = self
            .lower
            .as_ref()
            .map(|base| &base.root)
            .or(self.prior.as_ref())
            .ok_or(PhysicalRootError::Mode)?;
        let mount = attest_successor(&file, token, owner, words, &self.resources)?;
        if backing_identity_for_quota(&file, SELECTED_RUNTIME_QUOTA)? != mount.attached
            || !same_backing(original.mount.attached, mount.attached)
            || original.mount.namespace != mount.namespace
        {
            return Err(PhysicalRootError::Backing);
        }
        for descriptor in [&original.file, &file, &mount.token] {
            readonly::check_readonly(descriptor).map_err(PhysicalRootError::mount)?;
        }
        let root = Root { file, mount };
        if let Some(base) = &mut self.lower {
            base.root = root;
        } else {
            let credit = self
                .resources
                .reserve(std::mem::size_of::<RuntimeBase>(), 1, 0)?;
            self.lower = Some(SealedLower {
                root,
                scope: self.scope.clone(),
                _credit: self.credit.clone(),
                _root_credit: Some(credit),
                _retirement: self.retirement.worker_guard(),
            });
        }
        self.received_base = true;
        Ok(())
    }

    fn finish_reaped(
        mut self,
        capture: ReapedCapture,
        active: &dyn Fn() -> bool,
    ) -> Result<Volume, PhysicalRootError> {
        let root_identity = self
            .root_identity()
            .ok_or(PhysicalRootError::RootIdentity)?;
        if self.mode.is_initialize() {
            capture
                .binding()
                .verify_initialize(root_identity, self.mode)?;
        } else if self.mode.selected_workspace() {
            capture
                .binding()
                .verify_selected_attachment(root_identity, self.mode)?;
        } else {
            capture
                .binding()
                .verify_finalize(root_identity, self.mode)?;
        }
        if !self.mode.has_payload()
            && (capture.return_code() != 0
                || !capture.stdout().is_empty()
                || !capture.stderr().is_empty())
        {
            return Err(PhysicalRootError::Snapshot);
        }
        let post_scratch = if self.mode.has_payload() {
            Some(
                self.scratch
                    .as_ref()
                    .ok_or(PhysicalRootError::Mode)?
                    .capture(
                        &self.overlays,
                        add(capture.stdout().len(), capture.stderr().len())?,
                        active,
                    )?,
            )
        } else {
            None
        };
        let restored_views = self
            .views
            .as_mut()
            .map(|views| views.complete(&capture))
            .transpose()?;
        let root = self.candidate.ok_or(PhysicalRootError::RootIdentity)?;
        let archive_lower_usage = self
            .archive_lower_before
            .map(FrozenArchiveQuota::compact_facts);
        if let Some(after) = archive_lower_usage {
            let expected = (after.bytes, after.inodes);
            for file in [
                &root.file,
                &root.mount.token,
                &self.prior.as_ref().ok_or(PhysicalRootError::Mode)?.file,
            ] {
                readonly::check_readonly(file).map_err(PhysicalRootError::mount)?;
                if quota::facts_for_quota(file, expected)? != after {
                    return Err(PhysicalRootError::Backing);
                }
            }
            Arc::get_mut(&mut self.credit)
                .ok_or(PhysicalRootError::Resource)?
                .refund_backing_above(after.bytes)?;
        }
        Ok(Volume {
            archive_lower_usage,
            root,
            scratch: self.scratch,
            lower: self.lower,
            scope: self.scope,
            credit: self.credit,
            retirement: self.guard,
            capture: self.mode.has_payload().then_some(capture),
            post_scratch,
            restored_views,
            tool_mounts: self.tool_mounts,
            tool_layout: self.tool_layout,
        })
    }
}

#[path = "archive_overlay.rs"]
pub(in crate::runtime::repository_physical_root) mod archive_overlay;

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use super::*;
    use crate::runtime::repository_physical_root::native_tests::reservation;
    use crate::runtime::repository_root_io::WriteMode;

    #[test]
    fn optional_runtime_base_refunds_before_fresh_placement() {
        let runtime_bytes = SELECTED_RUNTIME_QUOTA.0;
        let scratch_bytes = wire::SELECTED_SCRATCH_QUOTA.0;
        let combined = 2 * runtime_bytes + scratch_bytes;
        for shortage in [0, 1] {
            let resources = RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(1 << 20, 32, combined - shortage).unwrap(),
            )
            .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let new_scope = || {
                SourceServiceScope::new_command(
                    NormalizedAbsolutePath::new("/selected_runtime_fixture").unwrap(),
                    deadline,
                    deadline + Duration::from_secs(3),
                    Default::default(),
                    resources.clone(),
                )
                .unwrap()
            };
            let scope = new_scope();
            let base = resources.reserve_optional(0, 1, runtime_bytes).unwrap();
            let (base, admission) =
                admit_layered_placement(Some(base), &scope, &resources).unwrap();
            if shortage == 0 {
                assert!(base.is_some());
                let scratch = &admission.as_ref().unwrap().scratch;
                assert!(scratch.belongs_to(&scope, &resources));
                assert!(!scratch.belongs_to(&new_scope(), &resources));
                assert_eq!(resources.snapshot().backing_bytes, combined);
            } else {
                assert!(base.is_none());
                assert!(admission.is_none());
                assert_eq!(resources.snapshot().backing_bytes, 0);
                let _scratch = ScratchAdmission::reserve(&scope, &resources).unwrap();
                let _runtime = resources
                    .reserve(runtime_control_bytes().unwrap(), 1, runtime_bytes)
                    .unwrap();
                assert_eq!(
                    resources.snapshot().backing_bytes,
                    runtime_bytes + scratch_bytes
                );
            }
            drop((base, admission));
            assert_eq!(resources.snapshot().backing_bytes, 0);
        }
    }

    #[test]
    #[ignore = "requires the installed native helper and unprivileged overlay mounts"]
    fn installed_selected_runtime_composes_two_sealed_layers() {
        let reservation = reservation(
            Path::new("/__slug_repositories__/selected_layer_fixture"),
            1,
        );
        let limits = io_limits(RepositoryWorkspaceMode::Archive, &reservation);
        let resources = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(64 << 20, 512, 8 << 30).unwrap(),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let scope = SourceServiceScope::new_command(
            reservation.workspace().clone(),
            deadline,
            deadline + Duration::from_secs(3),
            Default::default(),
            resources.clone(),
        )
        .unwrap();
        let command = RepositoryWorkspaceCommand::new(
            reservation.workspace().clone(),
            reservation.lease(),
            reservation.limits(),
            resources.clone(),
            scope.clone(),
            &|| true,
        )
        .unwrap();
        let baseline = resources.snapshot();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let launcher = command.launcher();
            let bootstrap = launch::BootstrapLaunch::new(
                reservation,
                resources.clone(),
                scope.clone(),
                &|| true,
            )
            .unwrap();
            let (_builder, namespace) =
                process_owner::run(bootstrap, launcher.platform().unwrap(), &|| true)
                    .await
                    .unwrap();
            let seed = |path: &'static str, body: &'static [u8]| {
                move |seed: &LayerSeedIo<'_>| {
                    let root = RootIo::new(seed.root, limits)?;
                    root.ensure_directory(Path::new("input"), 0o755)?;
                    root.write_file(Path::new(path), body, 0o644, WriteMode::CreateNew, &|| true)?;
                    Ok(())
                }
            };
            let base = seal_layer(
                namespace.clone.owner.as_fd(),
                SelectedLayerRole::FullRuntime,
                &scope,
                &resources,
                command.retirement_observer(),
                launcher,
                &|| true,
                seed("input/base", b"original"),
            )
            .await
            .unwrap();
            let delta = seal_layer(
                namespace.clone.owner.as_fd(),
                SelectedLayerRole::RuntimeDelta,
                &scope,
                &resources,
                command.retirement_observer(),
                launcher,
                &|| true,
                seed("input/delta", b"addition"),
            )
            .await
            .unwrap();
            let combined = compose_layers(
                SealedLower {
                    root: base.root,
                    scope: base.scope,
                    _credit: base.credit,
                    _root_credit: None,
                    _retirement: base.retirement,
                },
                delta,
                &scope,
                &resources,
                command.retirement_observer(),
                launcher,
                &|| true,
            )
            .await
            .unwrap();
            for (path, expected) in [
                ("input/base", b"original".as_slice()),
                ("input/delta", b"addition".as_slice()),
            ] {
                use std::io::Read;
                use std::os::unix::fs::MetadataExt;
                let root = RootIo::new(&combined.root.file, limits).unwrap();
                let mut body = Vec::new();
                let mut file = root.open_read_regular(Path::new(path)).unwrap();
                assert_eq!(
                    file.metadata().unwrap().dev(),
                    combined.root.mount.attached.device
                );
                file.read_to_end(&mut body).unwrap();
                assert_eq!(body, expected);
                assert_eq!(
                    root.write_file(
                        Path::new(path),
                        b"forbidden",
                        0o644,
                        WriteMode::ReplaceRegular,
                        &|| true
                    )
                    .unwrap_err()
                    .raw_os_error(),
                    Some(libc::EROFS),
                );
            }
        });
        let actual = resources.snapshot();
        assert_eq!(actual.retained_bytes, baseline.retained_bytes);
        assert_eq!(actual.native_fds, baseline.native_fds);
        assert_eq!(actual.backing_bytes, baseline.backing_bytes);
    }
}
