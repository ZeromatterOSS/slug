//! Broker-owned reads from the certified, sealed runtime mount.
use std::ffi::CStr;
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum OpenError {
    NoEntry,
    NotDirectory,
    Exists,
    IsDirectory,
}

impl OpenError {
    pub(in crate::runtime) fn errno(self) -> i32 {
        match self {
            Self::NoEntry => libc::ENOENT,
            Self::NotDirectory => libc::ENOTDIR,
            Self::Exists => libc::EEXIST,
            Self::IsDirectory => libc::EISDIR,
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
            match actual(OFlag::O_PATH, ResolveFlag::empty()) {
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
            PathUse::Metadata | PathUse::Execute => OFlag::O_PATH,
        },
        ResolveFlag::RESOLVE_NO_SYMLINKS,
    )?;
    let metadata = file.metadata()?;
    let shape_matches = match node.kind() {
        GuestNamespaceNodeKind::RegularFile(digest) => {
            metadata.is_file() && metadata.len() == digest.size_bytes()
        }
        GuestNamespaceNodeKind::Directory => purpose == PathUse::Metadata && metadata.is_dir(),
        GuestNamespaceNodeKind::Symlink => false,
    };
    if !shape_matches
        || metadata.dev() != mount.detached.device
        || metadata.mode() & 0o7777 != node.mode() & 0o7777
    {
        return Err(PhysicalRootError::Snapshot);
    }
    if canonical.as_c_str() != path {
        let named = actual(OFlag::O_PATH, ResolveFlag::empty())?.metadata()?;
        if (named.dev(), named.ino()) != (metadata.dev(), metadata.ino()) {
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
