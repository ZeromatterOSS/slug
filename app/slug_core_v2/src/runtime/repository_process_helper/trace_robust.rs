//! Bounds the non-PI robust-futex writes of a stopped native task group.
use super::entry::peek_word;
use super::writers::ROBUST_HEAD_BYTES;
use super::writers::WriteRange;
use super::writers::observed_rseq;
use super::*;

const KERNEL_LIST_LIMIT: usize = 2048;
const OWNER_DIED: u32 = 0x4000_0000;
const WAITERS: u32 = 0x8000_0000;

pub(super) fn admits_futex_operation(value: u64) -> bool {
    let flags = (libc::FUTEX_PRIVATE_FLAG | libc::FUTEX_CLOCK_REALTIME) as u64;
    matches!(
        value & !flags,
        n if [
            libc::FUTEX_WAIT, libc::FUTEX_WAKE, libc::FUTEX_REQUEUE, libc::FUTEX_CMP_REQUEUE,
            libc::FUTEX_WAKE_OP, libc::FUTEX_WAIT_BITSET, libc::FUTEX_WAKE_BITSET,
        ].into_iter().any(|call| n == call as u64)
    )
}

pub(super) fn unproved_writer() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "unproved kernel writes to a selected trace argument",
    )
}

/// No tracee returns to userspace between these stop checks and the guarded
/// kernel entry. The authority policy must separately exclude outside writes
/// and untracked sharing. PI and tagged robust links are outside this proof.
pub(super) fn quiescent_writers(
    group: &TraceGroup,
    reader: Task,
    call: SyscallEntry,
) -> io::Result<RobustWrites> {
    let siblings = group
        .tasks
        .iter()
        .flatten()
        .filter(|task| task.id != reader.id && task.address_space == reader.address_space);
    if !siblings
        .clone()
        .any(|task| task.writers.robust_list.is_some())
    {
        return Ok(RobustWrites::default());
    }
    // A resumed operation using this proof must not write to list metadata.
    // Each open ABI consumes a path and has no userspace output operand.
    if !matches!(
        libc::c_long::from(call.number),
        libc::SYS_open | libc::SYS_openat
    ) {
        return Err(unproved_writer());
    }
    // Before following links, attest each owner as stopped or inactive in
    // its exact admitted wait, with exit cleanup still ahead of it.
    let owners = group.tasks.iter().flatten().filter_map(|task| {
        (task.address_space == reader.address_space)
            .then_some(task.writers.robust_list)
            .flatten()
            .map(|head| (task, head.get()))
    });
    for (task, _) in owners.clone() {
        match task.state {
            TaskState::Stopped(_) if observed_rseq(task.tid)? == task.writers.rseq => {}
            TaskState::Running(Step::FutexWait(call) | Step::PipeIo(call, _)) => {
                group.proc.attest_wait(group, task.tid, call)?
            }
            _ => return Err(unproved_writer()),
        }
    }

    let mut walk = Walk {
        group,
        reader,
        metadata: Vec::new(),
        targets: Vec::new(),
    };
    for (_, head) in owners {
        walk.list(head)?;
    }
    walk.verify_disjoint()
}

struct Walk<'a> {
    group: &'a TraceGroup,
    reader: Task,
    metadata: Vec<WriteRange>,
    targets: Vec<WriteRange>,
}

impl Walk<'_> {
    fn list(&mut self, head: u64) -> io::Result<()> {
        self.metadata_range(head, ROBUST_HEAD_BYTES)?;
        let mut next = self.word(head)?;
        let offset = self.word(head + 8)? as i64;
        let pending = self.word(head + 16)?;
        if pending != 0 {
            self.target(pending, offset)?;
        }
        for _ in 0..KERNEL_LIST_LIMIT {
            if next == head {
                return Ok(());
            }
            self.target(next, offset)?;
            self.metadata_range(next, 8)?;
            next = self.word(next)?;
        }
        if next == head {
            Ok(())
        } else {
            Err(unproved_writer())
        }
    }

    fn metadata_range(&mut self, address: u64, bytes: u64) -> io::Result<()> {
        if address == 0 || address % 8 != 0 {
            return Err(unproved_writer());
        }
        let range = WriteRange::new(address, bytes)?;
        if self
            .group
            .overlaps_direct_write(self.reader.address_space, range)
        {
            return Err(unproved_writer());
        }
        push_range(&mut self.metadata, range)
    }

    fn word(&self, address: u64) -> io::Result<u64> {
        self.group.check_active()?;
        let value = peek_word(self.reader.tid, address as usize)?;
        // After the stop attestations, non-PI cleanup can only install an
        // aligned 32-bit OWNER_DIED value, with or without WAITERS. A word
        // without that signature did not change under the walk. The final
        // disjointness proof prevents any subsequent change to the links.
        for half in [value as u32, (value >> 32) as u32] {
            if half & !WAITERS == OWNER_DIED {
                return Err(unproved_writer());
            }
        }
        Ok(value)
    }

    fn target(&mut self, link: u64, offset: i64) -> io::Result<()> {
        // Alignment excludes both a PI tag and a partial pointer-word write.
        if link == 0 || link % 8 != 0 {
            return Err(unproved_writer());
        }
        let address = link
            .checked_add_signed(offset)
            .ok_or_else(unproved_writer)?;
        if address == 0 || address % 4 != 0 {
            return Err(unproved_writer());
        }
        let range = WriteRange::new(address, 4)?;
        push_range(&mut self.targets, range)
    }

    fn verify_disjoint(mut self) -> io::Result<RobustWrites> {
        self.metadata.sort_unstable_by_key(|range| range.start);
        self.targets.sort_unstable_by_key(|range| range.start);
        let mut metadata = self.metadata.into_iter().peekable();
        for target in &self.targets {
            while metadata
                .peek()
                .is_some_and(|range| range.end <= target.start)
            {
                metadata.next();
            }
            if metadata.peek().is_some_and(|range| range.overlaps(*target)) {
                return Err(unproved_writer());
            }
        }
        self.group.check_active()?;
        Ok(RobustWrites(self.targets))
    }
}

#[derive(Default)]
pub(super) struct RobustWrites(Vec<WriteRange>);

impl RobustWrites {
    pub(super) fn overlaps(&self, argument: WriteRange) -> bool {
        self.0.iter().any(|range| range.overlaps(argument))
    }
}

fn push_range(ranges: &mut Vec<WriteRange>, range: WriteRange) -> io::Result<()> {
    // At most one native list and one pending operation per traced task.
    ranges
        .try_reserve(1)
        .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
    ranges.push(range);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_robust_marks_exclude_priority_inheritance_and_unlock_extensions() {
        assert!(admits_futex_operation(
            (libc::FUTEX_WAIT | libc::FUTEX_PRIVATE_FLAG) as u64
        ));
        assert!(admits_futex_operation(libc::FUTEX_WAKE as u64));
        for call in [
            libc::FUTEX_LOCK_PI,
            libc::FUTEX_UNLOCK_PI,
            libc::FUTEX_TRYLOCK_PI,
            libc::FUTEX_WAIT_REQUEUE_PI,
            libc::FUTEX_CMP_REQUEUE_PI,
        ] {
            assert!(!admits_futex_operation(
                (call | libc::FUTEX_PRIVATE_FLAG) as u64
            ));
        }
        assert!(!admits_futex_operation((libc::FUTEX_WAKE as u64) | 0x200));
    }
}
