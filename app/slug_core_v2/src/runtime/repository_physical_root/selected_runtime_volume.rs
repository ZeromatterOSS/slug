//! Inactive command-owned installation and assembly of a certified runtime.
use std::ffi::CStr;
use std::ffi::CString;
use std::os::fd::AsFd;
use std::os::fd::BorrowedFd;

use dupe::Dupe;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_bzlmod_v2::SelectedScratchProcessCall;
use slug_bzlmod_v2::SelectedScratchProcessResult;
use slug_bzlmod_v2::SelectedToolRole;
use slug_loading_v2::GuestNamespaceBinding;
use slug_loading_v2::GuestNamespaceNodeKind;
use slug_loading_v2::GuestNamespaceOperation;
use slug_loading_v2::ObservedGuestNamespaceFacts;
use slug_loading_v2::ObservedSelectedExtensionScratchPrefix;
use slug_loading_v2::ObservedSelectedToolSource;
use slug_workspace_v2::ElfMetadataOutcome;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::super::process_owner::ProcessLaunch;
use super::super::process_owner::ReapedCapture;
use super::super::progress::command::RepositoryWorkspaceRetirementGuard;
use super::launch::attest_successor;
use super::launch::attest_successor_mount;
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
    volume: Volume,
}

struct Root {
    file: File,
    mount: AttachedMountClone,
}

struct Volume {
    root: Root,
    scratch: Option<SelectedScratchVolume>,
    lower: Option<SealedLower>,
    scope: Arc<SourceServiceScope>,
    credit: resources::ResourceCredit,
    retirement: RepositoryWorkspaceRetirementGuard,
    capture: Option<ReapedCapture>,
    post_scratch: Option<ScratchTree>,
}

struct SealedLower {
    root: Root,
    _credit: resources::ResourceCredit,
    _retirement: RepositoryWorkspaceRetirementGuard,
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
    let volume = seal_layer(
        namespace,
        scope,
        resources,
        retirement,
        launcher,
        active,
        |file| view.seed_runtime(file, scope, &|| check(scope, active).is_ok()),
    )
    .await?;
    Ok(SelectedRuntimeVolume {
        volume,
        facts: view.facts().clone(),
    })
}

async fn seal_layer(
    namespace: &File,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
    seed: impl FnOnce(&File) -> Result<(), PhysicalRootError>,
) -> Result<Volume, PhysicalRootError> {
    let namespace_credit = resources.reserve(std::mem::size_of::<PinnedNamespace>(), 1, 0)?;
    let namespace = PinnedNamespace {
        file: namespace.try_clone()?,
        _credit: namespace_credit,
    };
    let display =
        NormalizedAbsolutePath::new(SELECTED_RUNTIME_ROOT).expect("fixed selected runtime root");
    // The next root returned while the previous root is held is covered by
    // the runner's temporary descriptor allowance. Both share this backing.
    let credit = resources.reserve(
        std::mem::size_of::<Setup>() + SELECTED_RUNTIME_ROOT.len(),
        1,
        SELECTED_RUNTIME_QUOTA.0,
    )?;
    let setup = Setup {
        mode: RunMode::InitializeSelectedRuntime,
        prior: None,
        initial_namespace: Some(namespace),
        candidate: None,
        scratch: None,
        lower: None,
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
        let _io = resources.reserve(IO_SCRATCH, 3, 0)?;
        seed(&volume.root.file)?;
    }
    let setup = Setup {
        mode: RunMode::FinalizeSelectedRuntime,
        prior: Some(volume.root),
        initial_namespace: None,
        candidate: None,
        scratch: None,
        lower: None,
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

#[allow(dead_code)] // Qualified separately from replay and payload attachment.
async fn compose_layers(
    base: Volume,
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
    if base.scratch.is_some()
        || delta.scratch.is_some()
        || base.lower.is_some()
        || delta.lower.is_some()
        || base.root.mount.namespace != delta.root.mount.namespace
        || !Arc::ptr_eq(resources, &base.root.mount.resources)
        || !Arc::ptr_eq(resources, &delta.root.mount.resources)
    {
        return Err(PhysicalRootError::Reservation);
    }
    let setup = Setup {
        mode: RunMode::ComposeSelectedRuntime,
        prior: Some(delta.root),
        initial_namespace: None,
        candidate: None,
        scratch: None,
        lower: Some(SealedLower {
            root: base.root,
            _credit: base.credit,
            _retirement: base.retirement,
        }),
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
#[allow(dead_code)] // Kept private until execution and output capture qualify.
pub(in crate::runtime) struct SelectedWorkspace {
    volume: Volume,
    _facts: ObservedGuestNamespaceFacts,
    _scope: Arc<SourceServiceScope>,
}

/// The command's native evidence travels with the retained result. Only the
/// reaped selected workspace can create this observation.
#[allow(dead_code)] // Sequential Loading injection is inactive.
pub(in crate::runtime) struct SelectedProcessObservation {
    facts: ObservedGuestNamespaceFacts,
    scope: Arc<SourceServiceScope>,
    result: SelectedScratchProcessResult,
}

/// Carries replay authority only while the originating native scope is live.
#[allow(dead_code)]
pub(in crate::runtime) struct SelectedProcessReplay {
    scope: Arc<SourceServiceScope>,
    records: slug_loading_v2::SelectedExtensionReplay,
}

#[allow(dead_code)]
impl SelectedProcessReplay {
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
            || prefix.prefix().predecessor() != Some(self.records.result())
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
        &self,
        scope: &Arc<SourceServiceScope>,
        previous: Option<&SelectedProcessReplay>,
        resources: &slug_bzlmod_v2::SelectedScratchResources,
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
    pub(in crate::runtime::repository_physical_root) fn into_process_observation(
        mut self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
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
        check(scope, active)?;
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
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<SelectedWorkspace, PhysicalRootError> {
    if !mode.selected_workspace() {
        return Err(PhysicalRootError::Mode);
    }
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
        mode,
        prior: Some(runtime.volume.root),
        initial_namespace: None,
        candidate: None,
        scratch: Some(scratch),
        lower: None,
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
    })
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
    mode: RunMode,
    prior: Option<Root>,
    initial_namespace: Option<PinnedNamespace>,
    candidate: Option<Root>,
    scratch: Option<SelectedScratchVolume>,
    lower: Option<SealedLower>,
    overlays: Vec<CString>,
    interpreters: Option<InterpreterChecks>,
    _plan_paths_credit: Option<resources::ResourceCredit>,
    display: NormalizedAbsolutePath,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    credit: resources::ResourceCredit,
    guard: RepositoryWorkspaceRetirementGuard,
}

struct InterpreterChecks {
    paths: Vec<CString>,
    facts: ObservedGuestNamespaceFacts,
}

struct PinnedNamespace {
    file: File,
    _credit: resources::ResourceCredit,
}

impl ProcessLaunch for Setup {
    type Output = Volume;

    fn mode(&self) -> RunMode {
        self.mode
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
        if self.mode != RunMode::ExecuteSelectedWorkspace {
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
    ) -> Result<OpenResult<SealedPath<'_>>, PhysicalRootError> {
        let checked = self.interpreters.as_ref().ok_or(PhysicalRootError::Mode)?;
        let root = self.candidate.as_ref().ok_or(PhysicalRootError::Mode)?;
        if purpose == PathUse::Execute {
            let program = checked
                .facts
                .profile()
                .tool_sources()
                .sources()
                .find(|source| {
                    source.operand().role != SelectedToolRole::Generator
                        && source.selection().spelling().as_bytes() == path.to_bytes()
                })
                .ok_or(PhysicalRootError::Mode)?;
            check_label_executable(&checked.facts, program)?;
        }
        read_open::open_runtime(
            &root.mount,
            &checked.facts,
            &self.scope,
            path,
            purpose,
            active,
        )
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
        if let Some(lower) = &self.lower {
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
        if self.candidate.is_some() || quota.is_some() {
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
        let mount = attest_successor(&file, token, owner, words, &self.resources)?;
        let (identity, flags) =
            backing_identity_and_flags_for_quota(&file, SELECTED_RUNTIME_QUOTA)?;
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
        self.candidate = Some(Root { file, mount });
        Ok(())
    }

    fn finish_reaped(
        self,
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
        Ok(Volume {
            root: self.candidate.ok_or(PhysicalRootError::RootIdentity)?,
            scratch: self.scratch,
            lower: self.lower,
            scope: self.scope,
            credit: self.credit,
            retirement: self.guard,
            capture: self.mode.has_payload().then_some(capture),
            post_scratch,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use super::*;
    use crate::runtime::repository_physical_root::native_tests::reservation;
    use crate::runtime::repository_root_io::WriteMode;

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
                move |root: &File| {
                    let root = RootIo::new(root, limits)?;
                    root.ensure_directory(Path::new("input"), 0o755)?;
                    root.write_file(Path::new(path), body, 0o644, WriteMode::CreateNew, &|| true)?;
                    Ok(())
                }
            };
            let base = seal_layer(
                &namespace.clone.owner,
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
                &namespace.clone.owner,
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
                base,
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
