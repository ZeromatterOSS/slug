//! Broker-owned reads from the certified, sealed runtime mount.
use std::ffi::CStr;
use std::os::fd::AsRawFd;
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
    let node = facts.lookup_with(spelling, operation, &mut |node, _| {
        node.path() != wire::SELECTED_SCRATCH_ROOT
            && !matches!(node.binding(), GuestNamespaceBinding::ScratchEntry { .. })
    });
    readonly::check_readonly(&mount.token).map_err(PhysicalRootError::mount)?;
    let _request = mount
        .resources
        .reserve(path.to_bytes_with_nul().len(), 1, 0)?;
    let actual = |flags, resolve| mount_open(&mount.token, path, flags, resolve);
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
            match actual(lookup_flags, ResolveFlag::empty()) {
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
    let credit = mount.resources.reserve(node.path().len() + 1, 1, 0)?;
    let canonical = CString::new(node.path()).map_err(|_| PhysicalRootError::Snapshot)?;
    let file = mount_open(
        &mount.token,
        &canonical,
        match purpose {
            PathUse::Read => OFlag::O_RDONLY,
            PathUse::Metadata | PathUse::Execute | PathUse::ReadLink => lookup_flags,
        },
        ResolveFlag::RESOLVE_NO_SYMLINKS,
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
        || metadata.dev() != mount.detached.device
        || metadata.mode() & 0o7777 != node.mode() & 0o7777
    {
        return Err(PhysicalRootError::Snapshot);
    }
    if canonical.as_c_str() != path {
        let named = actual(lookup_flags, ResolveFlag::empty())?.metadata()?;
        if (named.dev(), named.ino()) != (metadata.dev(), metadata.ino()) {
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
    openat2(
        root,
        path,
        OpenHow::new().flags(flags | OFlag::O_CLOEXEC).resolve(
            ResolveFlag::RESOLVE_IN_ROOT
                | ResolveFlag::RESOLVE_NO_XDEV
                | ResolveFlag::RESOLVE_NO_MAGICLINKS
                | extra,
        ),
    )
    .map(File::from)
    .map_err(io::Error::from)
}
