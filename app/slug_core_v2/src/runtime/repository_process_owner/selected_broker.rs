//! The worker serves certified runtime reads until the selected helper is reaped.
use nix::fcntl::OFlag;
use nix::fcntl::OpenHow;
use nix::fcntl::ResolveFlag;
use nix::fcntl::open;
use nix::fcntl::openat2;
use nix::sys::stat::Mode;
use nix::sys::statfs::SYSFS_MAGIC;
use nix::sys::statfs::fstatfs;

use super::super::mount_lease::selected_runtime_volume::OpenChannel;
use super::super::mount_lease::selected_runtime_volume::OpenError;
use super::super::mount_lease::selected_runtime_volume::THP_SETTING_PATH;
use super::*;

enum ReadDescriptor<'a> {
    Runtime(SealedPath<'a>),
    Kernel {
        file: File,
        _credit: resources::ResourceCredit,
    },
}

impl AsFd for ReadDescriptor<'_> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::Runtime(file) => file.as_fd(),
            Self::Kernel { file, .. } => file.as_fd(),
        }
    }
}

/// Successful executable replies from the selected repository source policy.
#[derive(Clone, Copy, Default)]
pub(super) struct SelectedDescendantGrants {
    cargo: u32,
    rustc: u32,
}

impl SelectedDescendantGrants {
    pub(super) fn record(&mut self, role: SelectedToolRole) -> io::Result<()> {
        let count = match role {
            SelectedToolRole::Cargo => &mut self.cargo,
            SelectedToolRole::Rustc => &mut self.rustc,
            SelectedToolRole::Generator => return Err(invalid("foreign selected descendant role")),
        };
        *count = count
            .checked_add(1)
            .ok_or_else(|| invalid("selected descendant grant count overflow"))?;
        Ok(())
    }

    pub(super) fn authorizes(self, execs: u32) -> bool {
        self.cargo.checked_add(self.rustc) == Some(execs)
    }
}

pub(super) struct SelectedBroker {
    channel: OpenChannel,
    served: u16,
    grants: SelectedDescendantGrants,
    payload: bool,
    closed: bool,
    _credit: resources::ResourceCredit,
}

impl SelectedBroker {
    pub(super) fn start(
        owner: &impl ProcessLaunch,
        control: BorrowedFd<'_>,
        successor: &Frame,
    ) -> Result<Option<Self>, PhysicalRootError> {
        let payload = owner.mode().selected_execution();
        if owner.selected_interpreters().is_empty() && !payload {
            return Ok(None);
        }
        if !owner.mode().selected_workspace()
            || owner.selected_interpreters().len() > wire::MAX_SELECTED_INTERPRETERS
        {
            return Err(PhysicalRootError::Mode);
        }
        let credit = owner.resources().reserve(
            wire::SELECTED_READ_PATH_BYTES + std::mem::size_of::<Self>(),
            3,
            0,
        )?;
        let (local, remote) = spawn::socket()?;
        let channel = OpenChannel::new(
            local,
            successor.nonce,
            successor.index,
            owner.scope().work_deadline(),
        )?;
        let frame = Frame::new(Kind::SelectedBroker, successor.nonce, successor.index);
        wire::send(control, &frame, &[remote.as_fd()])?;
        Ok(Some(Self {
            channel,
            served: 0,
            grants: SelectedDescendantGrants::default(),
            payload,
            closed: false,
            _credit: credit,
        }))
    }

    pub(super) fn service(
        &mut self,
        owner: &impl ProcessLaunch,
        stop: &AtomicBool,
    ) -> Result<(), PhysicalRootError> {
        let expected = owner.selected_interpreters().get(usize::from(self.served));
        if self.closed || (expected.is_none() && !self.payload) {
            return Ok(());
        }
        let mut granted = None;
        let ready = self.channel.try_serve(|path, purpose| {
            if expected
                .is_some_and(|expected| path != expected.as_c_str() || purpose != PathUse::Read)
            {
                return Err(invalid("unexpected selected interpreter spelling"));
            }
            if expected.is_none() && purpose == PathUse::Read && path == THP_SETTING_PATH {
                return read_hugepage_setting(owner, stop);
            }
            match owner.selected_read(path, purpose, &|| !stop.load(Ordering::Acquire)) {
                Ok((OpenResult::File(file), role))
                    if role.is_some() == (purpose == PathUse::Execute)
                        && role != Some(SelectedToolRole::Generator) =>
                {
                    granted = role;
                    Ok(OpenResult::File(ReadDescriptor::Runtime(file)))
                }
                Ok((OpenResult::Error(reason), None)) if expected.is_none() => {
                    Ok(OpenResult::Error(reason))
                }
                Err(PhysicalRootError::Io(error)) => Err(error),
                _ if expected.is_some() => {
                    Err(invalid("selected interpreter lacks a sealed executable"))
                }
                _ if purpose == PathUse::Metadata => {
                    Err(invalid("selected runtime path lacks certified metadata"))
                }
                _ if purpose == PathUse::Execute => {
                    Err(invalid("selected descendant lacks a certified executable"))
                }
                _ if purpose == PathUse::ReadLink => Err(invalid(
                    "selected runtime path lacks a certified link lookup",
                )),
                _ => Err(invalid("selected runtime path lacks a certified read")),
            }
        });
        match ready {
            Ok(std::task::Poll::Ready(())) if expected.is_some() => self.served += 1,
            Ok(std::task::Poll::Ready(())) => {
                if let Some(role) = granted {
                    self.grants.record(role)?;
                }
            }
            Ok(std::task::Poll::Pending) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof && expected.is_none() => {
                self.closed = true;
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    pub(super) fn pending_fd(&self, count: usize) -> i32 {
        if !self.closed && (usize::from(self.served) < count || self.payload) {
            self.channel.as_fd().as_raw_fd()
        } else {
            -1
        }
    }

    pub(super) fn check_done(&self, count: usize) -> io::Result<SelectedDescendantGrants> {
        if usize::from(self.served) != count || !eof(self.channel.as_fd())? {
            return Err(invalid("selected read channel was not exhausted"));
        }
        Ok(self.grants)
    }
}

fn read_hugepage_setting(
    owner: &impl ProcessLaunch,
    stop: &AtomicBool,
) -> io::Result<OpenResult<ReadDescriptor<'static>>> {
    let check = || -> io::Result<()> {
        if stop.load(Ordering::Acquire) || owner.scope().check().is_err() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(())
    };
    check()?;
    let credit = owner
        .resources()
        .reserve(0, 2, 0)
        .map_err(|_| io::ErrorKind::OutOfMemory)?;
    let root = open(
        c"/sys",
        OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    )?;
    if fstatfs(&root)?.filesystem_type() != SYSFS_MAGIC {
        return Err(invalid("selected kernel setting lacks a sysfs root"));
    }
    let result = openat2(
        &root,
        c"kernel/mm/transparent_hugepage/enabled",
        OpenHow::new()
            .flags(OFlag::O_RDONLY | OFlag::O_CLOEXEC)
            .resolve(
                ResolveFlag::RESOLVE_BENEATH
                    | ResolveFlag::RESOLVE_NO_XDEV
                    | ResolveFlag::RESOLVE_NO_SYMLINKS,
            ),
    );
    check()?;
    match result {
        Ok(fd) => {
            let file = File::from(fd);
            if !file.metadata()?.is_file() {
                return Err(invalid(
                    "selected kernel setting is not a regular sysfs entry",
                ));
            }
            Ok(OpenResult::File(ReadDescriptor::Kernel {
                file,
                _credit: credit,
            }))
        }
        Err(nix::errno::Errno::ENOENT) => Ok(OpenResult::Error(OpenError::NoEntry)),
        Err(error) => Err(error.into()),
    }
}
