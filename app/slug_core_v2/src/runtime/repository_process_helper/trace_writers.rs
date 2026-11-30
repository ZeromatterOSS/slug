//! Kernel writer registrations that survive a ptrace stop.
use super::*;
use crate::runtime::repository_process_policy::CLONE_MASK;

// Linux UAPI linux/ptrace.h. Read back inherited registration at actual stops.
const GET_RSEQ_CONFIGURATION: u32 = 0x420f;
const ROBUST_HEAD_BYTES: u64 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct WriteRange {
    start: u64,
    end: u64,
}

impl WriteRange {
    fn new(start: u64, bytes: u64) -> io::Result<Self> {
        let end = start
            .checked_add(bytes)
            .filter(|end| *end > start)
            .ok_or_else(invalid)?;
        Ok(Self { start, end })
    }

    fn tid_word(address: u64) -> io::Result<Option<Self>> {
        (address != 0).then(|| Self::new(address, 4)).transpose()
    }

    fn overlaps(self, other: Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Writers {
    pub(super) clear_tid: Option<WriteRange>,
    pub(super) rseq: Option<WriteRange>,
    // Robust cleanup follows user pointers. Address-scoped admission needs its
    // own proof before this registration can coexist with sibling inspection.
    pub(super) robust_list: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BirthMemory {
    pub(super) shared: bool,
    pub(super) clear_tid: Option<WriteRange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Effect {
    None,
    Birth(BirthMemory),
    ClearTid(Option<WriteRange>),
    Rseq,
    RobustList(bool),
}

impl Effect {
    pub(super) fn admit(call: SyscallEntry) -> io::Result<Self> {
        let [first, second, _, fourth, _, _] = call.args;
        match i64::from(call.number) {
            libc::SYS_fork | libc::SYS_vfork => Ok(Self::Birth(BirthMemory {
                shared: i64::from(call.number) == libc::SYS_vfork,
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
                    clear_tid,
                }))
            }
            libc::SYS_set_tid_address => Ok(Self::ClearTid(WriteRange::tid_word(first)?)),
            libc::SYS_rseq => Ok(Self::Rseq),
            libc::SYS_set_robust_list if second == ROBUST_HEAD_BYTES => {
                Ok(Self::RobustList(first != 0))
            }
            libc::SYS_mmap if fourth & libc::MAP_TYPE as u64 != libc::MAP_PRIVATE as u64 => {
                Err(invalid())
            }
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
    pub(super) fn check_kernel_writes(
        &self,
        reader: Task,
        address: u64,
        bytes: usize,
    ) -> io::Result<()> {
        let argument = WriteRange::new(address, bytes as u64)?;
        let can_write = |task: &Task| {
            task.address_space == reader.address_space
                && ((task.id != reader.id && task.writers.robust_list)
                    || [task.writers.clear_tid, task.writers.rseq]
                        .into_iter()
                        .flatten()
                        .any(|range| range.overlaps(argument)))
        };
        if self.tasks.iter().flatten().any(can_write) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "selected trace argument can overlap a kernel writer",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
