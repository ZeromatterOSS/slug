//! Inactive command-owned installation of certified runtime bytes.
use std::os::fd::AsFd;
use std::os::fd::BorrowedFd;

use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_loading_v2::ObservedGuestNamespaceFacts;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::super::process_owner::ProcessLaunch;
use super::super::process_owner::ReapedCapture;
use super::super::progress::command::RepositoryWorkspaceRetirementGuard;
use super::launch::attest_successor;
use super::selected_scratch_volume::SelectedScratchVolume;
use super::*;
use crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease;
use crate::runtime::repository_process_wire::RunMode;
use crate::runtime::repository_process_wire::SELECTED_RUNTIME_QUOTA;
use crate::runtime::repository_process_wire::SELECTED_RUNTIME_ROOT;

/// The retained facts travel with the installed image. Scratch writes live
/// in the separately owned scratch volume.
#[allow(dead_code)]
pub(in crate::runtime) struct SelectedRuntimeVolume {
    _facts: ObservedGuestNamespaceFacts,
    _scope: Arc<SourceServiceScope>,
    _volume: Volume,
}

struct Root {
    file: File,
    mount: AttachedMountClone,
}

struct Volume {
    root: Root,
    credit: resources::ResourceCredit,
    retirement: RepositoryWorkspaceRetirementGuard,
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
    if view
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
    let namespace =
        scratch.runtime_namespace(view.facts().profile().tool_sources().prefix(), scope)?;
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
        view.seed_runtime(&volume.root.file, scope, &|| check(scope, active).is_ok())?;
    }
    let setup = Setup {
        mode: RunMode::FinalizeSelectedRuntime,
        prior: Some(volume.root),
        initial_namespace: None,
        candidate: None,
        display,
        scope: scope.clone(),
        resources: resources.clone(),
        retirement,
        guard: volume.retirement,
        credit: volume.credit,
    };
    let volume = process_owner::run(setup, launcher.platform()?, active).await?;
    Ok(SelectedRuntimeVolume {
        _volume: volume,
        _facts: view.facts().clone(),
        _scope: scope.clone(),
    })
}

impl SelectedRuntimeVolume {
    #[cfg(test)]
    pub(in crate::runtime) fn root_for_test(&self) -> &File {
        &self._volume.root.file
    }

    #[cfg(test)]
    pub(in crate::runtime) fn mount_for_test(&self) -> &File {
        &self._volume.root.mount.token
    }
}

struct Setup {
    mode: RunMode,
    prior: Option<Root>,
    initial_namespace: Option<PinnedNamespace>,
    candidate: Option<Root>,
    display: NormalizedAbsolutePath,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    credit: resources::ResourceCredit,
    guard: RepositoryWorkspaceRetirementGuard,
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
        self.prior
            .as_ref()
            .or(self.candidate.as_ref())
            .map(|root| root.mount.attached)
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
        send_incoming(
            socket,
            &prior.file,
            &prior.mount.token,
            &prior.mount.owner,
            nonce,
            0,
        )
        .map_err(PhysicalRootError::mount)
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

    fn finish_reaped(self, capture: ReapedCapture) -> Result<Volume, PhysicalRootError> {
        let root_identity = self
            .root_identity()
            .ok_or(PhysicalRootError::RootIdentity)?;
        if self.mode.is_initialize() {
            capture
                .binding()
                .verify_initialize(root_identity, self.mode)?;
        } else {
            capture
                .binding()
                .verify_finalize(root_identity, self.mode)?;
        }
        if capture.return_code() != 0
            || !capture.stdout().is_empty()
            || !capture.stderr().is_empty()
        {
            return Err(PhysicalRootError::Snapshot);
        }
        Ok(Volume {
            root: self.candidate.ok_or(PhysicalRootError::RootIdentity)?,
            credit: self.credit,
            retirement: self.guard,
        })
    }
}
