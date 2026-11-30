//! Stopped-task ownership for the inactive selected-extension mediator.
//! Only the trusted PID 1 in the private process namespace may own a group.
use std::io;
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::task::Poll;
use std::time::Instant;

use super::setup::MAX_PAYLOAD_TASKS;
use crate::runtime::repository_process_policy::AUDIT_ARCH_X86_64;
use crate::runtime::repository_process_policy::X32_SYSCALL_BIT;

#[path = "trace_entry.rs"]
mod entry;

const TRACE_OPTIONS: usize = (libc::PTRACE_O_EXITKILL
    | libc::PTRACE_O_TRACESYSGOOD
    | libc::PTRACE_O_TRACECLONE
    | libc::PTRACE_O_TRACEFORK
    | libc::PTRACE_O_TRACEVFORK
    | libc::PTRACE_O_TRACEEXEC) as usize;
const SYSCALL_STOP: i32 = libc::SIGTRAP | 0x80;
const INITIAL_STOP: i32 = (libc::SIGSTOP << 8) | 0x7f;

// Linux UAPI linux/ptrace.h. Use a fixed native byte buffer for the stable
// x86_64 layout on both GNU and musl. The kernel reports the initialized size.
const GET_SYSCALL_INFO: u32 = 0x420e;
const INFO_HEADER_BYTES: usize = 24;
const ENTRY_BYTES: usize = INFO_HEADER_BYTES + 7 * 8;
const EXIT_BYTES: usize = INFO_HEADER_BYTES + 8 + 1;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid selected trace transition",
    )
}

fn ptrace(request: u32, tid: libc::pid_t, address: usize, data: usize) -> io::Result<usize> {
    let rc = unsafe {
        libc::syscall(
            libc::SYS_ptrace,
            request as usize,
            tid as usize,
            address,
            data,
        )
    };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(rc as usize)
}

/// Called in the trusted fork child after dropping setup authority and before
/// running the first payload instruction. Failure must end in _exit.
pub(super) fn stop_for_parent() -> io::Result<()> {
    ptrace(libc::PTRACE_TRACEME as u32, 0, 0, 0)?;
    if unsafe { libc::kill(libc::getpid(), libc::SIGSTOP) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Syscall {
    Entry(SyscallEntry),
    Exit { value: i64, failed: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SyscallEntry {
    pub(super) number: u32,
    pub(super) args: [u64; 6],
}

fn decode_syscall(bytes: &[u8]) -> io::Result<Syscall> {
    let (op, header) = bytes.split_first().ok_or_else(invalid)?;
    if bytes.len() < INFO_HEADER_BYTES
        || header[..3] != [0; 3]
        || u32::from_le_bytes(bytes[4..8].try_into().unwrap()) != AUDIT_ARCH_X86_64
    {
        return Err(invalid());
    }
    let body = &bytes[INFO_HEADER_BYTES..];
    match (*op, bytes.len()) {
        (1, ENTRY_BYTES) => {
            let word = |i| u64::from_le_bytes(body[i..i + 8].try_into().unwrap());
            let number = word(0);
            if number >= u64::from(X32_SYSCALL_BIT) {
                return Err(invalid());
            }
            let args = std::array::from_fn(|i| word((i + 1) * 8));
            Ok(Syscall::Entry(SyscallEntry {
                number: number as u32,
                args,
            }))
        }
        (2, EXIT_BYTES) if body[8] <= 1 => Ok(Syscall::Exit {
            value: i64::from_le_bytes(body[..8].try_into().unwrap()),
            failed: body[8] == 1,
        }),
        _ => Err(invalid()),
    }
}

fn syscall_info(tid: libc::pid_t) -> io::Result<Syscall> {
    let mut bytes = [0u8; ENTRY_BYTES];
    let count = ptrace(
        GET_SYSCALL_INFO,
        tid,
        bytes.len(),
        bytes.as_mut_ptr() as usize,
    )?;
    decode_syscall(bytes.get(..count).ok_or_else(invalid)?)
}

fn event_tid(tid: libc::pid_t) -> io::Result<libc::pid_t> {
    let mut message: libc::c_ulong = 0;
    ptrace(
        libc::PTRACE_GETEVENTMSG as u32,
        tid,
        0,
        &mut message as *mut _ as usize,
    )?;
    libc::pid_t::try_from(message)
        .ok()
        .filter(|tid| *tid > 1)
        .ok_or_else(invalid)
}

enum KernelWait {
    Pending,
    Event { tid: libc::pid_t, status: i32 },
    Empty,
}

fn wait() -> io::Result<KernelWait> {
    let mut status = 0;
    let tid = unsafe { libc::waitpid(-1, &mut status, libc::__WALL | libc::WNOHANG) };
    if tid > 1 {
        return Ok(KernelWait::Event { tid, status });
    }
    if tid == 0 {
        return Ok(KernelWait::Pending);
    }
    if tid == -1 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::EINTR) => Ok(KernelWait::Pending),
            Some(libc::ECHILD) => Ok(KernelWait::Empty),
            _ => Err(error),
        };
    }
    Err(invalid())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TaskId {
    slot: usize,
    generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskState {
    Bootstrap,
    ExpectedNewborn,
    UnmatchedNewborn,
    Stopped(Stop),
    Running(Step),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Boundary(i32),
    Entry(SyscallEntry),
    Vfork(TaskId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Boundary,
    Syscall(u32),
    FutexWait,
}

impl Step {
    fn accepts(self, event: TraceEvent) -> bool {
        match event {
            TraceEvent::SyscallEntry(_) | TraceEvent::Signal { .. } => self == Self::Boundary,
            TraceEvent::SyscallExit { value, .. } => {
                // Linux internal restart results. A separate policy is needed
                // before resuming a continuation with saved kernel arguments.
                !matches!(value, -512 | -513 | -514 | -516)
            }
            TraceEvent::Spawn { .. } => matches!(
                self,
                Self::Syscall(n) if [libc::SYS_fork, libc::SYS_vfork, libc::SYS_clone, libc::SYS_clone3]
                    .contains(&(n as i64))
            ),
            TraceEvent::Exec(_) => matches!(
                self,
                Self::Syscall(n) if [libc::SYS_execve, libc::SYS_execveat].contains(&(n as i64))
            ),
            TraceEvent::Exit { .. } => true,
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
struct Task {
    tid: libc::pid_t,
    id: TaskId,
    state: TaskState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Birth {
    Fork,
    Vfork,
    Clone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TraceEvent {
    Initial(TaskId),
    Spawn {
        parent: TaskId,
        child: TaskId,
        kind: Birth,
        stopped: bool,
    },
    SyscallEntry(TaskId),
    SyscallExit {
        task: TaskId,
        value: i64,
        failed: bool,
    },
    Exec(TaskId),
    Signal {
        task: TaskId,
        number: i32,
    },
    Exit {
        task: TaskId,
        status: i32,
    },
    Reaped,
}

pub(super) struct TraceGroup {
    tasks: [Option<Task>; MAX_PAYLOAD_TASKS],
    generation: u64,
    exclusive: Option<TaskId>,
    deadline: Instant,
    retiring: bool,
    reaped: bool,
    _tracer_thread: PhantomData<*mut ()>,
}

impl TraceGroup {
    /// Binds the PID returned by this supervisor's fresh trusted fork.
    /// The caller owns the namespace and retains backing through outer reap.
    pub(super) fn new(main: libc::pid_t, deadline: Instant) -> io::Result<Self> {
        if main <= 1 || unsafe { libc::getpid() } != 1 {
            return Err(invalid());
        }
        let mut group = Self {
            tasks: [None; MAX_PAYLOAD_TASKS],
            generation: 0,
            exclusive: None,
            deadline,
            retiring: false,
            reaped: false,
            _tracer_thread: PhantomData,
        };
        group.add(main, TaskState::Bootstrap)?;
        Ok(group)
    }

    fn add(&mut self, tid: libc::pid_t, state: TaskState) -> io::Result<TaskId> {
        let slot = self
            .tasks
            .iter()
            .position(Option::is_none)
            .ok_or_else(invalid)?;
        self.generation = self.generation.checked_add(1).ok_or_else(invalid)?;
        let id = TaskId {
            slot,
            generation: self.generation,
        };
        self.tasks[slot] = Some(Task { tid, id, state });
        Ok(id)
    }

    fn find(&self, tid: libc::pid_t) -> Option<Task> {
        self.tasks
            .iter()
            .flatten()
            .find(|task| task.tid == tid)
            .copied()
    }

    fn set_state(&mut self, id: TaskId, state: TaskState) {
        self.tasks[id.slot]
            .as_mut()
            .expect("owned trace task")
            .state = state;
    }

    fn spawn(&mut self, parent: TaskId, tid: libc::pid_t, kind: Birth) -> io::Result<TraceEvent> {
        let (child, stopped) = match self.find(tid) {
            Some(task) if task.state == TaskState::UnmatchedNewborn => {
                self.set_state(task.id, TaskState::Stopped(Stop::Boundary(0)));
                (task.id, true)
            }
            None => (self.add(tid, TaskState::ExpectedNewborn)?, false),
            _ => return Err(invalid()),
        };
        Ok(TraceEvent::Spawn {
            parent,
            child,
            kind,
            stopped,
        })
    }

    fn transition(&mut self, tid: libc::pid_t, status: i32) -> io::Result<Option<TraceEvent>> {
        let Some(task) = self.find(tid) else {
            if status != INITIAL_STOP {
                return Err(invalid());
            }
            // Linux can report the child stop before the parent's birth event.
            self.add(tid, TaskState::UnmatchedNewborn)?;
            return Ok(None);
        };
        let id = task.id;
        let step = match task.state {
            TaskState::Bootstrap | TaskState::ExpectedNewborn if status == INITIAL_STOP => {
                if task.state == TaskState::Bootstrap {
                    ptrace(libc::PTRACE_SETOPTIONS as u32, tid, 0, TRACE_OPTIONS)?;
                }
                self.set_state(id, TaskState::Stopped(Stop::Boundary(0)));
                return Ok(Some(TraceEvent::Initial(id)));
            }
            TaskState::Running(step) => step,
            _ => return Err(invalid()),
        };
        if libc::WIFEXITED(status) || libc::WIFSIGNALED(status) {
            self.finish_step(id, step)?;
            self.tasks[id.slot] = None;
            self.release_vfork_parent(id);
            return Ok(Some(TraceEvent::Exit { task: id, status }));
        }
        if !libc::WIFSTOPPED(status) {
            return Err(invalid());
        }
        let signal = libc::WSTOPSIG(status);
        let event = status >> 16;
        let mut stop = Stop::Boundary(0);
        let event = match (signal, event) {
            (SYSCALL_STOP, 0) => match syscall_info(tid)? {
                Syscall::Entry(call) => {
                    stop = Stop::Entry(call);
                    TraceEvent::SyscallEntry(id)
                }
                Syscall::Exit { value, failed } => TraceEvent::SyscallExit {
                    task: id,
                    value,
                    failed,
                },
            },
            (libc::SIGTRAP, libc::PTRACE_EVENT_FORK) => {
                self.spawn(id, event_tid(tid)?, Birth::Fork)?
            }
            (libc::SIGTRAP, libc::PTRACE_EVENT_VFORK) => {
                self.spawn(id, event_tid(tid)?, Birth::Vfork)?
            }
            (libc::SIGTRAP, libc::PTRACE_EVENT_CLONE) => {
                self.spawn(id, event_tid(tid)?, Birth::Clone)?
            }
            (libc::SIGTRAP, libc::PTRACE_EVENT_EXEC) if event_tid(tid)? == tid => {
                TraceEvent::Exec(id)
            }
            (_, 0) => {
                // A group stop cannot be treated as a pending delivery.
                let mut info = MaybeUninit::<libc::siginfo_t>::uninit();
                ptrace(
                    libc::PTRACE_GETSIGINFO as u32,
                    tid,
                    0,
                    info.as_mut_ptr() as usize,
                )?;
                if unsafe { info.assume_init() }.si_signo != signal {
                    return Err(invalid());
                }
                stop = Stop::Boundary(signal);
                TraceEvent::Signal {
                    task: id,
                    number: signal,
                }
            }
            _ => return Err(invalid()),
        };
        if !step.accepts(event) {
            return Err(invalid());
        }
        match event {
            TraceEvent::Spawn {
                child,
                kind: Birth::Vfork,
                ..
            } => stop = Stop::Vfork(child),
            TraceEvent::Exec(task) => self.release_vfork_parent(task),
            _ => {}
        }
        self.finish_step(id, step)?;
        self.set_state(id, TaskState::Stopped(stop));
        Ok(Some(event))
    }

    fn finish_step(&mut self, id: TaskId, step: Step) -> io::Result<()> {
        if step == Step::FutexWait {
            return Ok(());
        }
        if self.exclusive.take() != Some(id) {
            return Err(invalid());
        }
        Ok(())
    }

    fn release_vfork_parent(&mut self, child: TaskId) {
        for task in self.tasks.iter_mut().flatten() {
            if task.state == TaskState::Stopped(Stop::Vfork(child)) {
                task.state = TaskState::Stopped(Stop::Boundary(0));
            }
        }
    }

    pub(super) fn poll(&mut self) -> io::Result<Poll<TraceEvent>> {
        let result = self.poll_event();
        if result.is_err() {
            self.begin_retirement();
        }
        result
    }

    fn poll_event(&mut self) -> io::Result<Poll<TraceEvent>> {
        loop {
            self.check_active()?;
            match wait()? {
                KernelWait::Pending => return Ok(Poll::Pending),
                KernelWait::Event { tid, status } => {
                    if let Some(event) = self.transition(tid, status)? {
                        return Ok(Poll::Ready(event));
                    }
                }
                KernelWait::Empty if self.tasks.iter().all(Option::is_none) => {
                    self.reaped = true;
                    return Ok(Poll::Ready(TraceEvent::Reaped));
                }
                KernelWait::Empty => return Err(invalid()),
            }
        }
    }

    fn check_active(&self) -> io::Result<()> {
        if self.retiring || self.reaped {
            return Err(invalid());
        }
        if Instant::now() >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }

    fn stopped(&self, id: TaskId) -> io::Result<(Task, Stop)> {
        self.check_active()?;
        let task = self.tasks[id.slot]
            .filter(|task| task.id == id)
            .ok_or_else(invalid)?;
        let TaskState::Stopped(stop) = task.state else {
            return Err(invalid());
        };
        Ok((task, stop))
    }

    fn start_step(&mut self, task: Task, step: Step, deliver: i32) -> io::Result<()> {
        self.check_active()?;
        if self.exclusive.is_some() {
            return Err(invalid());
        }
        ptrace(libc::PTRACE_SYSCALL as u32, task.tid, 0, deliver as usize)?;
        self.set_state(task.id, TaskState::Running(step));
        if step != Step::FutexWait {
            self.exclusive = Some(task.id);
        }
        Ok(())
    }

    /// Reaches the next kernel stop. Syscall entries require an owned decision
    /// through guarded_entry. At most one task can run beyond a boundary.
    pub(super) fn resume(&mut self, id: TaskId, deliver_signal: bool) -> io::Result<Poll<()>> {
        let result = (|| {
            let (task, stop) = self.stopped(id)?;
            let signal = match stop {
                Stop::Boundary(signal) => signal,
                Stop::Vfork(_) if !deliver_signal => return Ok(Poll::Pending),
                _ => return Err(invalid()),
            };
            if deliver_signal && signal == 0 {
                return Err(invalid());
            }
            if self.exclusive.is_some() {
                return Ok(Poll::Pending);
            }
            self.start_step(
                task,
                Step::Boundary,
                if deliver_signal { signal } else { 0 },
            )?;
            Ok(Poll::Ready(()))
        })();
        if result.is_err() {
            self.begin_retirement();
        }
        result
    }

    fn begin_retirement(&mut self) {
        if !self.retiring && !self.reaped {
            self.retiring = true;
            // The owner is PID 1 of this private PID namespace.
            unsafe { libc::kill(-1, libc::SIGKILL) };
        }
    }

    /// Drop and timeout initiate retirement. Only this path or a normal terminal
    /// wait can confirm ECHILD. The external reaper retains backing if PID1
    /// cannot finish cleanup on the command's original clock.
    pub(super) fn poll_retired(&mut self) -> io::Result<Poll<()>> {
        self.begin_retirement();
        if self.reaped {
            return Ok(Poll::Ready(()));
        }
        match wait()? {
            KernelWait::Pending | KernelWait::Event { .. } => Ok(Poll::Pending),
            KernelWait::Empty => {
                self.reaped = true;
                Ok(Poll::Ready(()))
            }
        }
    }
}

impl Drop for TraceGroup {
    fn drop(&mut self) {
        self.begin_retirement();
    }
}

#[cfg(test)]
#[path = "trace_tests.rs"]
mod tests;
