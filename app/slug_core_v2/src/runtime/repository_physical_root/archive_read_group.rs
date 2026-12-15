//! Closed native packing of detached, sealed Archive read descriptors.

use std::ffi::CStr;
use std::os::fd::AsFd;

use wire::Frame;
use wire::Kind;
use wire::RunMode;
use wire::ViewEntry;

use super::domain::NativeMountDomain;
use super::*;
use crate::runtime::repository_physical_root::process_owner::ProcessLaunch;
use crate::runtime::repository_physical_root::process_owner::ReapedCapture;
use crate::runtime::repository_physical_root::progress::command::RepositoryProcessJob;
use crate::runtime::repository_physical_root::read_view::ArchiveReadFile;

const MAX_MEMBERS: usize = wire::MAX_ARCHIVE_READ_GROUP_MEMBERS;
// The private slot loop bounds directory creation. Leave quota headroom for
// the kernel's tmpfs metadata, which also consumes inode credits.
const QUOTA: (u64, u64) = (4096, 64);
const OPTIONS: &CStr = c"size=4096,nr_inodes=64,mode=0700";

fn with_slot<T>(
    index: usize,
    use_name: impl FnOnce(&CStr) -> Result<T, MountLeaseError>,
) -> Result<T, MountLeaseError> {
    if index >= MAX_MEMBERS {
        return Err(MountLeaseError::Request);
    }
    let hex = b"0123456789abcdef";
    let name = [hex[index / 16], hex[index % 16], 0];
    use_name(CStr::from_bytes_with_nul(&name).unwrap())
}

pub(super) fn empty_parent(path: &CStr, count: usize) -> Result<File, MountLeaseError> {
    if !(2..=MAX_MEMBERS).contains(&count) {
        return Err(MountLeaseError::Request);
    }
    let flags = libc::MS_NOSUID | libc::MS_NODEV;
    if unsafe {
        libc::mount(
            c"tmpfs".as_ptr(),
            path.as_ptr(),
            c"tmpfs".as_ptr(),
            flags,
            OPTIONS.as_ptr().cast(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    // The fixed path was created on the private helper scaffold.
    let attached = File::open(Path::new(std::ffi::OsStr::from_bytes(path.to_bytes())))?;
    for index in 0..count {
        with_slot(index, |name| {
            if unsafe { libc::mkdirat(attached.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                return Err(io::Error::last_os_error().into());
            }
            Ok(())
        })?;
    }
    if unsafe {
        libc::mount(
            std::ptr::null(),
            path.as_ptr(),
            std::ptr::null(),
            flags | libc::MS_REMOUNT | libc::MS_RDONLY,
            std::ptr::null(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let parent = detach_tree(&attached, false)?;
    check_parent(&parent, count)?;
    Ok(parent)
}

fn check_parent(file: &File, count: usize) -> Result<RootIdentity, MountLeaseError> {
    readonly::check_readonly(file)?;
    // open_tree returns a mount token (O_PATH). The quota check need not
    // reopen it as an ordinary directory descriptor.
    let facts = quota::facts_for_quota(file, QUOTA)?;
    if facts.used_inodes < count as u64 + 1 {
        return Err(MountLeaseError::AttachedRoot);
    }
    identity(file)
}

fn check_member(file: &File, expected: RootIdentity) -> Result<(), MountLeaseError> {
    readonly::check_readonly(file)?;
    if mount_identity(file, MountRootKind::ArchiveOverlay)? != expected {
        return Err(MountLeaseError::AttachedRoot);
    }
    Ok(())
}

fn open_member(
    parent: &File,
    index: usize,
    expected: RootIdentity,
) -> Result<File, MountLeaseError> {
    let file = with_slot(index, |name| open_mount_directory(parent, name, true))?;
    check_member(&file, expected)?;
    Ok(file)
}

pub(super) fn attach_member(
    parent: &File,
    index: usize,
    file: &File,
    row: &ViewEntry,
) -> Result<(), MountLeaseError> {
    let expected = identity_from_row(row);
    check_member(file, expected)?;
    let destination = with_slot(index, |name| open_mount_directory(parent, name, false))?;
    move_mount_to(file, destination.as_raw_fd(), c"", MOVE_TO_EMPTY)?;
    drop(destination);
    open_member(parent, index, expected)?;
    Ok(())
}

fn identity_from_row(row: &ViewEntry) -> RootIdentity {
    RootIdentity {
        device: row.device,
        inode: row.inode,
        mount: row.mount,
    }
}

#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct ArchiveReadGroup {
    parent: File,
    identity: RootIdentity,
    // The parent pins every child until the last group owner closes it.
    _backings: Vec<Arc<RepositoryRootBacking>>,
    _credit: ResourceCredit,
}

impl ArchiveReadGroup {
    pub(in crate::runtime::repository_physical_root) fn member(
        &self,
        index: usize,
        expected: RootIdentity,
    ) -> Result<File, PhysicalRootError> {
        open_member(&self.parent, index, expected).map_err(PhysicalRootError::mount)
    }
}

pub(in crate::runtime::repository_physical_root) struct PackArchiveReadGroup {
    display: slug_workspace_v2::NormalizedAbsolutePath,
    domain: Arc<NativeMountDomain>,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    retirement: RepositoryWorkspaceRetirementObserver,
    pins: Vec<Arc<ArchiveReadFile>>,
    views: Vec<ViewEntry>,
    backings: Vec<Arc<RepositoryRootBacking>>,
    pending: Option<ArchiveReadGroup>,
    parent_credit: Option<ResourceCredit>,
    nonce: Option<[u8; 16]>,
    _control: ResourceCredit,
    admitted_job: Option<RepositoryProcessJob>,
}

pub(in crate::runtime::repository_physical_root) struct ArchiveGroupMember {
    pub(in crate::runtime::repository_physical_root) reservation:
        Arc<RepositoryWorkspaceReservation>,
    pub(in crate::runtime::repository_physical_root) read: Arc<ArchiveReadFile>,
    pub(in crate::runtime::repository_physical_root) identity: RootIdentity,
    pub(in crate::runtime::repository_physical_root) backing: Arc<RepositoryRootBacking>,
    pub(in crate::runtime::repository_physical_root) frozen: Option<FrozenArchiveQuota>,
}

impl PackArchiveReadGroup {
    pub(in crate::runtime::repository_physical_root) fn new(
        members: impl ExactSizeIterator<Item = ArchiveGroupMember>,
        domain: Arc<NativeMountDomain>,
        scope: Arc<SourceServiceScope>,
        resources: Arc<RepositoryRootResources>,
        retirement: RepositoryWorkspaceRetirementObserver,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        let count = members.len();
        if !(2..=MAX_MEMBERS).contains(&count) {
            return Err(PhysicalRootError::Reservation);
        }
        check(&scope, active)?;
        check_bank(&scope, &resources)?;
        let display_bytes = add(
            arc_bytes::<std::path::PathBuf>()?,
            wire::ARCHIVE_READ_GROUP_ROOT.len(),
        )?;
        let view_storage =
            count * (std::mem::size_of::<ViewEntry>() + std::mem::size_of::<Arc<ArchiveReadFile>>());
        let mut control =
            resources.reserve(add(add(std::mem::size_of::<Self>(), display_bytes)?, view_storage)?, 0, 0)?;
        let parent_credit = resources.reserve(
            add(
                arc_bytes::<ArchiveReadGroup>()?,
                count * std::mem::size_of::<Arc<RepositoryRootBacking>>(),
            )?,
            1,
            QUOTA.0,
        )?;
        let display = slug_workspace_v2::NormalizedAbsolutePath::new(wire::ARCHIVE_READ_GROUP_ROOT)
            .map_err(|_| PhysicalRootError::Reservation)?;
        let mut pins = Vec::with_capacity(count);
        let mut views = Vec::with_capacity(count);
        let mut backings = Vec::with_capacity(count);
        for ArchiveGroupMember {
            reservation,
            read,
            identity: expected,
            backing,
            frozen,
        } in members
        {
            domain
                .check_root(&reservation, &resources, &scope, active)
                .map_err(PhysicalRootError::mount)?;
            check_member(&read.file, expected).map_err(PhysicalRootError::mount)?;
            backing.matches_data(&resources, RepositoryWorkspaceMode::Archive, frozen)?;
            let RootIdentity {
                device,
                inode,
                mount,
            } = expected;
            let path = reservation.display_root().as_path().as_os_str().as_bytes();
            if path.len() > 4096 {
                return Err(PhysicalRootError::Reservation);
            }
            // The launch owns only this view's actual display spelling.
            control.grow_bytes(add(path.len(), 1)?)?;
            views.push(ViewEntry {
                display: wire::exact_cstring(path)?,
                instance: reservation.instance().value(),
                device,
                inode,
                mount,
            });
            pins.push(read);
            backings.push(backing);
        }
        Ok(Self {
            display,
            domain,
            scope,
            resources,
            retirement,
            pins,
            views,
            backings,
            pending: None,
            parent_credit: Some(parent_credit),
            nonce: None,
            _control: control,
            admitted_job: None,
        })
    }

    pub(in crate::runtime::repository_physical_root) fn admit_during_retirement(
        mut self,
        drain: &RepositoryProcessJobDrain<'_>,
    ) -> Result<Self, PhysicalRootError> {
        self.admitted_job = Some(drain.begin_archive_pack_job(&self.retirement)?);
        Ok(self)
    }

    fn check_members(&self, group: &ArchiveReadGroup) -> Result<(), PhysicalRootError> {
        for (index, row) in self.views.iter().enumerate() {
            self.scope.check()?;
            group.member(index, identity_from_row(row))?;
        }
        Ok(())
    }
}

impl ProcessLaunch for PackArchiveReadGroup {
    type Output = Arc<ArchiveReadGroup>;

    fn mode(&self) -> RunMode {
        RunMode::PackArchiveReadGroup
    }
    fn workspace(&self) -> &slug_workspace_v2::NormalizedAbsolutePath {
        self.scope.workspace()
    }
    fn display_root(&self) -> &slug_workspace_v2::NormalizedAbsolutePath {
        &self.display
    }
    fn request(&self) -> Option<&RepositoryWorkspaceRequest> {
        None
    }
    fn covered_request_owner(&self) -> Option<Arc<CoveredWorkspaceRequest>> {
        None
    }
    fn root_identity(&self) -> Option<RootIdentity> {
        self.pending.as_ref().map(|group| group.identity)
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
    fn take_admitted_job(&mut self) -> Option<RepositoryProcessJob> {
        self.admitted_job.take()
    }
    fn views(&self) -> &[ViewEntry] {
        &self.views
    }
    fn namespace(&self) -> Result<Option<BorrowedFd<'_>>, PhysicalRootError> {
        Ok(Some(self.domain.borrow_namespace()))
    }
    fn bind_attempt(&mut self, nonce: &[u8; 16]) -> Result<(), PhysicalRootError> {
        if self.nonce.replace(*nonce).is_some() {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }
    fn transfer(
        &mut self,
        socket: BorrowedFd<'_>,
        nonce: &[u8; 16],
    ) -> Result<(), PhysicalRootError> {
        for (index, (pin, row)) in self.pins.iter().zip(&self.views).enumerate() {
            self.scope.check()?;
            check_member(&pin.file, identity_from_row(row)).map_err(PhysicalRootError::mount)?;
            let mut frame = Frame::new(Kind::Incoming, *nonce, 0);
            frame.words[0] = index as u64;
            wire::send(socket, &frame, &[pin.file.as_fd()])?;
        }
        Ok(())
    }
    fn verify_successor(
        &mut self,
        _attached: File,
        _token: File,
        _userns: File,
        _words: [u64; 8],
        _quota: Option<[u64; 8]>,
    ) -> Result<(), PhysicalRootError> {
        Err(PhysicalRootError::Mode)
    }
    fn verify_archive_read_group(&mut self, parent: File) -> Result<(), PhysicalRootError> {
        let identity = check_parent(&parent, self.views.len()).map_err(PhysicalRootError::mount)?;
        let group = ArchiveReadGroup {
            parent,
            identity,
            _backings: std::mem::take(&mut self.backings),
            _credit: self
                .parent_credit
                .take()
                .ok_or(PhysicalRootError::Reservation)?,
        };
        self.check_members(&group)?;
        self.pending = Some(group);
        Ok(())
    }
    fn finish_reaped(
        mut self,
        capture: ReapedCapture,
        active: &dyn Fn() -> bool,
    ) -> Result<Self::Output, PhysicalRootError> {
        let group = self.pending.take().ok_or(PhysicalRootError::Reservation)?;
        capture.binding().verify_finalize_attempt(
            group.identity,
            self.mode(),
            &self.nonce.ok_or(PhysicalRootError::Reservation)?,
        )?;
        if capture.return_code() != 0
            || !capture.stdout().is_empty()
            || !capture.stderr().is_empty()
        {
            return Err(PhysicalRootError::Reservation);
        }
        let _lookup = self.resources.reserve(0, 1, 0)?;
        check(&self.scope, active)?;
        self.check_members(&group)?;
        Ok(Arc::new(group))
    }
}
