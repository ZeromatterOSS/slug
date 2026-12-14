//! Selected child and parent lifetimes meet at the kernel clone and wait results.
use super::trace::TaskId;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    BeforeExec,
    EnteredExec(ExecutableIdentity),
    Running,
    Exited,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wait {
    CloneExit,
    AwaitWait,
    EnteredWait,
    Waited,
}

pub(super) struct Descendant {
    pub(super) task: TaskId,
    pid: libc::pid_t,
    phase: Phase,
    wait: Wait,
    signal: bool,
    path: [u8; OPEN_PATH_BYTES],
    path_bytes: usize,
    descriptors: Descriptors,
}

impl Descendant {
    pub(super) fn new(group: &TraceGroup, task: TaskId, parent: &Descriptors) -> io::Result<Self> {
        Ok(Self {
            task,
            pid: group.task_pid(task)?,
            phase: Phase::BeforeExec,
            wait: Wait::CloneExit,
            signal: false,
            path: [0; OPEN_PATH_BYTES],
            path_bytes: 0,
            descriptors: parent.fork()?,
        })
    }

    pub(super) fn waited(&self) -> bool {
        self.wait == Wait::Waited
    }

    pub(super) fn admit(
        &mut self,
        mut entry: trace::ExclusiveEntry<'_>,
        broker: &mut OpenChannel,
        scratch: &selected_scratch::Access<'_>,
        views: &[wire::ViewEntry],
    ) -> io::Result<()> {
        match self.phase {
            Phase::BeforeExec => self.pre_exec(entry, broker, views),
            Phase::Running if entry.call().number == libc::SYS_clone3 as u32 => {
                entry.spawn_thread()
            }
            Phase::Running => {
                let path = CStr::from_bytes_with_nul(&self.path[..self.path_bytes])
                    .map_err(|_| denied())?;
                super::admit(entry, path, broker, scratch, &mut self.descriptors)
            }
            _ => Err(denied()),
        }
    }

    fn pre_exec(
        &mut self,
        mut entry: trace::ExclusiveEntry<'_>,
        broker: &mut OpenChannel,
        views: &[wire::ViewEntry],
    ) -> io::Result<()> {
        let call = entry.call();
        match libc::c_long::from(call.number) {
            libc::SYS_close => {
                self.descriptors.close(call.args[0])?;
                entry.allow()
            }
            libc::SYS_dup2 | libc::SYS_dup3 => self.descriptors.duplicate_stream(entry),
            libc::SYS_fcntl => self.descriptors.fcntl(entry),
            libc::SYS_rt_sigaction | libc::SYS_rt_sigprocmask => entry.allow(),
            libc::SYS_execve => {
                let path = entry.read_c_string(0, &mut self.path)?;
                // No sibling runs in the shared VM and the broker retains the
                // sealed mount through this exact pathname's kernel exec.
                let expected =
                    super::super::selected_workspace::certify_descendant(path, broker, views)?;
                self.path_bytes = path.to_bytes_with_nul().len();
                self.phase = Phase::EnteredExec(expected);
                entry.allow()
            }
            _ => Err(denied()),
        }
    }

    pub(super) fn exec(&mut self, group: &TraceGroup) -> io::Result<()> {
        let Phase::EnteredExec(expected) = self.phase else {
            return Err(denied());
        };
        let path =
            CStr::from_bytes_with_nul(&self.path[..self.path_bytes]).map_err(|_| denied())?;
        group.attest_executable(self.task, expected, Some(path))?;
        self.phase = Phase::Running;
        self.descriptors.exec();
        Ok(())
    }

    pub(super) fn child_syscall_exit(
        &mut self,
        group: &TraceGroup,
        task: TaskId,
        value: i64,
        failed: bool,
    ) -> io::Result<()> {
        if matches!(self.phase, Phase::BeforeExec | Phase::Running) {
            self.descriptors.finish(group, task, value, failed)
        } else {
            Err(denied())
        }
    }

    pub(super) fn exit(&mut self, status: i32) -> io::Result<()> {
        if self.phase != Phase::Running || !libc::WIFEXITED(status) {
            return Err(denied());
        }
        self.phase = Phase::Exited;
        Ok(())
    }

    pub(super) fn parent_syscall_exit(&mut self, value: i64, failed: bool) -> io::Result<()> {
        let next = match self.wait {
            Wait::CloneExit if matches!(self.phase, Phase::Running | Phase::Exited) => {
                Wait::AwaitWait
            }
            Wait::EnteredWait if self.phase == Phase::Exited => Wait::Waited,
            Wait::AwaitWait | Wait::Waited => return Ok(()),
            _ => return Err(denied()),
        };
        if failed || value != i64::from(self.pid) {
            return Err(denied());
        }
        self.wait = next;
        Ok(())
    }

    pub(super) fn wait(&mut self, entry: trace::ExclusiveEntry<'_>) -> io::Result<()> {
        let [pid, _, options, usage, _, _] = entry.call().args;
        if self.wait != Wait::AwaitWait || pid != self.pid as u64 || options != 0 || usage != 0 {
            return Err(denied());
        }
        self.wait = Wait::EnteredWait;
        entry.park_local()
    }

    pub(super) fn signal(&mut self, group: &TraceGroup, parent: TaskId) -> io::Result<()> {
        if self.signal
            || self.phase != Phase::Exited
            || !group.confirms_child_signal(parent, self.pid)?
        {
            return Err(denied());
        }
        self.signal = true;
        Ok(())
    }
}
