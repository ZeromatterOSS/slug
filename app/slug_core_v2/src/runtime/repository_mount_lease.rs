//! Inactive linear rolling-mount primitive. Only trusted native setup can mint
//! a clone from a checked, actually attached root. fstat/statx do not attest that
//! an incoming descriptor is detached or establish its creation history.
//!
//! Immutable requests/records bind structural identity, never native authority.
//! The closed native runner binds actual reap to the exact request/root before
//! snapshot/record acceptance; deterministic progress alone cannot mint it.
//! The command owns every usable token and advances trusted mutation records.
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::fd::BorrowedFd;
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;

use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceRecord;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_bzlmod_v2::RepositoryWorkspaceState;
use slug_workspace_v2::ImageDescriptorReservation;

use super::*;
use crate::runtime::repository_process_wire as wire;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_physical_root/archive_read_group.rs"]
pub(super) mod archive_read_group;
#[path = "repository_process_view_batch.rs"]
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) mod batch;

#[path = "repository_mount_domain.rs"]
pub(super) mod domain;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_process_helper.rs"]
pub(in crate::runtime) mod helper;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_process_launch.rs"]
pub(super) mod launch;
#[path = "repository_quota_transition.rs"]
pub(super) mod quota;
#[path = "repository_process_views.rs"]
pub(super) mod readonly;
#[path = "repository_readonly_quota.rs"]
pub(super) mod readonly_quota;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_physical_root/selected_runtime_volume.rs"]
pub(super) mod selected_runtime_volume;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_physical_root/selected_scratch_volume.rs"]
pub(super) mod selected_scratch_volume;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_source_root/launch.rs"]
pub(super) mod source;

const NS_GET_USERNS: libc::c_ulong = 0xb701;
const NS_GET_NSTYPE: libc::c_ulong = 0xb703;
const CLONE: u32 = 1;
const MOVE_FROM_EMPTY: u32 = 4;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
const MOVE_TO_EMPTY: u32 = 0x40;

#[derive(Debug)]
pub(super) enum MountLeaseError {
    Io(io::Error),
    Root(PhysicalRootError),
    Namespace,
    AttachedRoot,
    Request,
    UnsupportedOperation,
    Consumed,
    Completion,
}
impl From<io::Error> for MountLeaseError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<PhysicalRootError> for MountLeaseError {
    fn from(error: PhysicalRootError) -> Self {
        Self::Root(error)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NamespaceIdentity {
    device: u64,
    inode: u64,
}
fn namespace_identity(file: &File) -> Result<NamespaceIdentity, MountLeaseError> {
    let stat = nix::sys::stat::fstat(file).map_err(io::Error::from)?;
    if unsafe { libc::ioctl(file.as_raw_fd(), NS_GET_NSTYPE) } != libc::CLONE_NEWUSER {
        return Err(MountLeaseError::Namespace);
    }
    cloexec(file)?;
    Ok(NamespaceIdentity {
        device: stat.st_dev as u64,
        inode: stat.st_ino as u64,
    })
}
fn cloexec(file: &File) -> Result<(), MountLeaseError> {
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFD) };
    if flags < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if flags & libc::FD_CLOEXEC == 0 {
        return Err(MountLeaseError::Namespace);
    }
    Ok(())
}
#[derive(Debug, Clone, Copy)]
enum MountRootKind {
    Tmpfs,
    SelectedOverlay,
    ArchiveOverlay,
}

fn identity(file: &File) -> Result<RootIdentity, MountLeaseError> {
    mount_identity(file, MountRootKind::Tmpfs)
}

fn mount_identity(file: &File, kind: MountRootKind) -> Result<RootIdentity, MountLeaseError> {
    let stat = nix::sys::stat::fstat(file).map_err(io::Error::from)?;
    match kind {
        MountRootKind::Tmpfs if stat.st_ino != 1 => return Err(MountLeaseError::AttachedRoot),
        MountRootKind::Tmpfs => {}
        MountRootKind::SelectedOverlay | MountRootKind::ArchiveOverlay => {
            let fs = nix::sys::statfs::fstatfs(file).map_err(io::Error::from)?;
            if fs.filesystem_type() != nix::sys::statfs::OVERLAYFS_SUPER_MAGIC {
                return Err(MountLeaseError::AttachedRoot);
            }
            if matches!(kind, MountRootKind::SelectedOverlay) {
                readonly::check_readonly(file)?;
            }
        }
    }
    let mut extended = std::mem::MaybeUninit::<libc::statx>::zeroed();
    if unsafe {
        libc::statx(
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
            libc::STATX_BASIC_STATS | libc::STATX_MNT_ID,
            extended.as_mut_ptr(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let extended = unsafe { extended.assume_init() };
    let attribute = libc::STATX_ATTR_MOUNT_ROOT as u64;
    if stat.st_mode & libc::S_IFMT != libc::S_IFDIR
        || extended.stx_mask & libc::STATX_MNT_ID == 0
        || extended.stx_mnt_id == 0
        || extended.stx_attributes_mask & attribute == 0
        || extended.stx_attributes & attribute == 0
        || extended.stx_ino != stat.st_ino
    {
        return Err(MountLeaseError::AttachedRoot);
    }
    cloexec(file)?;
    Ok(RootIdentity {
        device: stat.st_dev as u64,
        inode: stat.st_ino as u64,
        mount: extended.stx_mnt_id,
    })
}
fn same_backing(left: RootIdentity, right: RootIdentity) -> bool {
    left.device == right.device && left.inode == right.inode
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Debug, Eq, PartialEq)]
struct ArchiveOverlayFilesystem {
    filesystem_id: u64,
    fragment_size: u64,
    block_size: u64,
    blocks: u64,
    blocks_free: u64,
    files: u64,
    files_free: u64,
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl ArchiveOverlayFilesystem {
    fn from_stat(stat: &nix::sys::statvfs::Statvfs) -> Self {
        Self {
            filesystem_id: stat.filesystem_id(),
            fragment_size: stat.fragment_size(),
            block_size: stat.block_size(),
            blocks: stat.blocks(),
            blocks_free: stat.blocks_free(),
            files: stat.files(),
            files_free: stat.files_free(),
        }
    }

    fn checked_sealed_view(&self, view: &File) -> Result<(RootIdentity, u64), MountLeaseError> {
        let identity = mount_identity(view, MountRootKind::ArchiveOverlay)?;
        let stat = nix::sys::statvfs::fstatvfs(view).map_err(io::Error::from)?;
        let flags = stat.flags().bits() as u64;
        readonly::validate_flags(flags)?;
        if Self::from_stat(&stat) != *self {
            return Err(MountLeaseError::AttachedRoot);
        }
        Ok((identity, flags))
    }
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
fn check_archive_overlay_quota(
    view: &File,
    upper: &File,
    expected: (u64, u64),
    sealed: bool,
) -> Result<(RootIdentity, RootIdentity), MountLeaseError> {
    archive_overlay_pair(view, upper, expected, sealed).map(|(view, upper, _)| (view, upper))
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
fn archive_overlay_pair(
    view: &File,
    upper: &File,
    expected: (u64, u64),
    sealed: bool,
) -> Result<(RootIdentity, RootIdentity, ArchiveOverlayFilesystem), MountLeaseError> {
    use nix::sys::statvfs::fstatvfs;

    let overlay = mount_identity(view, MountRootKind::ArchiveOverlay)?;
    let backing = backing_identity_for_quota(upper, expected)?;
    let view_quota = fstatvfs(view).map_err(io::Error::from)?;
    let upper_quota = fstatvfs(upper).map_err(io::Error::from)?;
    let filesystem = ArchiveOverlayFilesystem::from_stat(&view_quota);
    let required = (libc::ST_NOSUID | libc::ST_NODEV) as u64;
    let mask = required | (libc::ST_NOEXEC | libc::ST_RDONLY) as u64;
    let expected = required | if sealed { libc::ST_RDONLY as u64 } else { 0 };
    if overlay.device == backing.device
        || view_quota.flags().bits() as u64 & mask != expected
        || upper_quota.flags().bits() as u64 & mask != expected
        || filesystem != ArchiveOverlayFilesystem::from_stat(&upper_quota)
    {
        return Err(MountLeaseError::AttachedRoot);
    }
    Ok((overlay, backing, filesystem))
}

fn path_identity(path: &Path, expected: RootIdentity) -> Result<(), MountLeaseError> {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| MountLeaseError::AttachedRoot)?;
    let mut stat = std::mem::MaybeUninit::<libc::statx>::zeroed();
    if unsafe {
        libc::statx(
            libc::AT_FDCWD,
            path.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
            libc::STATX_BASIC_STATS | libc::STATX_MNT_ID,
            stat.as_mut_ptr(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let stat = unsafe { stat.assume_init() };
    let attribute = libc::STATX_ATTR_MOUNT_ROOT as u64;
    if !path.as_bytes().starts_with(b"/")
        || stat.stx_mode as u32 & libc::S_IFMT != libc::S_IFDIR
        || stat.stx_mask & libc::STATX_MNT_ID == 0
        || stat.stx_mnt_id != expected.mount
        || stat.stx_ino != expected.inode
        || libc::makedev(stat.stx_dev_major, stat.stx_dev_minor) != expected.device
        || stat.stx_attributes_mask & attribute == 0
        || stat.stx_attributes & attribute == 0
    {
        return Err(MountLeaseError::AttachedRoot);
    }
    Ok(())
}
fn current_owner(resources: &Arc<RepositoryRootResources>) -> Result<File, MountLeaseError> {
    // Retained callers prepay the returned owner FD; this temporary allowance
    // additionally covers mntns, self-userns and the ioctl result before transfer.
    let _temporary = resources.reserve(1024, 3, 0)?;
    let mount = File::open("/proc/self/ns/mnt")?;
    let current = File::open("/proc/self/ns/user")?;
    let descriptor = unsafe { libc::ioctl(mount.as_raw_fd(), NS_GET_USERNS) };
    if descriptor < 0 {
        return Err(io::Error::last_os_error().into());
    }
    let owner = unsafe { File::from_raw_fd(descriptor) };
    if unsafe { libc::fcntl(owner.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if namespace_identity(&owner)? != namespace_identity(&current)? {
        return Err(MountLeaseError::Namespace);
    }
    Ok(owner)
}

/// The actual user namespace pin and its admission belong to the same owner.
/// A mount successor can retain this allocation after its predecessor drops.
#[derive(Debug)]
struct MountNamespacePin {
    file: File,
    _credit: resources::ResourceCredit,
}

impl MountNamespacePin {
    fn pin(
        resources: &Arc<RepositoryRootResources>,
        acquire: impl FnOnce() -> Result<File, MountLeaseError>,
    ) -> Result<Arc<Self>, MountLeaseError> {
        let credit = resources.reserve(arc_bytes::<Self>()?, 1, 0)?;
        Ok(Arc::new(Self {
            file: acquire()?,
            _credit: credit,
        }))
    }
}

impl std::ops::Deref for MountNamespacePin {
    type Target = File;

    fn deref(&self) -> &File {
        &self.file
    }
}

/// Opaque output of trusted attached-root setup. No Clone or raw-FD accessor.
#[derive(Debug)]
pub(super) struct AttachedMountClone {
    token: File,
    owner: Arc<MountNamespacePin>,
    attached: RootIdentity,
    detached: RootIdentity,
    namespace: NamespaceIdentity,
    resources: Arc<RepositoryRootResources>,
    backing: Option<Arc<RepositoryRootBacking>>,
    credit: resources::ResourceCredit,
}

/// Runs only in trusted setup's actual owning user/mount namespace. The path
/// check names its selected attachment in THAT namespace; it is not a Host alias
/// or a data reopen. Never call this on a detached anchor.
pub(super) fn clone_from_attached_root(
    root: &File,
    display: &Path,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<AttachedMountClone, MountLeaseError> {
    clone_attached_tree(root, display, resources, scope, active, false)
}

fn clone_attached_tree(
    root: &File,
    display: &Path,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    recursive: bool,
) -> Result<AttachedMountClone, MountLeaseError> {
    clone_attached_mount(
        root,
        display,
        resources,
        scope,
        active,
        recursive,
        MountRootKind::Tmpfs,
    )
}

fn clone_attached_mount(
    root: &File,
    display: &Path,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    recursive: bool,
    kind: MountRootKind,
) -> Result<AttachedMountClone, MountLeaseError> {
    check(scope, active)?;
    if display.as_os_str().len() > 4096 {
        return Err(MountLeaseError::AttachedRoot);
    }
    let credit = resources.reserve(std::mem::size_of::<AttachedMountClone>(), 1, 0)?;
    let _scratch = resources.reserve(IO_METADATA_SCRATCH, 0, 0)?;
    let attached = mount_identity(root, kind)?;
    path_identity(display, attached)?;
    let owner = MountNamespacePin::pin(resources, || current_owner(resources))?;
    let namespace = namespace_identity(&owner)?;
    let token = detach_tree(root, recursive)?;
    let detached = mount_identity(&token, kind)?;
    if !same_backing(attached, detached) || attached.mount == detached.mount {
        return Err(MountLeaseError::AttachedRoot);
    }
    path_identity(display, attached)?;
    check(scope, active)?;
    Ok(AttachedMountClone {
        token,
        owner,
        attached,
        detached,
        namespace,
        resources: resources.clone(),
        backing: None,
        credit,
    })
}

fn detach_tree(root: &File, recursive: bool) -> io::Result<File> {
    let mut flags =
        CLONE | libc::O_CLOEXEC as u32 | (libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW) as u32;
    if recursive {
        flags |= libc::AT_RECURSIVE as u32;
    }
    let descriptor =
        unsafe { libc::syscall(libc::SYS_open_tree, root.as_raw_fd(), c"".as_ptr(), flags) };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(descriptor as i32) })
}

/// Consumes the one incoming token. Its detached creation is a trusted setup
/// provenance precondition; kernel metadata alone does not establish that fact.
/// Returns an actually attached root; it mints no successor automatically.
#[derive(Debug)]
pub(super) struct AttachedSetupRoot {
    file: File,
    _credit: resources::ResourceCredit,
}

enum MountTarget<'a> {
    Display(&'a Path),
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    Beneath {
        anchor: &'a File,
        relative: &'a std::ffi::CStr,
    },
}

pub(super) fn attach_in_owning_namespace(
    incoming: File,
    owner: &File,
    display: &Path,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<AttachedSetupRoot, MountLeaseError> {
    attach_mount(
        incoming,
        owner,
        MountTarget::Display(display),
        resources,
        scope,
        active,
        MountRootKind::Tmpfs,
    )
}

fn attach_mount(
    incoming: File,
    owner: &File,
    target: MountTarget<'_>,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    kind: MountRootKind,
) -> Result<AttachedSetupRoot, MountLeaseError> {
    check(scope, active)?;
    let retained = resources.reserve(std::mem::size_of::<AttachedSetupRoot>(), 1, 0)?;
    let _temporary = resources.reserve(IO_METADATA_SCRATCH, 4, 0)?;
    let current = current_owner(resources)?;
    if namespace_identity(owner)? != namespace_identity(&current)? {
        return Err(MountLeaseError::Namespace);
    }
    let expected = mount_identity(&incoming, kind)?;
    let root = match target {
        MountTarget::Display(display) => {
            use std::os::unix::fs::OpenOptionsExt;
            if !display.is_absolute() || display.as_os_str().len() > 4096 {
                return Err(MountLeaseError::AttachedRoot);
            }
            let path = std::ffi::CString::new(display.as_os_str().as_bytes())
                .map_err(|_| MountLeaseError::AttachedRoot)?;
            move_mount_to(&incoming, libc::AT_FDCWD, &path, 0)?;
            let root = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(display)?;
            path_identity(display, expected)?;
            root
        }
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        MountTarget::Beneath { anchor, relative } => {
            let (parent, name) = mount_parent(anchor, relative)?;
            let parent = parent.as_ref().unwrap_or(anchor);
            // Only the post-move lookup may cross a mount boundary, at the
            // final component. The parent stays pinned across the move.
            let destination = open_mount_directory(parent, name, false)?;
            move_mount_to(&incoming, destination.as_raw_fd(), c"", MOVE_TO_EMPTY)?;
            drop(destination);
            open_mount_directory(parent, name, true)?
        }
    };
    if mount_identity(&root, kind)? != expected {
        return Err(MountLeaseError::AttachedRoot);
    }
    check(scope, active)?;
    // Close consumed token before returning the checked attached descriptor.
    drop(incoming);
    Ok(AttachedSetupRoot {
        file: root,
        _credit: retained,
    })
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
fn mount_parent<'path>(
    anchor: &File,
    relative: &'path std::ffi::CStr,
) -> Result<(Option<File>, &'path std::ffi::CStr), MountLeaseError> {
    let bytes = relative.to_bytes();
    if bytes.len() > 4096
        || bytes
            .split(|&b| b == b'/')
            .any(|component| component.len() > 255 || matches!(component, b"" | b"." | b".."))
    {
        return Err(MountLeaseError::AttachedRoot);
    }
    match bytes.iter().rposition(|&b| b == b'/') {
        None => Ok((None, relative)),
        Some(split) => {
            let path = std::ffi::CString::new(&bytes[..split])
                .map_err(|_| MountLeaseError::AttachedRoot)?;
            let parent = open_mount_directory(anchor, &path, false)?;
            let name =
                std::ffi::CStr::from_bytes_with_nul(&relative.to_bytes_with_nul()[split + 1..])
                    .map_err(|_| MountLeaseError::AttachedRoot)?;
            Ok((Some(parent), name))
        }
    }
}

fn move_mount_to(
    incoming: &File,
    target: i32,
    path: &std::ffi::CStr,
    flags: u32,
) -> io::Result<()> {
    if unsafe {
        libc::syscall(
            libc::SYS_move_mount,
            incoming.as_raw_fd(),
            c"".as_ptr(),
            target,
            path.as_ptr(),
            MOVE_FROM_EMPTY | flags,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
fn open_mount_directory(
    parent: &File,
    path: &std::ffi::CStr,
    attached: bool,
) -> Result<File, MountLeaseError> {
    use nix::fcntl::OFlag;
    use nix::fcntl::OpenHow;
    use nix::fcntl::ResolveFlag;
    use nix::fcntl::openat2;
    let mut resolve = ResolveFlag::RESOLVE_BENEATH | ResolveFlag::RESOLVE_NO_SYMLINKS;
    let access = if attached {
        OFlag::O_RDONLY
    } else {
        resolve |= ResolveFlag::RESOLVE_NO_XDEV;
        OFlag::O_PATH
    };
    let how = OpenHow::new()
        .flags(access | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC)
        .resolve(resolve);
    openat2(parent, path, how)
        .map(File::from)
        .map_err(|error| io::Error::from(error).into())
}

/// Never-used archive setup authority. No execution index or fabricated
/// process record exists until the whole command mints first-execute admission.
#[derive(Debug)]
pub(super) struct InitialRepositoryMount {
    clone: AttachedMountClone,
    _control: resources::ResourceCredit,
    retirement: Option<super::progress::command::RepositoryWorkspaceRetirementGuard>,
}
impl InitialRepositoryMount {
    pub(super) fn bind(
        root: &RepositoryPhysicalRootBuilder,
        clone: AttachedMountClone,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, MountLeaseError> {
        let control = root.resources.reserve(
            std::mem::size_of::<Self>() - std::mem::size_of::<AttachedMountClone>(),
            0,
            0,
        )?;
        let initial = Self {
            clone,
            _control: control,
            retirement: None,
        };
        initial.check_binding(root, scope, active)?;
        Ok(initial)
    }
    pub(super) fn with_retirement_guard(
        mut self,
        guard: super::progress::command::RepositoryWorkspaceRetirementGuard,
    ) -> Self {
        self.retirement = Some(guard);
        self
    }
    pub(super) fn into_clone_for_finalize(
        self,
        progress: &super::progress::RepositoryWorkspaceProgress,
        domain: &Arc<domain::NativeMountDomain>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<AttachedMountClone, MountLeaseError> {
        let root = progress.builder();
        self.check_binding(root, scope, active)?;
        domain.check_root(&root.reservation, &root.resources, scope, active)?;
        domain.check_clone(&self.clone, scope, active)?;
        if progress.transcript().reservation() != &root.reservation
            || progress.transcript().current().mode() != RepositoryWorkspaceMode::Archive
        {
            return Err(MountLeaseError::Request);
        }
        Ok(self.clone)
    }
    pub(super) fn check_binding(
        &self,
        root: &RepositoryPhysicalRootBuilder,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), MountLeaseError> {
        check(scope, active)?;
        if root.mode != RepositoryWorkspaceMode::Archive
            || root.frozen_archive_quota.is_some()
            || self.clone.attached != root.identity
            || identity(&root.file)? != root.identity
            || !same_backing(self.clone.detached, root.identity)
            || !Arc::ptr_eq(&self.clone.resources, &root.resources)
            || !self
                .clone
                .backing
                .as_ref()
                .is_some_and(|backing| Arc::ptr_eq(backing, &root.backing))
        {
            return Err(MountLeaseError::Request);
        }
        root.backing
            .matches(&root.resources, RepositoryWorkspaceMode::Archive)?;
        if backing_identity(&root.file, RepositoryWorkspaceMode::Archive)? != root.identity {
            return Err(MountLeaseError::AttachedRoot);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct RepositoryMountLease {
    reservation: Arc<RepositoryWorkspaceReservation>,
    root: RootIdentity,
    index: usize,
    predecessor: CreditedMountPredecessor,
    clone: AttachedMountClone,
}

#[derive(Debug)]
struct CreditedMountPredecessor {
    state: Arc<RepositoryWorkspaceState>,
    credit: ImageDescriptorReservation,
}

impl CreditedMountPredecessor {
    fn new(
        state: &Arc<RepositoryWorkspaceState>,
        resources: &RepositoryRootResources,
    ) -> Result<Self, PhysicalRootError> {
        let credit = resources.reserve_body_bytes(
            state
                .retained_storage_bytes()
                .map_err(|_| PhysicalRootError::Resource)?,
        )?;
        Ok(Self {
            state: state.clone(),
            credit,
        })
    }

    fn advance(self, next: &Arc<RepositoryWorkspaceState>) -> Result<Self, PhysicalRootError> {
        let next_bytes = next
            .retained_storage_bytes()
            .map_err(|_| PhysicalRootError::Resource)?;
        let Self {
            state: previous,
            mut credit,
        } = self;
        // Progress retains the canonical history independently. The mount
        // lease has only one extra predecessor, so retire its old alias before
        // resizing the lease's credit and taking the new alias.
        drop(previous);
        let previous_bytes = credit.charged_bytes();
        if next_bytes > previous_bytes {
            credit
                .try_grow_reported(next_bytes - previous_bytes)
                .map_err(PhysicalRootError::retained_budget_error)?;
        } else if next_bytes < previous_bytes {
            credit
                .shrink_to(next_bytes)
                .map_err(|_| PhysicalRootError::Resource)?;
        }
        Ok(Self {
            state: next.clone(),
            credit,
        })
    }
}

#[derive(Debug)]
pub(super) struct RepositoryMountAttempt {
    request: Arc<CoveredWorkspaceRequest>,
    reservation: Arc<RepositoryWorkspaceReservation>,
    root: RootIdentity,
    clone: AttachedMountClone,
}
#[derive(Debug)]
pub(super) struct MountInFlight {
    reservation: Arc<RepositoryWorkspaceReservation>,
    root: RootIdentity,
    request: Arc<CoveredWorkspaceRequest>,
    owner: Arc<MountNamespacePin>,
    namespace: NamespaceIdentity,
    incoming: RootIdentity,
    backing: Arc<RepositoryRootBacking>,
    _credit: resources::ResourceCredit,
}
#[derive(Debug)]
pub(super) struct PendingMountLease {
    reservation: Arc<RepositoryWorkspaceReservation>,
    root: RootIdentity,
    request: Arc<CoveredWorkspaceRequest>,
    successor: AttachedMountClone,
    credit: ImageDescriptorReservation,
}

/// Constructed only from a closed request/root-bound reap proof and actual
/// native progress after bounded snapshot/immutable record acceptance. Fixed
/// primitive test drivers exercise the same sequence with their actual reaper.
#[derive(Debug)]
pub(super) struct QuiescedMountCompletion<'record> {
    record: &'record RepositoryWorkspaceRecord,
    root: RootIdentity,
}

impl<'a> QuiescedMountCompletion<'a> {
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn from_reaped_record(
        progress: &'a super::progress::RepositoryWorkspaceProgress,
        proof: &super::process_owner::ReapedBinding,
    ) -> Result<Self, PhysicalRootError> {
        let record = progress
            .transcript()
            .records()
            .last()
            .ok_or(PhysicalRootError::Snapshot)?;
        let root = progress.builder().identity;
        proof.verify(record.request(), root)?;
        Ok(Self { record, root })
    }
}
impl RepositoryMountLease {
    pub(super) fn into_clone_for_finalize(
        self,
        progress: &super::progress::RepositoryWorkspaceProgress,
        domain: &Arc<domain::NativeMountDomain>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<AttachedMountClone, MountLeaseError> {
        let root = progress.builder();
        domain.check_root(&root.reservation, &root.resources, scope, active)?;
        domain.check_clone(&self.clone, scope, active)?;
        root.check_writable_backing()?;
        if self.reservation != root.reservation
            || progress.transcript().reservation() != &self.reservation
            || self.index != progress.transcript().records().len()
            || &self.predecessor.state != progress.transcript().current()
            || progress.transcript().current().mode() != RepositoryWorkspaceMode::Process
            || root.identity != self.root
            || !same_backing(self.clone.detached, self.root)
            || !self
                .clone
                .backing
                .as_ref()
                .is_some_and(|backing| Arc::ptr_eq(backing, &root.backing))
        {
            return Err(MountLeaseError::Request);
        }
        Ok(self.clone)
    }
    /// Native deterministic mutation has already captured the actual root and
    /// accepted precisely this next record. No child or usable alias is live.
    pub(super) fn advance_trusted(
        mut self,
        progress: &super::progress::RepositoryWorkspaceProgress,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, MountLeaseError> {
        check(scope, active)?;
        let root = progress.builder();
        root.check_writable_backing()?;
        let transcript = progress.transcript();
        let record = transcript
            .records()
            .last()
            .ok_or(MountLeaseError::Completion)?;
        if record.request().reservation() != &self.reservation
            || record.request().index() != self.index
            || record.request().predecessor() != &self.predecessor.state
            || matches!(
                record.request().operation(),
                RepositoryWorkspaceOperation::Execute(_)
            )
            || root.identity != self.root
            || transcript.records().len()
                != self
                    .index
                    .checked_add(1)
                    .ok_or(MountLeaseError::Completion)?
            || !self
                .clone
                .backing
                .as_ref()
                .is_some_and(|backing| Arc::ptr_eq(backing, &root.backing))
        {
            return Err(MountLeaseError::Completion);
        }
        self.index = self
            .index
            .checked_add(1)
            .ok_or(MountLeaseError::Completion)?;
        self.predecessor = self.predecessor.advance(record.next()).map_err(|error| {
            error.at_workspace_allocation(scope, WorkspaceAllocationPhase::MountPredecessor)
        })?;
        Ok(self)
    }
    fn validate_request(
        &self,
        root: &RepositoryPhysicalRootBuilder,
        request: &RepositoryWorkspaceRequest,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), MountLeaseError> {
        check(scope, active)?;
        root.check_writable_backing()?;
        if request.reservation() != &self.reservation
            || request.reservation() != &root.reservation
            || request.index() != self.index
            || request.predecessor() != &self.predecessor.state
            || root.identity != self.root
            || !self
                .clone
                .backing
                .as_ref()
                .is_some_and(|backing| Arc::ptr_eq(backing, &root.backing))
        {
            return Err(MountLeaseError::Request);
        }
        if !matches!(
            request.operation(),
            RepositoryWorkspaceOperation::Execute(_)
        ) {
            return Err(MountLeaseError::UnsupportedOperation);
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn begin(
        self,
        root: &RepositoryPhysicalRootBuilder,
        request: RepositoryWorkspaceRequest,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<RepositoryMountAttempt, MountLeaseError> {
        let request = CoveredWorkspaceRequest::empty(request, &root.resources)?;
        self.begin_covered(root, request, scope, active)
    }

    pub(super) fn begin_covered(
        self,
        root: &RepositoryPhysicalRootBuilder,
        request: Arc<CoveredWorkspaceRequest>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<RepositoryMountAttempt, MountLeaseError> {
        self.validate_request(root, request.request(), scope, active)?;
        let Self {
            reservation,
            root,
            clone: mut attached,
            predecessor,
            index: _,
        } = self;
        // The checked request is now the only transition authority. Keep the
        // covered command history, and retire the consumed lease's predecessor
        // alias before admitting the incoming request or launcher.
        drop(predecessor);
        attached.credit.grow_bytes(request.owned_bytes())?;
        Ok(RepositoryMountAttempt {
            request,
            reservation,
            root,
            clone: attached,
        })
    }
}
impl RepositoryMountAttempt {
    /// Only fixed native launch setup may borrow this descriptor for bwrap's
    /// --userns argument. A source/root reader has no route to this type.
    pub(super) fn owning_user_namespace(&self) -> BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.clone.owner.as_fd()
    }
    /// Test/native transport consumes the token on success OR failure. No
    /// callback/reader is retained. The retained owner keeps exact setup context.
    fn transfer(
        self,
        root: &RepositoryPhysicalRootBuilder,
        socket: BorrowedFd<'_>,
        nonce: &[u8; 16],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<MountInFlight, MountLeaseError> {
        check(scope, active)?;
        if root.identity != self.root || root.reservation != self.reservation {
            return Err(MountLeaseError::Request);
        }
        let backing = self
            .clone
            .backing
            .as_ref()
            .ok_or(MountLeaseError::Request)?
            .clone();
        send_incoming(
            socket,
            &root.file,
            &self.clone.token,
            &self.clone.owner,
            nonce,
            self.request.request().index(),
        )?;
        check(scope, active)?;
        // Keep the consumed token closed, while retaining its prepaid owner and
        // metadata credits until the successor replaces the old attempt.
        let AttachedMountClone {
            token,
            owner,
            attached,
            detached,
            namespace,
            resources,
            backing: _prior_backing,
            credit,
        } = self.clone;
        drop(token);
        drop(resources);
        let _ = attached;
        Ok(MountInFlight {
            owner,
            namespace,
            incoming: detached,
            backing,
            _credit: credit,
            reservation: self.reservation,
            root: self.root,
            request: self.request,
        })
    }
}
impl MountInFlight {
    fn stage(
        self,
        mut successor: AttachedMountClone,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<PendingMountLease, MountLeaseError> {
        check(scope, active)?;
        if !self.backing.belongs_to(&successor.resources)
            || successor.namespace != self.namespace
            || successor.attached != self.incoming
            || !same_backing(successor.detached, self.root)
            || successor.detached.mount == successor.attached.mount
        {
            return Err(MountLeaseError::AttachedRoot);
        }
        if successor
            .backing
            .as_ref()
            .is_some_and(|backing| !Arc::ptr_eq(backing, &self.backing))
        {
            return Err(MountLeaseError::AttachedRoot);
        }
        successor.backing = Some(self.backing.clone());
        let credit = successor.resources.reserve_body_bytes(add(
            std::mem::size_of::<PendingMountLease>(),
            self.request.owned_bytes(),
        )?)?;
        Ok(PendingMountLease {
            successor,
            reservation: self.reservation,
            root: self.root,
            request: self.request,
            credit,
        })
    }
}
impl PendingMountLease {
    // Initial trusted setup also stages its pre-payload successor; it does not
    // grant a usable lease until the first real completion is accepted.
    fn bootstrap(
        root: &RepositoryPhysicalRootBuilder,
        request: RepositoryWorkspaceRequest,
        mut successor: AttachedMountClone,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, MountLeaseError> {
        let request = CoveredWorkspaceRequest::empty(request, &root.resources)?;
        check(scope, active)?;
        if !Arc::ptr_eq(&successor.resources, &root.resources)
            || request.request().reservation() != &root.reservation
            || successor.attached != root.identity
            || identity(&root.file)? != root.identity
            || !same_backing(successor.detached, root.identity)
        {
            return Err(MountLeaseError::Request);
        }
        if !matches!(
            request.request().operation(),
            RepositoryWorkspaceOperation::Execute(_)
        ) {
            return Err(MountLeaseError::UnsupportedOperation);
        }
        if successor
            .backing
            .as_ref()
            .is_some_and(|backing| !Arc::ptr_eq(backing, &root.backing))
        {
            return Err(MountLeaseError::Request);
        }
        successor.backing = Some(root.backing.clone());
        let credit = successor
            .resources
            .reserve_body_bytes(add(std::mem::size_of::<Self>(), request.owned_bytes())?)?;
        Ok(Self {
            reservation: root.reservation.clone(),
            root: root.identity,
            request,
            successor,
            credit,
        })
    }
    pub(super) fn accept(
        self,
        completion: QuiescedMountCompletion<'_>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<RepositoryMountLease, MountLeaseError> {
        check(scope, active)?;
        if self.successor.backing.is_none()
            || completion.root != self.root
            || completion.record.request() != self.request.request()
            || completion.record.next().reservation() != &self.reservation
        {
            return Err(MountLeaseError::Completion);
        }
        let index = self
            .request
            .request()
            .index()
            .checked_add(1)
            .ok_or(MountLeaseError::Completion)?;
        let Self {
            reservation,
            root,
            request,
            successor,
            credit,
        } = self;
        // The immutable record now carries the accepted history. The pending
        // request is finished and its debit must not follow the live token.
        drop(request);
        drop(credit);
        let predecessor = CreditedMountPredecessor::new(completion.record.next(), &successor.resources)
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::MountPredecessor)
            })?;
        Ok(RepositoryMountLease {
            clone: successor,
            reservation,
            root,
            index,
            predecessor,
        })
    }
}

fn send_incoming(
    socket: BorrowedFd<'_>,
    root: &File,
    token: &File,
    owner: &File,
    nonce: &[u8; 16],
    index: usize,
) -> Result<(), MountLeaseError> {
    send_mount_attachment(
        socket,
        [root, token, owner],
        wire::Kind::Incoming,
        nonce,
        index,
    )
}

fn send_mount_attachment(
    socket: BorrowedFd<'_>,
    roots: [&File; 3],
    kind: wire::Kind,
    nonce: &[u8; 16],
    index: usize,
) -> Result<(), MountLeaseError> {
    use std::os::fd::AsFd;

    let frame = wire::Frame::new(
        kind,
        *nonce,
        u64::try_from(index).map_err(|_| MountLeaseError::Request)?,
    );
    wire::send(socket, &frame, &roots.map(AsFd::as_fd))?;
    Ok(())
}

#[cfg(test)]
#[path = "repository_mount_lease/native_fixture.rs"]
mod native_fixture;
#[cfg(test)]
#[path = "repository_mount_lease/native_tests.rs"]
mod native_tests;
#[cfg(test)]
#[path = "repository_mount_lease/tests.rs"]
mod tests;
