//! Holds the traced task set across inspection and kernel argument use.
use std::ffi::CStr;
use std::fs::File;
use std::os::fd::AsFd;

use nix::errno::Errno;

use super::super::super::selected_runtime_volume::OPEN_PATH_BYTES;
use super::super::super::selected_runtime_volume::OpenResult;
use super::super::super::selected_runtime_volume::read_sealed_link;
use super::writers::WriteRange;
use super::*;
use crate::runtime::repository_process_policy::KERNEL_O_LARGEFILE;

const FUTEX_WAIT_PRIVATE: u64 = (libc::FUTEX_WAIT | libc::FUTEX_PRIVATE_FLAG) as u64;
// Linux UAPI asm-generic/mman-common.h.
const MADV_GUARD_INSTALL: libc::c_int = 102;
const PTHREAD_FLAGS: u64 = (libc::CLONE_VM
    | libc::CLONE_FS
    | libc::CLONE_FILES
    | libc::CLONE_SIGHAND
    | libc::CLONE_THREAD
    | libc::CLONE_SYSVSEM
    | libc::CLONE_SETTLS
    | libc::CLONE_PARENT_SETTID
    | libc::CLONE_CHILD_CLEARTID) as u64;
const CLONE_ARGS_WORDS: usize = 11;
const CLONE_ARGS_BYTES: usize = CLONE_ARGS_WORDS * size_of::<u64>();

#[derive(Clone, Copy)]
pub(in super::super) struct OpenCall {
    pub(in super::super) dirfd: u64,
    pub(in super::super) flags: u32,
    pub(in super::super) mode: u64,
}
impl OpenCall {
    pub(in super::super) fn read_only_absolute(self, path: &CStr) -> bool {
        let allowed = KERNEL_O_LARGEFILE | libc::O_CLOEXEC as u32;
        self.flags & !allowed == 0 && path.to_bytes().starts_with(b"/")
    }
}

impl TraceGroup {
    /// Acquires the sole syscall decision. Other tasks may wait in a different
    /// VM or in an admitted read-only kernel wait. Payload policy must
    /// separately exclude asynchronous and externally shared writers.
    pub(in super::super) fn guarded_entry(
        &mut self,
        id: TaskId,
    ) -> io::Result<Poll<ExclusiveEntry<'_>>> {
        let (task, call) = match self.stopped(id) {
            Ok((task, Stop::Entry(call))) => (task, call),
            Ok(_) => {
                self.begin_retirement();
                return Err(invalid());
            }
            Err(error) => {
                self.begin_retirement();
                return Err(error);
            }
        };
        if self.exclusive.is_some()
            || self.tasks.iter().flatten().any(|other| match other.state {
                TaskState::Stopped(_)
                | TaskState::Running(Step::FutexWait(_) | Step::PipeIo(..)) => false,
                TaskState::Running(Step::LocalWait) => other.address_space == task.address_space,
                _ => true,
            })
        {
            return Ok(Poll::Pending);
        }
        Ok(Poll::Ready(ExclusiveEntry {
            group: self,
            task,
            call,
            decided: false,
        }))
    }

    pub(in super::super) fn read_stopped(
        &self,
        id: TaskId,
        address: u64,
        bytes: &mut [u8],
    ) -> io::Result<()> {
        let (task, stop) = self.stopped(id)?;
        if !matches!(stop, Stop::Boundary(_) | Stop::Exec) {
            return Err(invalid());
        }
        let range = WriteRange::new(address, bytes.len() as u64)?;
        if self.overlaps_direct_write(task.address_space, range) {
            return Err(robust::unproved_writer());
        }
        peek_bytes(task.tid, address as usize, bytes)
    }
}

pub(in super::super) struct ExclusiveEntry<'a> {
    group: &'a mut TraceGroup,
    task: Task,
    call: SyscallEntry,
    decided: bool,
}

impl ExclusiveEntry<'_> {
    pub(in super::super) fn call(&self) -> SyscallEntry {
        self.call
    }

    pub(in super::super) fn task_id(&self) -> TaskId {
        self.task.id
    }

    pub(in super::super) fn targets_self(&self, pid: u64) -> bool {
        pid == 0 || pid == self.task.tid as u64
    }

    pub(in super::super) fn check_memory(&self, address: u64, len: usize) -> io::Result<()> {
        self.group.check_active()?;
        if address == 0 {
            return Err(invalid());
        }
        let range = WriteRange::new(address, len as u64)?;
        let indirect = robust::quiescent_writers(self.group, self.task, self.call)?;
        self.check_range(range, &indirect)
    }

    pub(in super::super) fn read_bytes(&self, address: u64, bytes: &mut [u8]) -> io::Result<()> {
        self.check_memory(address, bytes.len())?;
        peek_bytes(self.task.tid, address as usize, bytes)
    }

    /// The selected policy has checked the pipe or child operand. Scalar
    /// pipe reads declare their output range through the kernel exit stop.
    pub(in super::super) fn park_local(mut self) -> io::Result<()> {
        let step = match libc::c_long::from(self.call.number) {
            libc::SYS_read => {
                let [_, address, length, ..] = self.call.args;
                let output = (length != 0)
                    .then(|| WriteRange::new(address, length))
                    .transpose()?;
                Step::PipeIo(self.call, output)
            }
            libc::SYS_write | libc::SYS_writev => Step::PipeIo(self.call, None),
            libc::SYS_readv | libc::SYS_poll | libc::SYS_wait4
                if !self.group.tasks.iter().flatten().any(|task| {
                    task.id != self.task.id && task.address_space == self.task.address_space
                }) =>
            {
                Step::LocalWait
            }
            _ => return Err(invalid()),
        };
        self.group.start_step(self.task, step, 0)?;
        self.decided = true;
        Ok(())
    }

    pub(in super::super) fn spawn_thread(mut self) -> io::Result<()> {
        let [address, size, ..] = self.call.args;
        if self.call.number != libc::SYS_clone3 as u32
            || size != CLONE_ARGS_BYTES as u64
            || !self.group.tasks.iter().any(Option::is_none)
        {
            return Err(invalid());
        }
        let mut bytes = [0; CLONE_ARGS_BYTES];
        self.read_bytes(address, &mut bytes)?;
        let words = std::array::from_fn(|index| {
            let start = index * size_of::<u64>();
            u64::from_ne_bytes(bytes[start..start + size_of::<u64>()].try_into().unwrap())
        });
        let (parent_tid, child_tid) = pthread_tid_words(words)?;
        // The guarded copy and the parent's TID write precede any admitted
        // newborn execution. Clear-TID remains a live writer until reap.
        self.check_memory(parent_tid, 4)?;
        self.check_memory(child_tid.start, 4)?;
        if self.group.pending_clone3_seccomp.is_some() {
            return Err(invalid());
        }
        self.group.start_step(
            self.task,
            Step::Syscall {
                number: self.call.number,
                effect: Effect::Birth(BirthMemory {
                    shared: true,
                    thread: true,
                    clear_tid: Some(child_tid),
                }),
            },
            0,
        )?;
        if self.group.qualified_clone3 {
            self.group.pending_clone3_seccomp = Some(self.call);
        }
        self.decided = true;
        Ok(())
    }

    pub(in super::super) fn read_c_string<'a>(
        &mut self,
        arg: usize,
        output: &'a mut [u8],
    ) -> io::Result<&'a CStr> {
        let result = self.group.check_active().and_then(|()| {
            let address = *self
                .call
                .args
                .get(arg)
                .filter(|addr| **addr != 0)
                .ok_or_else(invalid)?;
            let indirect = robust::quiescent_writers(self.group, self.task, self.call)?;
            let text = read_c_string(self.task.tid, address as usize, output)?;
            let range = WriteRange::new(address, text.to_bytes_with_nul().len() as u64)?;
            self.check_range(range, &indirect)?;
            Ok(text)
        });
        if result.is_err() {
            self.group.begin_retirement();
        }
        result
    }

    pub(in super::super) fn allow(mut self) -> io::Result<()> {
        if notify::intercepts(self.call) && self.group.listener.is_some() {
            return Err(invalid());
        }
        let [address, length, arg2, flags, ..] = self.call.args;
        let altered_pages = match libc::c_long::from(self.call.number) {
            libc::SYS_mremap => {
                if flags != libc::MREMAP_MAYMOVE as u64 {
                    return Err(invalid());
                }
                WriteRange::pages(0, arg2)?;
                Some(WriteRange::pages(address, length)?)
            }
            libc::SYS_madvise => {
                if !matches!(
                    libc::c_int::try_from(arg2),
                    Ok(libc::MADV_DONTNEED | libc::MADV_FREE | MADV_GUARD_INSTALL)
                ) {
                    return Err(invalid());
                }
                Some(WriteRange::pages(address, length)?)
            }
            _ => None,
        };
        if let Some(pages) = altered_pages {
            if address == 0 {
                return Err(invalid());
            }
            // These operations can discard or move pages. Retain every
            // registered writer and its backing at the tracked address.
            let indirect = robust::quiescent_writers(self.group, self.task, self.call)?;
            self.check_range(pages, &indirect)?;
        }
        let effect = Effect::admit(self.call)?;
        self.group.start_step(
            self.task,
            Step::Syscall {
                number: self.call.number,
                effect,
            },
            0,
        )?;
        self.decided = true;
        Ok(())
    }

    /// Resolve exactly the stopped pathname, then answer the matching
    /// notification with a descriptor or an attested absence. The kernel
    /// never runs the tracee's original pathname lookup.
    pub(in super::super) fn broker_read_open<T: AsFd>(
        self,
        resolve: impl FnOnce(&CStr) -> io::Result<OpenResult<T>>,
    ) -> io::Result<()> {
        self.broker_open(|call, path, _, _| {
            if !call.read_only_absolute(path) {
                return Err(invalid());
            }
            resolve(path)
        })
        .map(|_| ())
    }

    pub(in super::super) fn broker_open<T: AsFd>(
        mut self,
        resolve: impl FnOnce(OpenCall, &CStr, &TraceProc, libc::pid_t) -> io::Result<OpenResult<T>>,
    ) -> io::Result<Option<i32>> {
        if self.group.listener.is_none() {
            return Err(invalid());
        }
        let [a, b, c, d, ..] = self.call.args;
        let (dirfd, path_arg, flags, mode) = match libc::c_long::from(self.call.number) {
            libc::SYS_open => (libc::AT_FDCWD as i64 as u64, 0, b, c),
            libc::SYS_openat => (a, 1, c, d),
            _ => return Err(invalid()),
        };
        let flags = u32::try_from(flags).map_err(|_| invalid())?;
        let mut bytes = [0u8; OPEN_PATH_BYTES];
        let path = self.read_c_string(path_arg, &mut bytes)?;
        let id = self.begin_broker()?;
        let result = resolve(
            OpenCall { dirfd, flags, mode },
            path,
            &self.group.proc,
            self.task.tid,
        )?;
        self.group.check_active()?;
        let returned = self
            .group
            .listener
            .as_ref()
            .expect("bound listener")
            .reply_open(id, flags & libc::O_CLOEXEC as u32 != 0, result)?;
        self.finish_broker(returned);
        Ok(i32::try_from(returned).ok().filter(|fd| *fd >= 0))
    }

    pub(in super::super) fn broker_status(
        mut self,
        effect: impl FnOnce() -> io::Result<Result<(), Errno>>,
    ) -> io::Result<()> {
        if matches!(
            libc::c_long::from(self.call.number),
            libc::SYS_open | libc::SYS_openat
        ) {
            return Err(invalid());
        }
        let id = self.begin_broker()?;
        let result = effect()?.map(|()| 0);
        self.send_result(id, result)
    }

    /// Write a fixed native ABI result to the notifying task after the lookup
    /// and the kernel both confirm its authority. The trace slot stays held.
    pub(in super::super) fn broker_stat(
        mut self,
        effect: impl FnOnce(&mut [u8]) -> io::Result<Result<(), Errno>>,
    ) -> io::Result<()> {
        let (arg, size) = match libc::c_long::from(self.call.number) {
            libc::SYS_stat => (1, size_of::<libc::stat>()),
            libc::SYS_newfstatat => (2, size_of::<libc::stat>()),
            libc::SYS_statx => (4, size_of::<libc::statx>()),
            _ => return Err(invalid()),
        };
        let address = self.call.args[arg];
        let mut bytes = [0; size_of::<libc::statx>()];
        let output = &mut bytes[..size];
        let id = self.begin_broker()?;
        let result = match effect(output)? {
            Ok(()) => self.write_output(id, address, output)?.map(|()| 0),
            Err(errno) => Err(errno),
        };
        self.send_result(id, result)
    }

    pub(in super::super) fn broker_readlink(
        mut self,
        executable_path: &CStr,
        resolve: impl FnOnce(&CStr) -> io::Result<OpenResult<File>>,
    ) -> io::Result<()> {
        let path_arg = match libc::c_long::from(self.call.number) {
            libc::SYS_readlink => 0,
            libc::SYS_readlinkat => 1,
            _ => return Err(invalid()),
        };
        let address = self.call.args[path_arg + 1];
        let capacity = self.call.args[path_arg + 2] as libc::c_int;
        let mut path = [0; OPEN_PATH_BYTES];
        let path = self.read_c_string(path_arg, &mut path)?;
        let executable = path == c"/proc/self/exe";
        let spelling = path.to_bytes();
        if !spelling.starts_with(b"/") || (!executable && spelling.starts_with(b"/proc/")) {
            return Err(io::Error::from_raw_os_error(libc::EPERM));
        }
        let id = self.begin_broker()?;
        if capacity <= 0 {
            return self.send_result(id, Err(Errno::EINVAL));
        }
        let mut target = [0; OPEN_PATH_BYTES];
        let bytes = if executable {
            // The proc pin stays with the tracer. Return the attested guest name.
            self.group
                .proc
                .verify_executable(self.task.tid, executable_path)?;
            let bytes = executable_path.to_bytes();
            &bytes[..bytes.len().min(capacity as usize)]
        } else {
            let file = match resolve(path)? {
                OpenResult::File(file) => file,
                OpenResult::Error(reason) => {
                    return self.send_result(id, Err(Errno::from_raw(reason.errno())));
                }
            };
            let length =
                read_sealed_link(&file, &mut target[..OPEN_PATH_BYTES.min(capacity as usize)])?;
            &target[..length]
        };
        let result = self
            .write_output(id, address, bytes)?
            .map(|()| bytes.len() as i64);
        self.send_result(id, result)
    }

    fn check_range(&self, range: WriteRange, indirect: &robust::RobustWrites) -> io::Result<()> {
        if self
            .group
            .overlaps_direct_write(self.task.address_space, range)
            || indirect.overlaps(range)
        {
            return Err(robust::unproved_writer());
        }
        Ok(())
    }

    fn write_output(&self, id: u64, address: u64, bytes: &[u8]) -> io::Result<Result<(), Errno>> {
        self.group.check_active()?;
        let range = WriteRange::new(address, bytes.len() as u64)?;
        let indirect = robust::quiescent_writers(self.group, self.task, self.call)?;
        self.check_range(range, &indirect)?;
        self.group
            .listener
            .as_ref()
            .expect("bound listener")
            .check_id(id)?;
        let local = libc::iovec {
            iov_base: bytes.as_ptr().cast_mut().cast(),
            iov_len: bytes.len(),
        };
        let remote = libc::iovec {
            iov_base: address as usize as *mut libc::c_void,
            iov_len: bytes.len(),
        };
        // No running user task can remap the buffer. Unlike PTRACE_POKEDATA,
        // process_vm_writev also requires the destination to be writable.
        let count = unsafe { libc::process_vm_writev(self.task.tid, &local, 1, &remote, 1, 0) };
        match count {
            n if n == bytes.len() as isize => Ok(Ok(())),
            -1 => {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::EFAULT) {
                    return Ok(Err(Errno::EFAULT));
                }
                Err(error)
            }
            _ => Err(invalid()),
        }
    }

    fn send_result(&mut self, id: u64, result: Result<i64, Errno>) -> io::Result<()> {
        self.group.check_active()?;
        let returned = self
            .group
            .listener
            .as_ref()
            .expect("bound listener")
            .reply_scalar(id, result)?;
        self.finish_broker(returned);
        Ok(())
    }

    fn begin_broker(&mut self) -> io::Result<u64> {
        if !notify::intercepts(self.call) || self.group.listener.is_none() {
            return Err(invalid());
        }
        let step = Step::Syscall {
            number: self.call.number,
            effect: Effect::None,
        };
        self.group.start_step(self.task, step, 0)?;
        self.group
            .listener
            .as_ref()
            .expect("bound listener")
            .match_request(self.group, self.task.tid, self.call)
    }

    fn finish_broker(&mut self, returned: i64) {
        self.group.set_state(
            self.task.id,
            TaskState::Running(Step::Syscall {
                number: self.call.number,
                effect: Effect::BrokerReply(returned),
            }),
        );
        self.decided = true;
    }

    /// Private, untimed FUTEX_WAIT reads a word and produces no user-memory,
    /// FD or filesystem output. It can wait while another task owns the slot.
    pub(in super::super) fn park_futex(mut self) -> io::Result<()> {
        let [address, op, expected, timeout, second, val3] = self.call.args;
        if self.call.number != libc::SYS_futex as u32
            || address == 0
            || address % 4 != 0
            || op != FUTEX_WAIT_PRIVATE
            || expected > u32::MAX as u64
            || [timeout, second, val3] != [0; 3]
        {
            return Err(invalid());
        }
        self.group
            .start_step(self.task, Step::FutexWait(self.call), 0)?;
        self.decided = true;
        Ok(())
    }
}

impl Drop for ExclusiveEntry<'_> {
    fn drop(&mut self) {
        if !self.decided {
            self.group.begin_retirement();
        }
    }
}

fn pthread_tid_words(words: [u64; CLONE_ARGS_WORDS]) -> io::Result<(u64, WriteRange)> {
    let [
        flags,
        pidfd,
        child_tid,
        parent_tid,
        signal,
        stack,
        stack_size,
        tls,
        set_tid,
        set_tid_size,
        cgroup,
    ] = words;
    if flags != PTHREAD_FLAGS
        || (pidfd != 0 && pidfd != parent_tid)
        || [signal, set_tid, set_tid_size, cgroup] != [0; 4]
        || [parent_tid, child_tid]
            .into_iter()
            .any(|word| word == 0 || word % 4 != 0)
        || stack == 0
        || tls == 0
    {
        return Err(invalid());
    }
    WriteRange::new(stack, stack_size)?;
    Ok((parent_tid, WriteRange::new(child_tid, 4)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_pthread_clone_args_reject_extra_authority() {
        let args = [
            PTHREAD_FLAGS,
            0x4020,
            0x4010,
            0x4020,
            0,
            0x1000,
            0x2000,
            0x4000,
            0,
            0,
            0,
        ];
        let (parent, child) = pthread_tid_words(args).unwrap();
        assert_eq!(parent, 0x4020);
        assert_eq!((child.start, child.end), (0x4010, 0x4014));
        for (field, value) in [
            (0, PTHREAD_FLAGS | libc::CLONE_UNTRACED as u64),
            (0, PTHREAD_FLAGS | libc::CLONE_PIDFD as u64),
            (2, 0x4011),
            (4, libc::SIGCHLD as u64),
            (6, u64::MAX),
            (8, 0x4030),
            (9, 1),
            (10, 7),
        ] {
            let mut invalid = args;
            invalid[field] = value;
            assert!(pthread_tid_words(invalid).is_err());
        }
    }
}

fn read_c_string(tid: libc::pid_t, mut address: usize, output: &mut [u8]) -> io::Result<&CStr> {
    const WORD: usize = size_of::<libc::c_ulong>();
    let limit = output.len().min(OPEN_PATH_BYTES);
    let mut filled = 0;
    while filled < limit {
        let aligned = address & !(WORD - 1);
        let bytes = peek_word(tid, aligned)?.to_ne_bytes();
        let start = address - aligned;
        let take = (WORD - start).min(limit - filled);
        let remaining = &bytes[start..start + take];
        if let Some(end) = remaining.iter().position(|byte| *byte == 0) {
            output[filled..filled + end + 1].copy_from_slice(&remaining[..=end]);
            return CStr::from_bytes_with_nul(&output[..filled + end + 1]).map_err(|_| invalid());
        }
        output[filled..filled + take].copy_from_slice(remaining);
        filled += take;
        address = address.checked_add(take).ok_or_else(invalid)?;
    }
    Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG))
}

fn peek_bytes(tid: libc::pid_t, mut address: usize, mut output: &mut [u8]) -> io::Result<()> {
    const WORD: usize = size_of::<libc::c_ulong>();
    while !output.is_empty() {
        let aligned = address & !(WORD - 1);
        let bytes = peek_word(tid, aligned)?.to_ne_bytes();
        let start = address - aligned;
        let take = (WORD - start).min(output.len());
        output[..take].copy_from_slice(&bytes[start..start + take]);
        output = &mut output[take..];
        address = address.checked_add(take).ok_or_else(invalid)?;
    }
    Ok(())
}

pub(super) fn peek_word(tid: libc::pid_t, address: usize) -> io::Result<u64> {
    let mut word: libc::c_ulong = 0;
    // The raw Linux PEEKDATA request writes through its local data pointer.
    ptrace(
        libc::PTRACE_PEEKDATA as u32,
        tid,
        address,
        &mut word as *mut _ as usize,
    )?;
    Ok(word as u64)
}
