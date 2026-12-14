//! Inactive selected execution in the assembled workspace.
use std::collections::VecDeque;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::fs::MetadataExt;
use std::task::Poll;

use nix::errno::Errno;
use nix::sys::socket::AddressFamily;
use nix::sys::socket::SockFlag;
use nix::sys::socket::SockType;
use nix::sys::socket::socketpair;

use super::super::selected_runtime_volume::OPEN_PATH_BYTES;
use super::super::selected_runtime_volume::OpenChannel;
use super::super::selected_runtime_volume::OpenError;
use super::super::selected_runtime_volume::OpenResult;
use super::trace::Birth;
use super::trace::ExecutableIdentity;
use super::trace::ForkedTrace;
use super::trace::SyscallListener;
use super::trace::TraceEvent;
use super::trace::TraceGroup;
use super::trace::TraceProc;
use super::*;

#[path = "selected_descendant.rs"]
mod descendant;
use descendant::Descendant;
#[path = "selected_descriptors.rs"]
mod descriptors;
use descriptors::Descriptors;
use descriptors::Kind as DescriptorKind;

const STAGE: u64 = 21;
use super::setup::MAX_PAYLOAD_FDS as FD_LIMIT;
use super::setup::MAX_PAYLOAD_TASKS;

const STATX_MASK: u64 = (libc::STATX_BASIC_STATS | libc::STATX_BTIME) as u64;

fn child(
    executable: File,
    channel: OwnedFd,
    handoff: &Frame,
    argv: &[*const libc::c_char],
    env: &[*const libc::c_char],
) -> ! {
    let prepare = || -> io::Result<()> {
        let listener = SyscallListener::install()?;
        wire::send(channel.as_fd(), handoff, &[listener.as_fd()])
    };
    let result = prepare();
    drop(channel);
    if result.is_ok()
        && unsafe { libc::close(wire::CONTROL_FD) } == 0
        && supervisor::reset_child_signals().is_ok()
        && unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 1, 0, 0, 0) } == 0
        && trace::stop_for_parent().is_ok()
    {
        unsafe {
            libc::syscall(
                libc::SYS_execveat,
                executable.as_raw_fd() as libc::c_long,
                c"".as_ptr(),
                argv.as_ptr(),
                env.as_ptr(),
                libc::AT_EMPTY_PATH as libc::c_long,
            );
        }
    }
    unsafe { libc::_exit(125) }
}

fn listener(socket: OwnedFd, frame: &Frame, deadline: Instant) -> io::Result<SyscallListener> {
    loop {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match wire::receive(socket.as_fd()) {
            Ok((actual, files)) if actual == *frame => {
                let [file] = files.try_into().map_err(|_| io::ErrorKind::InvalidData)?;
                return SyscallListener::received(file);
            }
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => return Err(error),
        }
    }
}

pub(super) fn run(
    plan: &RunPlan,
    executable: (File, ExecutableIdentity),
    proc: TraceProc,
    mut broker: OpenChannel,
    scratch: selected_scratch::Access<'_>,
    deadline: Instant,
    fork_permit: SelectedForkPermit,
) -> Result<wire::SelectedExecTrace> {
    let (executable, executable_identity) = executable;
    let at = |error| failure(STAGE, error);
    let pointers = |values: &[CString]| -> Vec<_> {
        values
            .iter()
            .map(|value| value.as_ptr())
            .chain(std::iter::once(std::ptr::null()))
            .collect()
    };
    let argv = pointers(&plan.argv);
    let env = pointers(&plan.env);
    let handoff = Frame::new(Kind::Ready, plan.nonce, plan.index);
    let (local, remote) = socketpair(
        AddressFamily::Unix,
        SockType::SeqPacket,
        None,
        SockFlag::SOCK_CLOEXEC,
    )
    .map_err(|error| at(error.into()))?;
    supervisor::reset_child_status_disposition().map_err(at)?;
    let child_status = supervisor::block_child_status();
    let qualified_clone3 = fork_permit.consume(plan)?;
    let mut group = match TraceGroup::fork(deadline, proc, qualified_clone3).map_err(at)? {
        ForkedTrace::Child => {
            drop(local);
            drop(broker);
            drop(scratch);
            child(executable, remote, &handoff, &argv, &env);
        }
        ForkedTrace::Parent(group) => group,
    };
    let executable_fd = executable.as_raw_fd() as u64;
    drop(executable);
    drop(remote);
    // Only the tracee can keep the capture writers alive.
    unsafe {
        libc::close(1);
        libc::close(2);
    }
    group
        .bind_listener(listener(local, &handoff, deadline).map_err(at)?)
        .map_err(at)?;
    // The blocked signal can already be pending. Reuse a released bootstrap
    // descriptor slot in PID 1 after the fork and listener handoff.
    let wakeup = child_status
        .as_ref()
        .and_then(supervisor::child_status_wakeup);
    supervise(
        group,
        (executable_fd, executable_identity),
        &plan.argv[0],
        &mut broker,
        &scratch,
        wakeup,
        &plan.views,
    )
    .map_err(at)
}

fn denied() -> io::Error {
    io::Error::from_raw_os_error(libc::EPERM)
}

fn schedule(
    ready: &mut VecDeque<(trace::TaskId, bool)>,
    task: trace::TaskId,
    signal: bool,
) -> io::Result<()> {
    if ready.len() >= MAX_PAYLOAD_TASKS || ready.iter().any(|(queued, _)| *queued == task) {
        return Err(denied());
    }
    ready.push_back((task, signal));
    Ok(())
}

fn supervise(
    mut group: TraceGroup,
    executable: (u64, ExecutableIdentity),
    executable_path: &CStr,
    broker: &mut OpenChannel,
    scratch: &selected_scratch::Access<'_>,
    mut wakeup: Option<OwnedFd>,
    views: &[wire::ViewEntry],
) -> io::Result<wire::SelectedExecTrace> {
    let (executable_fd, executable_identity) = executable;
    let mut exec_entry = false;
    let mut running = false;
    let mut terminal = None;
    let mut events = 0u32;
    let mut execs = 0u32;
    let mut descriptors = Descriptors::new();
    let mut main = None;
    let mut descendant: Option<Descendant> = None;
    let mut ready = VecDeque::with_capacity(MAX_PAYLOAD_TASKS);
    let mut deferred_entry = None;
    loop {
        let event = match group.poll()? {
            Poll::Ready(event) => {
                events = events.checked_add(1).ok_or_else(denied)?;
                event
            }
            Poll::Pending if deferred_entry.is_some() => deferred_entry.take().unwrap(),
            Poll::Pending => {
                if let Some((task, signal)) = ready.front().copied() {
                    if group.resume(task, signal)?.is_ready() {
                        ready.pop_front();
                        continue;
                    }
                }
                wait_for_trace_status(&mut wakeup);
                continue;
            }
        };
        match event {
            TraceEvent::QualifiedClone3 => {
                // The trace layer continued the existing exclusive step.
            }
            TraceEvent::Initial(task) if main.is_none() => {
                main = Some(task);
                schedule(&mut ready, task, false)?;
            }
            TraceEvent::Initial(task)
                if descendant
                    .as_ref()
                    .is_some_and(|child| group.leader(task) == Some(child.task)) =>
            {
                schedule(&mut ready, task, false)?;
            }
            TraceEvent::Spawn {
                parent,
                child,
                kind: Birth::Clone,
                stopped,
            } if descendant.as_ref().is_some_and(|owner| {
                group.leader(parent) == Some(owner.task) && group.leader(child) == Some(owner.task)
            }) =>
            {
                if stopped {
                    schedule(&mut ready, child, false)?;
                }
                schedule(&mut ready, parent, false)?;
            }
            TraceEvent::Spawn {
                parent,
                child,
                kind: Birth::Vfork,
                stopped,
            } if main == Some(parent)
                && running
                && descendant.as_ref().is_none_or(Descendant::waited) =>
            {
                descendant = Some(Descendant::new(&group, child, &descriptors)?);
                if stopped {
                    schedule(&mut ready, child, false)?;
                }
            }
            TraceEvent::SyscallExit {
                task,
                value,
                failed,
            } if main == Some(task) => {
                if exec_entry && !running {
                    return Err(denied());
                }
                if let Some(child) = descendant.as_mut() {
                    child.parent_syscall_exit(value, failed)?;
                }
                descriptors.finish(&group, task, value, failed)?;
                schedule(&mut ready, task, false)?;
            }
            TraceEvent::SyscallExit {
                task,
                value,
                failed,
            } if descendant
                .as_ref()
                .is_some_and(|child| group.leader(task) == Some(child.task)) =>
            {
                descendant
                    .as_mut()
                    .unwrap()
                    .child_syscall_exit(&group, task, value, failed)?;
                schedule(&mut ready, task, false)?;
            }
            TraceEvent::SyscallEntry(task) if deferred_entry.is_none() => {
                let owner = group.leader(task);
                let Poll::Ready(mut entry) = group.guarded_entry(task)? else {
                    // A newborn can still be reporting its stop. Keep the
                    // exact entry stopped and drain kernel events before
                    // resuming any task from the ready queue.
                    deferred_entry = Some(event);
                    wait_for_trace_status(&mut wakeup);
                    continue;
                };
                if main != Some(task) {
                    descendant
                        .as_mut()
                        .filter(|child| owner == Some(child.task))
                        .ok_or_else(denied)?
                        .admit(entry, broker, scratch, views)?;
                } else if !running {
                    let call = entry.call();
                    let [fd, _, _, _, flags, _] = call.args;
                    let mut byte = [0];
                    if exec_entry
                        || call.number != libc::SYS_execveat as u32
                        || fd != executable_fd
                        || flags != libc::AT_EMPTY_PATH as u64
                        || !entry.read_c_string(1, &mut byte)?.is_empty()
                    {
                        return Err(denied());
                    }
                    entry.allow()?;
                    exec_entry = true;
                } else {
                    match libc::c_long::from(entry.call().number) {
                        libc::SYS_clone => {
                            let flags = (libc::CLONE_VM | libc::CLONE_VFORK | libc::SIGCHLD) as u64;
                            if entry.call().args[0] != flags
                                || descendant.as_ref().is_some_and(|child| !child.waited())
                            {
                                return Err(denied());
                            }
                            entry.allow()?;
                        }
                        libc::SYS_wait4 => descendant.as_mut().ok_or_else(denied)?.wait(entry)?,
                        _ => admit(entry, executable_path, broker, scratch, &mut descriptors)?,
                    }
                }
            }
            TraceEvent::Exec(task) if main == Some(task) && exec_entry && !running => {
                group.attest_executable(task, executable_identity, None)?;
                execs = execs.checked_add(1).ok_or_else(denied)?;
                running = true;
                schedule(&mut ready, task, false)?;
            }
            TraceEvent::Exec(task)
                if descendant.as_ref().is_some_and(|child| child.task == task) =>
            {
                descendant.as_mut().unwrap().exec(&group)?;
                execs = execs.checked_add(1).ok_or_else(denied)?;
                schedule(&mut ready, main.ok_or_else(denied)?, false)?;
                schedule(&mut ready, task, false)?;
            }
            TraceEvent::Signal {
                task,
                number: libc::SIGCHLD,
            } if main == Some(task) => {
                descendant
                    .as_mut()
                    .ok_or_else(denied)?
                    .signal(&group, task)?;
                schedule(&mut ready, task, true)?;
            }
            TraceEvent::Exit {
                task,
                leader,
                status,
            } if descendant
                .as_ref()
                .is_some_and(|child| child.task == leader) =>
            {
                ready.retain(|(queued, _)| *queued != task);
                if task == leader {
                    if group.has_group_members(leader) {
                        return Err(denied());
                    }
                    descendant.as_mut().unwrap().exit(status)?;
                } else if !libc::WIFEXITED(status) {
                    return Err(denied());
                }
            }
            TraceEvent::Exit { task, status, .. }
                if main == Some(task)
                    && running
                    && libc::WIFEXITED(status)
                    && descendant.as_ref().is_none_or(Descendant::waited) =>
            {
                terminal = Some(status);
            }
            TraceEvent::Reaped => {
                return wire::SelectedExecTrace::new(terminal.ok_or_else(denied)?, execs, events);
            }
            _ => return Err(denied()),
        }
    }
}

fn wait_for_trace_status(wakeup: &mut Option<OwnedFd>) {
    let Some(fd) = wakeup.as_ref().map(AsRawFd::as_raw_fd) else {
        std::thread::sleep(Duration::from_millis(1));
        return;
    };
    let mut ready = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // The signal only schedules another waitpid. It never supplies status or
    // authority, and the regular poll still handles a coalesced wakeup.
    let count = unsafe { libc::poll(&mut ready, 1, 1) };
    if (count < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted)
        || (count > 0
            && (ready.revents & libc::POLLIN == 0 || !supervisor::consume_child_status_wakeup(fd)))
    {
        *wakeup = None;
    }
}

fn admit(
    mut entry: trace::ExclusiveEntry<'_>,
    executable_path: &CStr,
    broker: &mut OpenChannel,
    scratch: &selected_scratch::Access<'_>,
    descriptors: &mut Descriptors,
) -> io::Result<()> {
    let call = entry.call();
    let [arg0, arg1, arg2, arg3, arg4, _] = call.args;
    match i64::from(call.number) {
        libc::SYS_open | libc::SYS_openat => {
            let mut kind = DescriptorKind::Read;
            let mut cloexec = false;
            let fd = entry.broker_open(|request, path, proc, tid| {
                cloexec = request.flags & libc::O_CLOEXEC as u32 != 0;
                if let Some((result, is_writable)) = scratch.open(request, path)? {
                    if is_writable {
                        kind = DescriptorKind::ScratchWrite;
                    }
                    return Ok(result);
                }
                if !request.read_only_absolute(path) {
                    return Err(denied());
                }
                if let Some(result) = proc.open_payload_read(tid, path) {
                    return match result {
                        Err(error) if error.raw_os_error() == Some(libc::ENOENT) => {
                            Ok(OpenResult::Error(OpenError::NoEntry))
                        }
                        result => result.map(OpenResult::File),
                    };
                }
                if path == c"/dev/null" {
                    kind = DescriptorKind::NullInput;
                    return null_input().map(OpenResult::File);
                }
                broker.request(path)
            })?;
            if let Some(fd) = fd {
                descriptors.open(fd, kind, cloexec)?;
            }
            return Ok(());
        }
        libc::SYS_access | libc::SYS_faccessat | libc::SYS_faccessat2 => {
            return access(entry, broker, scratch);
        }
        libc::SYS_readlink | libc::SYS_readlinkat => {
            return entry.broker_readlink(executable_path, |path| broker.request_link(path));
        }
        libc::SYS_stat => return stat(entry, broker, scratch),
        libc::SYS_newfstatat if arg3 == 0 => return stat(entry, broker, scratch),
        libc::SYS_statx if arg2 == 0 && arg3 & !STATX_MASK == 0 => {
            return stat(entry, broker, scratch);
        }
        _ if trace::requires_broker(call) => {
            return selected_scratch::mutation::admit(entry, scratch);
        }
        libc::SYS_write | libc::SYS_writev => return descriptors.write(arg0, entry),
        libc::SYS_pwrite64 | libc::SYS_ftruncate if descriptors.scratch_write(arg0) => {}
        libc::SYS_fchmod if descriptors.scratch_write(arg0) && call.args[1] & !0o777 == 0 => {}
        libc::SYS_close if arg0 < FD_LIMIT => {
            // Clear conservatively at entry. Another descriptor cannot be
            // used before the kernel has finished this close.
            descriptors.close(arg0)?;
        }
        libc::SYS_read | libc::SYS_readv => return descriptors.read(arg0, entry),
        libc::SYS_pread64 | libc::SYS_fstat | libc::SYS_lseek if arg0 < FD_LIMIT => {}
        libc::SYS_newfstatat if arg0 < FD_LIMIT && arg3 == libc::AT_EMPTY_PATH as u64 => {
            if !entry.read_c_string(1, &mut [0])?.is_empty() {
                return Err(denied());
            }
        }
        libc::SYS_statx
            if arg0 < FD_LIMIT && arg2 == libc::AT_EMPTY_PATH as u64 && arg3 & !STATX_MASK == 0 =>
        {
            if !entry.read_c_string(1, &mut [0])?.is_empty() {
                return Err(denied());
            }
        }
        libc::SYS_fcntl => return descriptors.fcntl(entry),
        libc::SYS_pipe2 => return descriptors.pipe(entry),
        libc::SYS_mmap
            if arg3 & libc::MAP_TYPE as u64 == libc::MAP_PRIVATE as u64
                && (arg3 & libc::MAP_ANONYMOUS as u64 != 0 || arg4 < FD_LIMIT) => {}
        libc::SYS_mmap if trace::admits_droppable(call) => {}
        libc::SYS_mremap | libc::SYS_madvise => {}
        libc::SYS_prlimit64
            if arg0 == 0 && call.args[1] == libc::RLIMIT_STACK as u64 && arg2 == 0 => {}
        libc::SYS_getrandom
            if arg1 <= 256
                && matches!(
                    u32::try_from(arg2),
                    Ok(0 | libc::GRND_NONBLOCK | libc::GRND_INSECURE)
                ) => {}
        libc::SYS_poll => return descriptors.poll(entry),
        libc::SYS_sched_getaffinity if entry.targets_self(arg0) && (1..=4096).contains(&arg1) => {}
        libc::SYS_sigaltstack if arg0 == 0 || arg1 == 0 => {}
        libc::SYS_prctl if arg0 == libc::PR_SET_NAME as u64 && arg1 != 0 => {}
        libc::SYS_getcwd if (1..=OPEN_PATH_BYTES as u64).contains(&arg1) => {}
        // The two captured streams are pipes. Terminal probes on them
        // return the kernel's ENOTTY without exposing an ambient terminal.
        libc::SYS_ioctl if matches!(arg0, 1 | 2) && arg1 == libc::TCGETS2 as u64 => {}
        libc::SYS_ioctl if arg1 == libc::FIONBIO as u64 => {
            return descriptors.set_nonblocking(entry);
        }
        libc::SYS_futex
            if arg1 == (libc::FUTEX_WAKE | libc::FUTEX_PRIVATE_FLAG) as u64
                && arg2 <= i32::MAX as u64 => {}
        libc::SYS_futex if arg1 == (libc::FUTEX_WAIT | libc::FUTEX_PRIVATE_FLAG) as u64 => {
            return entry.park_futex();
        }
        libc::SYS_brk
        | libc::SYS_mprotect
        | libc::SYS_munmap
        | libc::SYS_arch_prctl
        | libc::SYS_set_tid_address
        | libc::SYS_set_robust_list
        | libc::SYS_rseq
        | libc::SYS_rt_sigaction
        | libc::SYS_rt_sigprocmask
        | libc::SYS_exit
        | libc::SYS_exit_group => {}
        _ => return Err(denied()),
    }
    entry.allow()
}

fn null_input() -> io::Result<File> {
    // The launcher installs its trusted read-only null file on PID 1's
    // stdin. The payload owns a different descriptor table after the fork.
    let fd = unsafe { libc::fcntl(libc::STDIN_FILENO, libc::F_DUPFD_CLOEXEC, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata()?;
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if !metadata.file_type().is_char_device()
        || metadata.rdev() != libc::makedev(1, 3)
        || flags & libc::O_ACCMODE != libc::O_RDONLY
    {
        return Err(denied());
    }
    Ok(file)
}

fn access(
    mut entry: trace::ExclusiveEntry<'_>,
    broker: &mut OpenChannel,
    scratch: &selected_scratch::Access<'_>,
) -> io::Result<()> {
    let call = entry.call();
    let [a, b, c, d, _, _] = call.args;
    let (dirfd, path_arg, mode, flags) = match libc::c_long::from(call.number) {
        libc::SYS_access => (libc::AT_FDCWD as i64 as u64, 0, b, 0),
        libc::SYS_faccessat => (a, 1, c, 0),
        libc::SYS_faccessat2 => (a, 1, c, d),
        _ => return Err(denied()),
    };
    if mode > 7 || flags & !(libc::AT_EACCESS as u64) != 0 {
        return Err(denied());
    }
    let mut bytes = [0; OPEN_PATH_BYTES];
    let path = entry.read_c_string(path_arg, &mut bytes)?;
    entry.broker_status(|| {
        // PID 1 and the tracee have the same real/effective IDs and retired
        // capabilities. Access tests the selected file description directly.
        let file = match metadata(dirfd, path, broker, scratch)? {
            OpenResult::File(file) => file,
            OpenResult::Error(error) => return Ok(Err(Errno::from_raw(error.errno()))),
        };
        let result = unsafe {
            libc::syscall(
                libc::SYS_faccessat2,
                file.as_raw_fd() as libc::c_long,
                c"".as_ptr(),
                mode as libc::c_long,
                (flags | libc::AT_EMPTY_PATH as u64) as libc::c_long,
            )
        };
        if result == 0 {
            return Ok(Ok(()));
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error().map(Errno::from_raw) {
            Some(errno @ (Errno::EACCES | Errno::EROFS)) => Ok(Err(errno)),
            _ => Err(error),
        }
    })
}

fn stat(
    mut entry: trace::ExclusiveEntry<'_>,
    broker: &mut OpenChannel,
    scratch: &selected_scratch::Access<'_>,
) -> io::Result<()> {
    let call = entry.call();
    let (dirfd, path_arg) = if call.number == libc::SYS_stat as u32 {
        (libc::AT_FDCWD as i64 as u64, 0)
    } else {
        (call.args[0], 1)
    };
    // These are the pathname forms. A null pathname fails before lookup,
    // including the statx availability probe used by Rust's standard library.
    if call.args[path_arg] == 0 {
        return entry.broker_status(|| Ok(Err(Errno::EFAULT)));
    }
    let mut bytes = [0; OPEN_PATH_BYTES];
    let path = entry.read_c_string(path_arg, &mut bytes)?;
    entry.broker_stat(|output| {
        let file = match metadata(dirfd, path, broker, scratch)? {
            OpenResult::File(file) => file,
            OpenResult::Error(error) => return Ok(Err(Errno::from_raw(error.errno()))),
        };
        // Raw byte storage preserves initialized padding in the native reply.
        let fd = file.as_raw_fd() as libc::c_long;
        let result = if i64::from(call.number) == libc::SYS_statx {
            unsafe {
                libc::syscall(
                    libc::SYS_statx,
                    fd,
                    c"".as_ptr(),
                    libc::AT_EMPTY_PATH as libc::c_long,
                    call.args[3] as libc::c_ulong,
                    output.as_mut_ptr(),
                )
            }
        } else {
            // stat, fstat and newfstatat use the same x86_64 kernel ABI.
            unsafe { libc::syscall(libc::SYS_fstat, fd, output.as_mut_ptr()) }
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Ok(()))
    })
}

fn metadata(
    dirfd: u64,
    path: &CStr,
    broker: &mut OpenChannel,
    scratch: &selected_scratch::Access<'_>,
) -> io::Result<OpenResult<File>> {
    match scratch.metadata(dirfd, path)? {
        Some(result) => Ok(result),
        None => broker.request_metadata(path),
    }
}
