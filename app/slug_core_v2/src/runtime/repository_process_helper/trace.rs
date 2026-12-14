//! Stopped-task ownership for the inactive selected-extension mediator.
//! Only the trusted PID 1 in the private process namespace may own a group.
use std::fs::Metadata;
use std::io;
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::os::unix::fs::MetadataExt;
use std::task::Poll;
use std::time::Instant;

use super::setup::MAX_PAYLOAD_TASKS;
use crate::runtime::repository_process_policy::AUDIT_ARCH_X86_64;
use crate::runtime::repository_process_policy::X32_SYSCALL_BIT;

#[path = "trace_entry.rs"]
mod entry;
pub(super) use entry::ExclusiveEntry;
pub(super) use entry::OpenCall;

#[path = "trace_notify.rs"]
mod notify;
pub(super) use notify::SyscallListener;
pub(super) use notify::intercepts as requires_broker;

#[path = "trace_proc.rs"]
mod procfs;
pub(super) use procfs::TraceProc;

#[path = "trace_robust.rs"]
mod robust;
#[path = "trace_writers.rs"]
mod writers;
use writers::BirthMemory;
use writers::Effect;
use writers::Writers;
pub(super) use writers::admits_droppable;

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
const SECCOMP_BYTES: usize = ENTRY_BYTES + 4;
const QUALIFIED_CLONE3_TAG: u32 = 0x534c;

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
    Seccomp { call: SyscallEntry, tag: u32 },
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
        (1, ENTRY_BYTES) | (3, SECCOMP_BYTES) => {
            let word = |i| u64::from_le_bytes(body[i..i + 8].try_into().unwrap());
            let number = word(0);
            if number >= u64::from(X32_SYSCALL_BIT) {
                return Err(invalid());
            }
            let args = std::array::from_fn(|i| word((i + 1) * 8));
            let call = SyscallEntry {
                number: number as u32,
                args,
            };
            if *op == 1 {
                Ok(Syscall::Entry(call))
            } else {
                let tag = u32::from_le_bytes(bytes[ENTRY_BYTES..].try_into().unwrap());
                Ok(Syscall::Seccomp { call, tag })
            }
        }
        (2, EXIT_BYTES) if body[8] <= 1 => Ok(Syscall::Exit {
            value: i64::from_le_bytes(body[..8].try_into().unwrap()),
            failed: body[8] == 1,
        }),
        _ => Err(invalid()),
    }
}

fn syscall_info(tid: libc::pid_t) -> io::Result<Syscall> {
    let mut bytes = [0u8; SECCOMP_BYTES];
    let count = ptrace(
        GET_SYSCALL_INFO,
        tid,
        bytes.len(),
        bytes.as_mut_ptr() as usize,
    )?;
    decode_syscall(bytes.get(..count).ok_or_else(invalid)?)
}

fn verify_clone3_seccomp(expected: SyscallEntry, observed: Syscall) -> io::Result<()> {
    if expected.number != libc::SYS_clone3 as u32
        || observed
            != (Syscall::Seccomp {
                call: expected,
                tag: QUALIFIED_CLONE3_TAG,
            })
    {
        return Err(invalid());
    }
    Ok(())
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

/// Identity taken from an admitted read-only executable file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ExecutableIdentity {
    device: u64,
    inode: u64,
}

impl ExecutableIdentity {
    pub(super) fn from_metadata(metadata: &Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }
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
    Exec,
    Entry(SyscallEntry),
    Vfork(TaskId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Boundary,
    Syscall { number: u32, effect: Effect },
    FutexWait(SyscallEntry),
    PipeIo(SyscallEntry, Option<writers::WriteRange>),
    LocalWait,
}

impl Step {
    fn holds_slot(self) -> bool {
        !matches!(
            self,
            Self::FutexWait(_) | Self::PipeIo(..) | Self::LocalWait
        )
    }

    fn accepts(self, event: TraceEvent) -> bool {
        match event {
            TraceEvent::SyscallEntry(_) | TraceEvent::Signal { .. } => self == Self::Boundary,
            TraceEvent::SyscallExit { value, failed, .. } => {
                if let Self::Syscall {
                    effect: Effect::BrokerReply(expected),
                    ..
                } = self
                {
                    return value == expected && failed == (expected < 0);
                }
                // Linux internal restart results. A separate policy is needed
                // before resuming a continuation with saved kernel arguments.
                !matches!(value, -512 | -513 | -514 | -516)
            }
            TraceEvent::Spawn { .. } => matches!(
                self,
                Self::Syscall {
                    effect: Effect::Birth(_),
                    ..
                }
            ),
            TraceEvent::Exec(_) => matches!(
                self,
                Self::Syscall { number, .. } if [libc::SYS_execve, libc::SYS_execveat].contains(&(number as i64))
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
    address_space: u64,
    leader: TaskId,
    thread_birth_result: Option<libc::pid_t>,
    group_exit: Option<i32>,
    writers: Writers,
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
    QualifiedClone3,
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
        leader: TaskId,
        status: i32,
    },
    Reaped,
}

pub(super) struct TraceGroup {
    tasks: [Option<Task>; MAX_PAYLOAD_TASKS],
    generation: u64,
    exclusive: Option<TaskId>,
    qualified_clone3: bool,
    pending_clone3_seccomp: Option<SyscallEntry>,
    deadline: Instant,
    proc: TraceProc,
    listener: Option<SyscallListener>,
    retiring: bool,
    reaped: bool,
    _tracer_thread: PhantomData<*mut ()>,
}

pub(super) enum ForkedTrace {
    Child,
    Parent(TraceGroup),
}

impl TraceGroup {
    pub(super) fn task_pid(&self, id: TaskId) -> io::Result<libc::pid_t> {
        self.tasks[id.slot]
            .filter(|task| task.id == id)
            .map(|task| task.tid)
            .ok_or_else(invalid)
    }

    pub(super) fn leader(&self, id: TaskId) -> Option<TaskId> {
        self.tasks[id.slot]
            .filter(|task| task.id == id)
            .map(|task| task.leader)
    }

    pub(super) fn has_group_members(&self, leader: TaskId) -> bool {
        self.tasks
            .iter()
            .flatten()
            .any(|task| task.leader == leader)
    }

    pub(super) fn attest_executable(
        &self,
        id: TaskId,
        expected: ExecutableIdentity,
        path: Option<&std::ffi::CStr>,
    ) -> io::Result<()> {
        let (task, stop) = self.stopped(id)?;
        if stop != Stop::Exec {
            return Err(invalid());
        }
        self.proc.verify_exec_image(task.tid, expected, path)
    }

    pub(super) fn confirms_child_signal(&self, id: TaskId, child: libc::pid_t) -> io::Result<bool> {
        let (task, stop) = self.stopped(id)?;
        if stop != Stop::Boundary(libc::SIGCHLD) {
            return Ok(false);
        }
        let mut info = MaybeUninit::<libc::siginfo_t>::uninit();
        ptrace(
            libc::PTRACE_GETSIGINFO as u32,
            task.tid,
            0,
            info.as_mut_ptr() as usize,
        )?;
        let info = unsafe { info.assume_init() };
        Ok(info.si_signo == libc::SIGCHLD
            && info.si_code == libc::CLD_EXITED
            && unsafe { info.si_pid() } == child)
    }

    /// Binds the PID returned by this supervisor's fresh trusted fork.
    /// The caller owns the namespace and retains backing through outer reap.
    fn new(
        main: libc::pid_t,
        deadline: Instant,
        proc: TraceProc,
        qualified_clone3: bool,
    ) -> io::Result<Self> {
        if main <= 1 || unsafe { libc::getpid() } != 1 {
            return Err(invalid());
        }
        let mut group = Self {
            tasks: [None; MAX_PAYLOAD_TASKS],
            generation: 0,
            exclusive: None,
            qualified_clone3,
            pending_clone3_seccomp: None,
            deadline,
            proc,
            listener: None,
            retiring: false,
            reaped: false,
            _tracer_thread: PhantomData,
        };
        group.add(main, TaskState::Bootstrap)?;
        Ok(group)
    }

    /// The first child must come from the kernel fork directly. A libc fork
    /// wrapper can register a robust-list writer before the initial stop.
    pub(super) fn fork(
        deadline: Instant,
        proc: TraceProc,
        qualified_clone3: bool,
    ) -> io::Result<ForkedTrace> {
        if unsafe { libc::getpid() } != 1 {
            return Err(invalid());
        }
        match unsafe { libc::syscall(libc::SYS_fork) } {
            0 => {
                drop(proc);
                Ok(ForkedTrace::Child)
            }
            pid if pid > 1 => Ok(ForkedTrace::Parent(Self::new(
                pid as libc::pid_t,
                deadline,
                proc,
                qualified_clone3,
            )?)),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// The trusted child transfers this listener before TRACEME's initial
    /// stop. Identity and lifetime are bound to this one trace group.
    pub(super) fn bind_listener(&mut self, listener: SyscallListener) -> io::Result<()> {
        self.check_active()?;
        if self.listener.is_some()
            || !self
                .tasks
                .iter()
                .flatten()
                .all(|task| task.state == TaskState::Bootstrap)
        {
            self.begin_retirement();
            return Err(invalid());
        }
        self.listener = Some(listener);
        Ok(())
    }

    fn next_generation(&mut self) -> io::Result<u64> {
        self.generation = self.generation.checked_add(1).ok_or_else(invalid)?;
        Ok(self.generation)
    }

    fn add(&mut self, tid: libc::pid_t, state: TaskState) -> io::Result<TaskId> {
        let slot = self
            .tasks
            .iter()
            .position(Option::is_none)
            .ok_or_else(invalid)?;
        let generation = self.next_generation()?;
        let id = TaskId { slot, generation };
        self.tasks[slot] = Some(Task {
            tid,
            id,
            state,
            address_space: generation,
            leader: id,
            thread_birth_result: None,
            group_exit: None,
            writers: Writers::default(),
        });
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

    fn spawn(
        &mut self,
        parent: Task,
        tid: libc::pid_t,
        kind: Birth,
        step: Step,
    ) -> io::Result<TraceEvent> {
        let Step::Syscall {
            effect: Effect::Birth(memory),
            ..
        } = step
        else {
            return Err(invalid());
        };
        let BirthMemory {
            shared,
            thread,
            clear_tid,
        } = memory;
        if thread && (!shared || kind != Birth::Clone) {
            return Err(invalid());
        }
        let (child, stopped) = match self.find(tid) {
            Some(task) if task.state == TaskState::UnmatchedNewborn => {
                self.set_state(task.id, TaskState::Stopped(Stop::Boundary(0)));
                (task.id, true)
            }
            None => (self.add(tid, TaskState::ExpectedNewborn)?, false),
            _ => return Err(invalid()),
        };
        let newborn = self.tasks[child.slot]
            .as_mut()
            .expect("matched trace birth");
        if shared {
            newborn.address_space = parent.address_space;
        }
        if thread {
            newborn.leader = parent.leader;
        }
        newborn.writers.clear_tid = clear_tid;
        newborn.writers.droppable = parent.writers.droppable;
        if matches!(step, Step::Syscall { number, .. } if number == libc::SYS_clone3 as u32) {
            let parent = self.tasks[parent.id.slot].as_mut().expect("trace parent");
            if parent.thread_birth_result.replace(tid).is_some() {
                return Err(invalid());
            }
        }
        Ok(TraceEvent::Spawn {
            parent: parent.id,
            child,
            kind,
            stopped,
        })
    }

    fn refresh_rseq(&mut self, id: TaskId, tid: libc::pid_t) -> io::Result<()> {
        self.tasks[id.slot]
            .as_mut()
            .expect("owned trace task")
            .writers
            .rseq = writers::observed_rseq(tid)?;
        Ok(())
    }

    fn transition(&mut self, tid: libc::pid_t, status: i32) -> io::Result<Option<TraceEvent>> {
        let Some(task) = self.find(tid) else {
            if status != INITIAL_STOP {
                return Err(invalid());
            }
            // Linux can report the child stop before the parent's birth event.
            let id = self.add(tid, TaskState::UnmatchedNewborn)?;
            self.refresh_rseq(id, tid)?;
            return Ok(None);
        };
        let id = task.id;
        if self.exclusive == Some(id)
            && let Some(expected) = self.pending_clone3_seccomp
        {
            if !libc::WIFSTOPPED(status)
                || libc::WSTOPSIG(status) != libc::SIGTRAP
                || status >> 16 != libc::PTRACE_EVENT_SECCOMP
                || !matches!(
                    task.state,
                    TaskState::Running(Step::Syscall {
                        number,
                        effect: Effect::Birth(BirthMemory { shared: true, thread: true, .. }),
                    }) if number == libc::SYS_clone3 as u32
                )
            {
                return Err(invalid());
            }
            verify_clone3_seccomp(expected, syscall_info(tid)?)?;
            // Keep the same admitted syscall, address-space exclusion and
            // birth/TID accounting through the additional kernel stop.
            ptrace(libc::PTRACE_SYSCALL as u32, tid, 0, 0)?;
            self.pending_clone3_seccomp = None;
            return Ok(Some(TraceEvent::QualifiedClone3));
        }
        if libc::WIFEXITED(status) || libc::WIFSIGNALED(status) {
            match (task.state, task.group_exit) {
                (_, Some(expected)) if status != expected => return Err(invalid()),
                (TaskState::Running(step), _) => self.finish_step(id, step)?,
                (TaskState::Stopped(_), Some(_)) => {}
                _ => return Err(invalid()),
            }
            self.tasks[id.slot] = None;
            self.release_vfork_parent(id);
            return Ok(Some(TraceEvent::Exit {
                task: id,
                leader: task.leader,
                status,
            }));
        }
        // Linux retires the marked thread group via exit_group. Any further
        // nonterminal stop cannot acquire another userspace execution slot.
        if task.group_exit.is_some() {
            return Err(invalid());
        }
        let step = match task.state {
            TaskState::Bootstrap | TaskState::ExpectedNewborn if status == INITIAL_STOP => {
                if task.state == TaskState::Bootstrap {
                    let options = if self.qualified_clone3 {
                        TRACE_OPTIONS | libc::PTRACE_O_TRACESECCOMP as usize
                    } else {
                        TRACE_OPTIONS
                    };
                    ptrace(libc::PTRACE_SETOPTIONS as u32, tid, 0, options)?;
                }
                self.refresh_rseq(id, tid)?;
                self.set_state(id, TaskState::Stopped(Stop::Boundary(0)));
                return Ok(Some(TraceEvent::Initial(id)));
            }
            TaskState::Running(step) => step,
            _ => return Err(invalid()),
        };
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
                Syscall::Seccomp { .. } => return Err(invalid()),
            },
            (libc::SIGTRAP, libc::PTRACE_EVENT_FORK) => {
                self.spawn(task, event_tid(tid)?, Birth::Fork, step)?
            }
            (libc::SIGTRAP, libc::PTRACE_EVENT_VFORK) => {
                self.spawn(task, event_tid(tid)?, Birth::Vfork, step)?
            }
            (libc::SIGTRAP, libc::PTRACE_EVENT_CLONE) => {
                self.spawn(task, event_tid(tid)?, Birth::Clone, step)?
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
        if let Some(expected) = task.thread_birth_result {
            if !matches!(event, TraceEvent::SyscallExit { value, failed: false, .. } if value == i64::from(expected))
            {
                return Err(invalid());
            }
            self.tasks[id.slot]
                .as_mut()
                .expect("trace parent")
                .thread_birth_result = None;
        }
        match event {
            TraceEvent::Spawn {
                child,
                kind: Birth::Vfork,
                ..
            } => stop = Stop::Vfork(child),
            TraceEvent::Exec(task) => {
                stop = Stop::Exec;
                self.release_vfork_parent(task);
                let address_space = self.next_generation()?;
                let executed = self.tasks[id.slot].as_mut().expect("executed trace task");
                executed.address_space = address_space;
                executed.writers = Writers::default();
                self.refresh_rseq(id, tid)?;
            }
            TraceEvent::SyscallExit {
                value,
                failed: false,
                ..
            } => {
                if let Step::Syscall { effect, .. } = step {
                    match effect {
                        Effect::ClearTid(range) => {
                            self.tasks[id.slot]
                                .as_mut()
                                .expect("owned trace task")
                                .writers
                                .clear_tid = range
                        }
                        Effect::RobustList(head) => {
                            self.tasks[id.slot]
                                .as_mut()
                                .expect("owned trace task")
                                .writers
                                .robust_list = head
                        }
                        Effect::Rseq => self.refresh_rseq(id, tid)?,
                        Effect::DroppableMap(bytes) | Effect::FixedMap(bytes) => {
                            let address = u64::try_from(value).map_err(|_| invalid())?;
                            self.update_droppable(
                                task.address_space,
                                writers::WriteRange::pages(address, bytes)?,
                                matches!(effect, Effect::DroppableMap(_)),
                            )?;
                        }
                        Effect::Unmap(address, bytes) => {
                            self.update_droppable(
                                task.address_space,
                                writers::WriteRange::pages(address, bytes)?,
                                false,
                            )?;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        self.finish_step(id, step)?;
        self.set_state(id, TaskState::Stopped(stop));
        Ok(Some(event))
    }

    fn finish_step(&mut self, id: TaskId, step: Step) -> io::Result<()> {
        if !step.holds_slot() {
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
        if let Step::Syscall {
            effect: Effect::GroupExit(status),
            ..
        } = step
        {
            for member in self
                .tasks
                .iter_mut()
                .flatten()
                .filter(|member| member.leader == task.leader)
            {
                member.group_exit = Some(status);
            }
        }
        if step.holds_slot() {
            self.exclusive = Some(task.id);
        }
        Ok(())
    }

    /// Reaches the next kernel stop. Syscall entries require an owned decision
    /// through guarded_entry. At most one task can run beyond a boundary.
    pub(super) fn resume(&mut self, id: TaskId, deliver_signal: bool) -> io::Result<Poll<()>> {
        let result = (|| {
            let (task, stop) = self.stopped(id)?;
            if task.group_exit.is_some() {
                return Ok(Poll::Ready(()));
            }
            let signal = match stop {
                Stop::Boundary(signal) => signal,
                Stop::Exec => 0,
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

#[cfg(test)]
#[path = "trace_open_tests.rs"]
mod open_tests;
