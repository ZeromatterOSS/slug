//! Kernel writer registrations that survive a ptrace stop.
use std::num::NonZeroU64;

use super::*;
use crate::runtime::repository_process_policy::CLONE_MASK;

// Linux UAPI linux/ptrace.h. Read back inherited registration at actual stops.
const GET_RSEQ_CONFIGURATION: u32 = 0x420f;
pub(super) const ROBUST_HEAD_BYTES: u64 = 24;
const PAGE: u64 = 4096;
const MAX_DROPPABLE_RANGES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WriteRange {
    pub(super) start: u64,
    pub(super) end: u64,
}

impl WriteRange {
    pub(super) fn new(start: u64, bytes: u64) -> io::Result<Self> {
        let end = start
            .checked_add(bytes)
            .filter(|end| *end > start)
            .ok_or_else(invalid)?;
        Ok(Self { start, end })
    }

    fn tid_word(address: u64) -> io::Result<Option<Self>> {
        (address != 0).then(|| Self::new(address, 4)).transpose()
    }

    pub(super) fn pages(address: u64, bytes: u64) -> io::Result<Self> {
        if address % PAGE != 0 {
            return Err(invalid());
        }
        let rounded = bytes.checked_add(PAGE - 1).ok_or_else(invalid)? & !(PAGE - 1);
        Self::new(address, rounded)
    }

    pub(super) fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct DroppableRanges([Option<WriteRange>; MAX_DROPPABLE_RANGES]);

impl DroppableRanges {
    fn insert(&mut self, range: WriteRange) -> io::Result<()> {
        *self
            .0
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or_else(invalid)? = Some(range);
        Ok(())
    }

    fn remove(&mut self, removed: WriteRange) -> io::Result<()> {
        let mut next = Self::default();
        for range in self.0.into_iter().flatten() {
            if !range.overlaps(removed) {
                next.insert(range)?;
                continue;
            }
            if range.start < removed.start {
                next.insert(WriteRange {
                    start: range.start,
                    end: removed.start,
                })?;
            }
            if range.end > removed.end {
                next.insert(WriteRange {
                    start: removed.end,
                    end: range.end,
                })?;
            }
        }
        *self = next;
        Ok(())
    }

    fn overlaps(&self, range: WriteRange) -> bool {
        self.0
            .iter()
            .flatten()
            .any(|current| current.overlaps(range))
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Writers {
    pub(super) clear_tid: Option<WriteRange>,
    pub(super) rseq: Option<WriteRange>,
    pub(super) robust_list: Option<NonZeroU64>,
    pub(super) droppable: DroppableRanges,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BirthMemory {
    pub(super) shared: bool,
    pub(super) thread: bool,
    pub(super) clear_tid: Option<WriteRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    None,
    Birth(BirthMemory),
    GroupExit(i32),
    ClearTid(Option<WriteRange>),
    Rseq,
    RobustList(Option<NonZeroU64>),
    DroppableMap(u64),
    FixedMap(u64),
    Unmap(u64, u64),
    BrokerReply(i64),
}

impl Effect {
    pub(super) fn admit(call: SyscallEntry) -> io::Result<Self> {
        let [first, second, _, fourth, _, _] = call.args;
        match i64::from(call.number) {
            libc::SYS_fork | libc::SYS_vfork => Ok(Self::Birth(BirthMemory {
                shared: i64::from(call.number) == libc::SYS_vfork,
                thread: false,
                clear_tid: None,
            })),
            libc::SYS_clone => {
                if first & !u64::from(CLONE_MASK) != 0 {
                    return Err(invalid());
                }
                let clear_tid = if first & libc::CLONE_CHILD_CLEARTID as u64 != 0 {
                    WriteRange::tid_word(fourth)?
                } else {
                    None
                };
                Ok(Self::Birth(BirthMemory {
                    shared: first & libc::CLONE_VM as u64 != 0,
                    thread: first & libc::CLONE_THREAD as u64 != 0,
                    clear_tid,
                }))
            }
            libc::SYS_exit_group => Ok(Self::GroupExit(((first & 0xff) << 8) as i32)),
            libc::SYS_futex if !robust::admits_futex_operation(second) => Err(invalid()),
            libc::SYS_set_tid_address => Ok(Self::ClearTid(WriteRange::tid_word(first)?)),
            libc::SYS_rseq => Ok(Self::Rseq),
            libc::SYS_set_robust_list if second == ROBUST_HEAD_BYTES => {
                Ok(Self::RobustList(NonZeroU64::new(first)))
            }
            libc::SYS_mmap if admits_droppable(call) => Ok(Self::DroppableMap(second)),
            libc::SYS_mmap if fourth & libc::MAP_TYPE as u64 != libc::MAP_PRIVATE as u64 => {
                Err(invalid())
            }
            libc::SYS_mmap if fourth & libc::MAP_FIXED as u64 != 0 => Ok(Self::FixedMap(second)),
            libc::SYS_munmap => Ok(Self::Unmap(first, second)),
            // These entry points can introduce untracked task, mapping or
            // asynchronous writer authority. A separate selected policy still
            // owns the full syscall and FD allowlist.
            libc::SYS_clone3
            | libc::SYS_restart_syscall
            | libc::SYS_shmat
            | libc::SYS_userfaultfd
            | libc::SYS_ptrace
            | libc::SYS_process_vm_writev
            | libc::SYS_io_uring_setup
            | libc::SYS_io_uring_enter
            | libc::SYS_io_uring_register
            | libc::SYS_io_setup
            | libc::SYS_io_submit
            | libc::SYS_setns
            | libc::SYS_unshare
            | libc::SYS_set_robust_list => Err(invalid()),
            _ => Ok(Self::None),
        }
    }
}

pub(in super::super) fn admits_droppable(call: SyscallEntry) -> bool {
    let [address, bytes, protection, flags, fd, offset] = call.args;
    flags == (libc::MAP_DROPPABLE | libc::MAP_ANONYMOUS) as u64
        && address == 0
        && (1..=64 * 1024).contains(&bytes)
        && protection == (libc::PROT_READ | libc::PROT_WRITE) as u64
        && matches!(fd, 0xffff_ffff | u64::MAX)
        && offset == 0
}

pub(super) fn observed_rseq(tid: libc::pid_t) -> io::Result<Option<WriteRange>> {
    let mut configuration = [0u8; 24];
    let size = ptrace(
        GET_RSEQ_CONFIGURATION,
        tid,
        configuration.len(),
        configuration.as_mut_ptr() as usize,
    )?;
    if size != configuration.len() || configuration[16..] != [0; 8] {
        return Err(invalid());
    }
    let address = u64::from_le_bytes(configuration[..8].try_into().unwrap());
    let bytes = u32::from_le_bytes(configuration[8..12].try_into().unwrap());
    match (address, bytes) {
        (0, 0) => Ok(None),
        (0, _) | (_, 0) => Err(invalid()),
        _ => WriteRange::new(address, u64::from(bytes)).map(Some),
    }
}

impl TraceGroup {
    pub(super) fn update_droppable(
        &mut self,
        address_space: u64,
        range: WriteRange,
        add: bool,
    ) -> io::Result<()> {
        // All tasks sharing an address space carry the same bounded writer
        // regions so a thread's exit cannot retire a live mapping.
        for task in self
            .tasks
            .iter_mut()
            .flatten()
            .filter(|task| task.address_space == address_space)
        {
            let mappings = &mut task.writers.droppable;
            if add {
                mappings.insert(range)?;
            } else {
                mappings.remove(range)?;
            }
        }
        Ok(())
    }

    pub(super) fn overlaps_direct_write(&self, address_space: u64, range: WriteRange) -> bool {
        self.tasks
            .iter()
            .flatten()
            .filter(|task| task.address_space == address_space)
            .any(|task| {
                task.writers.droppable.overlaps(range)
                    || [task.writers.clear_tid, task.writers.rseq]
                        .into_iter()
                        .flatten()
                        .any(|writer| writer.overlaps(range))
                    || matches!(
                        task.state,
                        TaskState::Running(Step::PipeIo(_, Some(writer))) if writer.overlaps(range)
                    )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_droppable_writers_track_page_rounding_and_partial_removal() {
        let mut ranges = DroppableRanges::default();
        ranges
            .insert(WriteRange::pages(0x1000, 0x2001).unwrap())
            .unwrap();
        ranges
            .remove(WriteRange::pages(0x2000, 1).unwrap())
            .unwrap();
        assert!(ranges.overlaps(WriteRange::new(0x1fff, 1).unwrap()));
        assert!(!ranges.overlaps(WriteRange::new(0x2000, 0x1000).unwrap()));
        assert!(ranges.overlaps(WriteRange::new(0x3fff, 1).unwrap()));
        assert!(!ranges.overlaps(WriteRange::new(0x4000, 1).unwrap()));
    }

    #[test]
    fn selected_writer_admission_refuses_untraced_birth_and_shared_mapping() {
        let entry = |number: i64, args| SyscallEntry {
            number: number as u32,
            args,
        };
        for flag in [
            libc::CLONE_UNTRACED,
            libc::CLONE_NEWUSER,
            libc::CLONE_NEWPID,
        ] {
            assert!(Effect::admit(entry(libc::SYS_clone, [flag as u64, 0, 0, 0, 0, 0])).is_err());
        }
        for flag in [libc::MAP_SHARED, libc::MAP_SHARED_VALIDATE] {
            assert!(Effect::admit(entry(libc::SYS_mmap, [0, 4096, 0, flag as u64, 0, 0])).is_err());
        }
        assert_eq!(
            Effect::admit(entry(
                libc::SYS_clone,
                [
                    (libc::CLONE_VM | libc::CLONE_CHILD_CLEARTID) as u64,
                    0,
                    0,
                    0x4000,
                    0,
                    0,
                ]
            ))
            .unwrap(),
            Effect::Birth(BirthMemory {
                shared: true,
                thread: false,
                clear_tid: Some(WriteRange {
                    start: 0x4000,
                    end: 0x4004
                }),
            }),
        );
        assert!(WriteRange::tid_word(u64::MAX - 2).is_err());
        let word = WriteRange::new(7, 4).unwrap();
        assert!(word.overlaps(WriteRange::new(10, 1).unwrap()));
        assert!(!word.overlaps(WriteRange::new(11, 1).unwrap()));
    }
}
