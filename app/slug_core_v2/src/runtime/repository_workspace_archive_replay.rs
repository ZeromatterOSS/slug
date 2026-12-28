//! Optional replay of verified archive conversion bytes. The TAR parser and rooted
//! writer still run for each command and charge every decoded byte.
use std::fs::File;
use std::io;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::sync::Mutex;

use slug_workspace_v2::ImageDescriptorReservation;
use starlark_map::small_map::SmallMap;

use super::super::PhysicalRootError;
use super::super::RepositoryRootResources;
use super::super::arc_bytes;
use super::super::resources::ResourceCredit;

const BACKING_STEP: u64 = 64 * 1024;
// A joined encoder costs more than streaming a small compressed Source.
const MIN_PACKED_SOURCE_BYTES: u64 = 4 * 1024 * 1024;
const SEALS: i32 = libc::F_SEAL_SEAL | libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW;
use crate::runtime::repository_generated_archive::AGGREGATE_DECODED_LIMIT;
use crate::runtime::repository_generated_archive::CALL_DECODED_LIMIT;

#[path = "repository_workspace_packed_source.rs"]
mod packed;
use packed::PackedTar;

#[cfg(test)]
pub(super) fn pinned_replay_trace(line: std::fmt::Arguments<'_>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ROWS: AtomicUsize = AtomicUsize::new(0);
    if ROWS.fetch_add(1, Ordering::Relaxed) < 48 {
        eprintln!("PINNED_TAR {line}");
    }
}

pub(in crate::runtime) struct ArchiveReplay {
    state: Mutex<Parked>,
    max_entries: usize,
    resources: Arc<RepositoryRootResources>,
    _storage: ImageDescriptorReservation,
}

struct Parked {
    entries: SmallMap<[u8; 32], Arc<DecodedTar>>,
    logical_backing: u64,
    recording: Option<(u64, DecodedTar)>,
    next_recording: u64,
    packed: Option<PackedEntry>,
    packed_recording: Option<(u64, bool)>,
}

struct PackedEntry {
    digest: [u8; 32],
    compressed_bytes: u64,
    tar: Arc<PackedTar>,
}

impl ArchiveReplay {
    pub(in crate::runtime::repository_physical_root) fn entry_storage_bytes(
        max_entries: usize,
    ) -> Result<usize, PhysicalRootError> {
        // Budget the entry vector and index, each retained Arc allocation,
        // and one extra owner for the synchronous recording or replay borrow.
        let entry = 128 + arc_bytes::<DecodedTar>()?.max(arc_bytes::<PackedTar>()?);
        max_entries
            .checked_add(1)
            .and_then(|count| count.checked_mul(entry))
            .ok_or(PhysicalRootError::Resource)
    }

    pub(in crate::runtime::repository_physical_root) fn new(
        max_entries: usize,
        resources: Arc<RepositoryRootResources>,
        storage: ImageDescriptorReservation,
    ) -> Self {
        Self {
            state: Mutex::new(Parked {
                entries: SmallMap::with_capacity(max_entries),
                logical_backing: 0,
                recording: None,
                next_recording: 0,
                packed: None,
                packed_recording: None,
            }),
            max_entries,
            resources,
            _storage: storage,
        }
    }

    pub(in crate::runtime::repository_physical_root) fn evict_packed(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if let Some((_, publish)) = &mut state.packed_recording {
            *publish = false;
        }
        state.packed.take().is_some()
    }

    pub(in crate::runtime::repository_physical_root) fn packed_source(
        &self,
        digest: &[u8; 32],
    ) -> Option<Arc<PackedTar>> {
        let state = self.state.lock().ok()?;
        let entry = state
            .packed
            .as_ref()
            .filter(|entry| &entry.digest == digest)?;
        Some(entry.tar.clone())
    }

    pub(in crate::runtime::repository_physical_root) fn record_source(
        &self,
        digest: [u8; 32],
        compressed_bytes: u64,
    ) -> Option<PackedAttempt<'_>> {
        let mut state = self.state.lock().ok()?;
        if compressed_bytes < MIN_PACKED_SOURCE_BYTES
            || state.packed_recording.is_some()
            || state.entries.len() >= self.max_entries
            || state
                .packed
                .as_ref()
                .is_some_and(|entry| entry.compressed_bytes >= compressed_bytes)
        {
            return None;
        }
        let index = state.next_recording.checked_add(1)?;
        state.next_recording = index;
        state.packed_recording = Some((index, true));
        Some(PackedAttempt {
            owner: self,
            index,
            digest,
            compressed_bytes,
        })
    }

    pub(in crate::runtime::repository_physical_root) fn evict(&self) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.entries.is_empty() && state.recording.is_none() {
            return false;
        }
        // Resource reserve releases its usage lock before calling evict.
        #[cfg(test)]
        pinned_replay_trace(format_args!("evicted entries={} logical={} partial={}",
            state.entries.len(), state.logical_backing, state.recording.is_some()));
        state.entries.clear();
        state.recording = None;
        state.logical_backing = 0;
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
        let Some(logical_backing) = state
            .logical_backing
            .checked_add(tar.logical_backing)
            .filter(|bytes| *bytes <= AGGREGATE_DECODED_LIMIT)
        else {
            #[cfg(test)]
            pinned_replay_trace(format_args!("aggregate_refusal {:02x?} logical={} previous={}",
                &digest[..4], tar.logical_backing, state.logical_backing));
            return;
        };
        #[cfg(test)]
        pinned_replay_trace(format_args!("published {:02x?} logical={} total={}",
            &digest[..4], tar.logical_backing, logical_backing));
        if state.packed.as_ref().is_some_and(|entry| {
            state.entries.len() + 1 == self.max_entries
                || logical_backing + entry.tar.logical_backing() > AGGREGATE_DECODED_LIMIT
        }) {
            state.packed = None;
        }
        state.entries.insert(digest, Arc::new(tar));
        state.logical_backing = logical_backing;
    }
}

impl Drop for ArchiveReplay {
    fn drop(&mut self) {
        self.resources.retire_archive_replay(self);
    }
}

pub(in crate::runtime::repository_physical_root) struct PackedAttempt<'a> {
    owner: &'a ArchiveReplay,
    index: u64,
    digest: [u8; 32],
    compressed_bytes: u64,
}

impl PackedAttempt<'_> {
    pub(in crate::runtime::repository_physical_root) fn read<R, T, E>(
        &self,
        decoder: R,
        active: &(dyn Fn() -> bool + Sync),
        use_reader: impl FnOnce(&mut dyn Read) -> Result<T, E>,
    ) -> (Result<T, E>, Option<PackedTar>)
    where
        R: Read,
    {
        packed::record(&self.owner.resources, decoder, active, use_reader)
    }

    pub(in crate::runtime::repository_physical_root) fn publish(self, tar: PackedTar) {
        let Ok(mut state) = self.owner.state.lock() else {
            return;
        };
        if state.packed_recording == Some((self.index, true))
            && state.entries.len() < self.owner.max_entries
            && state.logical_backing + tar.logical_backing() <= AGGREGATE_DECODED_LIMIT
        {
            state.packed = Some(PackedEntry {
                digest: self.digest,
                compressed_bytes: self.compressed_bytes,
                tar: Arc::new(tar),
            });
        }
    }
}

impl Drop for PackedAttempt<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.owner.state.lock()
            && state
                .packed_recording
                .is_some_and(|(index, _)| index == self.index)
        {
            state.packed_recording = None;
        }
    }
}

pub(super) struct DecodedTar {
    file: File,
    len: u64,
    logical_backing: u64,
    page_bytes: usize,
    credit: ResourceCredit,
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
        // SAFETY: _SC_PAGESIZE is a valid, read-only sysconf selector.
        let page_bytes = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
            .ok()
            .filter(|bytes| *bytes > 0)?;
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
            logical_backing: 0,
            page_bytes,
            credit,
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
            #[cfg(test)]
            pinned_replay_trace(format_args!("recording_refusal logical={} additional={} bank={:?}",
                tar.logical_backing, bytes.len(), self.owner.resources.snapshot()));
            state.recording = None;
        }
    }

    pub(super) fn publish(self, digest: [u8; 32]) {
        let Some(mut tar) = self.owner.take_recording(self.index) else {
            return;
        };
        if tar.seal().is_err() {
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
        let logical_backing = len.div_ceil(BACKING_STEP) * BACKING_STEP;
        if logical_backing > self.logical_backing {
            self.credit
                .grow_optional_backing(logical_backing - self.logical_backing)?;
            self.logical_backing = logical_backing;
        }
        self.write_sparse(bytes)?;
        self.len = len;
        Ok(())
    }

    fn write_sparse(&self, bytes: &[u8]) -> io::Result<()> {
        // A recording only appends. Unwritten zero pieces remain zero even
        // when the decoder splits one page between several calls.
        let mut page_left = self.page_bytes - (self.len % self.page_bytes as u64) as usize;
        let mut offset = 0;
        let mut write_from = 0;
        while offset < bytes.len() {
            let end = offset + page_left.min(bytes.len() - offset);
            if bytes[offset..end].iter().all(|byte| *byte == 0) {
                if write_from < offset {
                    self.file
                        .write_all_at(&bytes[write_from..offset], self.len + write_from as u64)?;
                }
                write_from = end;
            }
            offset = end;
            page_left = self.page_bytes;
        }
        if write_from < bytes.len() {
            self.file
                .write_all_at(&bytes[write_from..], self.len + write_from as u64)?;
        }
        Ok(())
    }

    fn seal(&mut self) -> Result<(), PhysicalRootError> {
        if self.len == 0 {
            return Err(PhysicalRootError::Resource);
        }
        self.file.set_len(self.len)?;
        // SAFETY: The private memfd is live and SEALS contains valid flags.
        if unsafe { libc::fcntl(self.file.as_raw_fd(), libc::F_ADD_SEALS, SEALS) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let frame = self.file.metadata()?;
        let occupied = frame
            .blocks()
            .checked_mul(512)
            .and_then(|bytes| bytes.checked_next_multiple_of(BACKING_STEP))
            .filter(|bytes| *bytes <= self.logical_backing)
            .ok_or(PhysicalRootError::Resource)?;
        if frame.len() != self.len {
            return Err(PhysicalRootError::Snapshot);
        }
        // The sealed owner reads through the same FD. Holes remain zero and
        // only the physical debit contracts. Logical replay limits still use
        // the complete stream length rounded to BACKING_STEP.
        self.credit.refund_backing_above(occupied)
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
    fn retiring_replay_releases_registration_while_a_reader_keeps_its_credit() {
        let resources = bank();
        let baseline = resources.snapshot();
        let owner = resources.enable_archive_replay(2).unwrap();
        assert!(Arc::ptr_eq(&resources.archive_replay().unwrap(), &owner));
        assert!(resources.enable_archive_replay(2).is_err());
        let digest = [1; 32];
        let mut writer = owner.record().unwrap();
        writer.record(b"immutable decoded archive");
        writer.publish(digest);
        let stored = owner.get(&digest).unwrap();
        drop(owner);
        assert!(resources.archive_replay().is_none());
        assert_eq!(resources.snapshot().backing_bytes, BACKING_STEP);
        assert_eq!(resources.snapshot().native_fds, 1);

        let successor = resources.enable_archive_replay(2).unwrap();
        assert!(successor.get(&digest).is_none());
        drop(stored);
        assert_eq!(resources.snapshot().backing_bytes, baseline.backing_bytes);
        assert_eq!(resources.snapshot().native_fds, baseline.native_fds);
        drop(successor);
        assert_eq!(resources.snapshot().retained_bytes, baseline.retained_bytes);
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

    #[test]
    fn sparse_replay_preserves_split_zero_pages_and_contracts_only_the_physical_credit() {
        let credits = 8 * BACKING_STEP;
        let resources = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(1024 * 1024, 8, credits).unwrap(),
        )
        .unwrap();
        let owner = resources.enable_archive_replay(2).unwrap();
        let digest = [3; 32];
        let mut bytes = vec![0; 4 * BACKING_STEP as usize + 13];
        bytes[17] = 1;
        bytes[2 * BACKING_STEP as usize + 11] = 2;
        let mut writer = owner.record().unwrap();
        for part in bytes.chunks(511) {
            writer.record(part);
        }
        assert_eq!(resources.snapshot().backing_bytes, 5 * BACKING_STEP);
        writer.publish(digest);

        let stored = owner.get(&digest).unwrap();
        let mut replayed = Vec::new();
        stored.reader().read_to_end(&mut replayed).unwrap();
        assert_eq!(replayed, bytes);
        let allocated = stored.file.metadata().unwrap().blocks() * 512;
        assert!(allocated > 0 && allocated < 4 * BACKING_STEP);
        assert_eq!(
            resources.snapshot().backing_bytes,
            allocated.next_multiple_of(BACKING_STEP)
        );
        assert_eq!(
            owner.state.lock().unwrap().logical_backing,
            5 * BACKING_STEP
        );
        assert!(owner.evict());
        assert!(resources.snapshot().backing_bytes > 0);
        drop(stored);
        assert_eq!(resources.snapshot().backing_bytes, 0);
        assert_eq!(resources.snapshot().native_fds, 0);
    }

    #[test]
    fn required_backing_evicts_packed_source_before_xz() {
        let resources = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(1024 * 1024, 8, 2 * BACKING_STEP).unwrap(),
        )
        .unwrap();
        let owner = resources.enable_archive_replay(2).unwrap();
        let mut writer = owner.record().unwrap();
        writer.record(b"decoded XZ TAR");
        writer.publish([1; 32]);
        let attempt = owner
            .record_source([2; 32], MIN_PACKED_SOURCE_BYTES)
            .unwrap();
        let body = vec![17; BACKING_STEP as usize + 13];
        let (result, tar) = attempt.read(body.as_slice(), &|| true, |reader| {
            let mut parsed = Vec::new();
            reader.read_to_end(&mut parsed)?;
            assert_eq!(parsed, body);
            Ok::<_, io::Error>(())
        });
        result.unwrap();
        let Some(tar) = tar else {
            assert!(!std::thread::available_parallelism().is_ok_and(|cpus| cpus.get() > 1));
            return;
        };
        attempt.publish(tar);
        let packed = owner.packed_source(&[2; 32]).unwrap();
        let scope = crate::runtime::repository_physical_root::tests::scope();
        let mut decoded = Vec::new();
        packed
            .reader(&scope)
            .unwrap()
            .read_to_end(&mut decoded)
            .unwrap();
        assert_eq!(decoded, body);
        drop(packed);
        let required = resources.reserve(0, 0, BACKING_STEP).unwrap();
        assert!(owner.packed_source(&[2; 32]).is_none());
        assert!(owner.get(&[1; 32]).is_some());
        drop(required);
        assert_eq!(resources.snapshot().backing_bytes, BACKING_STEP);
    }

    #[test]
    fn packed_source_retires_on_incomplete_parse_and_backing_refusal() {
        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let body = vec![17; BACKING_STEP as usize + 3];
        let attempt = owner
            .record_source([3; 32], MIN_PACKED_SOURCE_BYTES)
            .unwrap();
        let (result, tar) = attempt.read(body.as_slice(), &|| true, |reader| {
            reader.read_exact(&mut [0u8; 10])
        });
        result.unwrap();
        assert!(tar.is_none());
        drop(attempt);
        assert_eq!(resources.snapshot().native_fds, 0);

        let required = resources.reserve(0, 0, BACKING_STEP).unwrap();
        let attempt = owner
            .record_source([3; 32], MIN_PACKED_SOURCE_BYTES)
            .unwrap();
        let (result, tar) = attempt.read(body.as_slice(), &|| true, |reader| {
            let mut parsed = Vec::new();
            reader.read_to_end(&mut parsed)?;
            assert_eq!(parsed, body);
            Ok::<_, io::Error>(())
        });
        result.unwrap();
        assert!(tar.is_none());
        drop(attempt);
        assert_eq!(resources.snapshot().backing_bytes, BACKING_STEP);
        assert_eq!(resources.snapshot().native_fds, 0);
        drop(required);
    }

    #[test]
    fn packed_source_cannot_publish_after_pressure_invalidates_attempt() {
        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let attempt = owner
            .record_source([4; 32], MIN_PACKED_SOURCE_BYTES)
            .unwrap();
        let body = [19u8; 4096];
        let (result, tar) = attempt.read(body.as_slice(), &|| true, |reader| {
            io::copy(reader, &mut io::sink())
        });
        assert_eq!(result.unwrap(), body.len() as u64);
        let Some(tar) = tar else {
            assert!(!std::thread::available_parallelism().is_ok_and(|cpus| cpus.get() > 1));
            return;
        };
        assert!(!owner.evict_packed());
        assert!(
            owner
                .record_source([5; 32], 2 * MIN_PACKED_SOURCE_BYTES)
                .is_none()
        );
        attempt.publish(tar);
        assert!(owner.packed_source(&[4; 32]).is_none());
        assert_eq!(resources.snapshot().backing_bytes, 0);
        assert_eq!(resources.snapshot().native_fds, 0);
    }
}
