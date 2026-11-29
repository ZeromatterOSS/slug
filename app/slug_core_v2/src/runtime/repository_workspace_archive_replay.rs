//! Optional replay of verified XZ conversion bytes. The TAR parser and rooted
//! writer still run for each command and charge every decoded byte.
use std::fs::File;
use std::io::Read;
use std::io::Write;
use std::io::{self};
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use std::sync::Mutex;

use slug_workspace_v2::ImageDescriptorReservation;
use starlark_map::small_map::SmallMap;

use super::super::PhysicalRootError;
use super::super::RepositoryRootResources;
use super::super::arc_bytes;
use super::super::resources::ResourceCredit;

const BACKING_STEP: u64 = 64 * 1024;
const SEALS: i32 = libc::F_SEAL_SEAL | libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW;
use crate::runtime::repository_generated_archive::AGGREGATE_DECODED_LIMIT;
use crate::runtime::repository_generated_archive::CALL_DECODED_LIMIT;

pub(in crate::runtime) struct ArchiveReplay {
    state: Mutex<Parked>,
    max_entries: usize,
    resources: Arc<RepositoryRootResources>,
    _entries: ImageDescriptorReservation,
}

struct Parked {
    entries: SmallMap<[u8; 32], Arc<DecodedTar>>,
    backing: u64,
    recording: Option<(u64, DecodedTar)>,
    next_recording: u64,
}

impl ArchiveReplay {
    pub(in crate::runtime::repository_physical_root) fn entry_storage_bytes(
        max_entries: usize,
    ) -> Result<usize, PhysicalRootError> {
        // Budget the entry vector and index, each retained Arc allocation,
        // and one extra owner for the synchronous recording or replay borrow.
        let entry = 128 + arc_bytes::<DecodedTar>()?;
        max_entries
            .checked_add(1)
            .and_then(|count| count.checked_mul(entry))
            .ok_or(PhysicalRootError::Resource)
    }

    pub(in crate::runtime::repository_physical_root) fn new(
        max_entries: usize,
        resources: Arc<RepositoryRootResources>,
        entries: ImageDescriptorReservation,
    ) -> Self {
        Self {
            state: Mutex::new(Parked {
                entries: SmallMap::with_capacity(max_entries),
                backing: 0,
                recording: None,
                next_recording: 0,
            }),
            max_entries,
            resources,
            _entries: entries,
        }
    }

    pub(in crate::runtime::repository_physical_root) fn evict(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.entries.is_empty() && state.recording.is_none() {
            return false;
        }
        // Resource reserve releases its usage lock before calling evict.
        state.entries.clear();
        state.recording = None;
        state.backing = 0;
        true
    }

    pub(super) fn get(&self, digest: &[u8; 32]) -> Option<Arc<DecodedTar>> {
        self.state.lock().ok()?.entries.get(digest).cloned()
    }

    pub(super) fn belongs_to(&self, resources: &Arc<RepositoryRootResources>) -> bool {
        Arc::ptr_eq(&self.resources, resources)
    }

    pub(super) fn record(&self) -> Option<Writer<'_>> {
        let mut state = self.state.lock().ok()?;
        if state.entries.len() >= self.max_entries || state.recording.is_some() {
            return None;
        }
        let index = state.next_recording.checked_add(1)?;
        let tar = DecodedTar::new(&self.resources)?;
        state.next_recording = index;
        state.recording = Some((index, tar));
        Some(Writer { owner: self, index })
    }

    fn take_recording(&self, index: u64) -> Option<DecodedTar> {
        let mut state = self.state.lock().ok()?;
        if state.recording.as_ref()?.0 != index {
            return None;
        }
        state.recording.take().map(|(_, tar)| tar)
    }

    fn publish(&self, digest: [u8; 32], tar: DecodedTar) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.entries.len() >= self.max_entries || state.entries.contains_key(&digest) {
            return;
        }
        let Some(backing) = state
            .backing
            .checked_add(tar.backing)
            .filter(|bytes| *bytes <= AGGREGATE_DECODED_LIMIT)
        else {
            return;
        };
        state.entries.insert(digest, Arc::new(tar));
        state.backing = backing;
    }
}

pub(super) struct DecodedTar {
    file: File,
    len: u64,
    backing: u64,
    _credit: ResourceCredit,
}

impl DecodedTar {
    pub(super) fn reader(&self) -> impl Read + '_ {
        Reader {
            tar: self,
            offset: 0,
        }
    }
}

struct Reader<'a> {
    tar: &'a DecodedTar,
    offset: u64,
}

impl Read for Reader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let n = self.tar.file.read_at(output, self.offset)?;
        self.offset += n as u64;
        Ok(n)
    }
}

pub(super) struct Writer<'a> {
    owner: &'a ArchiveReplay,
    index: u64,
}

impl DecodedTar {
    fn new(resources: &Arc<RepositoryRootResources>) -> Option<Self> {
        let credit = resources.reserve_optional(0, 1, 0).ok()?;
        let fd = unsafe {
            libc::memfd_create(
                c"slug-decoded-archive".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        if fd < 0 {
            return None;
        }
        Some(Self {
            file: unsafe { File::from_raw_fd(fd) },
            len: 0,
            backing: 0,
            _credit: credit,
        })
    }
}

impl Writer<'_> {
    pub(super) fn record(&mut self, bytes: &[u8]) {
        let Ok(mut state) = self.owner.state.lock() else {
            return;
        };
        if let Some((index, tar)) = &mut state.recording
            && *index == self.index
            && tar.record(bytes).is_err()
        {
            state.recording = None;
        }
    }

    pub(super) fn publish(self, digest: [u8; 32]) {
        let Some(tar) = self.owner.take_recording(self.index) else {
            return;
        };
        if tar.len == 0
            || unsafe { libc::fcntl(tar.file.as_raw_fd(), libc::F_ADD_SEALS, SEALS) } != 0
        {
            return;
        }
        self.owner.publish(digest, tar);
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        let _ = self.owner.take_recording(self.index);
    }
}

impl DecodedTar {
    fn record(&mut self, bytes: &[u8]) -> Result<(), PhysicalRootError> {
        let len = self
            .len
            .checked_add(bytes.len() as u64)
            .filter(|len| *len <= CALL_DECODED_LIMIT)
            .ok_or(PhysicalRootError::Resource)?;
        let backing = len.div_ceil(BACKING_STEP) * BACKING_STEP;
        if backing > self.backing {
            self._credit.grow_optional_backing(backing - self.backing)?;
            self.backing = backing;
        }
        self.file.write_all(bytes)?;
        self.len = len;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;

    fn bank() -> Arc<RepositoryRootResources> {
        RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(1024 * 1024, 8, BACKING_STEP).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn parked_archive_is_sealed_and_refunded_before_required_backing() {
        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let digest = [1; 32];
        let mut writer = owner.record().unwrap();
        writer.record(b"immutable decoded archive");
        writer.publish(digest);
        assert!(owner.get(&[2; 32]).is_none());
        let stored = owner.get(&digest).unwrap();
        assert!(stored.file.write_at(b"replace", 0).is_err());
        let mut body = Vec::new();
        stored.reader().read_to_end(&mut body).unwrap();
        assert_eq!(body, b"immutable decoded archive");
        assert_eq!(resources.snapshot().backing_bytes, BACKING_STEP);
        assert_eq!(resources.snapshot().native_fds, 1);
        drop(stored);
        let required = resources.reserve(0, 0, BACKING_STEP).unwrap();
        assert!(owner.get(&digest).is_none());
        assert_eq!(resources.snapshot().native_fds, 0);
        assert_eq!(resources.snapshot().backing_bytes, BACKING_STEP);
        drop(required);
        assert_eq!(resources.snapshot().backing_bytes, 0);
    }

    #[test]
    fn recording_evicted_under_pressure_cannot_publish_or_retire_a_successor() {
        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let mut first = owner.record().unwrap();
        first.record(b"old");
        let required = resources.reserve(0, 0, BACKING_STEP).unwrap();
        assert_eq!(resources.snapshot().native_fds, 0);
        drop(required);
        let mut second = owner.record().unwrap();
        second.record(b"new");
        first.record(b"ignored");
        first.publish([1; 32]);
        assert!(owner.get(&[1; 32]).is_none());
        second.publish([2; 32]);
        assert!(owner.get(&[2; 32]).is_some());
        drop(owner);
        assert_eq!(resources.snapshot().native_fds, 0);
        assert_eq!(resources.snapshot().backing_bytes, 0);
    }
}
