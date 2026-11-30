//! Descriptor roles follow the kernel's successful operations in each task.
use super::*;

const MAX_PIPE_ENDS: usize = 6;
const MAX_POLL_FDS: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Closed,
    Read,
    NullInput,
    CapturedOutput,
    ScratchWrite,
    PipeRead,
    PipeWrite,
}

#[derive(Clone, Copy)]
struct Slot {
    kind: Kind,
    cloexec: bool,
}

const CLOSED: Slot = Slot {
    kind: Kind::Closed,
    cloexec: false,
};

enum Change {
    Pipe(u64),
    Duplicate { target: usize, slot: Slot },
    CloseOnExec { fd: usize, enabled: bool },
}

pub(super) struct Descriptors {
    slots: [Slot; FD_LIMIT as usize],
    pending: Option<(trace::TaskId, Change)>,
}

impl Descriptors {
    pub(super) fn new() -> Self {
        let mut slots = [CLOSED; FD_LIMIT as usize];
        slots[0].kind = Kind::NullInput;
        slots[1].kind = Kind::CapturedOutput;
        slots[2].kind = Kind::CapturedOutput;
        Self {
            slots,
            pending: None,
        }
    }

    pub(super) fn fork(&self) -> io::Result<Self> {
        if self.pending.is_some() {
            return Err(denied());
        }
        Ok(Self {
            slots: self.slots,
            pending: None,
        })
    }

    pub(super) fn exec(&mut self) {
        for slot in &mut self.slots {
            if slot.cloexec {
                *slot = CLOSED;
            }
        }
    }

    pub(super) fn open(&mut self, fd: i32, kind: Kind, cloexec: bool) -> io::Result<()> {
        let slot = self.slots.get_mut(fd as usize).ok_or_else(denied)?;
        if slot.kind != Kind::Closed {
            return Err(denied());
        }
        *slot = Slot { kind, cloexec };
        Ok(())
    }

    pub(super) fn close(&mut self, fd: u64) -> io::Result<()> {
        *self.slots.get_mut(fd as usize).ok_or_else(denied)? = CLOSED;
        Ok(())
    }

    pub(super) fn scratch_write(&self, fd: u64) -> bool {
        self.kind(fd) == Kind::ScratchWrite
    }

    fn kind(&self, fd: u64) -> Kind {
        self.slots
            .get(fd as usize)
            .map_or(Kind::Closed, |slot| slot.kind)
    }

    pub(super) fn read(&self, fd: u64, entry: trace::ExclusiveEntry<'_>) -> io::Result<()> {
        if fd >= FD_LIMIT {
            return Err(denied());
        }
        if self.kind(fd) == Kind::PipeRead {
            entry.park_local()
        } else {
            entry.allow()
        }
    }

    pub(super) fn write(&self, fd: u64, entry: trace::ExclusiveEntry<'_>) -> io::Result<()> {
        match self.kind(fd) {
            Kind::PipeWrite => entry.park_local(),
            Kind::CapturedOutput | Kind::ScratchWrite => entry.allow(),
            _ => Err(denied()),
        }
    }

    pub(super) fn fcntl(&mut self, entry: trace::ExclusiveEntry<'_>) -> io::Result<()> {
        let [fd, command, arg, ..] = entry.call().args;
        if fd >= FD_LIMIT {
            return Err(denied());
        }
        match i32::try_from(command) {
            Ok(libc::F_GETFL | libc::F_GETFD) if matches!(arg, 0 | 1) => entry.allow(),
            Ok(libc::F_SETFD) if matches!(arg, 0 | 1) => self.change(
                entry,
                Change::CloseOnExec {
                    fd: fd as usize,
                    enabled: arg != 0,
                },
            ),
            Ok(libc::F_SETFL)
                if matches!(self.kind(fd), Kind::PipeRead | Kind::PipeWrite)
                    && arg & !(libc::O_NONBLOCK as u64) == 0 =>
            {
                entry.allow()
            }
            _ => Err(denied()),
        }
    }

    pub(super) fn pipe(&mut self, entry: trace::ExclusiveEntry<'_>) -> io::Result<()> {
        let [output, flags, ..] = entry.call().args;
        let existing = self
            .slots
            .iter()
            .filter(|slot| matches!(slot.kind, Kind::PipeRead | Kind::PipeWrite))
            .count();
        if flags != libc::O_CLOEXEC as u64 || existing > MAX_PIPE_ENDS - 2 {
            return Err(denied());
        }
        entry.check_memory(output, 8)?;
        self.change(entry, Change::Pipe(output))
    }

    pub(super) fn duplicate_stream(&mut self, entry: trace::ExclusiveEntry<'_>) -> io::Result<()> {
        let call = entry.call();
        let [source, target, flags, ..] = call.args;
        let kind = self.kind(source);
        if !matches!(
            (target, kind),
            (0, Kind::PipeRead | Kind::NullInput) | (1 | 2, Kind::PipeWrite)
        ) || (call.number == libc::SYS_dup3 as u32 && (flags != 0 || source == target))
        {
            return Err(denied());
        }
        let mut slot = self.slots[source as usize];
        if source != target {
            slot.cloexec = false;
        }
        self.change(
            entry,
            Change::Duplicate {
                target: target as usize,
                slot,
            },
        )
    }

    pub(super) fn set_nonblocking(&self, entry: trace::ExclusiveEntry<'_>) -> io::Result<()> {
        let [fd, _, value, ..] = entry.call().args;
        if self.kind(fd) != Kind::PipeRead {
            return Err(denied());
        }
        let mut bytes = [0; size_of::<libc::c_int>()];
        entry.read_bytes(value, &mut bytes)?;
        if !matches!(libc::c_int::from_ne_bytes(bytes), 0 | 1) {
            return Err(denied());
        }
        entry.allow()
    }

    pub(super) fn poll(&self, entry: trace::ExclusiveEntry<'_>) -> io::Result<()> {
        let [address, count, timeout, ..] = entry.call().args;
        if count <= 3 && timeout == 0 {
            return entry.allow();
        }
        if timeout as i32 != -1 || !(1..=MAX_POLL_FDS as u64).contains(&count) {
            return Err(denied());
        }
        let mut bytes = [0; MAX_POLL_FDS * 8];
        let active = &mut bytes[..count as usize * 8];
        entry.read_bytes(address, active)?;
        let mut owned = false;
        for row in active.chunks_exact(8) {
            let fd = i32::from_ne_bytes(row[..4].try_into().unwrap());
            let events = i16::from_ne_bytes(row[4..6].try_into().unwrap());
            if fd == -1 {
                continue;
            }
            if self.kind(fd as u64) != Kind::PipeRead || events != libc::POLLIN {
                return Err(denied());
            }
            owned = true;
        }
        if !owned {
            return Err(denied());
        }
        entry.park_local()
    }

    fn change(&mut self, entry: trace::ExclusiveEntry<'_>, change: Change) -> io::Result<()> {
        if self.pending.is_some() {
            return Err(denied());
        }
        let task = entry.task_id();
        entry.allow()?;
        self.pending = Some((task, change));
        Ok(())
    }

    pub(super) fn finish(
        &mut self,
        group: &TraceGroup,
        task: trace::TaskId,
        value: i64,
        failed: bool,
    ) -> io::Result<()> {
        if self
            .pending
            .as_ref()
            .is_none_or(|(owner, _)| *owner != task)
        {
            return Ok(());
        }
        let Some((_, change)) = self.pending.take().filter(|_| !failed) else {
            return Ok(());
        };
        match change {
            Change::Pipe(address) if value == 0 => {
                let mut result = [0; 8];
                group.read_stopped(task, address, &mut result)?;
                let read = i32::from_ne_bytes(result[..4].try_into().unwrap()) as usize;
                let write = i32::from_ne_bytes(result[4..].try_into().unwrap()) as usize;
                if read == write
                    || self.kind(read as u64) != Kind::Closed
                    || self.kind(write as u64) != Kind::Closed
                    || read >= self.slots.len()
                    || write >= self.slots.len()
                {
                    return Err(denied());
                }
                self.slots[read] = Slot {
                    kind: Kind::PipeRead,
                    cloexec: true,
                };
                self.slots[write] = Slot {
                    kind: Kind::PipeWrite,
                    cloexec: true,
                };
            }
            Change::Duplicate { target, slot } if value == target as i64 => {
                self.slots[target] = slot
            }
            Change::CloseOnExec { fd, enabled }
                if value == 0 && self.slots[fd].kind != Kind::Closed =>
            {
                self.slots[fd].cloexec = enabled;
            }
            _ => return Err(denied()),
        }
        Ok(())
    }
}
