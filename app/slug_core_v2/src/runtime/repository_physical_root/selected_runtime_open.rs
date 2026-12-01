//! Broker-owned reads from the certified, sealed runtime mount.
use std::ffi::CStr;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt;

use nix::fcntl::OFlag;
use nix::fcntl::OpenHow;
use nix::fcntl::ResolveFlag;
use nix::fcntl::openat2;
use slug_loading_v2::GuestLookupError;
use slug_loading_v2::GuestNamespaceOperation;

use super::*;

#[path = "selected_runtime_open_channel.rs"]
mod channel;
pub(in crate::runtime) use channel::OPEN_PATH_BYTES;
pub(in crate::runtime) use channel::OpenChannel;

pub(in crate::runtime) enum OpenResult<T> {
    File(T),
    Error(OpenError),
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub(in crate::runtime) enum PathUse {
    Read = 0,
    Metadata = 1,
    Execute = 2,
    ReadLink = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum OpenError {
    NoEntry,
    NotDirectory,
    Exists,
    IsDirectory,
    NotSymlink,
}

impl OpenError {
    pub(in crate::runtime) fn errno(self) -> i32 {
        match self {
            Self::NoEntry => libc::ENOENT,
            Self::NotDirectory => libc::ENOTDIR,
            Self::Exists => libc::EEXIST,
            Self::IsDirectory => libc::EISDIR,
            Self::NotSymlink => libc::EINVAL,
        }
    }
}

pub(in crate::runtime) struct SealedPath<'a> {
    file: File,
    _credit: resources::ResourceCredit,
    _mount: &'a AttachedMountClone,
}

impl AsFd for SealedPath<'_> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}

impl SelectedWorkspace {
    #[cfg(test)]
    pub(in crate::runtime) fn serve_runtime_read(
        &self,
        channel: &mut OpenChannel<impl AsFd>,
        active: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        channel.serve(|path| {
            self.open_runtime_read(path, active)
                .map_err(|error| match error {
                    PhysicalRootError::Io(error) => error,
                    _ => io::ErrorKind::PermissionDenied.into(),
                })
        })
    }

    #[cfg(test)]
    pub(in crate::runtime) fn open_runtime_read(
        &self,
        path: &CStr,
        active: &dyn Fn() -> bool,
    ) -> Result<OpenResult<SealedPath<'_>>, PhysicalRootError> {
        open_runtime(
            &self.volume.root.mount,
            self.volume.tool_mounts.as_ref(),
            &self._facts,
            &self._scope,
            path,
            PathUse::Read,
            active,
        )
    }
}

/// The caller retains the certified mount and its workspace through reap.
pub(super) fn open_runtime<'a>(
    mount: &'a AttachedMountClone,
    tool_mounts: Option<&'a MountedToolViews>,
    facts: &ObservedGuestNamespaceFacts,
    scope: &SourceServiceScope,
    path: &CStr,
    purpose: PathUse,
    active: &dyn Fn() -> bool,
) -> Result<OpenResult<SealedPath<'a>>, PhysicalRootError> {
    check(scope, active)?;
    let spelling = path.to_str().map_err(|_| PhysicalRootError::Mode)?;
    let operation = match purpose {
        PathUse::Read | PathUse::Execute => GuestNamespaceOperation::ReadRegular,
        PathUse::Metadata => GuestNamespaceOperation::Stat,
        PathUse::ReadLink => GuestNamespaceOperation::Lstat,
    };
    let mut crossed_tool = false;
    let node = facts.lookup_with(spelling, operation, &mut |node, _| {
        crossed_tool |=
            tool_mounts.is_some_and(|views| views.route(Path::new(node.path())).is_some());
        runtime_node(node)
    });
    readonly::check_readonly(&mount.token).map_err(PhysicalRootError::mount)?;
    let _request = mount
        .resources
        .reserve(path.to_bytes_with_nul().len(), 1, 0)?;
    let actual = |flags, expected| {
        let direct = mount_open(&mount.token, path, flags, ResolveFlag::empty());
        if !crossed_tool {
            return Ok(direct);
        }
        if !direct
            .as_ref()
            .is_err_and(|error| error.raw_os_error() == Some(libc::EXDEV))
        {
            return Err(PhysicalRootError::Snapshot);
        }
        let _route = mount.resources.reserve(4 * OPEN_PATH_BYTES, 2, 0)?;
        let witnessed = facts.lookup_with_absence(
            spelling,
            operation,
            &mut |node, _| {
                runtime_node(node)
                    && check(scope, active).is_ok()
                    && verify_route(mount, tool_mounts, facts, node).is_ok()
            },
            &mut |parent, name| verify_absence(mount, tool_mounts, parent, name).is_ok(),
        );
        match (expected, witnessed) {
            (None, Ok(_)) => {}
            (Some(error), Err(actual)) if error == actual => {}
            _ => return Err(PhysicalRootError::Snapshot),
        }
        Ok(rooted_open(&mount.token, path, flags, ResolveFlag::empty()))
    };
    let lookup_flags = OFlag::O_PATH
        | if purpose == PathUse::ReadLink {
            OFlag::O_NOFOLLOW
        } else {
            OFlag::empty()
        };
    let node = match node {
        Ok(node) => node,
        Err(error) => {
            let expected = match error {
                GuestLookupError::Missing => OpenError::NoEntry,
                GuestLookupError::NotDirectory => OpenError::NotDirectory,
                _ => return Err(PhysicalRootError::Mode),
            };
            // Retain an observed absent errno only if the sealed kernel
            // namespace agrees for the exact original spelling.
            match actual(lookup_flags, Some(error))? {
                Err(error) if error.raw_os_error() == Some(expected.errno()) => {
                    check(scope, active)?;
                    return Ok(OpenResult::Error(expected));
                }
                _ => return Err(PhysicalRootError::Snapshot),
            }
        }
    };
    if !node.read_only() {
        return Err(PhysicalRootError::Mode);
    }
    let credit = mount.resources.reserve(2 * (node.path().len() + 1), 1, 0)?;
    let canonical = CString::new(node.path()).map_err(|_| PhysicalRootError::Snapshot)?;
    let (file, identity) = catalogue_open(
        mount,
        tool_mounts,
        &canonical,
        match purpose {
            PathUse::Read => OFlag::O_RDONLY,
            PathUse::Metadata | PathUse::Execute | PathUse::ReadLink => lookup_flags,
        },
    )?;
    let metadata = file.metadata()?;
    let shape_matches = match node.kind() {
        GuestNamespaceNodeKind::RegularFile(digest) => {
            metadata.is_file() && metadata.len() == digest.size_bytes()
        }
        GuestNamespaceNodeKind::Directory => {
            matches!(purpose, PathUse::Metadata | PathUse::ReadLink) && metadata.is_dir()
        }
        GuestNamespaceNodeKind::Symlink => {
            purpose == PathUse::ReadLink && metadata.file_type().is_symlink()
        }
    };
    if !shape_matches
        || metadata.dev() != identity.device
        || metadata.mode() & 0o7777 != node.mode() & 0o7777
    {
        return Err(PhysicalRootError::Snapshot);
    }
    if canonical.as_c_str() != path {
        let named_file = actual(lookup_flags, None)??;
        let named = named_file.metadata()?;
        if (named.dev(), named.ino()) != (metadata.dev(), metadata.ino())
            || (crossed_tool && descriptor_mount_id(&named_file)? != identity.mount)
        {
            return Err(PhysicalRootError::Snapshot);
        }
    }
    if purpose == PathUse::ReadLink {
        if node.kind() != GuestNamespaceNodeKind::Symlink {
            check(scope, active)?;
            return Ok(OpenResult::Error(OpenError::NotSymlink));
        }
        let literal = facts.link_target(node).ok_or(PhysicalRootError::Snapshot)?;
        let _link_credit = mount.resources.reserve(OPEN_PATH_BYTES, 0, 0)?;
        let mut bytes = [0; OPEN_PATH_BYTES];
        let length = read_sealed_link(&file, &mut bytes)?;
        if &bytes[..length] != literal.as_bytes() {
            return Err(PhysicalRootError::Snapshot);
        }
    }
    check(scope, active)?;
    Ok(OpenResult::File(SealedPath {
        file,
        _credit: credit,
        _mount: mount,
    }))
}

fn runtime_node(node: &slug_loading_v2::GuestNamespaceNode) -> bool {
    node.path() != wire::SELECTED_SCRATCH_ROOT
        && !matches!(node.binding(), GuestNamespaceBinding::ScratchEntry { .. })
}

fn catalogue_open(
    mount: &AttachedMountClone,
    views: Option<&MountedToolViews>,
    path: &CStr,
    flags: OFlag,
) -> io::Result<(File, RootIdentity)> {
    let canonical = Path::new(std::ffi::OsStr::from_bytes(path.to_bytes()));
    let Some((tool, suffix)) = views.and_then(|views| views.route(canonical)) else {
        let file = mount_open(&mount.token, path, flags, ResolveFlag::RESOLVE_NO_SYMLINKS)?;
        return Ok((file, mount.detached));
    };
    let suffix = if suffix.as_os_str().is_empty() {
        Path::new(".")
    } else {
        suffix
    };
    let suffix = CString::new(suffix.as_os_str().as_bytes())?;
    let file = mount_open(&tool.root, &suffix, flags, ResolveFlag::RESOLVE_NO_SYMLINKS)?;
    Ok((file, tool.identity))
}

fn verify_route(
    mount: &AttachedMountClone,
    views: Option<&MountedToolViews>,
    facts: &ObservedGuestNamespaceFacts,
    node: &slug_loading_v2::GuestNamespaceNode,
) -> Result<(), PhysicalRootError> {
    let path = CString::new(node.path()).map_err(|_| PhysicalRootError::Snapshot)?;
    let (file, id) = catalogue_open(mount, views, &path, OFlag::O_PATH | OFlag::O_NOFOLLOW)?;
    let metadata = file.metadata()?;
    let matches = match node.kind() {
        GuestNamespaceNodeKind::Directory => metadata.is_dir(),
        GuestNamespaceNodeKind::RegularFile(digest) => {
            metadata.is_file() && metadata.len() == digest.size_bytes()
        }
        GuestNamespaceNodeKind::Symlink => {
            let literal = facts.link_target(node).ok_or(PhysicalRootError::Snapshot)?;
            let mut bytes = [0; OPEN_PATH_BYTES];
            let length = read_sealed_link(&file, &mut bytes)?;
            metadata.file_type().is_symlink() && &bytes[..length] == literal.as_bytes()
        }
    };
    if !matches || metadata.dev() != id.device || metadata.mode() & 0o7777 != node.mode() & 0o7777 {
        return Err(PhysicalRootError::Snapshot);
    }
    Ok(())
}

fn verify_absence(
    mount: &AttachedMountClone,
    views: Option<&MountedToolViews>,
    parent: &slug_loading_v2::GuestNamespaceNode,
    name: &str,
) -> Result<(), PhysicalRootError> {
    let path = CString::new(parent.path()).map_err(|_| PhysicalRootError::Snapshot)?;
    let (parent, _) = catalogue_open(mount, views, &path, OFlag::O_PATH | OFlag::O_DIRECTORY)?;
    let name = CString::new(name).map_err(|_| PhysicalRootError::Snapshot)?;
    match mount_open(
        &parent,
        &name,
        OFlag::O_PATH | OFlag::O_NOFOLLOW,
        ResolveFlag::RESOLVE_NO_SYMLINKS,
    ) {
        Err(error) if error.raw_os_error() == Some(libc::ENOENT) => Ok(()),
        _ => Err(PhysicalRootError::Snapshot),
    }
}

fn descriptor_mount_id(file: &File) -> io::Result<u64> {
    let mut stat = std::mem::MaybeUninit::<libc::statx>::zeroed();
    if unsafe {
        libc::statx(
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
            libc::STATX_MNT_ID,
            stat.as_mut_ptr(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let stat = unsafe { stat.assume_init() };
    if stat.stx_mask & libc::STATX_MNT_ID == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(stat.stx_mnt_id)
}

/// The descriptor pins the final symlink on the read-only runtime mount.
pub(in crate::runtime) fn read_sealed_link(file: &File, bytes: &mut [u8]) -> io::Result<usize> {
    let length = unsafe {
        libc::readlinkat(
            file.as_raw_fd(),
            c"".as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    if length < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(length as usize)
}

fn mount_open(root: &File, path: &CStr, flags: OFlag, extra: ResolveFlag) -> io::Result<File> {
    rooted_open(root, path, flags, ResolveFlag::RESOLVE_NO_XDEV | extra)
}

fn rooted_open(root: &File, path: &CStr, flags: OFlag, extra: ResolveFlag) -> io::Result<File> {
    openat2(
        root,
        path,
        OpenHow::new()
            .flags(flags | OFlag::O_CLOEXEC)
            .resolve(ResolveFlag::RESOLVE_IN_ROOT | ResolveFlag::RESOLVE_NO_MAGICLINKS | extra),
    )
    .map(File::from)
    .map_err(io::Error::from)
}
