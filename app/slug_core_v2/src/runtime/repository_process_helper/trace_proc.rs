//! Kernel liveness evidence for waits allowed to run without a trace stop.
use std::ffi::CStr;
use std::ffi::CString;
use std::fs::File;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::time::Duration;

use nix::fcntl::OFlag;
use nix::fcntl::OpenHow;
use nix::fcntl::ResolveFlag;
use nix::fcntl::openat2;

use super::*;

// fs/proc/array.c emits task->flags from linux/sched.h in stat field 9.
// Exit sets PF_EXITING before futex_exit_release, and the bit is monotone.
const PF_EXITING: u32 = 0x0000_0004;
const PROC_LIMIT: usize = 4096;

pub(in super::super) struct TraceProc(OwnedFd);

impl TraceProc {
    /// Pin the helper's private procfs before pivoting away from the scaffold.
    /// Only the tracer owns the pin after fork.
    pub(in super::super) fn pin() -> io::Result<Self> {
        if unsafe { libc::getpid() } != 1 {
            return Err(invalid());
        }
        let raw = unsafe {
            libc::open(
                c"/proc".as_ptr(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let root = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut stat = MaybeUninit::<libc::statfs>::uninit();
        if unsafe { libc::fstatfs(root.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if unsafe { stat.assume_init() }.f_type != libc::PROC_SUPER_MAGIC {
            return Err(invalid());
        }
        let mut own = [0u8; 2];
        let count = unsafe {
            libc::readlinkat(
                root.as_raw_fd(),
                c"self".as_ptr(),
                own.as_mut_ptr().cast(),
                own.len(),
            )
        };
        if count != 1 || own[0] != b'1' {
            return Err(invalid());
        }
        Ok(Self(root))
    }

    pub(super) fn attest_wait(
        &self,
        group: &TraceGroup,
        tid: libc::pid_t,
        expected: SyscallEntry,
    ) -> io::Result<()> {
        // Both samples use one pinned task directory in the PID 1 namespace.
        // Admission has excluded new births while the whole group is parked.
        let task = self.open_task(tid)?;
        let mut bytes = [0u8; PROC_LIMIT];
        loop {
            group.check_active()?;
            let record = read_entry(&task, c"syscall", &mut bytes)?;
            if record != b"running\n" {
                if syscall_record(record)? != expected {
                    return Err(robust::unproved_writer());
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        // A real syscall record synchronizes with the inactive task via its
        // runqueue lock. Read the monotone exit flag after that witness: if
        // teardown starts later, it cannot have cached an older robust link.
        let flags = task_flags(read_entry(&task, c"stat", &mut bytes)?, tid)?;
        if flags & PF_EXITING != 0 {
            return Err(robust::unproved_writer());
        }
        group.check_active()
    }

    pub(super) fn verify_exec_image(
        &self,
        tid: libc::pid_t,
        expected: ExecutableIdentity,
        path: Option<&CStr>,
    ) -> io::Result<()> {
        let task = self.open_task(tid)?;
        if let Some(path) = path {
            Self::verify_executable_path(&task, path)?;
        }
        let mut observed = MaybeUninit::<libc::stat>::uninit();
        // Follow only the fixed kernel magic link in the pinned task directory.
        // This witnesses the running image without opening another descriptor.
        let stat =
            unsafe { libc::fstatat(task.as_raw_fd(), c"exe".as_ptr(), observed.as_mut_ptr(), 0) };
        if stat != 0 {
            return Err(io::Error::last_os_error());
        }
        let observed = unsafe { observed.assume_init() };
        if observed.st_dev != expected.device
            || observed.st_ino != expected.inode
            || observed.st_mode & libc::S_IFMT != libc::S_IFREG
            || observed.st_mode & 0o111 == 0
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn verify_executable(&self, tid: libc::pid_t, expected: &CStr) -> io::Result<()> {
        Self::verify_executable_path(&self.open_task(tid)?, expected)
    }

    fn verify_executable_path(task: &OwnedFd, expected: &CStr) -> io::Result<()> {
        let mut observed = [0u8; PROC_LIMIT];
        let expected = expected.to_bytes();
        let capacity = expected
            .len()
            .checked_add(1)
            .filter(|len| *len <= PROC_LIMIT)
            .ok_or_else(invalid)?;
        // Read the task's magic link as text. One extra byte rules out a
        // truncated match, including a kernel-added deleted suffix.
        let count = unsafe {
            libc::readlinkat(
                task.as_raw_fd(),
                c"exe".as_ptr(),
                observed.as_mut_ptr().cast(),
                capacity,
            )
        };
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        if count as usize != expected.len() || &observed[..expected.len()] != expected {
            return Err(invalid());
        }
        Ok(())
    }

    pub(in super::super) fn open_payload_read(
        &self,
        tid: libc::pid_t,
        path: &CStr,
    ) -> Option<io::Result<File>> {
        match path {
            p if p == c"/proc/self/maps" => Some(self.open_task_read(tid, c"maps")),
            p if p == c"/proc/self/statm" => Some(self.open_task_read(tid, c"statm")),
            p if p == c"/proc/sys/vm/overcommit_memory" => Some(
                open_entry(&self.0, c"sys/vm/overcommit_memory", OFlag::O_RDONLY).map(File::from),
            ),
            _ => None,
        }
    }

    fn open_task_read(&self, tid: libc::pid_t, entry: &CStr) -> io::Result<File> {
        // Only the tracer retains the proc root and the task directory.
        let task = self.open_task(tid)?;
        open_entry(&task, entry, OFlag::O_RDONLY).map(File::from)
    }

    fn open_task(&self, tid: libc::pid_t) -> io::Result<OwnedFd> {
        let name = CString::new(tid.to_string()).map_err(|_| invalid())?;
        open_entry(&self.0, &name, OFlag::O_PATH | OFlag::O_DIRECTORY)
    }
}

fn open_entry(parent: &OwnedFd, name: &CStr, flags: OFlag) -> io::Result<OwnedFd> {
    openat2(
        parent,
        name,
        OpenHow::new().flags(flags | OFlag::O_CLOEXEC).resolve(
            ResolveFlag::RESOLVE_BENEATH
                | ResolveFlag::RESOLVE_NO_SYMLINKS
                | ResolveFlag::RESOLVE_NO_XDEV,
        ),
    )
    .map_err(io::Error::from)
}

fn read_entry<'a>(
    task: &OwnedFd,
    name: &CStr,
    bytes: &'a mut [u8; PROC_LIMIT],
) -> io::Result<&'a [u8]> {
    let mut file = File::from(open_entry(task, name, OFlag::O_RDONLY)?);
    let mut count = 0;
    loop {
        if count == PROC_LIMIT {
            return Err(invalid());
        }
        match file.read(&mut bytes[count..]) {
            Ok(0) => break,
            Ok(read) => count += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    if count == 0 || bytes[count - 1] != b'\n' {
        return Err(invalid());
    }
    Ok(&bytes[..count])
}

fn syscall_record(bytes: &[u8]) -> io::Result<SyscallEntry> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let mut fields = text.split_ascii_whitespace();
    let number = fields
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(invalid)?;
    let mut word = || {
        fields
            .next()
            .and_then(|value| value.strip_prefix("0x"))
            .and_then(|value| u64::from_str_radix(value, 16).ok())
            .ok_or_else(invalid)
    };
    let mut args = [0u64; 6];
    for arg in &mut args {
        *arg = word()?;
    }
    let (_stack, _instruction) = (word()?, word()?);
    if fields.next().is_some() {
        return Err(invalid());
    }
    Ok(SyscallEntry { number, args })
}

fn task_flags(bytes: &[u8], tid: libc::pid_t) -> io::Result<u32> {
    let comm = bytes
        .iter()
        .position(|byte| *byte == b' ')
        .ok_or_else(invalid)?;
    let pid = std::str::from_utf8(&bytes[..comm])
        .ok()
        .and_then(|value| value.parse().ok());
    if pid != Some(tid) || bytes.get(comm + 1) != Some(&b'(') {
        return Err(invalid());
    }
    // comm can contain arbitrary spaces, newlines and parentheses.
    let end = bytes
        .iter()
        .rposition(|byte| *byte == b')')
        .ok_or_else(invalid)?;
    if end <= comm + 1 || bytes.get(end + 1) != Some(&b' ') {
        return Err(invalid());
    }
    let suffix = std::str::from_utf8(&bytes[end + 2..]).map_err(|_| invalid())?;
    let mut fields = suffix.split_ascii_whitespace();
    if !matches!(fields.next(), Some("R" | "S" | "D" | "T" | "t" | "I")) {
        return Err(robust::unproved_writer());
    }
    fields
        .nth(5)
        .and_then(|value| value.parse().ok())
        .ok_or_else(invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_proc_syscall_decodes_exact_args_and_refuses_short_rows() {
        let record = b"202 0x7f0000 0x80 0x7 0x0 0x0 0x0 0x7100 0x7200\n";
        assert_eq!(
            syscall_record(record).unwrap(),
            SyscallEntry {
                number: libc::SYS_futex as u32,
                args: [0x7f0000, 128, 7, 0, 0, 0]
            }
        );
        assert!(syscall_record(b"running\n").is_err());
        assert!(syscall_record(b"202 0x1 0x80 0x0 0x0 0x0 0x0 0x1\n").is_err());
        assert!(syscall_record(b"202 0x1 0x80 0x0 0x0 0x0 0x0 0x1 0x2 0x3\n").is_err());
    }

    #[test]
    fn selected_proc_stat_reads_kernel_flags_after_the_complete_comm() {
        let row = b"23 (name) Z 7 0 0 0 0 0\n\xff) S 1 1 1 0 -1 4194308 0\n";
        assert_eq!(task_flags(row, 23).unwrap() & PF_EXITING, PF_EXITING);
        assert!(task_flags(row, 24).is_err());
        assert!(task_flags(b"23 (dead) Z 1 1 1 0 -1 0 0\n", 23).is_err());
        assert!(task_flags(b"23 (short) S 1 1 0 0\n", 23).is_err());
    }
}
