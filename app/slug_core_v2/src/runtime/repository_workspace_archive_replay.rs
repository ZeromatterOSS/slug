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
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::super::NativeResourceBank;
use super::super::PhysicalRootError;
use super::super::RepositoryRootResources;
use super::super::arc_bytes;
use super::super::check_bank;
use super::super::resources::ReplayReserveSite;
use super::super::resources::ReplaySlots;
use super::super::resources::ResourceCredit;

const BACKING_STEP: u64 = 64 * 1024;
const REPLAY_WITNESS_LIMIT: usize = 8;
// A joined encoder costs more than streaming a small compressed Source.
const MIN_PACKED_SOURCE_BYTES: u64 = 4 * 1024 * 1024;
const SEALS: i32 = libc::F_SEAL_SEAL | libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW;
use crate::runtime::dice::source_service::SourceServiceScope;
use crate::runtime::repository_generated_archive::AGGREGATE_DECODED_LIMIT;
use crate::runtime::repository_generated_archive::CALL_DECODED_LIMIT;
use crate::runtime::repository_generated_archive::ReplayTarParserPermit;

#[path = "repository_workspace_packed_source.rs"]
mod packed;
use packed::PackedRecording;
use packed::PackedTar;

pub(in crate::runtime) struct ArchiveReplay {
    state: Mutex<Parked>,
    max_entries: usize,
    resources: Arc<RepositoryRootResources>,
    _storage: ImageDescriptorReservation,
}

struct Parked {
    entries: SmallMap<[u8; 32], Arc<StoredDecodedTar>>,
    logical_backing: u64,
    recording: Option<(u64, Option<[u8; 32]>, DecodedRecording)>,
    next_recording: u64,
    witnesses: [Option<ReplayWitness>; REPLAY_WITNESS_LIMIT],
    witness_overflow: bool,
    packed: Option<PackedEntry>,
    packed_recording: Option<u64>,
}

// Inline in ArchiveReplay, whose Arc body is charged at construction. Keep
// the first exact diagnostic digests for this owner's lifetime so an eviction
// or a subsequent larger archive cannot erase a witnessed outcome.
struct ReplayWitness {
    digest: [u8; 32],
    observed: ReplayHistory,
}

pub(in crate::runtime::repository_physical_root) enum ReplayHistorySnapshot {
    Known(ReplayHistory),
    Unseen,
    Saturated,
    Unavailable,
}

#[derive(Clone, Copy, Default)]
pub(in crate::runtime::repository_physical_root) struct ReplayHistory {
    started: u16,
    skipped: u16,
    descriptor_refused: u16,
    backing_abandoned: u16,
    other_abandoned: u16,
    recording_evicted: u16,
    published: u16,
    evicted: u16,
    replayed: u16,
    published_decoded_bytes: u64,
    published_backing_bytes: u64,
    last_eviction_bank: Option<NativeResourceBank>,
    reclaim: Option<ReclaimWitness>,
}

#[derive(Clone, Copy)]
struct ReclaimWitness {
    site: ReplayReserveSite,
    left: u64,
    refunded: u64,
    victim_refund: u64,
    eligible: u16,
}

impl ReplayHistory {
    fn record_reclaim(
        &mut self,
        needed: ReplaySlots,
        victim: ReplaySlots,
        earlier_refund: ReplaySlots,
        eligible: u16,
        site: ReplayReserveSite,
    ) {
        let bank = pressure_bank(needed, victim);
        let (left, refunded, victim_refund) = match bank {
            NativeResourceBank::NativeDescriptors => (
                needed.fds as u64,
                earlier_refund.fds as u64,
                victim.fds as u64,
            ),
            _ => (needed.backing, earlier_refund.backing, victim.backing),
        };
        self.last_eviction_bank = Some(bank);
        self.reclaim = Some(ReclaimWitness {
            site,
            left,
            refunded,
            victim_refund,
            eligible,
        });
    }
}

impl std::fmt::Debug for ReplayHistory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let bank = match self.last_eviction_bank {
            Some(NativeResourceBank::NativeDescriptors) => "fd",
            Some(NativeResourceBank::BackingBytes) => "backing",
            _ => "none",
        };
        write!(
            f,
            "start={} skip={} fd={} backing={} drop={} pub={} evict={}/{} hit={} bank={bank}",
            self.started,
            self.skipped,
            self.descriptor_refused,
            self.backing_abandoned,
            self.other_abandoned,
            self.published,
            self.evicted,
            self.recording_evicted,
            self.replayed
        )?;
        if self.published != 0 {
            write!(
                f,
                " decoded={} stored_backing={}",
                self.published_decoded_bytes, self.published_backing_bytes,
            )?;
        }
        if let Some(reclaim) = self.reclaim {
            write!(
                f,
                " reclaim={} left={} freed={} victim={} n={}",
                reclaim.site,
                reclaim.left,
                reclaim.refunded,
                reclaim.victim_refund,
                reclaim.eligible
            )?;
        }
        Ok(())
    }
}

impl Parked {
    fn remember(&mut self, digest: [u8; 32]) {
        for slot in &mut self.witnesses {
            match slot {
                Some(witness) if witness.digest == digest => return,
                Some(_) => {}
                None => {
                    *slot = Some(ReplayWitness {
                        digest,
                        observed: ReplayHistory::default(),
                    });
                    return;
                }
            }
        }
        self.witness_overflow = true;
    }

    fn history(&self, digest: &[u8; 32]) -> Option<&ReplayHistory> {
        self.witnesses
            .iter()
            .flatten()
            .find(|witness| &witness.digest == digest)
            .map(|witness| &witness.observed)
    }

    fn history_mut(&mut self, digest: Option<[u8; 32]>) -> Option<&mut ReplayHistory> {
        let digest = digest?;
        self.witnesses
            .iter_mut()
            .flatten()
            .find(|witness| witness.digest == digest)
            .map(|witness| &mut witness.observed)
    }
}

fn count(value: &mut u16) {
    *value = value.saturating_add(1);
}

struct PackedEntry {
    digest: [u8; 32],
    compressed_bytes: u64,
    tar: Arc<PackedTar>,
}

impl ArchiveReplay {
    pub(in crate::runtime::repository_physical_root) fn new(
        max_entries: usize,
        resources: Arc<RepositoryRootResources>,
        mut storage: ImageDescriptorReservation,
    ) -> Result<Self, PhysicalRootError> {
        let entries = SmallMap::try_with_capacity_bounded(max_entries, &mut |_, bytes| {
            storage
                .try_grow_reported(bytes)
                .map_err(PhysicalRootError::retained_budget_error)
        })
        .map_err(|error| match error {
            BoundedMapError::Operation(error) => error,
            _ => PhysicalRootError::Resource,
        })?;
        Ok(Self {
            state: Mutex::new(Parked {
                entries,
                logical_backing: 0,
                recording: None,
                next_recording: 0,
                witnesses: [const { None }; REPLAY_WITNESS_LIMIT],
                witness_overflow: false,
                packed: None,
                packed_recording: None,
            }),
            max_entries,
            resources,
            _storage: storage,
        })
    }

    /// Reclaim a bounded amount of refundable optional storage for required
    /// backing/FD capacity. Keep the normal bank reservation as final authority.
    pub(in crate::runtime::repository_physical_root) fn reclaim_mandatory(
        &self,
        requested: ReplaySlots,
        site: ReplayReserveSite,
    ) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        // Replay ownership is locked while the bank snapshot is taken. Never
        // hold the usage lock across a drop that refunds actual slots.
        let Some(mut needed) = self.resources.replay_shortage(requested) else {
            return false;
        };
        if !needed.any() {
            return true;
        }
        let packed = state
            .packed
            .as_mut()
            .and_then(|entry| Arc::get_mut(&mut entry.tar))
            .map(|tar| tar.replay_slots())
            .unwrap_or_default();
        let recording = state
            .recording
            .as_ref()
            .map(|(_, _, tar)| tar.replay_slots())
            .unwrap_or_default();
        // Count the optional owners that can refund either bank in the
        // initial shortage. Holders with other live Arc owners are excluded.
        let eligible_for_shortage = |slots: ReplaySlots| {
            (slots.backing != 0 && needed.backing != 0) || (slots.fds != 0 && needed.fds != 0)
        };
        let mut eligible =
            u16::from(eligible_for_shortage(packed)) + u16::from(eligible_for_shortage(recording));
        let available = state
            .entries
            .iter_mut()
            .filter_map(|(_, tar)| Arc::get_mut(tar))
            .fold(packed.add(recording), |total, tar| {
                let slots = tar.replay_slots();
                eligible = eligible.saturating_add(u16::from(eligible_for_shortage(slots)));
                total.add(slots)
            });
        if needed.missing(available).any() {
            return false;
        }

        // Keep the existing packed-first preference. The in-flight packed
        // encoder is elsewhere and cancelling its publication refunds nothing.
        let mut refunded = ReplaySlots::default();
        if packed.helps(needed) {
            drop(state.packed.take());
            needed = needed.missing(packed);
            refunded = packed;
        }
        while needed.any() {
            let candidate = state
                .entries
                .iter_mut()
                .filter_map(|(digest, tar)| {
                    let tar = Arc::get_mut(tar)?;
                    let slots = tar.replay_slots();
                    slots
                        .helps(needed)
                        .then_some((*digest, tar.decoded_bytes(), slots))
                })
                .min_by_key(|(digest, len, _)| (*len, *digest));
            let Some((digest, _, slots)) = candidate else {
                break;
            };
            let tar = state
                .entries
                .shift_remove(&digest)
                .expect("selected parked entry");
            state.logical_backing -= tar.logical_backing();
            drop(tar);
            if let Some(history) = state.history_mut(Some(digest)) {
                count(&mut history.evicted);
                history.record_reclaim(needed, slots, refunded, eligible, site);
            }
            needed = needed.missing(slots);
            refunded = refunded.add(slots);
        }
        if needed.any() {
            // The decoded writer's file and credit are owned here. Removing
            // the exact slot closes the file before refunding its debit.
            let (_, digest, tar) = state.recording.take().expect("preflighted recording");
            drop(tar);
            if let Some(history) = state.history_mut(digest) {
                count(&mut history.recording_evicted);
                history.record_reclaim(needed, recording, refunded, eligible, site);
            }
        }
        true
    }

    pub(in crate::runtime::repository_physical_root) fn reclaim_packed_encoder(
        &self,
        shortage: u64,
    ) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let Some((_, observed, DecodedRecording::Packed(recording))) = &state.recording else {
            return false;
        };
        if shortage == 0 || shortage > recording.retained_scratch_bytes() as u64 {
            return false;
        }
        let observed = *observed;
        state.recording = None;
        if let Some(history) = state.history_mut(observed) {
            count(&mut history.other_abandoned);
        }
        true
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
        state.packed_recording = Some(index);
        Some(PackedAttempt {
            owner: self,
            index,
            digest,
            compressed_bytes,
        })
    }

    #[cfg(test)]
    pub(in crate::runtime::repository_physical_root) fn evict(
        &self,
        bank: NativeResourceBank,
    ) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state.entries.is_empty() && state.recording.is_none() {
            return false;
        }
        let state = &mut *state;
        for witness in state.witnesses.iter_mut().flatten() {
            if state.entries.contains_key(&witness.digest) {
                count(&mut witness.observed.evicted);
                witness.observed.last_eviction_bank = Some(bank);
                witness.observed.reclaim = None;
            }
        }
        let current = state.recording.as_ref().and_then(|(_, digest, _)| *digest);
        if let Some(history) = state.history_mut(current) {
            count(&mut history.recording_evicted);
            history.last_eviction_bank = Some(bank);
            history.reclaim = None;
        }
        // Resource reserve releases its usage lock before calling evict.
        state.entries.clear();
        state.recording = None;
        state.logical_backing = 0;
        true
    }

    pub(super) fn get(&self, digest: &[u8; 32]) -> Option<(Arc<StoredDecodedTar>, bool)> {
        let state = self.state.lock().ok()?;
        let tar = state.entries.get(digest)?.clone();
        let watched = state.history(digest).is_some();
        Some((tar, watched))
    }

    pub(super) fn belongs_to(&self, resources: &Arc<RepositoryRootResources>) -> bool {
        Arc::ptr_eq(&self.resources, resources)
    }

    pub(super) fn history_snapshot(&self, digest: [u8; 32]) -> ReplayHistorySnapshot {
        let Ok(state) = self.state.lock() else {
            return ReplayHistorySnapshot::Unavailable;
        };
        match state.history(&digest) {
            Some(history) => ReplayHistorySnapshot::Known(*history),
            None if state.witness_overflow => ReplayHistorySnapshot::Saturated,
            None => ReplayHistorySnapshot::Unseen,
        }
    }

    #[cfg(test)]
    fn history(&self, digest: [u8; 32]) -> Option<ReplayHistory> {
        self.state.lock().ok()?.history(&digest).copied()
    }

    pub(super) fn record_hit(&self, digest: [u8; 32]) {
        if let Ok(mut state) = self.state.lock()
            && let Some(history) = state.history_mut(Some(digest))
        {
            count(&mut history.replayed);
        }
    }

    pub(super) fn record(
        &self,
        compressed_bytes: u64,
        observed: Option<[u8; 32]>,
    ) -> Option<Writer<'_>> {
        let mut state = self.state.lock().ok()?;
        if let Some(digest) = observed {
            state.remember(digest);
        }
        // The capture size selects storage. The decoded length still owns
        // placement and eviction, and the witness only affects diagnostics.
        let prefer_packed = compressed_bytes >= MIN_PACKED_SOURCE_BYTES;
        if state.entries.len() >= self.max_entries || state.recording.is_some() {
            if let Some(history) = state.history_mut(observed) {
                count(&mut history.skipped);
            }
            return None;
        }
        let index = state.next_recording.checked_add(1)?;
        let tar = match DecodedRecording::new(&self.resources, prefer_packed) {
            Ok(tar) => tar,
            Err(error) => {
                if let Some(history) = state.history_mut(observed) {
                    match error {
                        PhysicalRootError::ResourceLimit {
                            bank: NativeResourceBank::NativeDescriptors,
                            ..
                        } => count(&mut history.descriptor_refused),
                        _ => count(&mut history.skipped),
                    }
                }
                return None;
            }
        };
        if let Some(history) = state.history_mut(observed) {
            count(&mut history.started);
        }
        state.next_recording = index;
        state.recording = Some((index, observed, tar));
        Some(Writer { owner: self, index })
    }

    fn take_recording(&self, index: u64) -> Option<(Option<[u8; 32]>, DecodedRecording)> {
        let mut state = self.state.lock().ok()?;
        if state.recording.as_ref()?.0 != index {
            return None;
        }
        state
            .recording
            .take()
            .map(|(_, observed, tar)| (observed, tar))
    }

    fn publish(&self, digest: [u8; 32], mut tar: StoredDecodedTar, observed: Option<[u8; 32]>) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.entries.len() >= self.max_entries || state.entries.contains_key(&digest) {
            if let Some(history) = state.history_mut(observed) {
                count(&mut history.other_abandoned);
            }
            return;
        }
        let Some(logical_backing) = state
            .logical_backing
            .checked_add(tar.logical_backing())
            .filter(|bytes| *bytes <= AGGREGATE_DECODED_LIMIT)
        else {
            if let Some(history) = state.history_mut(observed) {
                count(&mut history.other_abandoned);
            }
            return;
        };
        // The table remains preallocated across evictions, including index
        // recovery after tombstones. Each published Arc pays its own lifetime.
        let control = arc_bytes::<StoredDecodedTar>().and_then(|bytes| tar.fund_control(bytes));
        if control.is_err() || state.entries.prepare_reserved_append(|_| Ok::<_, ()>(())).is_err() {
            if let Some(history) = state.history_mut(observed) {
                count(&mut history.other_abandoned);
            }
            return;
        }
        if state.packed.as_ref().is_some_and(|entry| {
            state.entries.len() + 1 == self.max_entries
                || logical_backing + entry.tar.logical_backing() > AGGREGATE_DECODED_LIMIT
        }) {
            state.packed = None;
        }
        if let Some(history) = state.history_mut(observed.filter(|key| *key == digest)) {
            count(&mut history.published);
            history.published_decoded_bytes = tar.decoded_bytes();
            history.published_backing_bytes = tar.replay_slots().backing;
        }
        state.entries.insert(digest, Arc::new(tar));
        state.logical_backing = logical_backing;
    }
}

fn pressure_bank(needed: ReplaySlots, refunded: ReplaySlots) -> NativeResourceBank {
    if needed.fds != 0 && refunded.fds != 0 {
        NativeResourceBank::NativeDescriptors
    } else {
        NativeResourceBank::BackingBytes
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

    pub(in crate::runtime::repository_physical_root) fn publish(self, mut tar: PackedTar) {
        let Ok(mut state) = self.owner.state.lock() else {
            return;
        };
        if state.packed_recording == Some(self.index)
            && state.entries.len() < self.owner.max_entries
            && state.logical_backing + tar.logical_backing() <= AGGREGATE_DECODED_LIMIT
            && arc_bytes::<PackedTar>().and_then(|bytes| tar.fund_control(bytes)).is_ok()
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
            && state.packed_recording == Some(self.index)
        {
            state.packed_recording = None;
        }
    }
}

pub(super) enum ReplayReadAdmission {
    Raw,
    Packed {
        _frames: ResourceCredit,
        parser: ReplayTarParserPermit,
    },
}

impl ReplayReadAdmission {
    pub(super) fn parser(&self) -> Option<&ReplayTarParserPermit> {
        match self {
            Self::Raw => None,
            Self::Packed { parser, .. } => Some(parser),
        }
    }
}

pub(super) enum StoredDecodedTar {
    Raw(DecodedTar),
    Packed(PackedTar),
}

impl StoredDecodedTar {
    fn fund_control(&mut self, bytes: usize) -> Result<(), PhysicalRootError> {
        match self {
            Self::Raw(tar) => tar.credit.grow_bytes(bytes),
            Self::Packed(tar) => tar.fund_control(bytes),
        }
    }

    fn decoded_bytes(&self) -> u64 {
        match self {
            Self::Raw(tar) => tar.len,
            Self::Packed(tar) => tar.decoded_bytes(),
        }
    }

    fn logical_backing(&self) -> u64 {
        self.decoded_bytes().next_multiple_of(BACKING_STEP)
    }

    fn replay_slots(&self) -> ReplaySlots {
        match self {
            Self::Raw(tar) => tar.credit.replay_slots(),
            Self::Packed(tar) => tar.replay_slots(),
        }
    }

    pub(super) fn admit_reader(
        &self,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
    ) -> Result<ReplayReadAdmission, PhysicalRootError> {
        if matches!(self, Self::Raw(_)) {
            return Ok(ReplayReadAdmission::Raw);
        }
        check_bank(scope, resources)?;
        // Both frame slabs are replay transport scratch. Together with the
        // exact Source parser permit they must fit before we select replay.
        // The archive keeps these holds alongside its existing IO_SCRATCH.
        let frames = resources.reserve_optional(packed::REPLAY_SCRATCH_BYTES, 0, 0)?;
        let parser = ReplayTarParserPermit::try_reserve(scope)?;
        Ok(ReplayReadAdmission::Packed {
            _frames: frames,
            parser,
        })
    }

    pub(super) fn reader<'a>(
        &'a self,
        admission: &'a ReplayReadAdmission,
    ) -> Result<impl Read + 'a, PhysicalRootError> {
        match (self, admission) {
            (Self::Raw(tar), ReplayReadAdmission::Raw) => Ok(ReplayReader::Raw(tar.reader())),
            (Self::Packed(tar), ReplayReadAdmission::Packed { .. }) => {
                Ok(ReplayReader::Packed(tar.replay_reader(admission)))
            }
            _ => Err(PhysicalRootError::Reservation),
        }
    }
}

enum ReplayReader<'a> {
    Raw(Reader<'a>),
    Packed(packed::PackedReader<'a, &'a ReplayReadAdmission>),
}

impl Read for ReplayReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Raw(reader) => reader.read(output),
            Self::Packed(reader) => reader.read(output),
        }
    }
}

enum DecodedRecording {
    Raw(DecodedTar),
    Packed(PackedRecording),
}

impl DecodedRecording {
    fn new(
        resources: &Arc<RepositoryRootResources>,
        prefer_packed: bool,
    ) -> Result<Self, PhysicalRootError> {
        if prefer_packed
            && let Some(recording) = PackedRecording::new(resources, CALL_DECODED_LIMIT)
        {
            return Ok(Self::Packed(recording));
        }
        DecodedTar::new(resources).map(Self::Raw)
    }

    fn replay_slots(&self) -> ReplaySlots {
        match self {
            Self::Raw(tar) => tar.credit.replay_slots(),
            Self::Packed(tar) => tar.replay_slots(),
        }
    }

    fn record(&mut self, bytes: &[u8]) -> Result<(), PhysicalRootError> {
        match self {
            Self::Raw(tar) => tar.record(bytes),
            Self::Packed(tar) => tar.record(bytes),
        }
    }

    fn seal(self) -> Option<StoredDecodedTar> {
        match self {
            Self::Raw(mut tar) => {
                tar.seal().ok()?;
                Some(StoredDecodedTar::Raw(tar))
            }
            Self::Packed(tar) => tar.seal().map(StoredDecodedTar::Packed),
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
    fn reader(&self) -> Reader<'_> {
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
    fn new(resources: &Arc<RepositoryRootResources>) -> Result<Self, PhysicalRootError> {
        // SAFETY: _SC_PAGESIZE is a valid, read-only sysconf selector.
        let page_bytes = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
            .ok()
            .filter(|bytes| *bytes > 0)
            .ok_or(PhysicalRootError::Resource)?;
        let credit = resources.reserve_optional(0, 1, 0)?;
        let fd = unsafe {
            libc::memfd_create(
                c"slug-decoded-archive".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self {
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
        if let Some((index, observed, tar)) = &mut state.recording
            && *index == self.index
            && let Err(error) = tar.record(bytes)
        {
            let observed = *observed;
            state.recording = None;
            if let Some(history) = state.history_mut(observed) {
                match error {
                    PhysicalRootError::ResourceLimit {
                        bank: NativeResourceBank::BackingBytes,
                        ..
                    } => count(&mut history.backing_abandoned),
                    _ => count(&mut history.other_abandoned),
                }
            }
        }
    }

    pub(super) fn publish(self, digest: [u8; 32]) {
        let Some((observed, tar)) = self.owner.take_recording(self.index) else {
            return;
        };
        let Some(tar) = tar.seal() else {
            self.note_abandoned(observed);
            return;
        };
        self.owner.publish(digest, tar, observed);
    }

    fn note_abandoned(&self, observed: Option<[u8; 32]>) {
        if let Some(digest) = observed
            && let Ok(mut state) = self.owner.state.lock()
            && let Some(history) = state.history_mut(Some(digest))
        {
            count(&mut history.other_abandoned);
        }
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        if let Some((observed, _tar)) = self.owner.take_recording(self.index) {
            self.note_abandoned(observed);
        }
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
    use crate::runtime::repository_physical_root::NativeResourceBank;
    use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;

    fn replay_test_scope() -> Arc<SourceServiceScope> {
        use std::time::Duration;
        use std::time::Instant;
        let deadline = Instant::now() + Duration::from_secs(10);
        SourceServiceScope::new_for_test(
            slug_workspace_v2::NormalizedAbsolutePath::new("/workspace").unwrap(),
            deadline,
            deadline + Duration::from_secs(3),
            Default::default(),
        )
        .unwrap()
    }

    fn bank() -> Arc<RepositoryRootResources> {
        RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(1024 * 1024, 8, BACKING_STEP).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn watched_replay_keeps_its_exact_published_hit_and_pressure_history() {
        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let digest = [1; 32];

        let held_fds = resources.reserve(0, 8, 0).unwrap();
        assert!(owner.record(20, Some(digest)).is_none());
        drop(held_fds);
        let mut writer = owner.record(20, Some(digest)).unwrap();
        let held_backing = resources.reserve(0, 0, BACKING_STEP).unwrap();
        writer.record(b"abandoned under backing pressure");
        writer.publish(digest);
        drop(held_backing);

        let mut writer = owner.record(20, Some(digest)).unwrap();
        writer.record(b"verified stream");
        writer.publish(digest);
        assert!(owner.get(&digest).is_some_and(|(_, watched)| watched));
        owner.record_hit(digest);
        let required = resources.reserve(0, 8, 0).unwrap();
        assert!(owner.get(&digest).is_none());
        drop(required);

        let smaller = [2; 32];
        drop(owner.record(10, Some(smaller)));
        let unsealed = owner.history(smaller).unwrap();
        assert_eq!(
            (unsealed.started, unsealed.published, unsealed.evicted),
            (1, 0, 0)
        );
        assert_eq!(unsealed.published_decoded_bytes, 0);
        let history = owner.history(digest).unwrap();
        assert_eq!(
            history.published_decoded_bytes,
            b"verified stream".len() as u64
        );
        assert_eq!(history.published_backing_bytes, BACKING_STEP);
        assert_eq!(history.started, 2);
        assert_eq!(history.descriptor_refused, 1);
        assert_eq!(history.backing_abandoned, 1);
        assert_eq!(
            (history.published, history.replayed, history.evicted),
            (1, 1, 1)
        );
        assert_eq!(
            history.last_eviction_bank,
            Some(NativeResourceBank::NativeDescriptors)
        );
    }

    #[test]
    fn replay_history_saturation_preserves_first_exact_digests() {
        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let overflow = [255; 32];
        assert!(matches!(
            owner.history_snapshot(overflow),
            ReplayHistorySnapshot::Unseen
        ));
        for index in 0..REPLAY_WITNESS_LIMIT {
            drop(owner.record(index as u64 + 1, Some([index as u8; 32])));
        }
        assert!(matches!(
            owner.history_snapshot(overflow),
            ReplayHistorySnapshot::Unseen
        ));
        drop(owner.record(4096, Some(overflow)));
        assert!(matches!(
            owner.history_snapshot(overflow),
            ReplayHistorySnapshot::Saturated
        ));
        drop(owner.record(1, Some([0; 32])));
        assert_eq!(owner.history([0; 32]).unwrap().started, 2);
        assert_eq!(owner.history([1; 32]).unwrap().started, 1);
    }

    #[test]
    fn replay_storage_pays_exact_table_and_published_controls() {
        const LIMIT: usize = 1 << 20;
        const CAPACITY: usize = 128;
        let resources = bank();
        let baseline = resources.snapshot().retained_bytes;
        let owner = resources.enable_archive_replay(CAPACITY).unwrap();
        let table = SmallMap::<[u8; 32], Arc<StoredDecodedTar>>::storage_bytes_for_capacity(CAPACITY)
            .unwrap();
        let empty = baseline + arc_bytes::<ArchiveReplay>().unwrap() + table;
        assert_eq!(resources.snapshot().retained_bytes, empty);
        let arc_bytes = arc_bytes::<StoredDecodedTar>().unwrap();
        for (available, admits) in [(arc_bytes - 1, false), (arc_bytes, true)] {
            let digest = [u8::from(admits); 32];
            let mut writer = owner.record(0, None).unwrap();
            writer.record(b"immutable decoded archive");
            let pressure = resources
                .reserve_optional(LIMIT - empty - available, 0, 0)
                .unwrap();
            writer.publish(digest);
            assert_eq!(owner.get(&digest).is_some(), admits);
            assert_eq!(
                resources.snapshot().retained_bytes,
                if admits { LIMIT } else { LIMIT - available }
            );
            drop(pressure);
        }
    }

    #[test]
    fn retiring_replay_releases_registration_while_a_reader_keeps_its_credit() {
        let resources = bank();
        let baseline = resources.snapshot();
        let owner = resources.enable_archive_replay(2).unwrap();
        assert!(Arc::ptr_eq(&resources.archive_replay().unwrap(), &owner));
        assert!(resources.enable_archive_replay(2).is_err());
        let digest = [1; 32];
        let mut writer = owner.record(0, None).unwrap();
        writer.record(b"immutable decoded archive");
        writer.publish(digest);
        let (stored, _) = owner.get(&digest).unwrap();
        drop(owner);
        assert!(resources.archive_replay().is_none());
        assert_eq!(
            resources.snapshot().retained_bytes,
            baseline.retained_bytes + arc_bytes::<StoredDecodedTar>().unwrap()
        );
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
        let mut writer = owner.record(0, None).unwrap();
        writer.record(b"immutable decoded archive");
        writer.publish(digest);
        assert!(owner.get(&[2; 32]).is_none());
        let (stored, _) = owner.get(&digest).unwrap();
        let StoredDecodedTar::Raw(raw) = stored.as_ref() else {
            panic!("small replay should remain raw");
        };
        assert!(raw.file.write_at(b"replace", 0).is_err());
        let mut body = Vec::new();
        raw.reader().read_to_end(&mut body).unwrap();
        assert_eq!(body, b"immutable decoded archive");
        assert_eq!(resources.snapshot().backing_bytes, BACKING_STEP);
        assert_eq!(resources.snapshot().native_fds, 1);
        drop(stored);

        let retained = resources.snapshot().retained_bytes;
        assert!(matches!(
            resources.reserve(1024 * 1024, 0, 0),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                used,
                ..
            }) if used == retained as u64
        ));
        assert!(owner.get(&digest).is_some());
        assert_eq!(resources.snapshot().backing_bytes, BACKING_STEP);
        assert_eq!(resources.snapshot().native_fds, 1);

        let required = resources.reserve(0, 0, BACKING_STEP).unwrap();
        assert!(owner.get(&digest).is_none());
        assert_eq!(resources.snapshot().native_fds, 0);
        assert_eq!(resources.snapshot().backing_bytes, BACKING_STEP);
        drop(required);
        assert_eq!(resources.snapshot().backing_bytes, 0);
    }

    #[test]
    fn mandatory_archive_reclaim_preserves_large_replay_and_uses_recording_last() {
        let resources = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(1024 * 1024, 3, 6 * BACKING_STEP).unwrap(),
        )
        .unwrap();
        let owner = resources.enable_archive_replay(3).unwrap();
        let (large, small, last) = ([1; 32], [2; 32], [3; 32]);
        let mut writer = owner.record(30, Some(large)).unwrap();
        let body = vec![17; 3 * BACKING_STEP as usize];
        writer.record(&body);
        writer.publish(large);
        let mut writer = owner.record(0, None).unwrap();
        writer.record(b"small archive");
        writer.publish(small);
        let mut current = owner.record(0, None).unwrap();
        current.record(b"last writer");

        for (fds, backing) in [(4, 0), (1, 7 * BACKING_STEP)] {
            assert!(matches!(
                resources.reserve(0, fds, backing),
                Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::NativeDescriptors,
                    ..
                })
            ));
        }
        assert_eq!(resources.snapshot().native_fds, 3);
        assert!(owner.get(&large).is_some());
        assert!(owner.get(&small).is_some());

        // One real FD and one backing quantum suffice. The oldest and
        // largest parked TAR and the current recording both stay live.
        let required = resources.reserve(0, 1, 2 * BACKING_STEP).unwrap();
        assert_eq!(resources.snapshot().native_fds, 3);
        assert_eq!(resources.snapshot().backing_bytes, 6 * BACKING_STEP);
        assert!(owner.get(&small).is_none());
        assert!(owner.state.lock().unwrap().recording.is_some());
        assert_eq!(owner.history(large).unwrap().evicted, 0);
        let (pinned, _) = owner.get(&large).unwrap();
        drop(required);

        // The pinned large reader owns three quanta. A request within the
        // bank limits can still be impossible without unlinking a reader.
        assert!(resources.reserve(0, 0, 6 * BACKING_STEP).is_err());
        assert_eq!(resources.snapshot().backing_bytes, 4 * BACKING_STEP);
        assert!(owner.state.lock().unwrap().recording.is_some());
        assert!(owner.get(&large).is_some());

        let required = resources.reserve(0, 0, 3 * BACKING_STEP).unwrap();
        assert_eq!(resources.snapshot().native_fds, 1);
        assert_eq!(resources.snapshot().backing_bytes, 6 * BACKING_STEP);
        current.publish(last);
        assert!(owner.get(&last).is_none());
        assert!(owner.get(&large).is_some());
        assert_eq!(owner.history(large).unwrap().evicted, 0);
        drop((pinned, required, owner));
        assert_eq!(resources.snapshot().native_fds, 0);
        assert_eq!(resources.snapshot().backing_bytes, 0);
    }

    #[test]
    fn process_backing_preserves_replay_for_metadata_and_selected_setup() {
        use crate::runtime::repository_process_wire::RunMode;

        let payload = RunMode::FirstExecute;
        let prior_payload_backing = 28 * 1024 * 1024 + 4096;
        for mode in [
            payload,
            RunMode::ContinueExecute,
            RunMode::FirstExecuteLayered,
            RunMode::ContinueExecuteLayered,
        ] {
            assert_eq!(mode.temporary_tmpfs_quota(), (16 * 1024 * 1024, 4096));
            assert_eq!(mode.temporary_backing(), prior_payload_backing);
        }

        let limit = prior_payload_backing + BACKING_STEP;
        let resources = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(1 << 20, 4, limit).unwrap(),
        )
        .unwrap();
        let owner = resources.enable_archive_replay(1).unwrap();
        let digest = [1; 32];
        let mut writer = owner.record(1, Some(digest)).unwrap();
        writer.record(b"one replay backing quantum");
        writer.publish(digest);
        let other = resources.reserve(0, 0, BACKING_STEP).unwrap();
        for mode in [
            RunMode::FinalizeSourceArchive,
            RunMode::ExecuteSelectedWorkspace,
            RunMode::ExecuteSelectedWorkspaceWithBase,
            RunMode::ExecuteSelectedLayeredWorkspace,
        ] {
            assert_eq!(mode.temporary_tmpfs_quota(), (1024 * 1024, 512));
            let setup = resources.reserve_process_temporary(0, 0, mode).unwrap();
            assert_eq!(
                resources.snapshot().backing_bytes,
                mode.temporary_backing() + 2 * BACKING_STEP,
            );
            assert!(owner.get(&digest).is_some());
            assert!(owner.history(digest).unwrap().reclaim.is_none());
            drop(setup);
        }

        let worker = resources.reserve_process_temporary(0, 0, payload).unwrap();
        assert!(owner.get(&digest).is_none());
        let reclaim = owner.history(digest).unwrap().reclaim.unwrap();
        assert!(matches!(reclaim.site, ReplayReserveSite::ProcessTemporary(mode) if mode == payload));
        assert_eq!(reclaim.left, BACKING_STEP);
        assert_eq!(reclaim.victim_refund, BACKING_STEP);
        assert_eq!(reclaim.eligible, 1);
        assert_eq!(resources.snapshot().backing_bytes, limit);
        drop((other, worker));
        assert_eq!(resources.snapshot().backing_bytes, 0);
    }

    #[test]
    fn standalone_archive_reclaim_names_opening_owner_and_exact_backing() {
        use super::super::super::ARCHIVE_BYTES;
        use super::super::super::resources::RepositoryRootBacking;
        use super::super::super::resources::StandaloneArchiveOpening;
        use slug_bzlmod_v2::RepositorySourceSnapshotKind;

        for (opening, expected) in [
            (StandaloneArchiveOpening::General, "open_general"),
            (
                StandaloneArchiveOpening::Source(RepositorySourceSnapshotKind::Immutable),
                "open_source_immutable",
            ),
        ] {
            let limit = ARCHIVE_BYTES + BACKING_STEP;
            let resources = RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(1 << 20, 4, limit).unwrap(),
            )
            .unwrap();
            let replay = resources.enable_archive_replay(1).unwrap();
            let held = resources.reserve(0, 0, BACKING_STEP).unwrap();
            let digest = [1; 32];
            let mut writer = replay.record(0, Some(digest)).unwrap();
            writer.record(b"one backing quantum");
            writer.publish(digest);

            let root = RepositoryRootBacking::new_standalone_archive(&resources, opening).unwrap();
            let history = replay.history(digest).unwrap();
            let reclaim = history.reclaim.unwrap();
            assert_eq!(
                reclaim.site.to_string(),
                format!("{expected}/{ARCHIVE_BYTES}")
            );
            assert_eq!(reclaim.left, BACKING_STEP);
            assert_eq!(reclaim.victim_refund, BACKING_STEP);
            assert_eq!(resources.snapshot().backing_bytes, limit);
            assert!(replay.get(&digest).is_none());
            drop((root, held));
            assert_eq!(resources.snapshot().backing_bytes, 0);
        }
    }

    #[test]
    fn watched_reclaim_reports_remaining_shortage_and_earlier_refund() {
        let resources = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(1 << 20, 4, 7 * BACKING_STEP).unwrap(),
        )
        .unwrap();
        let owner = resources.enable_archive_replay(3).unwrap();
        let (large, cheap, in_use) = ([1; 32], [2; 32], [3; 32]);
        let mut writer = owner.record(40, Some(large)).unwrap();
        writer.record(&vec![17; 3 * BACKING_STEP as usize]);
        writer.publish(large);
        for digest in [cheap, in_use] {
            let mut writer = owner.record(0, None).unwrap();
            writer.record(b"single backing quantum");
            writer.publish(digest);
        }
        let (pinned, _) = owner.get(&in_use).unwrap();

        let expected_line = line!() + 1;
        let required = resources.reserve(0, 0, 5 * BACKING_STEP).unwrap();
        let history = owner.history(large).unwrap();
        let reclaim = history.reclaim.unwrap();
        assert_eq!(
            history.last_eviction_bank,
            Some(NativeResourceBank::BackingBytes)
        );
        let ReplayReserveSite::Caller(site) = reclaim.site else {
            panic!("caller site expected");
        };
        assert_eq!(site.line(), expected_line);
        assert_eq!(reclaim.left, 2 * BACKING_STEP);
        assert_eq!(reclaim.refunded, BACKING_STEP);
        assert_eq!(reclaim.victim_refund, 3 * BACKING_STEP);
        assert_eq!(reclaim.eligible, 2);
        assert!(owner.get(&large).is_none());
        assert!(owner.get(&cheap).is_none());
        assert!(owner.get(&in_use).is_some());
        assert!(format!("{history:?}").contains(" left=131072 freed=65536 victim=196608 n=2"));
        drop((pinned, required));
    }

    #[test]
    fn recording_evicted_under_pressure_cannot_publish_or_retire_a_successor() {
        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let mut first = owner.record(0, None).unwrap();
        first.record(b"old");
        let required = resources.reserve(0, 0, BACKING_STEP).unwrap();
        assert_eq!(resources.snapshot().native_fds, 0);
        drop(required);
        let mut second = owner.record(0, None).unwrap();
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
        let mut writer = owner.record(0, None).unwrap();
        for part in bytes.chunks(511) {
            writer.record(part);
        }
        assert_eq!(resources.snapshot().backing_bytes, 5 * BACKING_STEP);
        writer.publish(digest);

        let (stored, _) = owner.get(&digest).unwrap();
        let StoredDecodedTar::Raw(raw) = stored.as_ref() else {
            panic!("sparse replay should remain raw");
        };
        let mut replayed = Vec::new();
        raw.reader().read_to_end(&mut replayed).unwrap();
        assert_eq!(replayed, bytes);
        let allocated = raw.file.metadata().unwrap().blocks() * 512;
        assert!(allocated > 0 && allocated < 4 * BACKING_STEP);
        assert_eq!(
            resources.snapshot().backing_bytes,
            allocated.next_multiple_of(BACKING_STEP)
        );
        assert_eq!(
            owner.state.lock().unwrap().logical_backing,
            5 * BACKING_STEP
        );
        assert!(owner.evict(NativeResourceBank::BackingBytes));
        assert!(resources.snapshot().backing_bytes > 0);
        drop(stored);
        assert_eq!(resources.snapshot().backing_bytes, 0);
        assert_eq!(resources.snapshot().native_fds, 0);
    }

    #[test]
    fn generated_packed_replay_keeps_large_entry_under_backing_pressure() {
        let scope = replay_test_scope();
        let body = vec![71; 3 * BACKING_STEP as usize + 13];
        let large = [1; 32];
        let cheap = [2; 32];
        for packed in [false, true] {
            let resources = RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(1 << 20, 8, 5 * BACKING_STEP).unwrap(),
            )
            .unwrap();
            let owner = resources.enable_archive_replay(2).unwrap();
            let held = (!packed).then(|| {
                let used = resources.snapshot().retained_bytes;
                resources.reserve_optional((1 << 20) - used, 0, 0).unwrap()
            });
            let mut writer = owner
                .record(MIN_PACKED_SOURCE_BYTES, (!packed).then_some(large))
                .unwrap();
            drop(held);
            for bytes in body.chunks(509) {
                writer.record(bytes);
            }
            writer.publish(large);
            let mut writer = owner.record(0, None).unwrap();
            writer.record(b"cheaper raw replay");
            writer.publish(cheap);

            let logical = owner.state.lock().unwrap().logical_backing;
            assert_eq!(logical, 5 * BACKING_STEP);
            let used = if packed { 2 } else { 5 };
            assert_eq!(resources.snapshot().backing_bytes, used * BACKING_STEP);
            let required = resources.reserve(0, 0, 4 * BACKING_STEP).unwrap();
            assert!(owner.get(&cheap).is_none());
            if packed {
                let (stored, watched) = owner.get(&large).unwrap();
                assert!(!watched);
                assert!(matches!(stored.as_ref(), StoredDecodedTar::Packed(_)));
                let retained = resources.snapshot().retained_bytes;
                let held = resources
                    .reserve_optional((1 << 20) - retained, 0, 0)
                    .unwrap();
                assert!(stored.admit_reader(&resources, &scope).is_err());
                drop(held);
                let admission = stored.admit_reader(&resources, &scope).unwrap();
                assert_eq!(
                    resources.snapshot().retained_bytes - retained,
                    packed::REPLAY_SCRATCH_BYTES
                );
                let mut replayed = Vec::new();
                stored
                    .reader(&admission)
                    .unwrap()
                    .read_to_end(&mut replayed)
                    .unwrap();
                assert_eq!(replayed, body);
                drop(admission);
                assert_eq!(resources.snapshot().retained_bytes, retained);
                assert!(owner.history(large).is_none());
            } else {
                assert!(owner.get(&large).is_none());
                assert_eq!(owner.history(large).unwrap().evicted, 1);
            }
            drop((required, owner));
            assert_eq!(resources.snapshot().backing_bytes, 0);
        }
    }

    #[test]
    fn generated_replay_keeps_paid_literal_frame_without_compression_savings() {
        let scope = replay_test_scope();
        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let digest = [7; 32];
        let mut writer = owner.record(MIN_PACKED_SOURCE_BYTES, None).unwrap();
        writer.record(b"x");
        writer.publish(digest);
        let (stored, watched) = owner.get(&digest).unwrap();
        assert!(!watched);
        assert!(matches!(stored.as_ref(), StoredDecodedTar::Packed(_)));
        assert_eq!(stored.decoded_bytes(), 1);
        assert_eq!(stored.replay_slots().backing, BACKING_STEP);
        let admission = stored.admit_reader(&resources, &scope).unwrap();
        let mut result = Vec::new();
        stored
            .reader(&admission)
            .unwrap()
            .read_to_end(&mut result)
            .unwrap();
        assert_eq!(result, b"x");
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    #[test]
    fn packed_replay_admits_both_parser_and_frames_without_poisoning() {
        use std::time::Duration;
        use std::time::Instant;

        use crate::runtime::dice::source_service::SourceServiceLimits;

        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let digest = [9; 32];
        let mut writer = owner.record(MIN_PACKED_SOURCE_BYTES, None).unwrap();
        writer.record(b"sealed packed replay source");
        writer.publish(digest);
        let (stored, _) = owner.get(&digest).unwrap();

        let deadline = Instant::now() + Duration::from_secs(10);
        const FULL_PARSER_BYTES: usize = 33 << 10;
        const MIN_PARSER_BYTES: usize = 3 << 10;
        let limits = SourceServiceLimits {
            live_buffer_bytes: FULL_PARSER_BYTES,
            ..Default::default()
        };
        let scope = SourceServiceScope::new_command(
            slug_workspace_v2::NormalizedAbsolutePath::new("/workspace").unwrap(),
            deadline,
            deadline + Duration::from_secs(3),
            limits,
            resources.clone(),
        )
        .unwrap();
        let before = resources.snapshot().retained_bytes;
        let admission = stored.admit_reader(&resources, &scope).unwrap();
        assert!(admission.parser().is_some());
        assert_eq!(scope.snapshot().live_buffer_bytes, limits.live_buffer_bytes);
        let total = resources.snapshot().retained_bytes - before;
        assert!(total > packed::REPLAY_SCRATCH_BYTES + limits.live_buffer_bytes);
        drop(admission);

        let minimum = total - FULL_PARSER_BYTES + MIN_PARSER_BYTES;
        let held_native = resources
            .reserve_optional((1 << 20) - before - minimum, 0, 0)
            .unwrap();
        let admission = stored.admit_reader(&resources, &scope).unwrap();
        assert_eq!(scope.snapshot().live_buffer_bytes, MIN_PARSER_BYTES);
        assert_eq!(resources.snapshot().retained_bytes, 1 << 20);
        let mut output = Vec::new();
        stored
            .reader(&admission)
            .unwrap()
            .read_to_end(&mut output)
            .unwrap();
        assert_eq!(output, b"sealed packed replay source");
        drop(admission);

        let one_more = resources.reserve_optional(1, 0, 0).unwrap();
        let held_bytes = resources.snapshot().retained_bytes;
        assert!(stored.admit_reader(&resources, &scope).is_err());
        assert_eq!(resources.snapshot().retained_bytes, held_bytes);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        assert_eq!(scope.first_error(), None);
        drop((one_more, held_native));

        let too_much_source = FULL_PARSER_BYTES - MIN_PARSER_BYTES + 1;
        let held_source = scope.reserve_buffer(too_much_source).unwrap();
        let held_bytes = resources.snapshot().retained_bytes;
        assert!(stored.admit_reader(&resources, &scope).is_err());
        assert_eq!(resources.snapshot().retained_bytes, held_bytes);
        assert_eq!(scope.snapshot().live_buffer_bytes, too_much_source);
        assert_eq!(scope.first_error(), None);
        drop(held_source);

        let exact = resources
            .reserve_optional((1 << 20) - before - total, 0, 0)
            .unwrap();
        let admission = stored.admit_reader(&resources, &scope).unwrap();
        assert_eq!(resources.snapshot().retained_bytes, 1 << 20);
        drop((admission, exact));
        assert_eq!(resources.snapshot().retained_bytes, before);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
    }

    #[test]
    fn mandatory_retained_pressure_reclaims_only_sufficient_packed_encoder_scratch() {
        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let parked = [1; 32];
        let candidate = [2; 32];
        let mut raw = owner.record(0, None).unwrap();
        raw.record(b"keep the parked stream");
        raw.publish(parked);
        let before = resources.snapshot().retained_bytes;
        let mut writer = owner
            .record(MIN_PACKED_SOURCE_BYTES, Some(candidate))
            .unwrap();
        writer.record(b"discard the optional recording");
        let live = resources.snapshot().retained_bytes;
        let scratch = live - before;
        assert!(scratch >= packed::REPLAY_SCRATCH_BYTES);
        let held = resources.reserve_optional((1 << 20) - live, 0, 0).unwrap();
        assert!(resources.reserve(scratch + 1, 0, 0).is_err());
        assert!(owner.state.lock().unwrap().recording.is_some());
        let decoder = resources.reserve(scratch, 0, 0).unwrap();
        assert!(owner.state.lock().unwrap().recording.is_none());
        assert_eq!(resources.snapshot().retained_bytes, 1 << 20);
        assert!(owner.get(&parked).is_some());
        writer.publish(candidate);
        assert!(owner.get(&candidate).is_none());
        assert_eq!(owner.history(candidate).unwrap().other_abandoned, 1);
        drop((decoder, held, owner));
        assert_eq!(resources.snapshot().backing_bytes, 0);
    }

    #[test]
    fn archive_digest_cache_growth_preserves_packed_replay_encoder() {
        use crate::runtime::repository_physical_root::admit_archive_digest_cache_for_test;

        const LIMIT: usize = 1 << 20;
        let resources = bank();
        let owner = resources.enable_archive_replay(2).unwrap();
        let baseline = resources.snapshot().retained_bytes;
        let digest = [3; 32];
        let mut writer = owner.record(MIN_PACKED_SOURCE_BYTES, Some(digest)).unwrap();
        writer.record(b"keep the optional packed recording");
        let live = resources.snapshot().retained_bytes;

        let cache = admit_archive_digest_cache_for_test(&resources).unwrap();
        let cache_bytes = resources.snapshot().retained_bytes - live;
        assert!(cache_bytes > 0 && cache_bytes < live - baseline);
        drop(cache);

        for shortage in [0, 1] {
            let pressure = resources
                .reserve_optional(LIMIT - live - cache_bytes + shortage, 0, 0)
                .unwrap();
            let before = resources.snapshot().retained_bytes;
            let cache = admit_archive_digest_cache_for_test(&resources);
            assert_eq!(cache.is_some(), shortage == 0);
            let charged = if cache.is_some() { cache_bytes } else { 0 };
            assert_eq!(resources.snapshot().retained_bytes, before + charged);
            drop((cache, pressure));
            assert_eq!(resources.snapshot().retained_bytes, live);
        }

        writer.publish(digest);
        let (tar, _) = owner.get(&digest).unwrap();
        assert!(matches!(tar.as_ref(), StoredDecodedTar::Packed(_)));
        assert_eq!(owner.history(digest).unwrap().other_abandoned, 0);
    }

    #[test]
    fn required_backing_evicts_packed_source_before_xz() {
        let resources = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(1024 * 1024, 8, 2 * BACKING_STEP).unwrap(),
        )
        .unwrap();
        let owner = resources.enable_archive_replay(2).unwrap();
        let mut writer = owner.record(0, None).unwrap();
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
    fn mandatory_reclaim_waits_for_inflight_packed_storage_to_park() {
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
        assert!(matches!(
            resources.reserve(0, 0, BACKING_STEP),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::BackingBytes,
                ..
            })
        ));
        assert!(
            owner
                .record_source([5; 32], 2 * MIN_PACKED_SOURCE_BYTES)
                .is_none()
        );
        let before = resources.snapshot().retained_bytes;
        attempt.publish(tar);
        assert!(owner.packed_source(&[4; 32]).is_some());
        assert_eq!(
            resources.snapshot().retained_bytes,
            before + arc_bytes::<PackedTar>().unwrap()
        );
        let required = resources.reserve(0, 0, BACKING_STEP).unwrap();
        assert!(owner.packed_source(&[4; 32]).is_none());
        assert_eq!(resources.snapshot().retained_bytes, before);
        assert_eq!(resources.snapshot().backing_bytes, BACKING_STEP);
        assert_eq!(resources.snapshot().native_fds, 0);
        drop(required);
    }
}
