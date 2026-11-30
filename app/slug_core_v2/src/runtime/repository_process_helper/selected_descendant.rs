//! Selected versions can run on inherited streams while their vfork parent is stopped.
use super::trace::TaskId;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    BeforeExec,
    EnteredExec,
    Running,
    CloneExit,
    AwaitWait,
    EnteredWait,
    Waited,
}

pub(super) struct Descendant {
    pub(super) task: TaskId,
    pid: libc::pid_t,
    phase: Phase,
    signal: bool,
    path: [u8; OPEN_PATH_BYTES],
    path_bytes: usize,
    writable: [bool; FD_LIMIT as usize],
}

impl Descendant {
    pub(super) fn new(
        group: &TraceGroup,
        task: TaskId,
        writable: [bool; FD_LIMIT as usize],
    ) -> io::Result<Self> {
        Ok(Self {
            task,
            pid: group.task_pid(task)?,
            phase: Phase::BeforeExec,
            signal: false,
            path: [0; OPEN_PATH_BYTES],
            path_bytes: 0,
            writable,
        })
    }

    pub(super) fn waited(&self) -> bool {
        self.phase == Phase::Waited
    }

    pub(super) fn admit(
        &mut self,
        mut entry: trace::ExclusiveEntry<'_>,
        broker: &mut OpenChannel,
        scratch: &selected_scratch::Access<'_>,
    ) -> io::Result<()> {
        match self.phase {
            Phase::BeforeExec if entry.call().number == libc::SYS_execve as u32 => {
                let path = entry.read_c_string(0, &mut self.path)?;
                // The guard holds the shared VM and the exact sealed pathname
                // through the kernel exec stop. The broker retains the mount.
                super::super::selected_workspace::certify_descendant(path, broker)?;
                self.path_bytes = path.to_bytes_with_nul().len();
                self.phase = Phase::EnteredExec;
                entry.allow()
            }
            Phase::Running => {
                let path = CStr::from_bytes_with_nul(&self.path[..self.path_bytes])
                    .map_err(|_| denied())?;
                super::admit(entry, path, broker, scratch, &mut self.writable)
            }
            _ => Err(denied()),
        }
    }

    pub(super) fn exec(&mut self, group: &TraceGroup) -> io::Result<()> {
        if self.phase != Phase::EnteredExec {
            return Err(denied());
        }
        let path =
            CStr::from_bytes_with_nul(&self.path[..self.path_bytes]).map_err(|_| denied())?;
        group.attest_executable(self.task, path)?;
        self.phase = Phase::Running;
        Ok(())
    }

    pub(super) fn child_syscall_exit(&self) -> io::Result<()> {
        if matches!(self.phase, Phase::BeforeExec | Phase::Running) {
            Ok(())
        } else {
            Err(denied())
        }
    }

    pub(super) fn exit(&mut self, status: i32) -> io::Result<()> {
        if self.phase != Phase::Running || !libc::WIFEXITED(status) {
            return Err(denied());
        }
        self.phase = Phase::CloneExit;
        Ok(())
    }

    pub(super) fn parent_syscall_exit(&mut self, value: i64, failed: bool) -> io::Result<()> {
        let next = match self.phase {
            Phase::CloneExit => Phase::AwaitWait,
            Phase::EnteredWait => Phase::Waited,
            Phase::AwaitWait | Phase::Waited => return Ok(()),
            _ => return Err(denied()),
        };
        if failed || value != i64::from(self.pid) {
            return Err(denied());
        }
        self.phase = next;
        Ok(())
    }

    pub(super) fn wait(&mut self, entry: trace::ExclusiveEntry<'_>) -> io::Result<()> {
        let [pid, _, options, usage, _, _] = entry.call().args;
        if self.phase != Phase::AwaitWait || pid != self.pid as u64 || options != 0 || usage != 0 {
            return Err(denied());
        }
        self.phase = Phase::EnteredWait;
        entry.allow()
    }

    pub(super) fn signal(&mut self, group: &mut TraceGroup, parent: TaskId) -> io::Result<()> {
        if self.signal
            || !matches!(self.phase, Phase::AwaitWait | Phase::Waited)
            || !group.confirms_child_signal(parent, self.pid)?
        {
            return Err(denied());
        }
        self.signal = true;
        resume(group, parent, true)
    }
}
