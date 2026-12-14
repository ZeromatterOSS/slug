//! Private installed qualification observer channel.
use std::fs::File;
use std::io;
use std::io::Read;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::os::fd::RawFd;
use std::os::unix::net::UnixStream;
use std::time::Instant;

const ENROLL: &[u8; 9] = b"SLUGCUST\x01";
const ACK: &[u8; 9] = b"SLUGCUST\x02";
const RETIRE: &[u8; 9] = b"SLUGCUST\x03";
const TRANSFER: u8 = 1;
const STATUS_LIMIT: u64 = 8192;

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
        custody.require_observer()?;
        Ok(Some(custody))
    }

    fn require_observer(&self) -> anyhow::Result<()> {
        let fd = self.0.as_raw_fd();
        anyhow::ensure!(
            socket_option::<libc::c_int>(fd, libc::SO_TYPE)? == libc::SOCK_SEQPACKET
                && unnamed(fd, false)?
                && unnamed(fd, true)?,
            "installed custody requires a private seqpacket"
        );
        let peer = socket_option::<libc::ucred>(fd, libc::SO_PEERCRED)?;
        let mut status = Vec::new();
        File::open("/proc/self/status")?
            .take(STATUS_LIMIT + 1)
            .read_to_end(&mut status)?;
        let mut tracer = status
            .split(|byte| *byte == b'\n')
            .filter_map(|line| line.strip_prefix(b"TracerPid:"))
            .map(|value| value.trim_ascii());
        anyhow::ensure!(
            status.len() as u64 <= STATUS_LIMIT
                && peer.pid > 0
                && peer.uid == unsafe { libc::geteuid() }
                && tracer.next() == Some(peer.pid.to_string().as_bytes())
                && tracer.next().is_none(),
            "installed custody peer is not the executable tracer"
        );
        Ok(())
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

    pub(super) fn enroll(&self, deadline: Instant) -> anyhow::Result<()> {
        self.require_observer()?;
        self.send(ENROLL)?;
        let mut ready = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            anyhow::ensure!(
                !left.is_zero(),
                "installed custody acknowledgement timed out"
            );
            let millis = left.as_millis().clamp(1, i32::MAX as u128) as i32;
            let count = unsafe { libc::poll(&mut ready, 1, millis) };
            if count >= 0 {
                if count != 0 {
                    break;
                }
            } else if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Err(io::Error::last_os_error().into());
            }
        }
        let mut packet = [0u8; ACK.len()];
        let size = unsafe {
            libc::recv(
                self.0.as_raw_fd(),
                packet.as_mut_ptr().cast(),
                packet.len(),
                libc::MSG_DONTWAIT | libc::MSG_TRUNC,
            )
        };
        anyhow::ensure!(
            size == packet.len() as isize && &packet == ACK,
            "invalid installed custody acknowledgement"
        );
        Ok(())
    }

    pub(super) fn retire(self) -> anyhow::Result<()> {
        self.send(RETIRE)
    }

    fn send(&self, packet: &[u8; 9]) -> anyhow::Result<()> {
        let sent = unsafe {
            libc::send(
                self.0.as_raw_fd(),
                packet.as_ptr().cast(),
                packet.len(),
                libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT,
            )
        };
        if sent < 0 {
            return Err(io::Error::last_os_error().into());
        }
        anyhow::ensure!(
            sent == packet.len() as isize,
            "incomplete installed custody packet"
        );
        Ok(())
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

fn socket_option<T>(fd: RawFd, option: libc::c_int) -> io::Result<T> {
    // Only the integer socket type and kernel ucred are requested.
    let mut value = MaybeUninit::<T>::uninit();
    let mut bytes = size_of::<T>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            option,
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    if bytes as usize != size_of::<T>() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(unsafe { value.assume_init() })
}

fn unnamed(fd: RawFd, peer: bool) -> io::Result<bool> {
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    let mut len = size_of::<libc::sockaddr_un>() as libc::socklen_t;
    let entry = if peer {
        libc::getpeername
    } else {
        libc::getsockname
    };
    let result = unsafe { entry(fd, (&raw mut addr).cast(), &mut len) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(addr.sun_family == libc::AF_UNIX as libc::sa_family_t
        && len as usize == std::mem::offset_of!(libc::sockaddr_un, sun_path))
}
