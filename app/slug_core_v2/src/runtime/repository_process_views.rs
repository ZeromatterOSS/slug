//! Linear process-only read views. These owners are separate from data roots:
//! a data reader can never obtain a namespace FD or an attachment operation.
use std::os::fd::AsFd;

use super::domain::NativeMountDomain;
use super::*;

const READONLY: u64 = 1;
const NOSUID: u64 = 2;
const NODEV: u64 = 4;

/// A trusted attached-root clone whose per-mount flags have been made readonly.
/// No metadata test proves detached provenance; the closed setup creates it.
#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct ReadOnlyMountClone {
    pub(super) clone: AttachedMountClone,
    kind: MountRootKind,
}
impl ReadOnlyMountClone {
    pub(super) fn from_received_clone(clone: AttachedMountClone) -> Result<Self, MountLeaseError> {
        Self::with_kind(clone, MountRootKind::Tmpfs)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn from_received_archive_overlay(
        clone: AttachedMountClone,
    ) -> Result<Self, MountLeaseError> {
        Self::with_kind(clone, MountRootKind::ArchiveOverlay)
    }

    fn with_kind(clone: AttachedMountClone, kind: MountRootKind) -> Result<Self, MountLeaseError> {
        let owner = Self { clone, kind };
        if mount_identity(&owner.clone.token, kind)? != owner.clone.detached {
            return Err(MountLeaseError::AttachedRoot);
        }
        check_readonly(&owner.clone.token)?;
        Ok(owner)
    }
    /// Only trusted helper/glue may strip the marker for bounded transport.
    pub(super) fn into_clone(self) -> AttachedMountClone {
        self.clone
    }
}

/// The helper reads the filesystem type of an authenticated readonly token.
/// Attachment still checks the exact device, inode and mount from its plan.
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) fn received_mount_kind(file: &File) -> Result<MountRootKind, MountLeaseError> {
    check_readonly(file)?;
    let kind = nix::sys::statfs::fstatfs(file)
        .map_err(io::Error::from)?
        .filesystem_type();
    match kind {
        nix::sys::statfs::TMPFS_MAGIC => Ok(MountRootKind::Tmpfs),
        nix::sys::statfs::OVERLAYFS_SUPER_MAGIC => Ok(MountRootKind::ArchiveOverlay),
        _ => Err(MountLeaseError::AttachedRoot),
    }
}

/// Checks the selected mount, including an open_tree O_PATH mount descriptor.
/// fstatvfs performs no path lookup or descriptor duplication.
pub(in crate::runtime::repository_physical_root) fn check_readonly(
    file: &File,
) -> Result<u64, MountLeaseError> {
    let flags = mount_flags(file)?;
    validate_flags(flags)?;
    Ok(flags)
}

pub(super) fn check_writable(file: &File) -> Result<(), MountLeaseError> {
    if mount_flags(file)? & libc::ST_RDONLY as u64 != 0 {
        return Err(MountLeaseError::AttachedRoot);
    }
    Ok(())
}

fn mount_flags(file: &File) -> Result<u64, MountLeaseError> {
    let mut value = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    if unsafe { libc::fstatvfs(file.as_raw_fd(), value.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(unsafe { value.assume_init() }.f_flag as u64)
}

pub(in crate::runtime::repository_physical_root) fn validate_flags(
    flags: u64,
) -> Result<(), MountLeaseError> {
    let required = libc::ST_RDONLY as u64 | libc::ST_NOSUID as u64 | libc::ST_NODEV as u64;
    if flags & required != required || flags & libc::ST_NOEXEC as u64 != 0 {
        return Err(MountLeaseError::AttachedRoot);
    }
    Ok(())
}

/// Called only in the actual owning namespace, while the root is attached.
/// Attribute changes affect the new clone, never the mutable source mount or
/// the shared tmpfs superblock. Executable repository tools remain executable.
pub(super) fn clone_readonly_from_attached_root(
    root: &File,
    display: &Path,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<ReadOnlyMountClone, MountLeaseError> {
    clone_readonly_mount(
        root,
        display,
        resources,
        scope,
        active,
        MountRootKind::Tmpfs,
    )
}

pub(super) fn clone_readonly_mount(
    root: &File,
    display: &Path,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    kind: MountRootKind,
) -> Result<ReadOnlyMountClone, MountLeaseError> {
    check(scope, active)?;
    let before = mount_flags(root)?;
    let clone = clone_attached_mount(root, display, resources, scope, active, false, kind)?;
    #[repr(C)]
    struct Attr {
        set: u64,
        clear: u64,
        propagation: u64,
        userns: u64,
    }
    let attr = Attr {
        set: READONLY | NOSUID | NODEV,
        clear: 0,
        propagation: 0,
        userns: 0,
    };
    if unsafe {
        libc::syscall(
            libc::SYS_mount_setattr,
            clone.token.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_RECURSIVE,
            &attr,
            std::mem::size_of::<Attr>(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    path_identity(display, clone.attached)?;
    if mount_flags(root)? != before {
        return Err(MountLeaseError::AttachedRoot);
    }
    check(scope, active)?;
    ReadOnlyMountClone::with_kind(clone, kind)
}

/// A closed full-seal receipt binds the token only after the actual finalizing
/// helper has reaped. The native command/glue is the sole caller of bind.
#[derive(Clone, Debug)]
enum ViewDataRoot {
    Workspace(Arc<RepositoryPhysicalRoot>),
    Source(Arc<super::super::source::RepositorySourceRoot>),
}
impl ViewDataRoot {
    fn resources(&self) -> &Arc<RepositoryRootResources> {
        match self {
            Self::Workspace(r) => &r.resources,
            Self::Source(r) => &r.resources,
        }
    }
    fn identity(&self) -> RootIdentity {
        match self {
            Self::Workspace(r) => r.identity,
            Self::Source(r) => r.identity,
        }
    }
    fn backing(&self) -> &Arc<RepositoryRootBacking> {
        match self {
            Self::Workspace(r) => &r.backing,
            Self::Source(r) => &r.backing,
        }
    }
    fn mode(&self) -> RepositoryWorkspaceMode {
        match self {
            Self::Workspace(r) => r.mode,
            Self::Source(_) => RepositoryWorkspaceMode::Archive,
        }
    }
    fn frozen_quota(&self) -> Option<FrozenArchiveQuota> {
        match self {
            Self::Workspace(root) => root.frozen_archive_quota,
            Self::Source(root) => root.frozen_archive_quota,
        }
    }
    fn validate_mount_backing(
        &self,
        mount: &FinalizedReadOnlyMount,
        token: &File,
    ) -> Result<(), MountLeaseError> {
        match self {
            Self::Workspace(root) =>
            {
                #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
                if root.archive_overlay.is_some() {
                    if !matches!(mount.kind, MountRootKind::ArchiveOverlay)
                        || root.backing_for_view(token)?.0 != mount.detached
                    {
                        return Err(MountLeaseError::AttachedRoot);
                    }
                    return Ok(());
                }
            }
            Self::Source(_) => (),
        }
        if !matches!(mount.kind, MountRootKind::Tmpfs) {
            return Err(MountLeaseError::AttachedRoot);
        }
        let expected = self
            .frozen_quota()
            .map_or_else(|| quota(self.mode()), |class| class.quota());
        super::quota::facts_for_quota(token, expected)?;
        Ok(())
    }
    fn display(&self) -> &slug_workspace_v2::NormalizedAbsolutePath {
        match self {
            Self::Workspace(r) => r.reservation.display_root(),
            Self::Source(r) => r.reservation().display_root(),
        }
    }
    fn instance(&self) -> slug_workspace_v2::PathObservationInstanceId {
        match self {
            Self::Workspace(r) => r.reservation.instance(),
            Self::Source(r) => r.reservation().instance(),
        }
    }
    fn check_domain(
        &self,
        domain: &NativeMountDomain,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), MountLeaseError> {
        match self {
            Self::Workspace(r) => {
                r.check_origin(scope, active)?;
                domain.check_root(&r.reservation, &r.resources, scope, active)
            }
            Self::Source(r) => domain.check_source_view(r, scope, active),
        }
    }
    fn validate_backing(&self) -> Result<(), PhysicalRootError> {
        match self {
            Self::Workspace(r) => r.validate_backing(),
            Self::Source(r) => r.validate_backing(),
        }
    }

    fn finish_initial_token(
        &mut self,
        mut clone: AttachedMountClone,
        _kind: MountRootKind,
    ) -> Result<FinalizedReadOnlyToken, MountLeaseError> {
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if let Self::Workspace(data) = self
            && data.frozen_archive_quota.is_some()
            && let Some(data) = Arc::get_mut(data)
            && let Some(archive) = &mut data.archive_overlay
        {
            if !matches!(_kind, MountRootKind::ArchiveOverlay)
                || !same_backing(clone.attached, data.identity)
                || !same_backing(clone.detached, data.identity)
                || clone.detached.mount == data.identity.mount
                || clone.attached.mount == clone.detached.mount
            {
                return Err(MountLeaseError::AttachedRoot);
            }
            // The full seal and paired upper proof used the original FD.
            // Close it before returning the clone's descriptor debit. The
            // sealed root's existing debit now covers the detached FD.
            data.read_file.replace_archive_file(clone.token)?;
            archive.read_mount = clone.detached.mount;
            return Ok(FinalizedReadOnlyToken::ReadRoot);
        }
        let descriptor = clone.credit.split_descriptor_credit(1)?;
        Ok(FinalizedReadOnlyToken::Owned {
            file: clone.token,
            _descriptor: descriptor,
        })
    }
}
/// A proved read-only token can outlive its issuing writer. Its only transport
/// goes through an active writer's checked Execute attempt.
#[derive(Debug)]
enum FinalizedReadOnlyToken {
    Owned {
        file: File,
        _descriptor: resources::ResourceCredit,
    },
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    ReadRoot,
}

#[derive(Debug)]
struct FinalizedReadOnlyMount {
    token: FinalizedReadOnlyToken,
    attached: RootIdentity,
    detached: RootIdentity,
    kind: MountRootKind,
}

#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct FinalizedRepositoryView {
    mount: FinalizedReadOnlyMount,
    root: ViewDataRoot,
    // A staged Source holds the token after the former writer releases its
    // setup controller and retirement guard.
    domain: Option<Arc<NativeMountDomain>>,
    _credit: resources::ResourceCredit,
    // LAST: standalone/queued view custody can outlive its returned command.
    retirement: Option<super::super::progress::command::RepositoryWorkspaceRetirementGuard>,
}
impl FinalizedRepositoryView {
    pub(in crate::runtime::repository_physical_root) fn bind_source(
        sealed: &super::super::source::SealedSourceSnapshot,
        mount: ReadOnlyMountClone,
        domain: Arc<NativeMountDomain>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, MountLeaseError> {
        domain.check_source(
            sealed.reservation(),
            &sealed.root().resources,
            scope,
            active,
        )?;
        Self::from_sealed_mount(
            ViewDataRoot::Source(sealed.root().clone()),
            mount,
            domain,
            scope,
            active,
        )
    }
    pub(in crate::runtime::repository_physical_root) fn bind(
        sealed: SealedWorkspaceMaterialization,
        mount: ReadOnlyMountClone,
        domain: Arc<NativeMountDomain>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(SealedWorkspaceMaterialization, Self), MountLeaseError> {
        let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(realization) =
            &sealed.request().kind
        else {
            return Err(MountLeaseError::Request);
        };
        if realization.reservation() != sealed.root().reservation()
            || !sealed.root().matches_state(realization.final_state())?
        {
            return Err(MountLeaseError::Request);
        }
        let (request, root, credit) = sealed.into_parts();
        // A failed bind drops the request before its history guard. Move the
        // root separately so an archive can still substitute its detached FD.
        let history = (request, credit);
        let view =
            Self::from_sealed_mount(ViewDataRoot::Workspace(root), mount, domain, scope, active)?;
        let root = view.data_root().ok_or(MountLeaseError::Request)?.clone();
        Ok((
            SealedWorkspaceMaterialization::from_command(history.0, root, history.1),
            view,
        ))
    }
    fn from_sealed_mount(
        mut root: ViewDataRoot,
        mount: ReadOnlyMountClone,
        domain: Arc<NativeMountDomain>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, MountLeaseError> {
        domain.check_clone(&mount.clone, scope, active)?;
        if !mount
            .clone
            .backing
            .as_ref()
            .is_some_and(|backing| Arc::ptr_eq(backing, root.backing()))
        {
            return Err(MountLeaseError::AttachedRoot);
        }
        let credit = root.resources().reserve(view_control_bytes(), 0, 0)?;
        let ReadOnlyMountClone { clone, kind } = mount;
        let attached = clone.attached;
        let detached = clone.detached;
        let token = root.finish_initial_token(clone, kind)?;
        let owner = Self {
            mount: FinalizedReadOnlyMount {
                token,
                attached,
                detached,
                kind,
            },
            root,
            domain: Some(domain),
            _credit: credit,
            retirement: None,
        };
        owner.validate(scope, active)?;
        Ok(owner)
    }
    pub(in crate::runtime::repository_physical_root) fn with_retirement_observer(
        mut self,
        observer: super::super::progress::command::RepositoryWorkspaceRetirementObserver,
    ) -> Self {
        assert!(
            self.retirement.is_none(),
            "finalized view retirement already bound"
        );
        self.retirement = Some(observer.worker_guard());
        self
    }
    fn validate(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), MountLeaseError> {
        self.root
            .check_domain(self.bound_domain()?, scope, active)?;
        self.validate_mount()
    }
    fn validate_mount(&self) -> Result<(), MountLeaseError> {
        self.with_token(|token| {
            if !same_backing(self.mount.attached, self.root.identity())
                || !same_backing(self.mount.detached, self.root.identity())
                || self.mount.attached.mount == self.mount.detached.mount
                || mount_identity(token, self.mount.kind)? != self.mount.detached
            {
                return Err(MountLeaseError::AttachedRoot);
            }
            self.root.validate_backing()?;
            self.root.validate_mount_backing(&self.mount, token)?;
            self.root.backing().matches_data(
                self.root.resources(),
                self.root.mode(),
                self.root.frozen_quota(),
            )?;
            check_readonly(token)?;
            Ok(())
        })
    }

    fn with_token<T>(
        &self,
        use_token: impl FnOnce(&File) -> Result<T, MountLeaseError>,
    ) -> Result<T, MountLeaseError> {
        match &self.mount.token {
            FinalizedReadOnlyToken::Owned { file, .. } => use_token(file),
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            FinalizedReadOnlyToken::ReadRoot => {
                let direct = self
                    .data_root()
                    .and_then(|root| root.read_file.direct_archive())
                    .ok_or(MountLeaseError::Request)?;
                use_token(&direct.file)
            }
        }
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn archive_group_member(
        &self,
        root: &Arc<RepositoryPhysicalRoot>,
        domain: &Arc<NativeMountDomain>,
    ) -> Option<super::archive_read_group::ArchiveGroupMember> {
        let frozen = root.frozen_archive_quota?;
        // Only this untouched Execute token still names the original detached
        // read mount. A renewed Execute successor has a separate mount ID.
        if !matches!(self.mount.token, FinalizedReadOnlyToken::ReadRoot)
            || !matches!(self.mount.kind, MountRootKind::ArchiveOverlay)
            || self.mount.detached != root.file_identity()
            || !self.in_domain(domain)
            || !self.data_root().is_some_and(|data| Arc::ptr_eq(data, root))
        {
            return None;
        }
        Some(super::archive_read_group::ArchiveGroupMember {
            reservation: root.reservation.clone(),
            read: root.read_file.direct_archive()?,
            identity: self.mount.detached,
            backing: root.backing.clone(),
            frozen: Some(frozen),
        })
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn stage_source(
        &mut self,
        data: &NativeReadViewData,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), MountLeaseError> {
        if !matches!((self.source_data_root(), data.source_root()),
            (Some(root), Some(data_root)) if Arc::ptr_eq(root, data_root))
        {
            return Err(MountLeaseError::Request);
        }
        if self.domain.is_some() {
            self.validate(scope, active)?;
        }
        self.domain = None;
        self.retirement = None;
        Ok(())
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn bind_to_writer(
        &mut self,
        domain: &Arc<NativeMountDomain>,
        observer: &super::super::progress::command::RepositoryWorkspaceRetirementObserver,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), MountLeaseError> {
        if let Some(bound) = &self.domain {
            return if Arc::ptr_eq(bound, domain) {
                Ok(())
            } else {
                Err(MountLeaseError::Namespace)
            };
        }
        let root = self.source_data_root().ok_or(MountLeaseError::Request)?;
        domain.check_source_view(root, scope, active)?;
        self.validate_mount()?;
        self.domain = Some(domain.clone());
        self.retirement = Some(observer.worker_guard());
        Ok(())
    }
    pub(in crate::runtime::repository_physical_root) fn display(
        &self,
    ) -> &slug_workspace_v2::NormalizedAbsolutePath {
        self.root.display()
    }
    pub(in crate::runtime::repository_physical_root) fn instance(
        &self,
    ) -> slug_workspace_v2::PathObservationInstanceId {
        self.root.instance()
    }
    pub(in crate::runtime::repository_physical_root) fn root_identity(&self) -> RootIdentity {
        self.root.identity()
    }
    pub(in crate::runtime::repository_physical_root) fn data_root(
        &self,
    ) -> Option<&Arc<RepositoryPhysicalRoot>> {
        match &self.root {
            ViewDataRoot::Workspace(root) => Some(root),
            _ => None,
        }
    }
    pub(in crate::runtime::repository_physical_root) fn source_data_root(
        &self,
    ) -> Option<&Arc<super::super::source::RepositorySourceRoot>> {
        match &self.root {
            ViewDataRoot::Source(root) => Some(root),
            _ => None,
        }
    }
    /// The incoming token's mount ID, rather than the original data FD's ID.
    pub(in crate::runtime::repository_physical_root) fn attachment_identity(&self) -> RootIdentity {
        self.mount.detached
    }
    pub(in crate::runtime::repository_physical_root) fn in_domain(
        &self,
        domain: &Arc<NativeMountDomain>,
    ) -> bool {
        self.domain
            .as_ref()
            .is_some_and(|bound| Arc::ptr_eq(bound, domain))
    }
    fn bound_domain(&self) -> Result<&Arc<NativeMountDomain>, MountLeaseError> {
        self.domain.as_ref().ok_or(MountLeaseError::Request)
    }
    pub(in crate::runtime::repository_physical_root) fn begin(
        self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<ReadOnlyViewAttempt, MountLeaseError> {
        self.validate(scope, active)?;
        Ok(ReadOnlyViewAttempt {
            view: Some(self),
            poisoned: false,
        })
    }
}

#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct ReadOnlyViewAttempt {
    view: Option<FinalizedRepositoryView>,
    poisoned: bool,
}
#[derive(Debug)]
pub(super) struct ViewUseBinding {
    purpose: ViewUse,
    root: RootIdentity,
    nonce: [u8; 16],
    _credit: resources::ResourceCredit,
}

#[derive(Debug)]
enum ViewUse {
    Repository(Arc<CoveredWorkspaceRequest>),
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    Selected {
        mode: wire::RunMode,
        domain: Arc<NativeMountDomain>,
    },
}

impl ViewUseBinding {
    pub(super) fn new(
        request: Arc<CoveredWorkspaceRequest>,
        root: RootIdentity,
        nonce: [u8; 16],
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, MountLeaseError> {
        Self::bind(ViewUse::Repository(request), root, nonce, resources)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn selected(
        mode: wire::RunMode,
        domain: Arc<NativeMountDomain>,
        root: RootIdentity,
        nonce: [u8; 16],
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, MountLeaseError> {
        if !mode.selected_workspace() {
            return Err(MountLeaseError::Request);
        }
        Self::bind(ViewUse::Selected { mode, domain }, root, nonce, resources)
    }

    fn bind(
        purpose: ViewUse,
        root: RootIdentity,
        nonce: [u8; 16],
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, MountLeaseError> {
        let credit = resources.reserve(arc_bytes::<Self>()?, 0, 0)?;
        Ok(Arc::new(Self {
            purpose,
            root,
            nonce,
            _credit: credit,
        }))
    }

    fn check_view(
        &self,
        view: &FinalizedRepositoryView,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), MountLeaseError> {
        view.validate(scope, active)?;
        match &self.purpose {
            ViewUse::Repository(request) => view.bound_domain()?.check_root(
                request.request().reservation(),
                view.root.resources(),
                scope,
                active,
            ),
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            ViewUse::Selected { domain, .. } if view.in_domain(domain) => Ok(()),
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            ViewUse::Selected { .. } => Err(MountLeaseError::Namespace),
        }
    }

    fn index(&self) -> Result<u64, MountLeaseError> {
        match &self.purpose {
            ViewUse::Repository(request) => {
                u64::try_from(request.request().index()).map_err(|_| MountLeaseError::Request)
            }
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            ViewUse::Selected { .. } => Ok(0),
        }
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn check_capture(
        &self,
        capture: &super::super::process_owner::ReapedCapture,
    ) -> Result<(), MountLeaseError> {
        match &self.purpose {
            ViewUse::Repository(request) => {
                capture
                    .binding()
                    .verify_attempt(request.request(), self.root, &self.nonce)?
            }
            ViewUse::Selected { mode, .. } => {
                capture
                    .binding()
                    .verify_selected_attempt(self.root, *mode, &self.nonce)?
            }
        }
        Ok(())
    }
}
#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct ReadOnlyViewInFlight {
    binding: Option<Arc<ViewUseBinding>>,
    view: Option<FinalizedRepositoryView>,
    slot: usize,
    poisoned: bool,
}
#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct PendingReadOnlyView {
    binding: Arc<ViewUseBinding>,
    view: Option<FinalizedRepositoryView>,
    poisoned: bool,
}
fn view_control_bytes() -> usize {
    std::mem::size_of::<FinalizedRepositoryView>()
        .max(std::mem::size_of::<ReadOnlyViewAttempt>())
        .max(std::mem::size_of::<ReadOnlyViewInFlight>())
        .max(std::mem::size_of::<PendingReadOnlyView>())
        + 64
}
impl ReadOnlyViewAttempt {
    pub(in crate::runtime::repository_physical_root) fn attachment_identity(&self) -> RootIdentity {
        self.view
            .as_ref()
            .expect("untransferred view")
            .attachment_identity()
    }
    pub(in crate::runtime::repository_physical_root) fn display(
        &self,
    ) -> &slug_workspace_v2::NormalizedAbsolutePath {
        self.view.as_ref().expect("untransferred view").display()
    }
    pub(in crate::runtime::repository_physical_root) fn instance(
        &self,
    ) -> slug_workspace_v2::PathObservationInstanceId {
        self.view.as_ref().expect("untransferred view").instance()
    }
    pub(in crate::runtime::repository_physical_root) fn domain(&self) -> &Arc<NativeMountDomain> {
        self.view
            .as_ref()
            .expect("untransferred view")
            .bound_domain()
            .expect("admitted view domain")
    }
    /// The worker keeps this phase armed through cleanup on every error. It
    /// cannot retry after transfer starts; no source backing retires on Err.
    pub(in crate::runtime::repository_physical_root) fn transfer(
        &mut self,
        socket: BorrowedFd<'_>,
        binding: Arc<ViewUseBinding>,
        slot: usize,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<ReadOnlyViewInFlight, MountLeaseError> {
        use crate::runtime::repository_process_wire::Frame;
        use crate::runtime::repository_process_wire::Kind;
        use crate::runtime::repository_process_wire::{self as wire};
        if self.poisoned {
            return Err(MountLeaseError::Consumed);
        }
        self.poisoned = true;
        let view = self.view.as_ref().ok_or(MountLeaseError::Consumed)?;
        binding.check_view(view, scope, active)?;
        let mut frame = Frame::new(Kind::ViewIncoming, binding.nonce, binding.index()?);
        frame.words[0] = u64::try_from(slot).map_err(|_| MountLeaseError::Request)?;
        view.with_token(|token| Ok(wire::send(socket, &frame, &[token.as_fd()])?))?;
        check(scope, active)?;
        // No fallible step follows this move. On all earlier errors self still
        // owns data/backing and the consumed authority until the worker reaps.
        Ok(ReadOnlyViewInFlight {
            binding: Some(binding),
            view: self.view.take(),
            slot,
            poisoned: false,
        })
    }
}
impl ReadOnlyViewInFlight {
    /// Received rights have the driver's transient credit. Keep the original
    /// phase owner through every refusal; only a fully checked successor moves.
    pub(in crate::runtime::repository_physical_root) fn stage_successor(
        &mut self,
        attached: File,
        token: File,
        words: [u64; 8],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<PendingReadOnlyView, MountLeaseError> {
        if self.poisoned {
            return Err(MountLeaseError::Consumed);
        }
        self.poisoned = true;
        let view = self.view.as_ref().ok_or(MountLeaseError::Consumed)?;
        view.validate(scope, active)?;
        let kind = view.mount.kind;
        let attached_id = mount_identity(&attached, kind)?;
        let detached = mount_identity(&token, kind)?;
        let flags = check_readonly(&token)?;
        check_readonly(&attached)?;
        if words
            != [
                self.slot as u64,
                attached_id.device,
                attached_id.inode,
                attached_id.mount,
                detached.device,
                detached.inode,
                detached.mount,
                flags,
            ]
            || attached_id != view.mount.detached
            || !same_backing(detached, view.root.identity())
            || detached.mount == attached_id.mount
        {
            return Err(MountLeaseError::AttachedRoot);
        }
        let resources = view.root.resources();
        let credit = resources.reserve(view_control_bytes(), 0, 0)?;
        let descriptor = resources.reserve(0, 1, 0)?;
        let mount = FinalizedReadOnlyMount {
            token: FinalizedReadOnlyToken::Owned {
                file: token,
                _descriptor: descriptor,
            },
            attached: attached_id,
            detached,
            kind,
        };
        let mut next = FinalizedRepositoryView {
            mount,
            root: view.root.clone(),
            domain: view.domain.clone(),
            _credit: credit,
            // The original armed phase retains custody through every fallible
            // successor check. Move its guard only after validation succeeds.
            retirement: None,
        };
        next.validate(scope, active)?;
        next.retirement = self
            .view
            .as_mut()
            .expect("armed source view")
            .retirement
            .take();
        let binding = self.binding.take().expect("unconsumed view use");
        drop(self.view.take());
        Ok(PendingReadOnlyView {
            binding,
            view: Some(next),
            poisoned: false,
        })
    }
}
impl PendingReadOnlyView {
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn check_capture(
        &self,
        capture: &super::super::process_owner::ReapedCapture,
    ) -> Result<(), MountLeaseError> {
        self.binding.check_capture(capture)
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn check_completion(
        &self,
        capture: &super::super::process_owner::ReapedCapture,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), MountLeaseError> {
        if self.poisoned {
            return Err(MountLeaseError::Consumed);
        }
        let view = self.view.as_ref().ok_or(MountLeaseError::Consumed)?;
        self.binding.check_view(view, scope, active)?;
        self.check_capture(capture)?;
        Ok(())
    }
    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn check_capture_for_test(
        &self,
        capture: &super::super::process_owner::ReapedCapture,
    ) -> Result<(), MountLeaseError> {
        self.check_capture(capture)
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn accept_after_reap(
        &mut self,
        capture: &super::super::process_owner::ReapedCapture,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<FinalizedRepositoryView, MountLeaseError> {
        if self.poisoned {
            return Err(MountLeaseError::Consumed);
        }
        let checked = self.check_completion(capture, scope, active);
        self.poisoned = true;
        checked?;
        Ok(self.view.take().expect("verified pending view"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn readonly_flags_require_each_security_bit_and_preserve_tool_execution() {
        let flags = libc::ST_RDONLY as u64 | libc::ST_NOSUID as u64 | libc::ST_NODEV as u64;
        assert!(validate_flags(flags).is_ok());
        for bit in [libc::ST_RDONLY, libc::ST_NOSUID, libc::ST_NODEV] {
            assert!(matches!(
                validate_flags(flags & !(bit as u64)),
                Err(MountLeaseError::AttachedRoot)
            ));
        }
        assert!(matches!(
            validate_flags(flags | libc::ST_NOEXEC as u64),
            Err(MountLeaseError::AttachedRoot)
        ));
    }
    #[test]
    fn readonly_mint_refuses_host_and_cancelled_scope_without_leaking_credit() {
        let fixture = tempfile::tempdir().unwrap();
        let root = File::open(fixture.path()).unwrap();
        let resources = super::super::super::tests::resources();
        let scope = super::super::super::tests::scope();
        let baseline = resources.snapshot().retained_bytes;
        assert!(matches!(
            clone_readonly_from_attached_root(&root, fixture.path(), &resources, &scope, &|| true),
            Err(MountLeaseError::AttachedRoot)
        ));
        scope.cancel();
        assert!(matches!(
            clone_readonly_from_attached_root(&root, fixture.path(), &resources, &scope, &|| true),
            Err(MountLeaseError::Root(PhysicalRootError::SourceService(
                SourceServiceError::Cancelled
            )))
        ));
        let after = resources.snapshot();
        assert_eq!(
            (after.retained_bytes, after.native_fds, after.backing_bytes),
            (baseline, 0, 0)
        );
    }
}
