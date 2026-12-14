//! Scoped stage observer for the protected installed repository daemon.
use std::io::Read;
use std::mem::MaybeUninit;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::TryLockError;

use super::*;

const MAGIC: &[u8; 8] = b"SLUGCUST";
const ENROLL: &[u8; 9] = b"SLUGCUST\x01";
const ENROLL_ACK: &[u8; 9] = b"SLUGCUST\x02";
const RETIRE: &[u8; 9] = b"SLUGCUST\x03";
const ARM: u8 = 4;
const ARM_ACK: u8 = 5;
const CLOSE: u8 = 6;
const CLOSE_ACK: u8 = 7;
const KEY_BYTES: usize = 34;
const ARM_BYTES: usize = KEY_BYTES + 3 * 8 + 4;
const POLL_SLICE: Duration = Duration::from_millis(5);
const STATUS_LIMIT: u64 = 8192;

#[doc(hidden)]
pub struct InstalledStageCustody(Arc<Channel>);

pub(super) struct StageAuthority(Arc<Channel>);

struct Channel {
    fd: OwnedFd,
    // A non-cloneable grant holds this lock from before ARM through CLOSE-ACK.
    // The protected bit records that an admitted exchange did not close.
    transaction: Mutex<bool>,
    _credit: ResourceCredit,
}

impl InstalledStageCustody {
    pub(super) fn attach(
        fd: OwnedFd,
        resources: &Arc<RepositoryRootResources>,
        deadline: Instant,
    ) -> Result<(Self, StageAuthority), PhysicalRootError> {
        // The observer's credentialled reply can autobind its socket. Verify
        // the private unnamed peer before sending the enrollment packet.
        Self::require_observer(fd.as_fd())?;
        let credit = resources.reserve(arc_bytes::<Channel>()?, 1, 0)?;
        custody_remaining(deadline)?;
        send_packet(fd.as_fd(), ENROLL, None)?;
        wait_for_ack(fd.as_fd(), ENROLL_ACK, || custody_remaining(deadline))?;
        let channel = Arc::new(Channel {
            fd,
            transaction: Mutex::new(false),
            _credit: credit,
        });
        Ok((Self(channel.clone()), StageAuthority(channel)))
    }

    /// Authenticate the unnamed qualification socket supplied by the active tracer.
    #[doc(hidden)]
    pub fn require_observer(fd: BorrowedFd<'_>) -> io::Result<()> {
        wire::check_socket(fd)?;
        let descriptor_flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
        if descriptor_flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if descriptor_flags & libc::FD_CLOEXEC == 0 {
            return Err(invalid("installed custody descriptor is inheritable"));
        }
        let mut peer = MaybeUninit::<libc::ucred>::uninit();
        let mut size = size_of::<libc::ucred>() as libc::socklen_t;
        let result = unsafe {
            libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                peer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        if size as usize != size_of::<libc::ucred>() {
            return Err(invalid("invalid installed custody peer credentials"));
        }
        let peer = unsafe { peer.assume_init() };
        let mut status = Vec::new();
        File::open("/proc/self/status")?
            .take(STATUS_LIMIT + 1)
            .read_to_end(&mut status)?;
        let mut tracer = status
            .split(|byte| *byte == b'\n')
            .filter_map(|line| line.strip_prefix(b"TracerPid:"))
            .map(|value| value.trim_ascii());
        if status.len() as u64 > STATUS_LIMIT
            || peer.pid <= 0
            || peer.uid != unsafe { libc::geteuid() }
            || tracer.next() != Some(peer.pid.to_string().as_bytes())
            || tracer.next().is_some()
        {
            return Err(invalid(
                "installed custody peer is not the executable tracer",
            ));
        }
        Ok(())
    }

    /// Publish successful retirement only after the consuming daemon drops its runtime.
    #[doc(hidden)]
    pub fn retire(self) -> io::Result<()> {
        let channel = Arc::try_unwrap(self.0)
            .map_err(|_| invalid("installed custody still owned by native processes"))?;
        if channel.transaction.into_inner().unwrap_or(true) {
            return Err(invalid("installed custody was not closed"));
        }
        send_packet(channel.fd.as_fd(), RETIRE, None)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Correlation {
    nonce: [u8; 16],
    index: u64,
    mode: RunMode,
}

impl Correlation {
    fn from_plan(plan: &RunPlan) -> Self {
        Self {
            nonce: plan.nonce,
            index: plan.index,
            mode: plan.mode,
        }
    }

    fn packet(self, kind: u8) -> [u8; KEY_BYTES] {
        let mut packet = [0u8; KEY_BYTES];
        packet[..8].copy_from_slice(MAGIC);
        packet[8] = kind;
        packet[9..25].copy_from_slice(&self.nonce);
        packet[25..33].copy_from_slice(&self.index.to_be_bytes());
        packet[33] = self.mode as u8;
        packet
    }
}

impl StageAuthority {
    pub(super) fn arm(
        &self,
        plan: &RunPlan,
        hello: Frame,
        image: &libc::stat,
        pid1: BorrowedFd<'_>,
        wait: Wait<'_>,
    ) -> Result<Armed<'_>, PhysicalRootError> {
        if !plan.mode.selected_execution()
            || hello.kind != Kind::Hello
            || !hello.matches(plan)
            || hello.words != plan.hello_words()
        {
            return Err(invalid("foreign selected custody header").into());
        }
        let key = Correlation::from_plan(plan);
        let size = u64::try_from(image.st_size)
            .map_err(|_| invalid("invalid selected custody image size"))?;
        let mut packet = [0u8; ARM_BYTES];
        packet[..KEY_BYTES].copy_from_slice(&key.packet(ARM));
        packet[34..42].copy_from_slice(&image.st_dev.to_be_bytes());
        packet[42..50].copy_from_slice(&image.st_ino.to_be_bytes());
        packet[50..58].copy_from_slice(&size.to_be_bytes());
        packet[58..62].copy_from_slice(&image.st_mode.to_be_bytes());
        let mut grant = self.0.acquire(&wait)?;
        self.0
            .exchange(&mut grant, &packet, Some(pid1), &key.packet(ARM_ACK), wait)?;
        Ok(Armed {
            channel: &self.0,
            grant,
            key,
            closed: false,
        })
    }
}

pub(super) struct Armed<'a> {
    channel: &'a Channel,
    grant: MutexGuard<'a, bool>,
    key: Correlation,
    closed: bool,
}

impl Armed<'_> {
    pub(super) fn check_plan(&self, plan: &RunPlan) -> io::Result<()> {
        if self.key == Correlation::from_plan(plan) {
            Ok(())
        } else {
            Err(invalid("foreign selected custody completion"))
        }
    }

    pub(super) fn close(
        mut self,
        _proof: lifecycle::NamespaceReaped,
        wait: Wait<'_>,
    ) -> Result<(), PhysicalRootError> {
        self.channel.exchange(
            &mut self.grant,
            &self.key.packet(CLOSE),
            None,
            &self.key.packet(CLOSE_ACK),
            wait,
        )?;
        self.closed = true;
        Ok(())
    }
}

impl Drop for Armed<'_> {
    fn drop(&mut self) {
        if !self.closed {
            *self.grant = true;
        }
    }
}

pub(super) struct Wait<'a> {
    scope: &'a SourceServiceScope,
    stop: &'a AtomicBool,
    deadline: Instant,
}

impl<'a> Wait<'a> {
    pub(super) fn new(
        scope: &'a SourceServiceScope,
        stop: &'a AtomicBool,
        deadline: Instant,
    ) -> Self {
        Self {
            scope,
            stop,
            deadline: deadline.min(scope.work_deadline()),
        }
    }

    fn slice(&self) -> Result<Duration, PhysicalRootError> {
        self.scope.check()?;
        if self.stop.load(Ordering::Acquire) {
            return Err(PhysicalRootError::Inactive);
        }
        Ok(custody_remaining(self.deadline)?.min(POLL_SLICE))
    }
}

fn custody_remaining(deadline: Instant) -> Result<Duration, PhysicalRootError> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "installed custody acknowledgement expired",
        )
        .into());
    }
    Ok(left)
}

impl Channel {
    fn acquire(&self, wait: &Wait<'_>) -> Result<MutexGuard<'_, bool>, PhysicalRootError> {
        let grant = loop {
            let duration = wait.slice()?;
            match self.transaction.try_lock() {
                Ok(guard) => break guard,
                Err(TryLockError::WouldBlock) => std::thread::sleep(duration),
                Err(TryLockError::Poisoned(_)) => {
                    return Err(invalid("installed custody transaction poisoned").into());
                }
            }
        };
        if *grant {
            return Err(invalid("installed custody transaction poisoned").into());
        }
        Ok(grant)
    }

    fn exchange(
        &self,
        grant: &mut MutexGuard<'_, bool>,
        packet: &[u8],
        right: Option<BorrowedFd<'_>>,
        expected: &[u8; KEY_BYTES],
        wait: Wait<'_>,
    ) -> Result<(), PhysicalRootError> {
        let result = self.exchange_locked(packet, right, expected, wait);
        if result.is_err() {
            // Poison before unlocking so no other caller can acquire a reply
            // stream whose last exchange is incomplete.
            **grant = true;
        }
        result
    }

    fn exchange_locked(
        &self,
        packet: &[u8],
        right: Option<BorrowedFd<'_>>,
        expected: &[u8; KEY_BYTES],
        wait: Wait<'_>,
    ) -> Result<(), PhysicalRootError> {
        wait.slice()?;
        let fd = self.fd.as_fd();
        send_packet(fd, packet, right)?;
        wait_for_ack(fd, expected, || wait.slice())
    }
}

fn wait_for_ack<const N: usize>(
    fd: BorrowedFd<'_>,
    expected: &[u8; N],
    mut remaining: impl FnMut() -> Result<Duration, PhysicalRootError>,
) -> Result<(), PhysicalRootError> {
    let mut pollfd = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let millis = remaining()?.as_millis().clamp(1, i32::MAX as u128) as i32;
        match receive_ack(fd, expected) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
        if unsafe { libc::poll(&mut pollfd, 1, millis) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error.into());
            }
        }
    }
}

fn send_packet(fd: BorrowedFd<'_>, packet: &[u8], right: Option<BorrowedFd<'_>>) -> io::Result<()> {
    let mut data = libc::iovec {
        iov_base: packet.as_ptr().cast_mut().cast(),
        iov_len: packet.len(),
    };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut data;
    msg.msg_iovlen = 1;
    let mut control = [0usize; 3];
    if let Some(right) = right {
        msg.msg_control = control.as_mut_ptr().cast();
        msg.msg_controllen = unsafe { libc::CMSG_SPACE(size_of::<i32>() as u32) } as usize;
        let header = unsafe { libc::CMSG_FIRSTHDR(&msg) };
        unsafe {
            (*header).cmsg_level = libc::SOL_SOCKET;
            (*header).cmsg_type = libc::SCM_RIGHTS;
            (*header).cmsg_len = libc::CMSG_LEN(size_of::<i32>() as u32) as usize;
            libc::CMSG_DATA(header)
                .cast::<i32>()
                .write_unaligned(right.as_raw_fd());
        }
    }
    let count = unsafe {
        libc::sendmsg(
            fd.as_raw_fd(),
            &msg,
            libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
        )
    };
    if count < 0 {
        return Err(io::Error::last_os_error());
    }
    if count as usize != packet.len() {
        return Err(invalid("incomplete installed custody packet"));
    }
    Ok(())
}

fn receive_ack<const N: usize>(fd: BorrowedFd<'_>, expected: &[u8; N]) -> io::Result<()> {
    let mut packet = [0u8; N];
    let mut data = libc::iovec {
        iov_base: packet.as_mut_ptr().cast(),
        iov_len: packet.len(),
    };
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut data;
    msg.msg_iovlen = 1;
    // No receive control buffer. Unexpected rights are discarded by the
    // kernel and MSG_CTRUNC refuses the acknowledgement.
    let count = unsafe { libc::recvmsg(fd.as_raw_fd(), &mut msg, libc::MSG_DONTWAIT) };
    if count < 0 {
        return Err(io::Error::last_os_error());
    }
    if count as usize != packet.len()
        || msg.msg_flags & (libc::MSG_TRUNC | libc::MSG_CTRUNC) != 0
        || &packet != expected
    {
        return Err(invalid("foreign installed custody acknowledgement"));
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn selected_custody_ack_requires_exact_correlation_without_rights() {
    let (owner, observer) = spawn::socket().unwrap();
    let key = Correlation {
        nonce: [7; 16],
        index: 0x1020304050607080,
        mode: RunMode::ExecuteSelectedWorkspaceWithBase,
    };
    let expected = key.packet(ARM_ACK);
    assert_eq!(&expected[..9], b"SLUGCUST\x05");
    assert_eq!(&expected[9..25], &[7; 16]);
    assert_eq!(&expected[25..], &[16, 32, 48, 64, 80, 96, 112, 128, 13]);
    send_packet(observer.as_fd(), &expected, Some(owner.as_fd())).unwrap();
    assert!(receive_ack(owner.as_fd(), &expected).is_err());
    send_packet(observer.as_fd(), &key.packet(CLOSE_ACK), None).unwrap();
    assert!(receive_ack(owner.as_fd(), &expected).is_err());
    send_packet(observer.as_fd(), &expected, None).unwrap();
    receive_ack(owner.as_fd(), &expected).unwrap();
}
