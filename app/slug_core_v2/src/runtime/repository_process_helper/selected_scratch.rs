//! Descriptor-relative access for the selected writable mount.
use std::os::unix::fs::MetadataExt;

use nix::errno::Errno;
use nix::fcntl::OFlag;
use nix::fcntl::OpenHow;
use nix::fcntl::ResolveFlag;
use nix::fcntl::openat2;
use nix::sys::stat::Mode;

use super::super::selected_runtime_volume::OpenError;
use super::super::selected_runtime_volume::OpenResult;
use super::trace::OpenCall;
use super::*;
use crate::runtime::repository_process_policy::KERNEL_O_LARGEFILE;

#[path = "scratch_mutation.rs"]
pub(super) mod mutation;

const STAGE: u64 = 22;
const MOUNT_FLAGS: u64 = (libc::ST_NOEXEC | libc::ST_NOSUID | libc::ST_NODEV) as u64;
const RESOLVE: ResolveFlag = ResolveFlag::RESOLVE_BENEATH
    .union(ResolveFlag::RESOLVE_NO_XDEV)
    .union(ResolveFlag::RESOLVE_NO_SYMLINKS);
const AT_CWD: u64 = libc::AT_FDCWD as i64 as u64;

pub(super) struct Access<'plan> {
    root: File,
    cwd: File,
    device: u64,
    plan: &'plan RunPlan,
}

struct Target<'anchor, 'path> {
    anchor: &'anchor File,
    base: &'anchor [u8],
    relative: &'path CStr,
}

fn denied() -> io::Error {
    io::Error::from_raw_os_error(libc::EPERM)
}

impl<'plan> Access<'plan> {
    pub(super) fn pin(expected: RootIdentity, plan: &'plan RunPlan) -> Result<Self> {
        // Trusted setup attached this exact mount. open_executable has
        // already entered the sealed plan's scratch-relative cwd.
        let root = File::open(wire::SELECTED_SCRATCH_ROOT).map_err(|err| failure(STAGE, err))?;
        let (actual, flags) =
            backing_identity_and_flags_for_quota(&root, wire::SELECTED_SCRATCH_QUOTA)
                .map_err(|_| invalid(STAGE))?;
        if !same_backing(expected, actual)
            || flags & (MOUNT_FLAGS | libc::ST_RDONLY as u64) != MOUNT_FLAGS
        {
            return Err(invalid(STAGE));
        }
        let cwd = File::open(".").map_err(|err| failure(STAGE, err))?;
        let info = cwd.metadata().map_err(|err| failure(STAGE, err))?;
        if !info.is_dir() || info.dev() != actual.device {
            return Err(invalid(STAGE));
        }
        Ok(Self {
            root,
            cwd,
            device: actual.device,
            plan,
        })
    }

    fn target<'anchor, 'path>(
        &'anchor self,
        dirfd: u64,
        path: &'path CStr,
    ) -> io::Result<Option<Target<'anchor, 'path>>> {
        let spelling = path.to_bytes_with_nul();
        let (anchor, base, relative) = if spelling.starts_with(b"/") {
            let Some(suffix) = spelling
                .strip_prefix(wire::SELECTED_SCRATCH_ROOT.as_bytes())
                .and_then(|suffix| suffix.strip_prefix(b"/"))
            else {
                return Ok(None);
            };
            (
                &self.root,
                wire::SELECTED_SCRATCH_ROOT.as_bytes(),
                CStr::from_bytes_with_nul(suffix).map_err(|_| denied())?,
            )
        } else {
            if dirfd != (libc::AT_FDCWD as u32) as u64 && dirfd != AT_CWD {
                return Err(denied());
            }
            (&self.cwd, self.plan.cwd.as_bytes(), path)
        };
        if relative.to_str().is_err()
            || relative.to_bytes().split(|c| *c == b'/').any(|component| {
                component.is_empty()
                    || component == b"."
                    || component == b".."
                    || component.len() > 255
            })
        {
            return Err(denied());
        }
        Ok(Some(Target {
            anchor,
            base,
            relative,
        }))
    }

    pub(super) fn open(
        &self,
        call: OpenCall,
        path: &CStr,
    ) -> io::Result<Option<(OpenResult<File>, bool)>> {
        let Some(target) = self.target(call.dirfd, path)? else {
            return Ok(None);
        };
        let flags = call.flags;
        let access = flags & libc::O_ACCMODE as u32;
        let writable = access != libc::O_RDONLY as u32;
        let create = flags & libc::O_CREAT as u32 != 0;
        let allowed = (libc::O_ACCMODE
            | libc::O_CREAT
            | libc::O_TRUNC
            | libc::O_EXCL
            | libc::O_APPEND
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK) as u32
            | KERNEL_O_LARGEFILE;
        if access > libc::O_RDWR as u32
            || flags & !allowed != 0
            || (!create && flags & libc::O_EXCL as u32 != 0)
            || (!writable && flags & (libc::O_TRUNC | libc::O_APPEND) as u32 != 0)
            || (create && call.mode & !0o777 != 0)
        {
            return Err(denied());
        }
        let mode = if create { call.mode as libc::mode_t } else { 0 };
        let opened = openat2(
            target.anchor,
            target.relative,
            OpenHow::new()
                .flags(OFlag::from_bits_retain(flags as i32) | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK)
                .mode(Mode::from_bits_retain(mode))
                .resolve(RESOLVE),
        );
        let file = match opened {
            Ok(fd) => File::from(fd),
            Err(err) => {
                let error = match err {
                    Errno::ENOENT => OpenError::NoEntry,
                    Errno::ENOTDIR => OpenError::NotDirectory,
                    Errno::EISDIR => OpenError::IsDirectory,
                    Errno::EEXIST => OpenError::Exists,
                    _ => return Err(err.into()),
                };
                return Ok(Some((OpenResult::Error(error), false)));
            }
        };
        let metadata = file.metadata()?;
        if metadata.dev() != self.device || metadata.nlink() != 1 || !metadata.is_file() {
            return Err(denied());
        }
        if flags & libc::O_NONBLOCK as u32 == 0 {
            let fd = file.as_raw_fd();
            let status = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if status < 0
                || unsafe { libc::fcntl(fd, libc::F_SETFL, status & !libc::O_NONBLOCK) } != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Some((OpenResult::File(file), writable)))
    }

    pub(super) fn metadata(&self, dirfd: u64, path: &CStr) -> io::Result<Option<OpenResult<File>>> {
        if path.to_bytes() == wire::SELECTED_SCRATCH_ROOT.as_bytes() {
            return Ok(Some(OpenResult::File(self.root.try_clone()?)));
        }
        if path == c"." && (dirfd == (libc::AT_FDCWD as u32) as u64 || dirfd == AT_CWD) {
            return Ok(Some(OpenResult::File(self.cwd.try_clone()?)));
        }
        let Some(target) = self.target(dirfd, path)? else {
            return Ok(None);
        };
        match openat2(
            target.anchor,
            target.relative,
            OpenHow::new()
                .flags(OFlag::O_PATH | OFlag::O_CLOEXEC)
                .resolve(RESOLVE),
        ) {
            Ok(file) => Ok(Some(OpenResult::File(File::from(file)))),
            Err(Errno::ENOENT) => Ok(Some(OpenResult::Error(OpenError::NoEntry))),
            Err(Errno::ENOTDIR) => Ok(Some(OpenResult::Error(OpenError::NotDirectory))),
            Err(error) => Err(error.into()),
        }
    }
}
