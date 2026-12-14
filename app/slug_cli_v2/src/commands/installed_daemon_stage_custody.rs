//! Private installed qualification observer channel.
use std::io;
use std::os::fd::AsFd;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::os::fd::RawFd;
use std::os::unix::net::UnixStream;

use slug_core_v2::runtime::InstalledStageCustody;

const TRANSFER: u8 = 1;

pub(super) struct StageCustody(OwnedFd);

impl StageCustody {
    pub(super) fn qualification_stdin(qualification: bool) -> anyhow::Result<Option<Self>> {
        if !qualification || std::env::var_os("SLUG_QUALIFICATION_DAEMON_CUSTODY").is_none() {
            return Ok(None);
        }
        anyhow::ensure!(
            matches!(
                std::env::var("SLUG_QUALIFICATION_DAEMON_CUSTODY").as_deref(),
                Ok("1")
            ),
            "invalid installed custody enablement"
        );
        let fd = unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_DUPFD_CLOEXEC, 3) };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let custody = Self(unsafe { OwnedFd::from_raw_fd(fd) });
        InstalledStageCustody::require_observer(custody.0.as_fd())?;
        Ok(Some(custody))
    }

    pub(super) fn transfer(&self, stream: &UnixStream) -> anyhow::Result<()> {
        let mut marker = TRANSFER;
        let mut io = libc::iovec {
            iov_base: (&mut marker as *mut u8).cast(),
            iov_len: 1,
        };
        let mut control = [0usize; 3];
        let mut msg = message(&mut io, &mut control);
        msg.msg_controllen = unsafe { libc::CMSG_SPACE(size_of::<RawFd>() as u32) } as usize;
        let header = unsafe { libc::CMSG_FIRSTHDR(&msg) };
        unsafe {
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(size_of::<RawFd>() as u32) as usize;
            libc::CMSG_DATA(header)
                .cast::<RawFd>()
                .write_unaligned(self.0.as_raw_fd());
        }
        let sent = unsafe { libc::sendmsg(stream.as_raw_fd(), &msg, libc::MSG_NOSIGNAL) };
        if sent < 0 {
            return Err(io::Error::last_os_error().into());
        }
        anyhow::ensure!(sent == 1, "incomplete installed custody transfer");
        Ok(())
    }

    pub(super) fn receive(stream: &UnixStream) -> anyhow::Result<Self> {
        let mut marker = 0u8;
        let mut io = libc::iovec {
            iov_base: (&mut marker as *mut u8).cast(),
            iov_len: 1,
        };
        let mut control = [0usize; 3];
        let mut msg = message(&mut io, &mut control);
        let read = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC) };
        if read < 0 {
            return Err(io::Error::last_os_error().into());
        }
        let mut descriptor = None;
        let mut valid = true;
        let mut header = unsafe { libc::CMSG_FIRSTHDR(&msg) };
        while !header.is_null() {
            let cmsg = unsafe { &*header };
            if cmsg.cmsg_level == libc::SOL_SOCKET && cmsg.cmsg_type == libc::SCM_RIGHTS {
                let bytes = cmsg
                    .cmsg_len
                    .saturating_sub(unsafe { libc::CMSG_LEN(0) } as usize);
                valid &= bytes == size_of::<RawFd>();
                for index in 0..bytes / size_of::<RawFd>() {
                    // The kernel installs each returned FD even for excessive rights.
                    let fd = unsafe {
                        libc::CMSG_DATA(header)
                            .cast::<RawFd>()
                            .add(index)
                            .read_unaligned()
                    };
                    let next = unsafe { OwnedFd::from_raw_fd(fd) };
                    valid &= descriptor.replace(next).is_none();
                }
            } else {
                valid = false;
            }
            header = unsafe { libc::CMSG_NXTHDR(&msg, header) };
        }
        anyhow::ensure!(
            read == 1
                && marker == TRANSFER
                && msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) == 0
                && valid,
            "invalid installed custody transfer"
        );
        descriptor
            .map(Self)
            .ok_or_else(|| anyhow::anyhow!("missing installed custody descriptor"))
    }

    pub(super) fn into_fd(self) -> OwnedFd {
        self.0
    }
}

fn message(io: &mut libc::iovec, control: &mut [usize; 3]) -> libc::msghdr {
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = io;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr().cast();
    msg.msg_controllen = std::mem::size_of_val(control);
    msg
}
