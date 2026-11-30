//! Private seccomp reply lane for brokered pathname syscalls.
use std::fs::File;
use std::os::fd::AsFd;
use std::os::fd::AsRawFd;
use std::os::fd::BorrowedFd;
use std::os::fd::FromRawFd;

use nix::errno::Errno;

use super::super::super::selected_runtime_volume::OpenResult;
use super::*;

pub(in super::super) struct SyscallListener(File);

const BROKERED: [libc::c_long; 16] = [
    libc::SYS_open,
    libc::SYS_openat,
    libc::SYS_stat,
    libc::SYS_access,
    libc::SYS_faccessat,
    libc::SYS_faccessat2,
    libc::SYS_readlink,
    libc::SYS_readlinkat,
    libc::SYS_mkdir,
    libc::SYS_mkdirat,
    libc::SYS_unlink,
    libc::SYS_unlinkat,
    libc::SYS_rmdir,
    libc::SYS_rename,
    libc::SYS_renameat,
    libc::SYS_renameat2,
];
const PATH_STATS: [(libc::c_long, usize); 2] = [(libc::SYS_newfstatat, 3), (libc::SYS_statx, 2)];

pub(in super::super) fn intercepts(call: SyscallEntry) -> bool {
    let number = libc::c_long::from(call.number);
    BROKERED.contains(&number)
        || PATH_STATS
            .iter()
            .any(|&(nr, flag)| nr == number && call.args[flag] as u32 == 0)
}

impl AsFd for SyscallListener {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl SyscallListener {
    /// Install in the trusted child before sending the listener to its tracer.
    /// This interception layer is composed with syscall admission.
    pub(in super::super) fn install() -> io::Result<Self> {
        const LD_WORD: u16 = 0x20;
        const JEQ: u16 = 0x15;
        const JGE: u16 = 0x35;
        const RET: u16 = 0x06;
        let ins = |code, jt, jf, k| libc::sock_filter { code, jt, jf, k };
        const HEADER: usize = 6;
        const PATH_FILTERS: usize = 5 * PATH_STATS.len();
        const REGULAR: usize = HEADER + PATH_FILTERS;
        let mut filter =
            [ins(RET, 0, 0, libc::SECCOMP_RET_ALLOW); REGULAR + 2 * BROKERED.len() + 1];
        filter[..HEADER].copy_from_slice(&[
            ins(LD_WORD, 0, 0, 4),
            ins(JEQ, 1, 0, AUDIT_ARCH_X86_64),
            ins(RET, 0, 0, libc::SECCOMP_RET_KILL_PROCESS),
            ins(LD_WORD, 0, 0, 0),
            ins(JGE, 0, 1, X32_SYSCALL_BIT),
            ins(RET, 0, 0, libc::SECCOMP_RET_KILL_PROCESS),
        ]);
        for ((number, flag), code) in PATH_STATS
            .into_iter()
            .zip(filter[HEADER..REGULAR].chunks_exact_mut(5))
        {
            // Flags are an int. Descriptor-only calls bypass this listener
            // and still require ptrace admission.
            code.copy_from_slice(&[
                ins(JEQ, 0, 4, number as u32),
                ins(LD_WORD, 0, 0, (16 + flag * 8) as u32),
                ins(JEQ, 0, 1, 0),
                ins(RET, 0, 0, libc::SECCOMP_RET_USER_NOTIF),
                ins(RET, 0, 0, libc::SECCOMP_RET_ALLOW),
            ]);
        }
        for (number, pair) in BROKERED
            .into_iter()
            .zip(filter[REGULAR..].chunks_exact_mut(2))
        {
            pair[0] = ins(JEQ, 0, 1, number as u32);
            pair[1] = ins(RET, 0, 0, libc::SECCOMP_RET_USER_NOTIF);
        }
        let program = libc::sock_fprog {
            len: filter.len() as u16,
            filter: filter.as_mut_ptr(),
        };
        let fd = unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                libc::SECCOMP_FILTER_FLAG_NEW_LISTENER
                    | libc::SECCOMP_FILTER_FLAG_WAIT_KILLABLE_RECV,
                &program,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { File::from_raw_fd(fd as i32) }))
    }

    /// The file is delivered over the dedicated trusted pre-payload channel.
    pub(in super::super) fn received(file: File) -> io::Result<Self> {
        let fd = file.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if flags < 0 || flags & libc::FD_CLOEXEC == 0 {
            return Err(invalid());
        }
        let mut sizes: libc::seccomp_notif_sizes = unsafe { std::mem::zeroed() };
        let size_status = unsafe {
            libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_GET_NOTIF_SIZES,
                0,
                &mut sizes,
            )
        };
        if size_status != 0 {
            return Err(io::Error::last_os_error());
        }
        if usize::from(sizes.seccomp_notif) != size_of::<libc::seccomp_notif>()
            || usize::from(sizes.seccomp_notif_resp) != size_of::<libc::seccomp_notif_resp>()
            || usize::from(sizes.seccomp_data) != size_of::<libc::seccomp_data>()
        {
            return Err(invalid());
        }
        // No target has executed an intercepted syscall during handoff.
        // A notification handle therefore reports an unknown ID, while an
        // unrelated file cannot answer this listener ioctl.
        let unused_id = 0u64;
        let status = unsafe { libc::ioctl(fd, libc::SECCOMP_IOCTL_NOTIF_ID_VALID, &unused_id) };
        if status != -1 || io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT) {
            return Err(invalid());
        }
        Ok(Self(file))
    }

    pub(super) fn match_request(
        &self,
        group: &TraceGroup,
        tid: libc::pid_t,
        call: SyscallEntry,
    ) -> io::Result<u64> {
        let request = self.receive(group)?;
        if request.pid != tid as u32
            || request.flags != 0
            || request.data.arch != AUDIT_ARCH_X86_64
            || request.data.nr != call.number as i32
            || request.data.args != call.args
        {
            return Err(invalid());
        }
        group.check_active()?;
        self.check_id(request.id)?;
        Ok(request.id)
    }

    pub(super) fn check_id(&self, id: u64) -> io::Result<()> {
        if unsafe { libc::ioctl(self.0.as_raw_fd(), libc::SECCOMP_IOCTL_NOTIF_ID_VALID, &id) } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn reply_open<T: AsFd>(
        &self,
        id: u64,
        close_on_exec: bool,
        reply: OpenResult<T>,
    ) -> io::Result<i64> {
        let fd = self.0.as_raw_fd();
        match reply {
            OpenResult::File(file) => {
                let add = libc::seccomp_notif_addfd {
                    id,
                    flags: libc::SECCOMP_ADDFD_FLAG_SEND as u32,
                    srcfd: file.as_fd().as_raw_fd() as u32,
                    newfd: 0,
                    newfd_flags: if close_on_exec {
                        libc::O_CLOEXEC as u32
                    } else {
                        0
                    },
                };
                let result = unsafe { libc::ioctl(fd, libc::SECCOMP_IOCTL_NOTIF_ADDFD, &add) };
                if result < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(i64::from(result))
            }
            OpenResult::Error(error) => self.send_reply(id, 0, -error.errno()),
        }
    }

    pub(super) fn reply_scalar(&self, id: u64, result: Result<i64, Errno>) -> io::Result<i64> {
        match result {
            Ok(value) => self.send_reply(id, value, 0),
            Err(error) => self.send_reply(id, 0, -(error as i32)),
        }
    }

    fn send_reply(&self, id: u64, value: i64, error: i32) -> io::Result<i64> {
        let response = libc::seccomp_notif_resp {
            id,
            val: value,
            error,
            flags: 0,
        };
        if unsafe {
            libc::ioctl(
                self.0.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_SEND,
                &response,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(if error == 0 { value } else { i64::from(error) })
    }

    fn receive(&self, group: &TraceGroup) -> io::Result<libc::seccomp_notif> {
        let fd = self.0.as_raw_fd();
        loop {
            group.check_active()?;
            let mut ready = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let count = unsafe { libc::poll(&mut ready, 1, 10) };
            if count < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
            if ready.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
                return Err(invalid());
            }
            if ready.revents & libc::POLLIN != 0 {
                break;
            }
        }
        // One trace slot and one consumer own this listener. The native
        // helper's outer reaper covers a peer disappearing during an ioctl.
        let mut request: libc::seccomp_notif = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(fd, libc::SECCOMP_IOCTL_NOTIF_RECV, &mut request) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(request)
    }
}
