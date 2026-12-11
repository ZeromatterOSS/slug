//! Command-owned selected-extension scratch. The setup helper runs without a
//! payload and the empty root is admitted only after its full reap.
use std::os::fd::AsFd;
use std::os::fd::BorrowedFd;
use std::os::unix::fs::PermissionsExt;

use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_bzlmod_v2::SelectedScratchEntry;
use slug_bzlmod_v2::SelectedScratchPrefix;
use slug_loading_v2::ObservedSelectedExtensionScratchPrefix;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::super::process_owner::ProcessLaunch;
use super::super::process_owner::ReapedCapture;
use super::super::progress::command::RepositoryWorkspaceRetirementGuard;
use super::launch::attest_successor;
use super::selected_runtime_volume::PinnedNamespace;
use super::*;
use crate::runtime::dice::source_service::SourceCounter;
use crate::runtime::repository_process_wire::RunMode;
use crate::runtime::repository_process_wire::SELECTED_SCRATCH_QUOTA;
use crate::runtime::repository_process_wire::SELECTED_SCRATCH_ROOT;
use crate::runtime::repository_root_io::WriteMode;

#[path = "selected_scratch_capture.rs"]
mod capture;
pub(super) use capture::ScratchTree;

/// Owns the writable tree and the detached token for its next confined
/// attachment. The selected invocation remains distinct from repository specs.
#[allow(dead_code)] // The certified process profile will consume the mount token.
pub(in crate::runtime) struct SelectedScratchVolume {
    root: File,
    mount: AttachedMountClone,
    prefix: ObservedSelectedExtensionScratchPrefix,
    scope: Arc<SourceServiceScope>,
    _credit: resources::ResourceCredit,
    _retirement: RepositoryWorkspaceRetirementGuard,
}

pub(super) struct ScratchAdmission {
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    credit: resources::ResourceCredit,
}

impl ScratchAdmission {
    pub(super) fn reserve(
        scope: &Arc<SourceServiceScope>,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Self, PhysicalRootError> {
        check_bank(scope, resources)?;
        let credit = resources.reserve_selected_scratch(add(
            std::mem::size_of::<Bootstrap>(),
            SELECTED_SCRATCH_ROOT.len(),
        )?)?;
        Ok(Self {
            scope: scope.clone(),
            resources: resources.clone(),
            credit,
        })
    }

    pub(super) fn belongs_to(
        &self,
        scope: &Arc<SourceServiceScope>,
        resources: &Arc<RepositoryRootResources>,
    ) -> bool {
        Arc::ptr_eq(&self.scope, scope) && Arc::ptr_eq(&self.resources, resources)
    }
}

pub(in crate::runtime::repository_physical_root) async fn initialize(
    prefix: ObservedSelectedExtensionScratchPrefix,
    namespace: Option<&File>,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<SelectedScratchVolume, PhysicalRootError> {
    initialize_admitted(
        prefix, namespace, scope, resources, retirement, launcher, active, None,
    )
    .await
}

pub(super) async fn initialize_admitted(
    prefix: ObservedSelectedExtensionScratchPrefix,
    namespace: Option<&File>,
    scope: &Arc<SourceServiceScope>,
    resources: &Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    launcher: &RepositoryWorkspaceLauncher,
    active: &(dyn Fn() -> bool + Sync),
    admission: Option<ScratchAdmission>,
) -> Result<SelectedScratchVolume, PhysicalRootError> {
    check(scope, active)?;
    check_bank(scope, resources)?;
    if prefix.prefix().workspace().normalized_ref() != scope.workspace() {
        return Err(PhysicalRootError::Reservation);
    }
    let credit = match admission {
        Some(admission) if admission.belongs_to(scope, resources) => admission.credit,
        Some(_) => return Err(PhysicalRootError::Reservation),
        None => ScratchAdmission::reserve(scope, resources)?.credit,
    };
    let bootstrap = Bootstrap {
        candidate: None,
        prefix,
        namespace: namespace
            .map(|file| PinnedNamespace::new(file, resources))
            .transpose()?,
        display: NormalizedAbsolutePath::new(SELECTED_SCRATCH_ROOT)
            .expect("fixed selected scratch root"),
        resources: resources.clone(),
        scope: scope.clone(),
        retirement,
        credit,
    };
    let root = process_owner::run(bootstrap, launcher.platform()?, active).await?;
    root.seed(resources, active)?;
    Ok(root)
}

impl SelectedScratchVolume {
    pub(super) fn runtime_namespace(
        &self,
        prefix: &ObservedSelectedExtensionScratchPrefix,
        scope: &Arc<SourceServiceScope>,
    ) -> Result<&File, PhysicalRootError> {
        if !Arc::ptr_eq(scope, &self.scope) || prefix != &self.prefix {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(&self.mount.owner)
    }

    pub(super) fn transfer_to_workspace(
        &self,
        socket: BorrowedFd<'_>,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        send_mount_attachment(
            socket,
            [&self.root, &self.mount.token, &self.mount.owner],
            wire::Kind::SelectedScratchIncoming,
            nonce,
            0,
        )
        .map_err(PhysicalRootError::mount)
    }

    fn seed(
        &self,
        resources: &Arc<RepositoryRootResources>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        check(&self.scope, active)?;
        let _io = resources.reserve(IO_SCRATCH, 3, 0)?;
        seed_root(&self.root, self.prefix.prefix(), &self.scope, active)?;
        if backing_identity_for_quota(&self.root, SELECTED_SCRATCH_QUOTA)? != self.mount.attached {
            return Err(PhysicalRootError::Backing);
        }
        check(&self.scope, active)
    }

    #[cfg(test)]
    pub(in crate::runtime) fn root_for_test(&self) -> &File {
        &self.root
    }

    #[cfg(test)]
    pub(in crate::runtime) fn free_inode_units_for_test(&self) -> u64 {
        let quota = super::quota::facts_for_quota(&self.root, SELECTED_SCRATCH_QUOTA).unwrap();
        quota.inodes - quota.used_inodes
    }
}

pub(super) fn seed_root(
    root: &File,
    prefix: &SelectedScratchPrefix,
    scope: &SourceServiceScope,
    active: &dyn Fn() -> bool,
) -> Result<(), PhysicalRootError> {
    let limits = prefix.policy().limits();
    let rooted = RootIo::new(
        root,
        RootIoLimits {
            max_path_bytes: limits
                .max_path_bytes
                .saturating_sub(SELECTED_SCRATCH_ROOT.len() + 1),
            max_name_bytes: 255,
            max_depth: limits.max_depth,
            max_entries: limits.max_entries,
            max_directory_name_bytes: limits.max_descriptor_bytes,
            max_file_bytes: limits.max_file_bytes as u64,
            max_link_bytes: 0,
        },
    )?;
    for (path, blob, mode) in prefix.seed_files() {
        check(scope, active)?;
        let relative = Path::new(path);
        let bytes = blob.bytes();
        let parent = relative.parent().ok_or(PhysicalRootError::Reservation)?;
        rooted.ensure_directory(parent, 0o755)?;
        scope.charge(SourceCounter::WrittenBytes, bytes.len() as u64)?;
        rooted.write_file(relative, bytes, mode, WriteMode::ReplaceRegular, &|| {
            check(scope, active).is_ok()
        })?;
    }
    for entry in prefix.entries().iter().rev() {
        check(scope, active)?;
        if let SelectedScratchEntry::Directory { path, .. } = entry {
            let relative = Path::new(path.relative());
            rooted.ensure_directory(relative, 0o755)?;
            rooted
                .open_directory(relative)?
                .set_permissions(std::fs::Permissions::from_mode(entry.mode()))?;
        }
    }
    check(scope, active)
}

struct Bootstrap {
    candidate: Option<(File, AttachedMountClone)>,
    prefix: ObservedSelectedExtensionScratchPrefix,
    namespace: Option<PinnedNamespace>,
    display: NormalizedAbsolutePath,
    resources: Arc<RepositoryRootResources>,
    scope: Arc<SourceServiceScope>,
    retirement: RepositoryWorkspaceRetirementObserver,
    credit: resources::ResourceCredit,
}

impl ProcessLaunch for Bootstrap {
    type Output = SelectedScratchVolume;

    fn mode(&self) -> RunMode {
        RunMode::InitializeSelectedScratch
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
        self.candidate.as_ref().map(|(_, mount)| mount.attached)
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
            .namespace
            .as_ref()
            .map(|namespace| namespace.file().as_fd()))
    }

    fn transfer(&mut self, _: BorrowedFd<'_>, _: &[u8; 16]) -> Result<(), PhysicalRootError> {
        Err(PhysicalRootError::Mode)
    }

    fn verify_successor(
        &mut self,
        root: File,
        token: File,
        owner: File,
        words: [u64; 8],
        quota: Option<[u64; 8]>,
    ) -> Result<(), PhysicalRootError> {
        if self.candidate.is_some() || quota.is_some() {
            return Err(PhysicalRootError::Mode);
        }
        let mount = attest_successor(&root, token, owner, words, &self.resources)?;
        if let Some(namespace) = &self.namespace {
            if namespace_identity(namespace.file()).map_err(PhysicalRootError::mount)?
                != mount.namespace
            {
                return Err(PhysicalRootError::Reservation);
            }
        }
        let (identity, flags) =
            backing_identity_and_flags_for_quota(&root, SELECTED_SCRATCH_QUOTA)?;
        let required = (libc::ST_NOSUID | libc::ST_NODEV | libc::ST_NOEXEC) as u64;
        if identity != mount.attached || flags & (required | libc::ST_RDONLY as u64) != required {
            return Err(PhysicalRootError::Backing);
        }
        self.candidate = Some((root, mount));
        Ok(())
    }

    fn finish_reaped(
        self,
        capture: ReapedCapture,
        _active: &dyn Fn() -> bool,
    ) -> Result<Self::Output, PhysicalRootError> {
        let (root, mount) = self.candidate.ok_or(PhysicalRootError::RootIdentity)?;
        capture
            .binding()
            .verify_initialize(mount.attached, RunMode::InitializeSelectedScratch)?;
        if capture.return_code() != 0
            || !capture.stdout().is_empty()
            || !capture.stderr().is_empty()
        {
            return Err(PhysicalRootError::Snapshot);
        }
        Ok(SelectedScratchVolume {
            root,
            mount,
            prefix: self.prefix,
            scope: self.scope,
            _credit: self.credit,
            _retirement: self.retirement.worker_guard(),
        })
    }
}
