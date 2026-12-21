//! Compare actual frozen aliases independently of descriptor traversal.
use std::num::NonZeroUsize;

use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use fxhash::FxHashMap;
use fxhash::FxHashSet;
use starlark_map::Hashed;
use starlark_map::reversible_index::Entry as TerminalEntry;
use starlark_map::reversible_index::ReversibleIndex;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_map::SmallMap;

use super::*;

type NodeKey = (usize, u32);
type TerminalOrdinals = ReversibleIndex<NonZeroUsize, 2, 4>;
const FROZEN_BATCH_BUCKETS: usize = 256;
static NEXT_FROZEN_PREFIX_PROOF: AtomicUsize = AtomicUsize::new(1);
const FROZEN_PROOF_PHASE_BITS: u32 = 2;
const FROZEN_PRIMARY: usize = 0;
const FROZEN_PAIRED: usize = 1;
const FROZEN_PRIMARY_ACCEPTED: usize = 2;
const FROZEN_INDEXED_COMPANION: usize = 3;

fn frozen_prefix_phase(issuance: NonZeroUsize, phase: usize) -> Option<NonZeroUsize> {
    NonZeroUsize::new((issuance.get() << FROZEN_PROOF_PHASE_BITS) | phase)
}

fn frozen_batch_bucket(hash: starlark_map::StarlarkHashValue) -> usize {
    // Actual frozen addresses have aligned low bits.
    (hash.get() >> 24) as usize
}
fn issue_frozen_prefix_proof(work: &mut usize) -> Result<NonZeroUsize, PublishedValueError> {
    const REFUSED: PublishedValueError =
        PublishedValueError::Limit("receipt frozen prefix identity");
    // Issuance is optional and spends a finite number of attempts even if
    // other receipts race to acquire their own unique identity.
    for _ in 0..8 {
        spend_receipt_work(work, 1)?;
        let issuance = NEXT_FROZEN_PREFIX_PROOF.load(Ordering::Relaxed);
        let next = issuance
            .checked_add(1)
            .filter(|&next| next <= (usize::MAX >> FROZEN_PROOF_PHASE_BITS))
            .ok_or(REFUSED)?;
        if NEXT_FROZEN_PREFIX_PROOF
            .compare_exchange(issuance, next, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            return NonZeroUsize::new(issuance).ok_or(REFUSED);
        }
    }
    Err(REFUSED)
}

// A new terminal original needs a slot read, the packed suffix lookup, one
// terminal probe group, and two units for its append and possible rollback.
const MIN_SOURCE_ORDINAL_WORK: usize = 5;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum OccurrenceKey {
    Frozen(NonZeroUsize),
    Synthetic(NodeKey),
}

#[derive(Default)]
enum OccurrenceSlots {
    #[default]
    Anchors,
    Decoded(Box<[Option<NonZeroUsize>]>),
    Prefix(Box<dyn PublishedOccurrencePrefix>),
    Synthetic,
}

impl OccurrenceSlots {
    fn key(
        &self,
        value: &PublishedValueRef,
        slot: PublishedRootSlot,
    ) -> Result<Option<OccurrenceKey>, PublishedValueError> {
        let key = match self {
            Self::Anchors => {
                return Ok(value
                    .arena()
                    .originals()
                    .anchored_occurrence(slot)
                    .map(OccurrenceKey::Frozen));
            }
            Self::Decoded(values) => {
                OccurrenceKey::Frozen(values.get(slot.index()).copied().flatten().ok_or(
                    PublishedValueError::Invalid("missing original occurrence slot"),
                )?)
            }
            Self::Prefix(_) => unreachable!("receipt prefix requires paid lookup"),
            Self::Synthetic => OccurrenceKey::Synthetic(value.key()),
        };
        Ok(Some(key))
    }

    fn decode(
        arena: &PublishedValueArena,
        charge_work: &mut dyn FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Self, PublishedValueError> {
        let original = arena.originals();
        match original.decode_occurrences(arena, charge_work)? {
            Some(decoded) if decoded.len() == original.root_count() => Ok(Self::Decoded(decoded)),
            Some(_) => Err(PublishedValueError::Invalid(
                "original occurrence slot count",
            )),
            None => Ok(Self::Synthetic),
        }
    }
}

/// A first-encounter number in one receipt-local resolver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SealedOccurrenceOrdinal(u32);

impl SealedOccurrenceOrdinal {
    pub fn ordinal(self) -> u32 {
        self.0
    }
}

/// A complete lookup of ordered frozen keys in one resolver's committed prefix.
/// Keep the actual original owners live until the terminal transaction completes.
#[doc(hidden)]
pub struct PreparedFrozenOrdinals {
    issuance: NonZeroUsize,
    kind: FrozenProofKind,
    counts: [usize; 2],
    keys: [NonZeroUsize; SealedOccurrenceResolver::MAX_FROZEN_BATCH],
    hits: [Option<SealedOccurrenceOrdinal>; SealedOccurrenceResolver::MAX_FROZEN_BATCH],
    len: usize,
}

impl PreparedFrozenOrdinals {
    /// The caller prepays this storage for as long as the proof is staged.
    pub const CONTROL_BYTES: usize = std::mem::size_of::<Self>();
    /// Additional fixed controls live only during the reversible trial.
    pub const TRIAL_CONTROL_BYTES: usize = std::mem::size_of::<FrozenOrdinalTrial<'static>>()
        + std::mem::size_of::<[SealedOccurrenceOrdinal; SealedOccurrenceResolver::MAX_FROZEN_BATCH]>(
        );
}

#[derive(PartialEq, Eq)]
enum FrozenProofKind {
    Primary,
    IndexedPrimary,
    IndexedCompanion,
}

/// A paid index of the exact immutable base and suffix issued with a primary.
#[doc(hidden)]
pub struct PreparedFrozenPrefixIndex {
    issuance: NonZeroUsize,
    counts: [usize; 2],
    // Word zero is the small primary candidate mask; word one is the head.
    buckets: [[u16; 2]; FROZEN_BATCH_BUCKETS],
    links: Vec<u16>,
}

impl PreparedFrozenPrefixIndex {
    /// Physical row links and both co-live inline forms during construction.
    #[doc(hidden)]
    pub fn reserved_bytes(&self) -> usize {
        self.links.capacity() * std::mem::size_of::<u16>() + 2 * std::mem::size_of::<Self>()
    }
}

struct FrozenOrdinalTrial<'a> {
    tail: &'a mut TerminalOrdinals,
    checkpoint: usize,
}

impl Drop for FrozenOrdinalTrial<'_> {
    fn drop(&mut self) {
        self.tail.truncate(self.checkpoint);
    }
}

/// One source writer borrows the resolver and its reversible cleanup reserve.
/// Failed frames keep the reserve charged and remove only their own ordinals.
#[doc(hidden)]
pub struct SourceFrozenOrdinalFrame<'a> {
    resolver: &'a mut SealedOccurrenceResolver,
    checkpoint: u32,
    sibling_checkpoint: u32,
}

impl SourceFrozenOrdinalFrame<'_> {
    const TERMINAL: u32 = 1 << 31;
    const COMMITTED: u32 = u32::MAX;

    pub fn checkpoint(&self) -> usize {
        (self.checkpoint & !Self::TERMINAL) as usize
    }

    pub fn sibling_checkpoint(&self) -> usize {
        self.sibling_checkpoint as usize
    }

    pub fn remaining_work(&self) -> usize {
        self.resolver.remaining_work()
    }

    pub fn charge_work(&mut self, work: usize) -> Result<(), PublishedValueError> {
        self.resolver.charge_terminal_work(work)
    }

    pub fn identify(
        &mut self,
        value: &PublishedValueRef,
    ) -> (Result<Option<SealedOccurrenceOrdinal>, PublishedValueError>, [usize; 3]) {
        if self.checkpoint & Self::TERMINAL != 0 {
            self.resolver.identify_with_terminal_work(value)
        } else {
            (self.resolver.identify(value), [0; 3])
        }
    }

    /// Source retries frequently revisit the same terminal originals.
    /// A hit in the reversible table needs no search of the sealed suffix.
    #[doc(hidden)]
    pub fn identify_prefer_terminal(
        &mut self,
        value: &PublishedValueRef,
    ) -> (
        Result<Option<SealedOccurrenceOrdinal>, PublishedValueError>,
        [usize; 3],
    ) {
        if self.checkpoint & Self::TERMINAL == 0 {
            return self.identify(value);
        }
        self.resolver.identify_metered::<true>(value)
    }

    pub fn reserve_sibling<K: Eq + std::hash::Hash, V>(
        &mut self,
        count: usize,
    ) -> Result<SmallMap<K, V>, PublishedValueError> {
        self.resolver.reserve_sibling_index(count)
    }

    pub fn append_sibling<K: Eq + std::hash::Hash>(
        &mut self,
        index: &mut SmallMap<K, ()>,
        key: K,
    ) -> Result<usize, PublishedValueError> {
        self.resolver.append_sibling_ordinal(index, key)
    }

    /// The caller has committed the complete writer frame. Existing terminal
    /// rows imply a full, immutable base and suffix. A new prefix row never
    /// contributes to the reversible reserve returned here.
    pub fn commit(mut self) -> usize {
        let [base, suffix, tail] = self.resolver.committed_frozen_counts();
        let prior_tail = self.checkpoint().saturating_sub(base + suffix);
        let returned = if self.checkpoint & Self::TERMINAL != 0 {
            tail - prior_tail
        } else {
            0
        };
        self.resolver.remaining_work += returned;
        self.checkpoint = Self::COMMITTED;
        returned
    }
}

impl Drop for SourceFrozenOrdinalFrame<'_> {
    fn drop(&mut self) {
        if self.checkpoint != Self::COMMITTED {
            let checkpoint = self.checkpoint();
            self.resolver.discard_ordinals_after(checkpoint);
        }
    }
}

const _: () = assert!(RETAINED_FACT_LIMIT < SourceFrozenOrdinalFrame::TERMINAL as usize);

/// Resolves frozen alias identity independently from descriptor body proof.
/// Keep one instance for all covered roots of an accepted command receipt.
/// Only first-encounter ordinals leave this table.
pub struct SealedOccurrenceResolver {
    arenas: SmallMap<PublishedArenaIdentity, OccurrenceSlots>,
    ordinals: SmallMap<NonZeroUsize, ()>,
    ordinal_suffix: Option<SmallMap<NonZeroUsize, ()>>,
    terminal_ordinals: Option<TerminalOrdinals>,
    suffix_limit: usize,
    suffix_growth: Option<NonZeroUsize>,
    prepared_frozen_prefix: Option<NonZeroUsize>,
    slots: usize,
    arena_limit: usize,
    ordinal_limit: usize,
    remaining_work: usize,
    remaining_bytes: usize,
}

fn spend_receipt_work(remaining: &mut usize, work: usize) -> Result<(), PublishedValueError> {
    *remaining = remaining
        .checked_sub(work)
        .ok_or(PublishedValueError::Limit(
            "receipt original occurrence work",
        ))?;
    Ok(())
}

type ClosedArenaGuard = (PublishedArenaIdentity, OccurrenceSlots);

/// A closed witness knows a descriptor ceiling but discovers its exact arenas
/// during traversal. Keep their owners and original cursors in encounter order.
pub(in crate::published_value) struct ClosedWitnessOccurrences {
    resolver: SealedOccurrenceResolver,
    guards: Vec<ClosedArenaGuard>,
}

impl ClosedWitnessOccurrences {
    pub(in crate::published_value) fn ordinal_index_quote(
        entries: usize,
    ) -> Option<(usize, usize)> {
        SmallMap::<NonZeroUsize, ()>::fresh_reservation_quote(entries)
    }

    pub(in crate::published_value) fn new(
        entries: usize,
        work: usize,
        bytes: usize,
    ) -> Result<Self, PublishedValueError> {
        let mut resolver =
            SealedOccurrenceResolver::with_reserved_ordinal_frontier(0, entries, work, bytes)?;
        resolver.arena_limit = entries;
        resolver.ordinal_limit = entries;
        Ok(Self { resolver, guards: Vec::new() })
    }

    pub(in crate::published_value) fn identify(
        &mut self,
        value: &PublishedValueRef,
        work: usize,
        bytes: usize,
    ) -> (
        Result<Option<SealedOccurrenceOrdinal>, PublishedValueError>,
        [usize; 2],
    ) {
        let resolver = &mut self.resolver;
        resolver.remaining_work = resolver.remaining_work.min(work);
        resolver.remaining_bytes = resolver.remaining_bytes.min(bytes);
        let (work, bytes) = (resolver.remaining_work, resolver.remaining_bytes);
        let result = resolver
            .frozen_key(value, Some(&mut self.guards))
            .and_then(|key| key.map(|key| resolver.frozen_ordinal(key)).transpose());
        (
            result,
            [work - resolver.remaining_work, bytes - resolver.remaining_bytes],
        )
    }

    fn slot<'a>(
        guards: &'a mut Vec<ClosedArenaGuard>,
        identity: PublishedArenaIdentity,
        limit: usize,
        work: &mut usize,
        bytes: &mut usize,
    ) -> Result<&'a mut OccurrenceSlots, PublishedValueError> {
        const BYTES: PublishedValueError =
            PublishedValueError::Limit("receipt original occurrence bytes");
        let mut hit = None;
        for (index, (candidate, _)) in guards.iter().enumerate() {
            spend_receipt_work(work, 1)?;
            if candidate == &identity {
                hit = Some(index);
                break;
            }
        }
        if let Some(index) = hit {
            return Ok(&mut guards[index].1);
        }
        let len = guards.len();
        if len == limit {
            return Err(PublishedValueError::Limit("receipt original occurrence arenas"));
        }
        if len == guards.capacity() {
            let capacity = len.checked_mul(2).ok_or(BYTES)?.max(1).min(limit);
            let peak = capacity.checked_mul(std::mem::size_of::<ClosedArenaGuard>()).ok_or(BYTES)?;
            if peak > *bytes {
                return Err(BYTES);
            }
            // Both old and new backing may coexist during reservation.
            // Move the exact existing owners, then install one guard.
            spend_receipt_work(work, len + 1)?;
            let mut replacement = Vec::new();
            replacement.try_reserve_exact(capacity).map_err(|_| BYTES)?;
            if replacement.capacity() != capacity {
                return Err(BYTES);
            }
            replacement.append(guards);
            *guards = replacement;
            *bytes -= peak - len * std::mem::size_of::<ClosedArenaGuard>();
        } else {
            spend_receipt_work(work, 1)?;
        }
        guards.push((identity, OccurrenceSlots::Anchors));
        Ok(&mut guards[len].1)
    }
}

/// An immutable borrow of the existing resolved arena map. The last
/// successful arena index is usable only after exact arena identity validation.
/// No new original cursor, allocation or ordinal is admitted.
#[doc(hidden)]
pub struct BorrowedFrozenKeyLookup<'a> {
    resolver: &'a SealedOccurrenceResolver,
    last: Option<NonZeroUsize>,
}

impl BorrowedFrozenKeyLookup<'_> {
    pub const CONTROL_BYTES: usize = std::mem::size_of::<Self>();

    pub fn resolved_frozen_key_with_work(
        &mut self,
        value: &PublishedValueRef,
        work: &mut usize,
    ) -> Result<Option<NonZeroUsize>, PublishedValueError> {
        self.resolver.resolved_frozen_key_cached(
            value, Some(&mut self.last), &mut |amount| spend_receipt_work(work, amount),
        )
    }
}

impl SealedOccurrenceResolver {
    pub const MAX_FROZEN_BATCH: usize = u16::BITS as usize;

    const FROZEN_BATCH_SCRATCH: usize = std::mem::size_of::<[u16; FROZEN_BATCH_BUCKETS]>()
        + std::mem::size_of::<[Option<SealedOccurrenceOrdinal>; Self::MAX_FROZEN_BATCH]>();

    /// Current committed counts in the base, suffix and reversible table.
    fn committed_frozen_counts(&self) -> [usize; 3] {
        [
            self.ordinals.len(),
            self.ordinal_suffix.as_ref().map_or(0, SmallMap::len),
            self.terminal_ordinals
                .as_ref()
                .map_or(0, TerminalOrdinals::len),
        ]
    }

    fn scan_frozen_prefix<const WORDS: usize>(
        &self,
        keys: &[NonZeroUsize],
        work: &mut usize,
        buckets: &mut [[u16; WORDS]; FROZEN_BATCH_BUCKETS],
        mut links: Option<&mut Vec<u16>>,
    ) -> Result<[Option<SealedOccurrenceOrdinal>; Self::MAX_FROZEN_BATCH], PublishedValueError> {
        let [base, suffix, _] = self.committed_frozen_counts();
        spend_receipt_work(work, FROZEN_BATCH_BUCKETS + keys.len() + base + suffix)?;
        let mut result = [None; Self::MAX_FROZEN_BATCH];
        for (index, &key) in keys.iter().enumerate() {
            buckets[frozen_batch_bucket(Hashed::new(key).hash())][0] |= 1 << index;
        }
        let tables = std::iter::once((&self.ordinals, 0)).chain(
            self.ordinal_suffix.iter().map(|rows| (rows, self.ordinal_limit)),
        );
        for (rows, start) in tables {
            for (index, (key, _)) in rows.iter_hashed().enumerate() {
                let bucket = &mut buckets[frozen_batch_bucket(key.hash())];
                let mut candidates = bucket[0];
                if let Some(links) = &mut links {
                    // The same charged row visit writes one consecutive link
                    // and its head. The reservation needs no zeroed row pass.
                    let head = bucket.get_mut(1).ok_or(PublishedValueError::Invalid(
                        "receipt frozen prefix head storage",
                    ))?;
                    links.push(*head);
                    *head = links.len() as u16;
                }
                while candidates != 0 {
                    spend_receipt_work(work, 1)?;
                    let candidate = candidates.trailing_zeros() as usize;
                    candidates &= candidates - 1;
                    if *key.key() == &keys[candidate]
                        && result[candidate]
                            .replace(SealedOccurrenceOrdinal((start + index) as u32))
                            .is_some()
                    {
                        return Err(PublishedValueError::Invalid("duplicate receipt frozen batch key"));
                    }
                }
            }
        }
        Ok(result)
    }

    /// Resolve the complete paid base and suffix before Source opens the tail.
    fn probe_committed_frozen_prefix(
        &self,
        keys: &[NonZeroUsize],
        work: &mut usize,
    ) -> Result<[Option<SealedOccurrenceOrdinal>; Self::MAX_FROZEN_BATCH], PublishedValueError> {
        if keys.len() > Self::MAX_FROZEN_BATCH {
            return Err(PublishedValueError::Limit("receipt frozen batch keys"));
        }
        if Self::FROZEN_BATCH_SCRATCH > self.remaining_bytes {
            return Err(PublishedValueError::Limit("receipt frozen batch scratch"));
        }
        let mut buckets = [[0u16; 1]; FROZEN_BATCH_BUCKETS];
        self.scan_frozen_prefix(keys, work, &mut buckets, None)
    }

    /// Pay for a complete ordered prefix lookup before opening the terminal tail.
    /// Only the newest proof issued by this resolver can enter its terminal trial.
    #[doc(hidden)]
    pub fn prepare_frozen_ordinals(
        &mut self,
        keys: &[NonZeroUsize],
        work: &mut usize,
    ) -> Result<PreparedFrozenOrdinals, PublishedValueError> {
        let [base, suffix, terminal] = self.committed_frozen_counts();
        if base != self.ordinal_limit || terminal != 0 || keys.is_empty() {
            return Err(PublishedValueError::Invalid("receipt frozen prefix shape"));
        }
        let hits = self.probe_committed_frozen_prefix(keys, work)?;
        let issuance = issue_frozen_prefix_proof(work)?;
        let mut owned_keys = [keys[0]; Self::MAX_FROZEN_BATCH];
        owned_keys[..keys.len()].copy_from_slice(keys);
        self.prepared_frozen_prefix = frozen_prefix_phase(issuance, FROZEN_PRIMARY);
        Ok(PreparedFrozenOrdinals {
            issuance,
            kind: FrozenProofKind::Primary,
            counts: [base, suffix],
            keys: owned_keys,
            hits,
            len: keys.len(),
        })
    }

    /// Size of the retained index; the caller pays it outside Source's bank.
    #[doc(hidden)]
    pub fn prepared_frozen_prefix_index_bytes(&self) -> Option<usize> {
        let [base, suffix, terminal] = self.committed_frozen_counts();
        let rows = base.checked_add(suffix)?;
        if base != self.ordinal_limit || terminal != 0 || rows > u16::MAX as usize {
            return None;
        }
        rows.checked_mul(std::mem::size_of::<u16>())?
            .checked_add(2 * std::mem::size_of::<PreparedFrozenPrefixIndex>())
    }

    /// Issue the primary and construct its reusable exact prefix index in the
    /// same paid ordered scan. Admission refusal falls back to the ordinary scan.
    #[doc(hidden)]
    pub fn prepare_indexed_frozen_primary(
        &mut self,
        keys: &[NonZeroUsize],
        work: &mut usize,
        index_bytes: usize,
    ) -> Result<(PreparedFrozenOrdinals, Option<PreparedFrozenPrefixIndex>), PublishedValueError> {
        if !(1..=Self::MAX_FROZEN_BATCH).contains(&keys.len())
            || Self::FROZEN_BATCH_SCRATCH > self.remaining_bytes
            || !self.prepared_frozen_prefix_index_bytes().is_some_and(|size| size <= index_bytes)
        {
            return self.prepare_frozen_ordinals(keys, work).map(|proof| (proof, None));
        }
        let [base, suffix, _] = self.committed_frozen_counts();
        let count = base + suffix;
        let mut links = Vec::new();
        if links.try_reserve_exact(count).is_err() || links.capacity() != count {
            return self.prepare_frozen_ordinals(keys, work).map(|proof| (proof, None));
        }
        let mut buckets = [[0u16; 2]; FROZEN_BATCH_BUCKETS];
        let hits = self.scan_frozen_prefix(keys, work, &mut buckets, Some(&mut links))?;
        let issuance = issue_frozen_prefix_proof(work)?;
        let counts = [base, suffix];
        let mut owned_keys = [keys[0]; Self::MAX_FROZEN_BATCH];
        owned_keys[..keys.len()].copy_from_slice(keys);
        self.prepared_frozen_prefix = frozen_prefix_phase(issuance, FROZEN_PAIRED);
        let proof = PreparedFrozenOrdinals {
            issuance, kind: FrozenProofKind::IndexedPrimary, counts, keys: owned_keys, hits, len: keys.len(),
        };
        Ok((proof, Some(PreparedFrozenPrefixIndex { issuance, counts, buckets, links })))
    }

    /// Issue one row after the indexed primary has committed. Consume it
    /// before requesting another row from the same reserved prefix.
    #[doc(hidden)]
    pub fn prepare_indexed_frozen_companion(
        &mut self,
        prefix: &PreparedFrozenPrefixIndex,
        keys: &[NonZeroUsize],
        work: &mut usize,
    ) -> Result<PreparedFrozenOrdinals, PublishedValueError> {
        const INVALID: PublishedValueError =
            PublishedValueError::Invalid("receipt indexed frozen companion prefix");
        let [base, suffix, _] = self.committed_frozen_counts();
        if self.prepared_frozen_prefix != frozen_prefix_phase(prefix.issuance, FROZEN_PRIMARY_ACCEPTED)
            || [base, suffix] != prefix.counts
            || !((1..=Self::MAX_FROZEN_BATCH).contains(&keys.len()))
        {
            return Err(INVALID);
        }
        let mut hits = [None; Self::MAX_FROZEN_BATCH];
        for (&key, result) in keys.iter().zip(&mut hits) {
            *result = self.find_owned_frozen_prefix(prefix, key, &mut |amount| spend_receipt_work(work, amount))?;
        }
        let mut owned_keys = [keys[0]; Self::MAX_FROZEN_BATCH];
        owned_keys[..keys.len()].copy_from_slice(keys);
        self.prepared_frozen_prefix = frozen_prefix_phase(prefix.issuance, FROZEN_INDEXED_COMPANION);
        Ok(PreparedFrozenOrdinals {
            issuance: prefix.issuance,
            counts: prefix.counts,
            kind: FrozenProofKind::IndexedCompanion,
            keys: owned_keys,
            hits,
            len: keys.len(),
        })
    }

    fn find_owned_frozen_prefix(
        &self,
        prefix: &PreparedFrozenPrefixIndex,
        key: NonZeroUsize,
        charge: &mut impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<SealedOccurrenceOrdinal>, PublishedValueError> {
        const INVALID: PublishedValueError =
            PublishedValueError::Invalid("receipt owned frozen prefix row");
        charge(1)?;
        let hash = Hashed::new(key).hash();
        let mut head = prefix.buckets[frozen_batch_bucket(hash)][1];
        let [base, _] = prefix.counts;
        while let Some(row) = head.checked_sub(1).map(usize::from) {
            charge(1)?;
            let (entry, ordinal) = if row < base {
                (self.ordinals.get_index(row), row)
            } else {
                let local = row - base;
                (self.ordinal_suffix.as_ref().and_then(|rows| rows.get_index(local)), self.ordinal_limit + local)
            };
            if *entry.ok_or(INVALID)?.0 == key {
                return Ok(Some(SealedOccurrenceOrdinal(ordinal as u32)));
            }
            head = *prefix.links.get(row).ok_or(INVALID)?;
        }
        Ok(None)
    }

    /// Upper bound on trial work after Source has used its existing work loan.
    #[doc(hidden)]
    pub fn primary_frozen_trial_reserve(keys: usize, source_work: usize) -> usize {
        // Each Source append to the terminal table charges the suffix lookup,
        // at least one probe group, and the two-unit insertion.
        let occupied = (source_work / 4).min(TerminalOrdinals::MAX_CAPACITY);
        keys.saturating_mul(4 + TerminalOrdinals::lookup_work_upper_bound(occupied + keys))
    }

    /// Resolve the same ordered keys and append new ordinals in the paid tail.
    /// Prefix hits keep their IDs. Every other key is looked up on the current
    /// tail, including Source rows and earlier occurrences in this trial.
    /// The caller must publish provisionally until `commit` returns success.
    #[doc(hidden)]
    pub fn with_prepared_frozen_ordinal_trial<T, E>(
        &mut self,
        proof: PreparedFrozenOrdinals,
        keys: &[NonZeroUsize],
        work: &mut usize,
        commit: impl FnOnce(&[SealedOccurrenceOrdinal]) -> Result<T, E>,
    ) -> Result<Result<T, E>, PublishedValueError> {
        const INVALID: PublishedValueError =
            PublishedValueError::Invalid("receipt frozen prefix changed");
        const FULL: PublishedValueError =
            PublishedValueError::Limit("receipt original occurrence entries");
        let [base, suffix, _] = self.committed_frozen_counts();
        let phase = match proof.kind {
            FrozenProofKind::Primary => FROZEN_PRIMARY,
            FrozenProofKind::IndexedPrimary => FROZEN_PAIRED,
            FrozenProofKind::IndexedCompanion => FROZEN_INDEXED_COMPANION,
        };
        if self.prepared_frozen_prefix != frozen_prefix_phase(proof.issuance, phase)
            || [base, suffix] != proof.counts
            || base != self.ordinal_limit
            || suffix != self.suffix_limit
            || keys.len() != proof.len
        {
            return Err(INVALID);
        }
        if proof.kind == FrozenProofKind::IndexedCompanion {
            self.prepared_frozen_prefix =
                frozen_prefix_phase(proof.issuance, FROZEN_PRIMARY_ACCEPTED);
        }
        spend_receipt_work(work, keys.len())?;
        if keys != &proof.keys[..proof.len] {
            return Err(INVALID);
        }
        let tail = self.terminal_ordinals.as_mut().ok_or(FULL)?;
        if proof.kind != FrozenProofKind::IndexedCompanion {
            self.prepared_frozen_prefix = None;
        }
        let checkpoint = tail.len();
        let mut trial = FrozenOrdinalTrial { tail, checkpoint };
        let mut result = [SealedOccurrenceOrdinal(0); Self::MAX_FROZEN_BATCH];
        for ((&key, prior), assigned) in keys.iter().zip(proof.hits).zip(&mut result) {
            spend_receipt_work(work, 1)?;
            *assigned = if let Some(prior) = prior {
                prior
            } else {
                let index = match trial
                    .tail
                    .entry(Hashed::new(key), || spend_receipt_work(work, 1))?
                {
                    TerminalEntry::Found(index) => index,
                    TerminalEntry::Vacant(entry) => {
                        entry.insert(|| spend_receipt_work(work, 2))?.ok_or(FULL)?
                    }
                };
                SealedOccurrenceOrdinal((base + suffix + index) as u32)
            };
        }
        let outcome = commit(&result[..keys.len()]);
        if outcome.is_ok() {
            trial.checkpoint = trial.tail.len();
            if proof.kind == FrozenProofKind::IndexedPrimary {
                self.prepared_frozen_prefix =
                    frozen_prefix_phase(proof.issuance, FROZEN_PRIMARY_ACCEPTED);
            }
        }
        Ok(outcome)
    }

    // Allowed ordinal maxima are bounded by RETAINED_FACT_LIMIT.
    const SPENT_SUFFIX_GROWTH: NonZeroUsize = NonZeroUsize::MAX;

    /// Inline growth control. Callers with an aggregate scratch cap account
    /// for this independently of the resolver's index and decoder byte limit.
    #[doc(hidden)]
    pub const SUFFIX_GROWTH_CONTROL_BYTES: usize =
        std::mem::size_of::<Option<NonZeroUsize>>();

    /// Inline control held with the original occurrence resolver.
    #[doc(hidden)]
    pub const PREPARED_FROZEN_PREFIX_CONTROL_BYTES: usize =
        std::mem::size_of::<Option<NonZeroUsize>>();

    #[doc(hidden)]
    pub const TERMINAL_ORDINAL_CONTROL_BYTES: usize =
        std::mem::size_of::<Option<TerminalOrdinals>>();

    /// `entries` bounds both the guarded arenas and distinct frozen identities.
    /// `work` covers lookup, slot initialization, and original decoder visits.
    /// `bytes` covers both fixed indexes and overlapping decode storage.
    pub fn new(entries: usize, work: usize, bytes: usize) -> Result<Self, PublishedValueError> {
        Self::with_reserved_ordinal_frontier(entries, entries, work, bytes)
    }

    /// Prepay a later phase's ordinal capacity while keeping the initial
    /// ordinal limit equal to the number of allowed arena guards.
    #[doc(hidden)]
    pub fn with_reserved_ordinal_frontier(
        arenas: usize,
        ordinals: usize,
        work: usize,
        bytes: usize,
    ) -> Result<Self, PublishedValueError> {
        if arenas > ordinals || ordinals > RETAINED_FACT_LIMIT {
            return Err(PublishedValueError::Limit(
                "receipt original occurrence entries",
            ));
        }
        let remaining_bytes =
            SmallMap::<PublishedArenaIdentity, OccurrenceSlots>::storage_bytes_for_capacity(
                arenas,
            )
            .zip(SmallMap::<NonZeroUsize, ()>::storage_bytes_for_capacity(
                ordinals,
            ))
            .and_then(|(arenas, ordinals)| arenas.checked_add(ordinals))
            .and_then(|bytes_used| bytes.checked_sub(bytes_used))
            .ok_or(PublishedValueError::Limit(
                "receipt original occurrence bytes",
            ))?;
        Ok(Self {
            arenas: SmallMap::with_capacity(arenas),
            ordinals: SmallMap::with_capacity(ordinals),
            ordinal_suffix: None,
            terminal_ordinals: None,
            suffix_limit: 0,
            suffix_growth: None,
            prepared_frozen_prefix: None,
            slots: 0,
            arena_limit: arenas,
            ordinal_limit: arenas,
            remaining_work: work,
            remaining_bytes,
        })
    }

    /// Open the prepaid suffix without moving any committed frozen ordinals.
    #[doc(hidden)]
    pub fn open_reserved_ordinal_frontier(&mut self) {
        self.ordinal_limit = self.ordinals.capacity();
    }

    /// Open only the named prefix of the prepaid ordinal storage.
    #[doc(hidden)]
    pub fn open_reserved_ordinal_prefix(
        &mut self,
        limit: usize,
    ) -> Result<(), PublishedValueError> {
        if !(self.ordinal_limit..=self.ordinals.capacity()).contains(&limit) {
            return Err(PublishedValueError::Invalid("receipt original occurrence frontier"));
        }
        self.ordinal_limit = limit;
        Ok(())
    }

    /// Permit optional late ordinals after the existing physical frontier.
    /// Allocation and initialization are charged only when that frontier fills.
    #[doc(hidden)]
    pub fn allow_late_ordinal_suffix(&mut self, entries: usize) -> Result<(), PublishedValueError> {
        if self.ordinal_limit != self.ordinals.capacity()
            || self.suffix_limit != 0
            || self.ordinal_limit.checked_add(entries).is_none_or(|total| total > RETAINED_FACT_LIMIT)
        {
            return Err(PublishedValueError::Invalid("receipt original occurrence frontier"));
        }
        self.suffix_limit = entries;
        Ok(())
    }

    /// Permit one attempt to grow the ordinal suffix within its existing index.
    /// The prior frontier stays in use until a distinct ordinal exhausts it.
    #[doc(hidden)]
    pub fn allow_late_ordinal_suffix_growth(
        &mut self,
        maximum: usize,
    ) -> Result<(), PublishedValueError> {
        let invalid = || PublishedValueError::Invalid("receipt original occurrence frontier");
        let maximum = NonZeroUsize::new(maximum).ok_or_else(invalid)?;
        if self.suffix_limit == 0
            || self.suffix_growth.is_some()
            || maximum.get() <= self.suffix_limit
            || self.ordinal_limit.checked_add(maximum.get()).is_none_or(|total| total > RETAINED_FACT_LIMIT)
        {
            return Err(invalid());
        }
        self.suffix_growth = Some(maximum);
        Ok(())
    }

    /// Open source-only ordinal capacity after all narrower consumers retire.
    /// The caller transfers scratch and unused work previously excluded from this bank.
    /// Earlier entries retain their insertion positions and alias identities.
    #[doc(hidden)]
    pub fn extend_final_ordinals(
        &mut self,
        maximum: usize,
        retired_scratch: usize,
        retired_work: usize,
    ) -> Result<(), PublishedValueError> {
        const INVALID: PublishedValueError =
            PublishedValueError::Invalid("receipt terminal original frontier");
        if maximum > RETAINED_FACT_LIMIT
            || maximum <= self.ordinal_limit
            || self.suffix_limit == 0
            || self.terminal_ordinals.is_some()
        {
            return Err(INVALID);
        }
        let remaining_bytes = self.remaining_bytes.checked_add(retired_scratch).ok_or(INVALID)?;
        self.remaining_work = self.remaining_work.checked_add(retired_work).ok_or(INVALID)?;
        self.remaining_bytes = remaining_bytes;
        let maximum = maximum - self.ordinal_limit;
        // Retain proof work even if admission chooses the largest affordable
        // allocation. Rebuilding committed entries would spend the fresh
        // index's increasing probe allowance again.
        let setup_work = self.remaining_work / 2;
        if let Some(suffix) = &mut self.ordinal_suffix
            && suffix.len() <= setup_work
        {
            let added = suffix.try_grow_reserved_ordered_rows(
                maximum,
                self.remaining_bytes,
                |work| spend_receipt_work(&mut self.remaining_work, work),
            ).map_err(|error| match error {
                BoundedMapError::Operation(error) => error,
                _ => PublishedValueError::Limit("receipt original occurrence bytes"),
            })?;
            if let Some(added) = added {
                self.remaining_bytes -= added;
                self.suffix_limit = suffix.capacity();
                return Ok(());
            }
        }

        // Keep the populated SmallMap as a read-only prefix for terminal
        // frames. Even spare ordered rows can require rebuilding its index
        // after earlier frame rollbacks. Keep the lazy suffix unchanged when
        // no keys have been admitted there.
        let prior_limit = self
            .ordinal_suffix
            .as_ref()
            .filter(|suffix| !suffix.is_empty())
            .map_or(self.suffix_limit, SmallMap::len);
        let Some(maximum) = maximum.checked_sub(prior_limit).filter(|&count| count != 0) else {
            return Ok(());
        };
        let (prior_work, prior_bytes) = if self.ordinal_suffix.is_none() {
            SmallMap::<NonZeroUsize, ()>::fresh_reservation_quote(self.suffix_limit)
                .ok_or(INVALID)?
        } else {
            (0, 0)
        };
        let Some(bytes) = self.remaining_bytes.checked_sub(prior_bytes) else {
            return Ok(());
        };
        let maximum = maximum.min(TerminalOrdinals::MAX_CAPACITY);
        let geometry_work = TerminalOrdinals::geometry_count(maximum).ok_or(INVALID)?;
        let Some(init_work) = setup_work
            .saturating_sub(prior_work)
            .checked_sub(geometry_work)
        else {
            return Ok(());
        };
        spend_receipt_work(&mut self.remaining_work, geometry_work)?;
        let capacity = TerminalOrdinals::useful_capacity(
            maximum,
            bytes,
            self.remaining_work.saturating_sub(prior_work),
            init_work,
            MIN_SOURCE_ORDINAL_WORK,
        )
        .ok_or(INVALID)?;
        if capacity != 0 {
            let (init, retained) = TerminalOrdinals::quote(capacity).ok_or(INVALID)?;
            spend_receipt_work(&mut self.remaining_work, init)?;
            self.terminal_ordinals = Some(TerminalOrdinals::try_new(capacity).ok_or(
                PublishedValueError::Limit("receipt original occurrence bytes"),
            )?);
            self.remaining_bytes -= retained;
            // The physical allocation stays charged. Only the unassigned
            // ordinal range changes, after the reversible table is ready.
            self.suffix_limit = prior_limit;
            self.suffix_growth = Some(Self::SPENT_SUFFIX_GROWTH);
        }
        Ok(())
    }

    #[doc(hidden)]
    pub fn terminal_frontier(&self) -> [usize; 4] {
        [
            self.ordinal_checkpoint(),
            self.ordinal_limit + self.suffix_limit
                + self.terminal_ordinals.as_ref().map_or(0, TerminalOrdinals::capacity),
            self.remaining_work,
            self.remaining_bytes,
        ]
    }

    #[doc(hidden)]
    pub fn charge_terminal_work(&mut self, work: usize) -> Result<(), PublishedValueError> {
        spend_receipt_work(&mut self.remaining_work, work)
    }

    /// Allocate a sibling ordinal index from the same retained proof bank.
    /// The caller keeps that index within this resolver's receipt lifetime.
    #[doc(hidden)]
    pub fn reserve_sibling_index<K: Eq + std::hash::Hash, V>(
        &mut self,
        entries: usize,
    ) -> Result<SmallMap<K, V>, PublishedValueError> {
        let mut debit = 0;
        let index = SmallMap::try_with_capacity_bounded(entries, &mut |work, bytes| {
            if bytes > self.remaining_bytes {
                return Err(PublishedValueError::Limit("receipt original occurrence bytes"));
            }
            spend_receipt_work(&mut self.remaining_work, work)?;
            debit = bytes;
            Ok(())
        })
        .map_err(|error| match error {
            BoundedMapError::Operation(error) => error,
            _ => PublishedValueError::Limit("receipt original occurrence bytes"),
        })?;
        self.remaining_bytes -= debit;
        Ok(index)
    }

    /// Append a known-absent key without growing its prepaid sibling index.
    #[doc(hidden)]
    pub fn append_sibling_ordinal<K: Eq + std::hash::Hash>(
        &mut self,
        index: &mut SmallMap<K, ()>,
        key: K,
    ) -> Result<usize, PublishedValueError> {
        Self::append_ordinal(index, Hashed::new(key), &mut self.remaining_work)
    }

    #[doc(hidden)]
    pub fn remaining_work(&self) -> usize {
        self.remaining_work
    }

    /// Work and retained bytes for the two equal-sized indexes in `new`.
    #[doc(hidden)]
    pub fn initial_index_quote(entries: usize) -> Option<(usize, usize)> {
        let (arena_work, arena_bytes) =
            SmallMap::<PublishedArenaIdentity, OccurrenceSlots>::fresh_reservation_quote(entries)?;
        let (ordinal_work, ordinal_bytes) =
            SmallMap::<NonZeroUsize, ()>::fresh_reservation_quote(entries)?;
        Some((
            arena_work.checked_add(ordinal_work)?,
            arena_bytes.checked_add(ordinal_bytes)?,
        ))
    }

    /// Mark the append-only ordinal table before an optional receipt frame.
    #[doc(hidden)]
    pub fn ordinal_checkpoint(&self) -> usize {
        self.ordinals.len() + self.ordinal_suffix.as_ref().map_or(0, SmallMap::len)
            + self.terminal_ordinals.as_ref().map_or(0, TerminalOrdinals::len)
    }

    /// Discard uncommitted ordinals. Decoded arena proofs remain cached and
    /// all work already spent on validating them stays charged.
    #[doc(hidden)]
    pub fn discard_ordinals_after(&mut self, checkpoint: usize) {
        let prefix = self.ordinals.len() + self.ordinal_suffix.as_ref().map_or(0, SmallMap::len);
        if checkpoint < prefix {
            // Count equality cannot distinguish rollback and refill.
            self.prepared_frozen_prefix = None;
        }
        if let Some(terminal) = &mut self.terminal_ordinals {
            terminal.truncate(checkpoint.saturating_sub(prefix));
        }
        if let Some(suffix) = &mut self.ordinal_suffix {
            let keep = checkpoint.saturating_sub(self.ordinals.len());
            while suffix.len() > keep {
                let _ = suffix.pop();
            }
        }
        while self.ordinals.len() > checkpoint {
            let _ = self.ordinals.pop();
        }
    }

    /// Read an assigned frozen ordinal from an anchor or an already complete
    /// proof for this exact arena. The caller meters lookup work.
    #[doc(hidden)]
    pub fn existing_resolved_ordinal(
        &self,
        value: &PublishedValueRef,
    ) -> Option<SealedOccurrenceOrdinal> {
        let slot = value.original_slot()?;
        let arena = value.arena();
        let frozen = match arena.originals().anchored_occurrence(slot) {
            Some(frozen) => frozen,
            None => match self.arenas.get(&arena.identity())? {
                OccurrenceSlots::Decoded(slots) => slots.get(slot.index()).copied().flatten()?,
                OccurrenceSlots::Prefix(prefix) => prefix.resolved_omitted_occurrence(value)?,
                OccurrenceSlots::Anchors | OccurrenceSlots::Synthetic => return None,
            },
        };
        let key = Hashed::new(frozen);
        if let Some(index) = self.ordinals.get_index_of_hashed(key.as_ref()) {
            return Some(SealedOccurrenceOrdinal(index as u32));
        }
        if let Some(index) = self.ordinal_suffix.as_ref()
            .and_then(|suffix| suffix.get_index_of_hashed(key.as_ref()))
        {
            return Some(SealedOccurrenceOrdinal((self.ordinal_limit + index) as u32));
        }
        let index = self
            .terminal_ordinals.as_ref()?
            .find(key.as_ref(), || Ok::<(), std::convert::Infallible>(()))
            .expect("read-only terminal ordinal lookup")?;
        Some(SealedOccurrenceOrdinal((self.ordinal_limit + self.suffix_limit + index) as u32))
    }

    /// Look up a committed frozen ordinal using a caller-owned work balance.
    /// This path neither opens an original prefix nor assigns an ordinal.
    #[doc(hidden)]
    pub fn existing_resolved_ordinal_with_work(
        &self,
        value: &PublishedValueRef,
        mut charge: impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<SealedOccurrenceOrdinal>, PublishedValueError> {
        let Some(frozen) = self.resolved_frozen_key_with_work(value, &mut charge)? else {
            return Ok(None);
        };
        self.committed_frozen_key_with_work(frozen, &mut charge)
    }

    fn find_committed<K: Eq, V>(
        map: &SmallMap<K, V>,
        key: Hashed<&K>,
        charge: &mut impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<usize>, PublishedValueError> {
        map.find_hashed_bounded(
            key.hash(),
            |candidate| Ok(candidate == *key.key()),
            &mut |work, _bytes| charge(work),
        )
        .map_err(|error| match error {
            BoundedMapError::Operation(error) => error,
            _ => PublishedValueError::Invalid("receipt committed original map"),
        })
    }

    /// Resolve only a frozen anchor or an already completed exact arena slot.
    /// The caller keeps the borrowed value's frozen owner alive.
    #[doc(hidden)]
    pub fn resolved_frozen_key_with_work(
        &self,
        value: &PublishedValueRef,
        charge: &mut impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<NonZeroUsize>, PublishedValueError> {
        self.resolved_frozen_key_cached(value, None, charge)
    }

    /// Reuse one exact existing row while the resolver remains borrowed.
    #[doc(hidden)]
    pub fn borrow_frozen_key_lookup(&self) -> BorrowedFrozenKeyLookup<'_> {
        BorrowedFrozenKeyLookup { resolver: self, last: None }
    }

    fn resolved_frozen_key_cached(
        &self,
        value: &PublishedValueRef,
        cache: Option<&mut Option<NonZeroUsize>>,
        charge: &mut impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<NonZeroUsize>, PublishedValueError> {
        charge(1)?;
        let Some(slot) = value.original_slot() else {
            return Ok(None);
        };
        let arena = value.arena();
        let original = arena.originals();
        if let Some(frozen) = original.anchored_occurrence(slot) {
            return Ok(Some(frozen));
        }
        let identity = Hashed::new(arena.identity());
        let cached = if let Some(index) = cache.as_deref().copied().flatten() {
            charge(1)?;
            let index = index.get() - 1;
            let (candidate, slots) = self.arenas.get_index(index).ok_or(
                PublishedValueError::Invalid("receipt committed arena slot"),
            )?;
            (candidate == identity.key()).then_some((index, slots))
        } else {
            None
        };
        let (index, slots) = if let Some(cached) = cached {
            cached
        } else {
            let Some(index) = Self::find_committed(&self.arenas, identity.as_ref(), charge)? else {
                if let Some(cache) = cache {
                    *cache = None;
                }
                return Ok(None);
            };
            let (_, slots) = self.arenas.get_index(index).ok_or(
                PublishedValueError::Invalid("receipt committed arena slot"),
            )?;
            charge(1)?;
            (index, slots)
        };
        if let Some(cache) = cache {
            *cache = index.checked_add(1).and_then(NonZeroUsize::new);
        }
        let frozen = match slots {
            OccurrenceSlots::Decoded(slots) => slots.get(slot.index()).copied().flatten(),
            OccurrenceSlots::Prefix(prefix) => prefix.resolved_omitted_occurrence(value),
            OccurrenceSlots::Anchors | OccurrenceSlots::Synthetic => None,
        };
        Ok(frozen)
    }

    fn committed_frozen_key_with_work(
        &self,
        frozen: NonZeroUsize,
        charge: &mut impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<SealedOccurrenceOrdinal>, PublishedValueError> {
        let key = Hashed::new(frozen);
        if let Some(index) = Self::find_committed(&self.ordinals, key.as_ref(), charge)? {
            return Ok(Some(SealedOccurrenceOrdinal(index as u32)));
        }
        if let Some(suffix) = &self.ordinal_suffix
            && let Some(index) = Self::find_committed(suffix, key.as_ref(), charge)?
        {
            return Ok(Some(SealedOccurrenceOrdinal(
                (self.ordinal_limit + index) as u32,
            )));
        }
        self.committed_terminal_frozen_key_with_work(key.as_ref(), charge)
    }

    fn committed_terminal_frozen_key_with_work(
        &self,
        key: Hashed<&NonZeroUsize>,
        charge: &mut impl FnMut(usize) -> Result<(), PublishedValueError>,
    ) -> Result<Option<SealedOccurrenceOrdinal>, PublishedValueError> {
        let Some(terminal) = &self.terminal_ordinals else {
            return Ok(None);
        };
        let index = terminal.find(key, || charge(1))?;
        Ok(index.map(|index| {
            SealedOccurrenceOrdinal((self.ordinal_limit + self.suffix_limit + index) as u32)
        }))
    }

    /// An absent result indicates that no frozen occurrence is proved by this binding.
    /// A shared ordinal does not admit or equate the stored descriptions.
    pub fn identify(
        &mut self,
        value: &PublishedValueRef,
    ) -> Result<Option<SealedOccurrenceOrdinal>, PublishedValueError> {
        self.frozen_key(value, None)?
            .map(|key| self.frozen_ordinal(key))
            .transpose()
    }

    /// Borrow the same frozen resolver until one Source supplement settles.
    #[doc(hidden)]
    pub fn open_source_ordinal_frame(
        &mut self,
        sibling_checkpoint: u32,
        terminal: bool,
    ) -> SourceFrozenOrdinalFrame<'_> {
        let checkpoint = self.ordinal_checkpoint() as u32
            | if terminal { SourceFrozenOrdinalFrame::TERMINAL } else { 0 };
        SourceFrozenOrdinalFrame { resolver: self, checkpoint, sibling_checkpoint }
    }

    /// Resolve once and report charged slot and ordinal work alongside the
    /// number of terminal index buckets actually inspected.
    #[doc(hidden)]
    pub fn identify_with_terminal_work(
        &mut self,
        value: &PublishedValueRef,
    ) -> (
        Result<Option<SealedOccurrenceOrdinal>, PublishedValueError>,
        [usize; 3],
    ) {
        self.identify_metered::<false>(value)
    }

    fn identify_metered<const PREFER_TERMINAL: bool>(
        &mut self,
        value: &PublishedValueRef,
    ) -> (
        Result<Option<SealedOccurrenceOrdinal>, PublishedValueError>,
        [usize; 3],
    ) {
        let before = self.remaining_work;
        let key = self.frozen_key(value, None);
        let before_ordinal = self.remaining_work;
        let mut probes = 0;
        let result = key.and_then(|key| {
            key.map(|key| self.frozen_ordinal_counted::<PREFER_TERMINAL>(key, Some(&mut probes)))
                .transpose()
        });
        (
            result,
            [
                before - before_ordinal,
                before_ordinal - self.remaining_work,
                probes,
            ],
        )
    }

    /// Inspect an already-paid omitted Target in this exact arena.
    #[doc(hidden)]
    pub fn resolved_target_matches(
        &self,
        value: &PublishedValueRef,
        mut matches: impl FnMut(&crate::ConfiguredTargetValue) -> bool,
    ) -> bool {
        match self.arenas.get(&value.arena().identity()) {
            Some(OccurrenceSlots::Prefix(prefix)) => {
                prefix.resolved_target_matches(value, &mut matches)
            }
            _ => false,
        }
    }

    fn frozen_key(
        &mut self,
        value: &PublishedValueRef,
        closed_guards: Option<&mut Vec<ClosedArenaGuard>>,
    ) -> Result<Option<NonZeroUsize>, PublishedValueError> {
        spend_receipt_work(&mut self.remaining_work, 1)?;
        let Some(slot) = value.original_slot() else {
            return Ok(None);
        };
        let arena = value.arena();
        let identity = arena.identity();
        let slots = if let Some(guards) = closed_guards {
            ClosedWitnessOccurrences::slot(
                guards,
                identity,
                self.arena_limit,
                &mut self.remaining_work,
                &mut self.remaining_bytes,
            )?
        } else {
            if !self.arenas.contains_key(&identity) {
                if self.arenas.len() == self.arena_limit {
                    return Err(PublishedValueError::Limit(
                        "receipt original occurrence arenas",
                    ));
                }
                self.arenas
                    .insert(identity.clone(), OccurrenceSlots::Anchors);
            }
            self.arenas
                .get_mut(&identity)
                .expect("guarded occurrence arena")
        };
        let original = arena.originals();
        let mut key = match slots {
            OccurrenceSlots::Prefix(_) => original
                .anchored_occurrence(slot)
                .map(OccurrenceKey::Frozen),
            _ => slots.key(value, slot)?,
        };
        if key.is_none() && matches!(slots, OccurrenceSlots::Anchors) {
            // Count every logical slot, although the cursor stores only omitted values.
            let mut charge = None;
            let prefix = original.occurrence_prefix(arena, &mut |initialized, bytes| {
                if charge.is_some() || initialized > original.root_count() {
                    return Err(PublishedValueError::Invalid(
                        "receipt original occurrence prefix admission",
                    ));
                }
                let next = self
                    .slots
                    .checked_add(original.root_count())
                    .filter(|&next| next <= RETAINED_FACT_LIMIT)
                    .ok_or(PublishedValueError::Limit(
                        "receipt original occurrence slots",
                    ))?;
                if bytes > self.remaining_bytes {
                    return Err(PublishedValueError::Limit(
                        "receipt original occurrence bytes",
                    ));
                }
                spend_receipt_work(&mut self.remaining_work, initialized)?;
                charge = Some((next, bytes));
                Ok(())
            })?;
            match (prefix, charge) {
                (Some(prefix), Some((next, bytes))) => {
                    self.slots = next;
                    self.remaining_bytes -= bytes;
                    *slots = OccurrenceSlots::Prefix(prefix);
                }
                (None, None) => {}
                _ => {
                    return Err(PublishedValueError::Invalid(
                        "receipt original occurrence prefix admission",
                    ));
                }
            }
        }
        if key.is_none()
            && let OccurrenceSlots::Prefix(prefix) = slots
        {
            let occurrence = prefix.omitted_occurrence(value, &mut |work| {
                spend_receipt_work(&mut self.remaining_work, work)
            })?;
            key = Some(OccurrenceKey::Frozen(occurrence));
        }
        if key.is_none() {
            let count = original.root_count();
            let next = self
                .slots
                .checked_add(count)
                .filter(|&n| n <= RETAINED_FACT_LIMIT)
                .ok_or(PublishedValueError::Limit(
                    "receipt original occurrence slots",
                ))?;
            let Some(peak) = original.occurrence_decode_peak_bytes() else {
                return Ok(None);
            };
            let retained = count
                .checked_mul(std::mem::size_of::<Option<NonZeroUsize>>())
                .filter(|&bytes| bytes <= peak && peak <= self.remaining_bytes)
                .ok_or(PublishedValueError::Limit(
                    "receipt original occurrence bytes",
                ))?;
            let initial_work =
                arena
                    .local_nodes()
                    .len()
                    .checked_add(count)
                    .ok_or(PublishedValueError::Limit(
                        "receipt original occurrence work",
                    ))?;
            spend_receipt_work(&mut self.remaining_work, initial_work)?;
            let OccurrenceSlots::Decoded(decoded) = OccurrenceSlots::decode(arena, &mut |work| {
                spend_receipt_work(&mut self.remaining_work, work)
            })?
            else {
                return Err(PublishedValueError::Invalid(
                    "forecast original occurrence decode unavailable",
                ));
            };
            *slots = OccurrenceSlots::Decoded(decoded);
            self.slots = next;
            self.remaining_bytes -= retained;
            key = slots.key(value, slot)?;
        }
        Ok(match key {
            Some(OccurrenceKey::Frozen(key)) => Some(key),
            _ => None,
        })
    }

    fn frozen_ordinal(
        &mut self,
        key: NonZeroUsize,
    ) -> Result<SealedOccurrenceOrdinal, PublishedValueError> {
        self.frozen_ordinal_counted::<false>(key, None)
    }

    fn frozen_ordinal_counted<const PREFER_TERMINAL: bool>(
        &mut self,
        key: NonZeroUsize,
        probes: Option<&mut usize>,
    ) -> Result<SealedOccurrenceOrdinal, PublishedValueError> {
        let key = Hashed::new(key);
        if let Some(index) = self.ordinals.get_index_of_hashed(key.as_ref()) {
            return Ok(SealedOccurrenceOrdinal(index as u32));
        }
        if self.ordinals.len() < self.ordinal_limit {
            return Self::append_ordinal(&mut self.ordinals, key, &mut self.remaining_work)
                .map(|index| SealedOccurrenceOrdinal(index as u32));
        }
        let limit = "receipt original occurrence entries";
        if self.suffix_limit == 0 {
            return Err(PublishedValueError::Limit(limit));
        }
        if self.ordinal_suffix.is_none() {
            self.ordinal_suffix = Some(self.reserve_sibling_index(self.suffix_limit)?);
        }
        let suffix = self.ordinal_suffix.as_mut().expect("admitted late ordinal suffix");
        let base = self.ordinal_limit;
        let find_suffix = |suffix: &SmallMap<NonZeroUsize, ()>, work: &mut usize| {
            spend_receipt_work(work, 1)?;
            Ok::<_, PublishedValueError>(
                suffix
                    .get_index_of_hashed(key.as_ref())
                    .map(|index| SealedOccurrenceOrdinal((base + index) as u32)),
            )
        };
        // A terminal key was admitted only after both earlier tiers missed.
        // Rollback clears the entire tail before it can shorten either tier.
        // Keep suffix-first when a worst-case probe could strand a suffix hit.
        let terminal_first = PREFER_TERMINAL
            && suffix.len() == self.suffix_limit
            && self
                .suffix_growth
                .is_none_or(|cap| cap == Self::SPENT_SUFFIX_GROWTH)
            && self.terminal_ordinals.as_ref().is_some_and(|tail| {
                !tail.is_empty()
                    && self.remaining_work > TerminalOrdinals::lookup_work_upper_bound(tail.len())
            });
        if !terminal_first && let Some(found) = find_suffix(suffix, &mut self.remaining_work)? {
            return Ok(found);
        }
        if suffix.len() == self.suffix_limit {
            if let Some(maximum) = self.suffix_growth
                && maximum != Self::SPENT_SUFFIX_GROWTH
            {
                self.suffix_growth = Some(Self::SPENT_SUFFIX_GROWTH);
                let added = suffix.try_grow_reserved_ordered_rows(
                    maximum.get(),
                    self.remaining_bytes,
                    |work| spend_receipt_work(&mut self.remaining_work, work),
                ).map_err(|error| match error {
                    BoundedMapError::Operation(error) => error,
                    _ => PublishedValueError::Limit("receipt original occurrence bytes"),
                })?;
                if let Some(added) = added {
                    self.remaining_bytes -= added;
                    self.suffix_limit = suffix.capacity();
                }
            }
            if suffix.len() == self.suffix_limit {
                let Some(terminal) = &mut self.terminal_ordinals else {
                    return Err(PublishedValueError::Limit(limit));
                };
                let base = base + self.suffix_limit;
                let charge = || spend_receipt_work(&mut self.remaining_work, 1);
                let entry = if let Some(probes) = probes {
                    let (entry, inspected) = terminal.entry_with_probe_count(key, charge);
                    *probes = inspected;
                    entry
                } else {
                    terminal.entry(key, charge)
                };
                let index = match entry? {
                    TerminalEntry::Found(index) => index,
                    TerminalEntry::Vacant(entry) => {
                        // Retain the paid vacancy across the suffix check.
                        // Even a full tail must still return an earlier alias.
                        if terminal_first
                            && let Some(found) = find_suffix(suffix, &mut self.remaining_work)?
                        {
                            return Ok(found);
                        }
                        entry
                            .insert(|| spend_receipt_work(&mut self.remaining_work, 2))?
                            .ok_or(PublishedValueError::Limit(limit))?
                    }
                };
                return Ok(SealedOccurrenceOrdinal((base + index) as u32));
            }
        }
        Self::append_ordinal(suffix, key, &mut self.remaining_work)
            .map(|index| SealedOccurrenceOrdinal((base + index) as u32))
    }

    fn append_ordinal<K>(
        table: &mut SmallMap<K, ()>,
        key: Hashed<K>,
        work: &mut usize,
    ) -> Result<usize, PublishedValueError> {
        let index = table.len();
        // Tombstones from rolled-back rows must never grow either paid index.
        table.prepare_reserved_append(|charge| spend_receipt_work(work, charge))
            .map_err(|error| match error {
                BoundedMapError::Operation(error) => error,
                _ => PublishedValueError::Invalid("receipt original occurrence index"),
            })?;
        table.insert_hashed_unique_unchecked(key, ());
        Ok(index)
    }
}

#[test]
fn prepared_frozen_trial_preserves_real_hits_and_rolls_back_partial_append() {
    // The shared and distinct keys come from live borrowed storage. The
    // resolver's paid prefix probe supplies all positive and negative facts.
    let owners = [0u8; 7];
    let key = |index: usize| NonZeroUsize::new(std::ptr::from_ref(&owners[index]).addr()).unwrap();
    let keys = [key(1), key(3), key(3), key(2), key(4), key(0)];
    let setup = || {
        let mut resolver = SealedOccurrenceResolver::new(1, 256, 16_384).unwrap();
        resolver.allow_late_ordinal_suffix(4).unwrap();
        assert_eq!(resolver.frozen_ordinal(key(0)).unwrap().ordinal(), 0);
        assert_eq!(resolver.frozen_ordinal(key(1)).unwrap().ordinal(), 1);
        let proof = resolver.prepare_frozen_ordinals(&keys, &mut 1024).unwrap();
        resolver.extend_final_ordinals(16, 0, 0).unwrap();
        assert_eq!(resolver.frozen_ordinal(key(2)).unwrap().ordinal(), 2);
        (resolver, proof)
    };
    let verify = |assigned: &[SealedOccurrenceOrdinal]| {
        assert_eq!(assigned.len(), 6);
        assert!(
            assigned
                .iter()
                .map(|value| value.ordinal())
                .eq([1, 3, 3, 2, 4, 0])
        );
    };
    let (mut resolver, proof) = setup();
    let frontier = resolver.terminal_frontier();
    let mut work = 128;
    assert_eq!(
        resolver.with_prepared_frozen_ordinal_trial(proof, &keys, &mut work, |assigned| {
            verify(assigned);
            Err::<(), _>("writer refused")
        }),
        Ok(Err("writer refused")),
    );
    assert_eq!(resolver.terminal_frontier(), frontier);
    let exact = 128 - work;

    let (mut resolver, proof) = setup();
    let mut short = exact - 1;
    assert!(matches!(
        resolver.with_prepared_frozen_ordinal_trial(
            proof,
            &keys,
            &mut short,
            |_| -> Result<(), ()> { unreachable!("underfunded trial reached writer") }
        ),
        Err(PublishedValueError::Limit(
            "receipt original occurrence work"
        )),
    ));
    assert_eq!(resolver.terminal_frontier(), frontier);

    let (mut resolver, proof) = setup();
    let mut work = exact;
    assert_eq!(
        resolver.with_prepared_frozen_ordinal_trial(proof, &keys, &mut work, |assigned| {
            verify(assigned);
            Ok::<_, ()>(())
        }),
        Ok(Ok(())),
    );
    assert_eq!(work, 0);
    assert_eq!(resolver.terminal_frontier()[0], frontier[0] + 2);
    assert_eq!(resolver.terminal_frontier()[1..], frontier[1..]);
    assert_eq!(resolver.frozen_ordinal(key(3)).unwrap().ordinal(), 3);
    assert_eq!(resolver.frozen_ordinal(key(4)).unwrap().ordinal(), 4);

    let mut resolver = SealedOccurrenceResolver::new(1, 256, 16_384).unwrap();
    resolver.allow_late_ordinal_suffix(4).unwrap();
    resolver.frozen_ordinal(key(0)).unwrap();
    resolver.frozen_ordinal(key(1)).unwrap();
    let proof = resolver.prepare_frozen_ordinals(&keys, &mut 1024).unwrap();
    resolver.extend_final_ordinals(3, 0, 0).unwrap();
    let frontier = resolver.terminal_frontier();
    assert_eq!(frontier[..2], [2, 3]);
    assert!(matches!(
        resolver.with_prepared_frozen_ordinal_trial(
            proof,
            &keys,
            &mut 128,
            |_| -> Result<(), ()> { unreachable!("full tail trial reached writer") }
        ),
        Err(PublishedValueError::Limit(
            "receipt original occurrence entries"
        )),
    ));
    assert_eq!(resolver.terminal_frontier(), frontier);

    let (mut resolver, proof) = setup();
    let frontier = resolver.terminal_frontier();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = resolver.with_prepared_frozen_ordinal_trial(
                proof,
                &keys,
                &mut 128,
                |_| -> Result<(), ()> { panic!("writer unwound") },
            );
        }))
        .is_err()
    );
    assert_eq!(resolver.terminal_frontier(), frontier);
}

#[test]
fn prepared_frozen_trial_commits_eight_actual_absences_in_order() {
    let owners = [0u8; 10];
    let key = |index: usize| NonZeroUsize::new(std::ptr::from_ref(&owners[index]).addr()).unwrap();
    let keys: [_; 8] = std::array::from_fn(|index| key(index + 2));
    let mut resolver = SealedOccurrenceResolver::new(1, 256, 16_384).unwrap();
    resolver.allow_late_ordinal_suffix(4).unwrap();
    resolver.frozen_ordinal(key(0)).unwrap();
    resolver.frozen_ordinal(key(1)).unwrap();
    let proof = resolver.prepare_frozen_ordinals(&keys, &mut 1024).unwrap();
    resolver.extend_final_ordinals(16, 0, 0).unwrap();
    resolver
        .charge_terminal_work(resolver.remaining_work())
        .unwrap();
    let frontier = resolver.terminal_frontier();
    assert_eq!(
        resolver.with_prepared_frozen_ordinal_trial(proof, &keys, &mut 128, |assigned| {
            assert!(assigned.iter().map(|value| value.ordinal()).eq(2..10));
            Ok::<_, ()>(())
        }),
        Ok(Ok(())),
    );
    assert_eq!(resolver.committed_frozen_counts(), [1, 1, 8]);
    assert_eq!(resolver.terminal_frontier()[1..], frontier[1..]);
}

#[test]
fn prepared_frozen_trial_rejects_foreign_order_and_same_length_prefix_replacement() {
    let key = |value| NonZeroUsize::new(value).unwrap();
    let keys = [key(1), key(3)];
    let prefix = || {
        let mut resolver = SealedOccurrenceResolver::new(1, 256, 16_384).unwrap();
        resolver.allow_late_ordinal_suffix(4).unwrap();
        resolver.frozen_ordinal(key(1)).unwrap();
        resolver.frozen_ordinal(key(2)).unwrap();
        let proof = resolver.prepare_frozen_ordinals(&keys, &mut 1024).unwrap();
        resolver.extend_final_ordinals(16, 0, 0).unwrap();
        (resolver, proof)
    };
    let (_, foreign) = prefix();
    let (mut resolver, proof) = prefix();
    let mut work = 64;
    let refused = |_: &[SealedOccurrenceOrdinal]| -> Result<(), ()> {
        panic!("invalid proof reached writer")
    };
    assert!(matches!(
        resolver.with_prepared_frozen_ordinal_trial(foreign, &keys, &mut work, refused),
        Err(PublishedValueError::Invalid(_)),
    ));
    assert_eq!(work, 64);
    assert!(matches!(
        resolver.with_prepared_frozen_ordinal_trial(proof, &[key(3), key(1)], &mut work, refused),
        Err(PublishedValueError::Invalid(_)),
    ));
    assert_eq!(work, 62);

    let (mut resolver, proof) = prefix();
    let counts = resolver.committed_frozen_counts();
    resolver.discard_ordinals_after(1);
    assert_eq!(resolver.frozen_ordinal(key(3)).unwrap().ordinal(), 1);
    assert_eq!(resolver.committed_frozen_counts(), counts);
    assert!(matches!(
        resolver.with_prepared_frozen_ordinal_trial(proof, &keys, &mut work, refused),
        Err(PublishedValueError::Invalid(_)),
    ));
    assert_eq!(work, 62);
}

#[test]
fn lazy_late_ordinal_suffix_keeps_old_headroom_and_rolls_back_exactly() {
    let mut table = SealedOccurrenceResolver::new(2, 100, 4096).unwrap();
    let fresh = |value| NonZeroUsize::new(value).unwrap();
    let base_headroom = table.remaining_bytes;
    table.allow_late_ordinal_suffix(2).unwrap();
    assert_eq!(table.remaining_bytes, base_headroom);
    assert_eq!(table.frozen_ordinal(fresh(1)).unwrap().ordinal(), 0);
    let checkpoint = table.ordinal_checkpoint();
    assert_eq!(table.frozen_ordinal(fresh(2)).unwrap().ordinal(), 1);
    let debit = SmallMap::<NonZeroUsize, ()>::storage_bytes_for_capacity(2).unwrap();
    table.remaining_bytes = debit - 1;
    assert!(matches!(
        table.frozen_ordinal(fresh(3)),
        Err(PublishedValueError::Limit("receipt original occurrence bytes")),
    ));
    assert!(table.ordinal_suffix.is_none());
    table.remaining_bytes = debit;
    assert_eq!(table.frozen_ordinal(fresh(3)).unwrap().ordinal(), 2);
    assert_eq!(table.remaining_bytes, 0);
    assert_eq!(table.frozen_ordinal(fresh(4)).unwrap().ordinal(), 3);
    assert!(matches!(
        table.frozen_ordinal(fresh(5)),
        Err(PublishedValueError::Limit("receipt original occurrence entries")),
    ));
    table.discard_ordinals_after(checkpoint);
    assert!(table.ordinal_suffix.as_ref().unwrap().is_empty());
    assert_eq!(table.remaining_bytes, 0);
    assert_eq!(table.frozen_ordinal(fresh(1)).unwrap().ordinal(), 0);
    assert_eq!(table.frozen_ordinal(fresh(5)).unwrap().ordinal(), 1);
    assert_eq!(table.frozen_ordinal(fresh(3)).unwrap().ordinal(), 2);
}

#[test]
fn terminal_ordinals_preserve_work_and_prior_aliases_at_large_requested_capacity() {
    for unused_work in [0, 48] {
        let mut table = SealedOccurrenceResolver::new(1, 48, 65_536).unwrap();
        let fresh = |value| NonZeroUsize::new(value).unwrap();
        table.allow_late_ordinal_suffix(1).unwrap();
        assert_eq!(table.frozen_ordinal(fresh(1)).unwrap().ordinal(), 0);
        assert_eq!(table.frozen_ordinal(fresh(2)).unwrap().ordinal(), 1);
        let checkpoint = table.ordinal_checkpoint();
        if unused_work != 0 {
            table.charge_terminal_work(table.remaining_work()).unwrap();
        }
        let prior_work = table.remaining_work() + unused_work;
        let headroom = table.remaining_bytes;
        table.extend_final_ordinals(RETAINED_FACT_LIMIT, 0, unused_work).unwrap();
        assert!(table.remaining_work() >= prior_work.div_ceil(2));
        let capacity = table.terminal_ordinals.as_ref().unwrap().capacity();
        assert!(capacity > 1 && capacity < RETAINED_FACT_LIMIT);
        let (initialization, storage) = TerminalOrdinals::quote(capacity).unwrap();
        let geometry = TerminalOrdinals::geometry_count(TerminalOrdinals::MAX_CAPACITY).unwrap();
        assert_eq!(
            table.remaining_work(),
            prior_work - geometry - initialization
        );
        assert_eq!(table.remaining_bytes, headroom - storage);
        let remaining = table.remaining_work;
        table.remaining_work = 3;
        let mut probes = 0;
        assert!(matches!(
            table.frozen_ordinal_counted::<false>(fresh(3), Some(&mut probes)),
            Err(PublishedValueError::Limit("receipt original occurrence work")),
        ));
        assert_eq!(probes, 1);
        assert_eq!(table.ordinal_checkpoint(), checkpoint);
        table.remaining_work = 4;
        assert_eq!(
            table
                .frozen_ordinal_counted::<false>(fresh(3), Some(&mut probes))
                .unwrap()
                .ordinal(),
            2
        );
        assert_eq!(probes, 1);
        assert_eq!(table.remaining_work, 0);
        table.remaining_work = remaining - 4;
        assert_eq!(table.frozen_ordinal(fresh(2)).unwrap().ordinal(), 1);
        table.discard_ordinals_after(checkpoint);
        assert_eq!(table.frozen_ordinal(fresh(4)).unwrap().ordinal(), 2);
        assert_eq!(table.frozen_ordinal(fresh(3)).unwrap().ordinal(), 3);
        assert_eq!(table.frozen_ordinal(fresh(1)).unwrap().ordinal(), 0);
    }
}

#[test]
fn terminal_ordinals_skip_unassigned_rows_of_an_existing_suffix() {
    let key = |value| NonZeroUsize::new(value).unwrap();
    let mut resolver = SealedOccurrenceResolver::new(1, 256, 16_384).unwrap();
    resolver.allow_late_ordinal_suffix(4).unwrap();
    assert_eq!(resolver.frozen_ordinal(key(1)).unwrap().ordinal(), 0);
    assert_eq!(resolver.frozen_ordinal(key(2)).unwrap().ordinal(), 1);
    let checkpoint = resolver.ordinal_checkpoint();
    let before = resolver.remaining_work;

    // No reversible table can be admitted. Preserve the original frontier.
    resolver.remaining_work = 1;
    resolver.extend_final_ordinals(16, 0, 0).unwrap();
    assert!(resolver.terminal_ordinals.is_none());
    assert_eq!(resolver.suffix_limit, 4);

    resolver.remaining_work = before;
    resolver.extend_final_ordinals(16, 0, 0).unwrap();
    let tail = resolver.terminal_ordinals.as_ref().unwrap();
    assert_eq!(tail.capacity(), 14);
    assert_eq!(resolver.ordinal_suffix.as_ref().unwrap().capacity(), 4);
    assert_eq!(resolver.terminal_frontier()[..2], [2, 16]);

    let mut probes = 0;
    resolver.remaining_work = 3;
    assert_eq!(
        resolver.frozen_ordinal_counted::<false>(key(3), Some(&mut probes)),
        Err(PublishedValueError::Limit(
            "receipt original occurrence work"
        )),
    );
    assert_eq!((probes, resolver.ordinal_checkpoint()), (1, checkpoint));
    resolver.remaining_work = 4;
    assert_eq!(
        resolver
            .frozen_ordinal_counted::<false>(key(3), Some(&mut probes))
            .unwrap()
            .ordinal(),
        2,
    );
    assert_eq!((probes, resolver.remaining_work), (1, 0));

    resolver.remaining_work = before;
    assert_eq!(resolver.frozen_ordinal(key(2)).unwrap().ordinal(), 1);
    // Rolling back an older checkpoint first clears all dependent tail rows.
    resolver.discard_ordinals_after(checkpoint - 1);
    assert!(resolver.terminal_ordinals.as_ref().unwrap().is_empty());
    assert_eq!(resolver.frozen_ordinal(key(4)).unwrap().ordinal(), 1);
    assert_eq!(resolver.frozen_ordinal(key(3)).unwrap().ordinal(), 2);
    assert_eq!(resolver.frozen_ordinal(key(1)).unwrap().ordinal(), 0);

    let mut lazy = SealedOccurrenceResolver::new(1, 256, 16_384).unwrap();
    lazy.allow_late_ordinal_suffix(4).unwrap();
    lazy.extend_final_ordinals(16, 0, 0).unwrap();
    assert!(lazy.ordinal_suffix.is_none());
    assert_eq!(lazy.suffix_limit, 4);
    assert_eq!(lazy.frozen_ordinal(key(1)).unwrap().ordinal(), 0);
    assert_eq!(
        lazy.frozen_ordinal_counted::<false>(key(2), Some(&mut probes))
            .unwrap()
            .ordinal(),
        1,
    );
    assert!(!lazy.ordinal_suffix.as_ref().unwrap().is_empty());
}

#[test]
fn paid_ordinal_growth_keeps_exact_ids_on_refusal_and_rollback() {
    const PREFIX: usize = 2;
    const SUFFIX: usize = 64;
    let fresh = |index| NonZeroUsize::new(index + 1).unwrap();
    let limit = PREFIX + SUFFIX;
    let filled = || {
        let mut table = SealedOccurrenceResolver::new(PREFIX, 4096, 65_536).unwrap();
        table.allow_late_ordinal_suffix(SUFFIX).unwrap();
        for index in 0..limit {
            assert_eq!(table.frozen_ordinal(fresh(index)).unwrap().ordinal(), index as u32);
        }
        table
    };
    let mut table = filled();
    let checkpoint = table.ordinal_checkpoint();
    assert_eq!(
        table.frozen_ordinal(fresh(limit)),
        Err(PublishedValueError::Limit("receipt original occurrence entries")),
    );
    table.allow_late_ordinal_suffix_growth(SUFFIX + 1).unwrap();
    let before_bytes = table.remaining_bytes;
    assert_eq!(table.frozen_ordinal(fresh(PREFIX)).unwrap().ordinal(), PREFIX as u32);
    assert_eq!(table.remaining_bytes, before_bytes);
    let before_work = table.remaining_work;
    assert!(SmallMap::<NonZeroUsize, ()>::same_reserved_index_capacity(SUFFIX, SUFFIX + 1));
    let bytes = SmallMap::<NonZeroUsize, ()>::storage_bytes_for_capacity;
    assert_eq!(table.frozen_ordinal(fresh(limit)).unwrap().ordinal(), limit as u32);
    assert_eq!(table.remaining_bytes, before_bytes - (bytes(SUFFIX + 1).unwrap() - bytes(SUFFIX).unwrap()));
    assert_eq!(table.remaining_work, before_work - 1 - SUFFIX);
    assert_eq!(
        table.frozen_ordinal(fresh(limit + 1)),
        Err(PublishedValueError::Limit("receipt original occurrence entries")),
    );
    table.discard_ordinals_after(checkpoint);
    assert_eq!(table.frozen_ordinal(fresh(PREFIX)).unwrap().ordinal(), PREFIX as u32);
    assert_eq!(table.frozen_ordinal(fresh(limit + 1)).unwrap().ordinal(), limit as u32);
    assert!(table.allow_late_ordinal_suffix_growth(SUFFIX + 2).is_err());

    let mut refused = filled();
    refused.allow_late_ordinal_suffix_growth(SUFFIX + 1).unwrap();
    let headroom = std::mem::replace(&mut refused.remaining_bytes, 0);
    let entries = Err(PublishedValueError::Limit("receipt original occurrence entries"));
    assert_eq!(refused.frozen_ordinal(fresh(limit)), entries);
    refused.remaining_bytes = headroom;
    assert!(refused.allow_late_ordinal_suffix_growth(SUFFIX + 1).is_err());
    assert_eq!(refused.frozen_ordinal(fresh(limit)), entries);
    assert_eq!(refused.frozen_ordinal(fresh(PREFIX)).unwrap().ordinal(), PREFIX as u32);
}

#[derive(Default)]
struct Occurrences {
    // Owning arena keys keep the addresses valid across all roots in this comparison.
    arenas: FxHashMap<PublishedArenaIdentity, OccurrenceSlots>,
    decoded_slots: usize,
    decode_work: usize,
}

impl Occurrences {
    fn key(&mut self, value: &PublishedValueRef) -> Result<OccurrenceKey, ()> {
        let Some(slot) = value.original_slot() else {
            return Ok(OccurrenceKey::Synthetic(value.key()));
        };
        let arena = value.arena();
        let original = arena.originals();
        let slots = self.arenas.entry(arena.identity()).or_default();
        if let Some(key) = slots.key(value, slot).map_err(|_| ())? {
            return Ok(key);
        }
        let next = self
            .decoded_slots
            .checked_add(original.root_count())
            .ok_or(())?;
        if next > RETAINED_FACT_LIMIT {
            return Err(());
        }
        let spend = |work: &mut usize, amount: usize| {
            *work = work
                .checked_add(amount)
                .filter(|total| *total <= 8 * RETAINED_FACT_LIMIT)
                .ok_or(PublishedValueError::Limit("compared original occurrences"))?;
            Ok(())
        };
        spend(
            &mut self.decode_work,
            arena.local_nodes().len() + original.root_count(),
        )
        .map_err(|_| ())?;
        *slots = OccurrenceSlots::decode(arena, &mut |amount| spend(&mut self.decode_work, amount))
            .map_err(|_| ())?;
        if matches!(slots, OccurrenceSlots::Decoded(_)) {
            self.decoded_slots = next;
        }
        slots.key(value, slot).map_err(|_| ())?.ok_or(())
    }
}

#[derive(Default)]
pub(crate) struct OriginalComparison {
    left: Occurrences,
    right: Occurrences,
    left_to_right: FxHashMap<OccurrenceKey, OccurrenceKey>,
    right_to_left: FxHashMap<OccurrenceKey, OccurrenceKey>,
    descriptors: FxHashSet<(NodeKey, NodeKey)>,
}

impl OriginalComparison {
    pub(crate) fn enter(
        &mut self,
        left: &PublishedValueRef,
        right: &PublishedValueRef,
    ) -> Result<bool, ()> {
        let left_key = self.left.key(left)?;
        let right_key = self.right.key(right)?;
        let new_pair = if let Some(prior) = self.left_to_right.get(&left_key) {
            if *prior != right_key {
                return Err(());
            }
            false
        } else {
            if self.left_to_right.len() >= RETAINED_FACT_LIMIT
                || self.right_to_left.contains_key(&right_key)
            {
                return Err(());
            }
            self.left_to_right.insert(left_key, right_key);
            self.right_to_left.insert(right_key, left_key);
            true
        };
        if matches!(
            (left_key, right_key),
            (OccurrenceKey::Synthetic(_), OccurrenceKey::Synthetic(_))
        ) {
            return Ok(new_pair);
        }
        // One actual object may have several certified descriptions across
        // arenas. Compare each pair of descriptions even when its alias pair
        // was already established through another edge.
        let pair = (left.key(), right.key());
        if self.descriptors.contains(&pair) {
            return Ok(false);
        }
        if self.descriptors.len() >= RETAINED_FACT_LIMIT {
            return Err(());
        }
        self.descriptors.insert(pair);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct Binding {
        slots: Vec<usize>,
        imports: Vec<PublishedValueArena>,
    }

    impl PublishedOriginalBinding for Binding {
        fn as_any(&self) -> &dyn Any {
            self
        }

        fn root_count(&self) -> usize {
            self.slots.len()
        }

        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &self.imports
        }

        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            self.slots
                .get(slot.index())
                .copied()
                .and_then(NonZeroUsize::new)
        }
    }

    fn append(builder: &mut PublishedValueArenaBuilder, row: PublishedNode) -> PublishedNodeId {
        let id = builder.reserve().unwrap();
        builder.set_node(id, row).unwrap();
        builder
            .set_original_slot(id, PublishedRootSlot::new(id.index()).unwrap())
            .unwrap();
        id
    }

    fn integer(builder: &mut PublishedValueArenaBuilder, value: i64) -> PublishedNodeId {
        let atom = builder
            .native_atom(crate::AnalysisValue::integer(value))
            .unwrap();
        append(builder, PublishedNode::Native(atom))
    }

    fn seal(builder: PublishedValueArenaBuilder, slots: &[usize]) -> PublishedValueArena {
        let imports = builder.imports().to_vec();
        builder
            .seal(Arc::new(Binding {
                slots: slots.to_vec(),
                imports,
            }))
            .unwrap()
    }

    #[test]
    fn source_frozen_frame_returns_only_committed_tail_cleanup() {
        let value = |key| {
            let mut builder = PublishedValueArenaBuilder::new();
            let leaf = builder.string_leaf("equal body").unwrap();
            let node = append(&mut builder, leaf);
            seal(builder, &[key]).value(node).unwrap()
        };
        let [first, suffix, source, foreign] = [1, 2, 3, 4].map(value);
        let mut resolver = SealedOccurrenceResolver::new(8, 128, 65_536).unwrap();
        resolver.ordinal_limit = 1;
        resolver.suffix_limit = 1;
        assert_eq!(resolver.identify(&first).unwrap().unwrap().ordinal(), 0);
        {
            let mut frame = resolver.open_source_ordinal_frame(15, true);
            assert_eq!(frame.sibling_checkpoint(), 15);
            assert_eq!(frame.identify(&suffix).0.unwrap().unwrap().ordinal(), 1);
            assert_eq!(frame.commit(), 0);
        }
        // Install a paid terminal table with the same full prefix as
        // the ordinary terminal Source frontier.
        let (init, bytes) = TerminalOrdinals::quote(8).unwrap();
        resolver.charge_terminal_work(init).unwrap();
        resolver.remaining_bytes -= bytes;
        resolver.terminal_ordinals = Some(TerminalOrdinals::try_new(8).unwrap());

        resolver.remaining_work = 4;
        {
            let mut frame = resolver.open_source_ordinal_frame(15, true);
            let (result, used) = frame.identify(&source);
            assert_eq!(result, Err(PublishedValueError::Limit("receipt original occurrence work")));
            assert_eq!(used, [1, 2, 1]);
        }
        assert_eq!(resolver.remaining_work(), 1);
        assert_eq!(resolver.ordinal_checkpoint(), 2);

        resolver.remaining_work = 5;
        {
            let mut frame = resolver.open_source_ordinal_frame(15, true);
            assert_eq!(frame.identify(&source).0.unwrap().unwrap().ordinal(), 2);
            assert_eq!(frame.remaining_work(), 0);
            assert_eq!(frame.commit(), 1);
        }
        assert_eq!(resolver.remaining_work(), 1);
        assert_eq!(resolver.ordinal_checkpoint(), 3);

        // One lookup of the same committed terminal key saves one suffix
        // probe. A real suffix hit still resolves to the earlier ordinal.
        resolver.remaining_work = 12;
        {
            let mut f = resolver.open_source_ordinal_frame(15, true);
            let (old, old_cost) = f.identify(&source);
            let (hit, cost) = f.identify_prefer_terminal(&source);
            assert_eq!(old, hit);
            assert_eq!(old_cost, [1, 2, 1]);
            assert_eq!(cost, [1, 1, 1]);
            let (prior, cost) = f.identify_prefer_terminal(&suffix);
            assert_eq!(prior.unwrap().unwrap().ordinal(), 1);
            assert_eq!(cost[0..2], [1, 2]);
            assert_eq!(f.commit(), 0);
        }
        resolver.remaining_work = 2;
        {
            let mut f = resolver.open_source_ordinal_frame(15, true);
            let (prior, cost) = f.identify_prefer_terminal(&suffix);
            assert_eq!(prior.unwrap().unwrap().ordinal(), 1);
            assert_eq!(cost, [1, 1, 0]);
            assert_eq!(f.remaining_work(), 0);
        }
        for budget in [4, 5, 8] {
            resolver.remaining_work = budget;
            let mut f = resolver.open_source_ordinal_frame(15, true);
            let (result, cost) = f.identify_prefer_terminal(&foreign);
            if budget == 4 {
                assert_eq!(
                    result,
                    Err(PublishedValueError::Limit(
                        "receipt original occurrence work"
                    ))
                );
                assert_eq!(cost[0..2], [1, 2]);
                assert_eq!(f.remaining_work(), 1);
            } else {
                assert_eq!(result.unwrap().unwrap().ordinal(), 3);
                assert_eq!(cost[0..2], [1, 4]);
                if budget == 8 {
                    let (again, cost) = f.identify_prefer_terminal(&foreign);
                    assert_eq!(again.unwrap().unwrap().ordinal(), 3);
                    assert_eq!(cost[0..2], [1, 1]);
                }
            }
            drop(f);
            assert_eq!(resolver.ordinal_checkpoint(), 3);
        }

        resolver.remaining_work = 8;
        {
            let mut frame = resolver.open_source_ordinal_frame(15, true);
            assert_eq!(frame.identify(&source).0.unwrap().unwrap().ordinal(), 2);
            assert_eq!(frame.identify(&foreign).0.unwrap().unwrap().ordinal(), 3);
            assert_eq!(frame.remaining_work(), 0);
            // The recorded writer refusal drops the whole tentative frame.
        }
        assert_eq!(resolver.remaining_work(), 0);
        assert_eq!(resolver.ordinal_checkpoint(), 3);

        resolver.remaining_work = 5;
        {
            let mut frame = resolver.open_source_ordinal_frame(15, false);
            assert_eq!(frame.identify(&foreign).0.unwrap().unwrap().ordinal(), 3);
            assert_eq!(frame.commit(), 0);
        }
        assert_eq!(resolver.remaining_work(), 0);
        assert_eq!(resolver.ordinal_checkpoint(), 4);

        // Exhaust the terminal allocation. A vacancy must still consult
        // the earlier suffix before reporting the entry limit.
        resolver.remaining_work = 128;
        for n in 5..=10 {
            resolver
                .frozen_ordinal(NonZeroUsize::new(n).unwrap())
                .unwrap();
        }
        assert_eq!(resolver.ordinal_checkpoint(), 10);
        let mut frame = resolver.open_source_ordinal_frame(15, true);
        let (prior, cost) = frame.identify_prefer_terminal(&suffix);
        assert_eq!(prior.unwrap().unwrap().ordinal(), 1);
        assert!(cost[2] > 0);
        assert_eq!(
            frame.identify_prefer_terminal(&value(11)).0,
            Err(PublishedValueError::Limit(
                "receipt original occurrence entries"
            ))
        );
        drop(frame);
        assert_eq!(resolver.ordinal_checkpoint(), 10);
    }

    fn mixed(imported_payload: i64) -> PublishedValueRef {
        let mut donor = PublishedValueArenaBuilder::new();
        let remote = integer(&mut donor, imported_payload);
        let donor = seal(donor, &[2]);
        let mut draft = PublishedValueArenaBuilder::new();
        let arena = draft.import(donor).unwrap();
        let local = integer(&mut draft, 7);
        let edges = draft
            .append_edges(&[
                PublishedEdge::Local(local),
                PublishedEdge::Imported {
                    arena,
                    node: remote,
                },
            ])
            .unwrap();
        let root = append(&mut draft, PublishedNode::List(edges));
        seal(draft, &[2, 1]).value(root).unwrap()
    }

    fn local(split: bool) -> PublishedValueRef {
        let mut draft = PublishedValueArenaBuilder::new();
        let first = integer(&mut draft, 7);
        let second = if split { integer(&mut draft, 7) } else { first };
        let edges = draft
            .append_edges(&[PublishedEdge::Local(first), PublishedEdge::Local(second)])
            .unwrap();
        let root = append(&mut draft, PublishedNode::List(edges));
        seal(draft, if split { &[4, 5, 3] } else { &[4, 3] })
            .value(root)
            .unwrap()
    }

    #[test]
    fn closed_original_file_witness_preserves_aliases_across_file_layouts() {
        use crate::AnalysisArtifact;
        use crate::AnalysisValue;
        use crate::analysis_value::owner_witness::WitnessBudget;
        use crate::analysis_value::owner_witness::WitnessError;
        use slug_identity_v2::CanonicalLabel;

        fn graph(path: &str, second: &str, second_key: usize) -> PublishedValueRef {
            let file = |path| {
                AnalysisValue::artifact(AnalysisArtifact::Source(
                    CanonicalLabel::parse(path).unwrap(),
                ))
            };
            let mut draft = PublishedValueArenaBuilder::new();
            let compact = draft.reserve().unwrap();
            draft.set_source_artifact(compact, &file(path)).unwrap();
            draft
                .set_original_slot(compact, PublishedRootSlot::new(0).unwrap())
                .unwrap();
            let native = draft.native_atom(file(second)).unwrap();
            let native = append(&mut draft, PublishedNode::Native(native));
            let edges = draft
                .append_edges(&[PublishedEdge::Local(compact), PublishedEdge::Local(native)])
                .unwrap();
            let root = append(&mut draft, PublishedNode::List(edges));
            seal(draft, &[1, second_key, 3]).value(root).unwrap()
        }

        let work = 4096;
        let bytes = 16 << 10;
        let prove = |root: &PublishedValueRef, allowance| {
            let mut budget = WitnessBudget::new(allowance, bytes);
            let result = closed_original_graph_witness(&[root], &mut budget, 16, 4 << 10);
            (result, allowance - budget.remaining().0)
        };
        let shared = graph("@@//p:first", "@@//p:first", 1);
        let separate = graph("@@//p:first", "@@//p:first", 2);
        let invalid_alternate = graph("@@//p:first", "@@//p:other", 1);
        let changed = graph("@@//p:first", "@@//p:other", 2);
        let (digest, used) = prove(&shared, work);
        assert!(digest.is_ok());
        assert_eq!(prove(&shared, used), (digest, used));
        assert_eq!(prove(&shared, used - 1).0, Err(WitnessError::Limit));
        assert_ne!(prove(&separate, work).0.unwrap(), digest.unwrap());
        assert_ne!(prove(&separate, work).0.unwrap(), prove(&changed, work).0.unwrap());
        assert_eq!(prove(&invalid_alternate, work).0, Err(WitnessError::Unsupported));
    }

    #[test]
    fn closed_original_witness_checks_imported_aliases_and_alternate_bodies() {
        use crate::analysis_value::owner_witness::{WitnessBudget, WitnessError};

        fn list(draft: &mut PublishedValueArenaBuilder, edges: &[PublishedEdge]) -> PublishedNodeId {
            let edges = draft.append_edges(edges).unwrap();
            append(draft, PublishedNode::List(edges))
        }

        fn fixture(imported: Option<(&str, [usize; 2])>) -> PublishedValueRef {
            let mut draft = PublishedValueArenaBuilder::new();
            let text = draft.string_leaf("same").unwrap();
            let leaf = append(&mut draft, text);
            let local = PublishedEdge::Local(list(&mut draft, &[PublishedEdge::Local(leaf)]));
            let other = match imported {
                Some((text, keys)) => {
                    let mut donor = PublishedValueArenaBuilder::new();
                    let text = donor.string_leaf(text).unwrap();
                    let leaf = append(&mut donor, text);
                    let node = list(&mut donor, &[PublishedEdge::Local(leaf)]);
                    let arena = draft.import(seal(donor, &keys)).unwrap();
                    PublishedEdge::Imported { arena, node }
                }
                None => local,
            };
            let list = list(&mut draft, &[local, other]);
            let values = draft.append_edges(&[PublishedEdge::Local(list)]).unwrap();
            let identity = crate::ProviderIdentity::user(crate::ProviderId::new("@@//p:defs.bzl", "Info").unwrap());
            let root = append(
                &mut draft,
                PublishedNode::Provider(PublishedProvider {
                    identity: identity.into(),
                    names: ["data".into()].into(),
                    has_schema: true,
                    values,
                    files_to_run: None,
                }),
            );
            seal(draft, &[1, 2, 3, 4]).value(root).unwrap()
        }

        let witness = |root: &PublishedValueRef| {
            closed_original_graph_witness(
                &[root], &mut WitnessBudget::new(4096, 16 << 10), 16, 4 << 10,
            )
        };
        let local = fixture(None);
        let imported = fixture(Some(("same", [1, 2])));
        let split = fixture(Some(("same", [5, 6])));
        let changed = fixture(Some(("changed", [1, 2])));
        assert!(local.publication_eq(&imported));
        assert_eq!(witness(&local).unwrap(), witness(&imported).unwrap());
        assert_ne!(witness(&local).unwrap(), witness(&split).unwrap());
        assert_eq!(witness(&changed), Err(WitnessError::Unsupported));

        const WORK: usize = 4096;
        const BYTES: usize = 64 << 10;
        for root in [&local, &imported, &split, &changed] {
            let (wide, packed) =
                crate::published_value::closed_original::witness_in_both_descriptor_layouts(root);
            let narrowed = witness(root);
            assert_eq!(wide, narrowed);
            assert_eq!(packed, narrowed);
        }
        // A large ceiling must not spend that capacity for this small sealed
        // graph. The concrete mixed witness starts with 1 MiB total bytes.
        let whole = |budget: &mut WitnessBudget| {
            closed_original_graph_witness(&[&imported], budget, 4096, 1 << 20)
        };
        assert_eq!(
            whole(&mut WitnessBudget::new(WORK, 4 << 10)),
            witness(&imported),
        );
        let mut ample = WitnessBudget::new(WORK, BYTES);
        let digest = whole(&mut ample).unwrap();
        let work = WORK - ample.remaining().0;
        let bytes = BYTES - ample.remaining().1;
        let mut exact = WitnessBudget::new(work, bytes);
        assert_eq!(whole(&mut exact), Ok(digest));
        assert_eq!(exact.remaining(), (0, 0));
        for (work, bytes) in [(work - 1, bytes), (work, bytes - 1)] {
            assert_eq!(
                whole(&mut WitnessBudget::new(work, bytes)),
                Err(WitnessError::Limit),
            );
        }
    }

    #[test]
    fn closed_witness_only_allocates_encountered_arena_guards() {
        const ROWS: usize = 1_088;
        const GUARD: usize = std::mem::size_of::<ClosedArenaGuard>();
        const BYTES: PublishedValueError =
            PublishedValueError::Limit("receipt original occurrence bytes");
        let (old_work, _) = SealedOccurrenceResolver::initial_index_quote(ROWS).unwrap();
        let (work, ordinal_bytes) = ClosedWitnessOccurrences::ordinal_index_quote(ROWS).unwrap();
        assert_eq!(old_work - work, 2_064);
        let build = |key| {
            let mut draft = PublishedValueArenaBuilder::new();
            let id = integer(&mut draft, 1);
            seal(draft, &[key]).value(id).unwrap()
        };
        let first = build(7);
        let same = build(7);
        let other = build(8);
        let mut resolve =
            ClosedWitnessOccurrences::new(ROWS, 16, ordinal_bytes + 4 * GUARD).unwrap();
        let mut probe = |value: &PublishedValueRef, available| {
            let (result, used) = resolve.identify(value, 16, available);
            (result.map(|ordinal| ordinal.map(|ordinal| ordinal.ordinal())), used)
        };

        assert_eq!(probe(&first, 4 * GUARD), (Ok(Some(0)), [2, GUARD]));
        assert_eq!(probe(&first, 4 * GUARD), (Ok(Some(0)), [2, 0]));
        // The next guard needs room for two cells while the first is live.
        assert_eq!(probe(&same, 2 * GUARD - 1), (Err(BYTES), [2, 0]));
        drop(probe);
        assert_eq!(resolve.guards.len(), 1);
        assert_eq!(resolve.resolver.ordinal_checkpoint(), 1);

        let mut exact =
            ClosedWitnessOccurrences::new(ROWS, 16, ordinal_bytes + 5 * GUARD).unwrap();
        let mut probe = |value: &PublishedValueRef| {
            let (result, used) = exact.identify(value, 16, 5 * GUARD);
            (result.map(|ordinal| ordinal.map(|ordinal| ordinal.ordinal())), used)
        };
        assert_eq!(probe(&first), (Ok(Some(0)), [2, GUARD]));
        assert_eq!(probe(&same), (Ok(Some(0)), [4, GUARD]));
        assert_eq!(probe(&other), (Err(BYTES), [3, 0]));
    }

    #[test]
    fn closed_witness_checks_decode_peak_before_committing_retained_bytes() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering;

        const PEAK: usize = 1024;
        const RETAINED: usize = std::mem::size_of::<Option<NonZeroUsize>>();
        let refusal = Err(PublishedValueError::Limit(
            "receipt original occurrence bytes",
        ));

        #[derive(Debug)]
        struct DenseBinding(Arc<AtomicUsize>);

        impl PublishedOriginalBinding for DenseBinding {
            fn as_any(&self) -> &dyn Any {
                self
            }

            fn root_count(&self) -> usize {
                1
            }

            fn imported_arenas(&self) -> &[PublishedValueArena] {
                &[]
            }

            fn occurrence_decode_peak_bytes(&self) -> Option<usize> {
                Some(PEAK)
            }

            fn decode_occurrences(
                &self,
                _arena: &PublishedValueArena,
                _charge_work: &mut dyn FnMut(usize) -> Result<(), PublishedValueError>,
            ) -> Result<Option<Box<[Option<NonZeroUsize>]>>, PublishedValueError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                let decoded = vec![NonZeroUsize::new(1)].into_boxed_slice();
                let temporary = vec![0u8; PEAK - RETAINED];
                std::hint::black_box(&temporary);
                Ok(Some(decoded))
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let value = || {
            let mut draft = PublishedValueArenaBuilder::new();
            let row = draft.string_leaf("dense replay").unwrap();
            let root = append(&mut draft, row);
            draft
                .seal(Arc::new(DenseBinding(calls.clone())))
                .unwrap()
                .value(root)
                .unwrap()
        };
        let first = value();
        let second = value();
        const GUARD: usize = std::mem::size_of::<ClosedArenaGuard>();
        let (_, index_bytes) = ClosedWitnessOccurrences::ordinal_index_quote(2).unwrap();
        let resolver =
            |scratch| ClosedWitnessOccurrences::new(2, 4096, index_bytes + scratch).unwrap();

        // After the first guard, either remaining allowance can refuse the decode peak.
        for (scratch, budget) in [(PEAK, PEAK - 1), (PEAK - 1, PEAK)] {
            let mut resolver = resolver(scratch + GUARD);
            let (result, [work, bytes]) = resolver.identify(&first, 4096, budget + GUARD);
            assert_eq!(result, refusal);
            assert!(work > 0);
            assert_eq!(bytes, GUARD);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 0);

        let mut exact = resolver(PEAK + RETAINED + GUARD);
        let (result, [_, bytes]) = exact.identify(&first, 4096, PEAK + GUARD);
        assert_eq!(result.unwrap().unwrap().ordinal(), 0);
        assert_eq!(bytes, RETAINED + GUARD);
        // Reusing the paid decoded row needs no remaining allowance or decoder call.
        let (result, [_, bytes]) = exact.identify(&first, 4096, 0);
        assert_eq!(result.unwrap().unwrap().ordinal(), 0);
        assert_eq!(bytes, 0);
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // Retained cells still reduce the peak available after adding a second guard.
        let mut pair = resolver(PEAK + RETAINED + 2 * GUARD - 1);
        let (result, [_, bytes]) =
            pair.identify(&first, 4096, PEAK + RETAINED + 2 * GUARD);
        assert_eq!(result.unwrap().unwrap().ordinal(), 0);
        assert_eq!(bytes, RETAINED + GUARD);
        let (result, [_, bytes]) = pair.identify(&second, 4096, PEAK + GUARD);
        assert_eq!(result, refusal);
        assert_eq!(bytes, GUARD);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn mixed_source_witness_keeps_original_and_native_aliases_across_rows() {
        use slug_identity_v2::CanonicalLabel;

        use crate::AnalysisValue;
        use crate::DefaultInfo;
        use crate::FilesToRunProvider;
        use crate::OutputGroupInfo;
        use crate::OwnerDependencyProviderWitnesses;
        use crate::ProviderId;
        use crate::ProviderIdentity;
        use crate::ProviderValue;
        use crate::analysis_value::owner_witness::WitnessBudget;
        use crate::analysis_value::owner_witness::WitnessWriter;
        use crate::analysis_value::owner_witness::write_mixed_source_dependency_values;
        use crate::analysis_value::publication_eq_owner_dependency_inputs;
        use crate::providers::OwnerProviderWitness;

        let identity = ProviderIdentity::user(ProviderId::new("@@//p:defs.bzl", "Model").unwrap());
        let mut draft = PublishedValueArenaBuilder::new();
        let [first, independent] = [(); 2].map(|()| {
            let values = draft.append_edges(&[]).unwrap();
            append(
                &mut draft,
                PublishedNode::Provider(PublishedProvider {
                    identity: identity.clone().into(),
                    names: [].into(),
                    has_schema: true,
                    values,
                    files_to_run: None,
                }),
            )
        });
        let arena = seal(draft, &[1, 2]);
        let label = CanonicalLabel::parse("@@//p:source").unwrap();
        let info = DefaultInfo::from_source_file_target(label.clone(), None);
        let native = AnalysisValue::tuple(vec![AnalysisValue::depset(info.files().clone())]);
        let mixed = |node, reverse, group_files| {
            let native = (
                ProviderIdentity::builtin("DefaultInfo"),
                OwnerProviderWitness::Native(ProviderValue::DefaultInfo(info.clone())),
            );
            let projected = (
                identity.clone(),
                OwnerProviderWitness::Projected(arena.value(node).unwrap()),
            );
            let groups = (
                ProviderIdentity::builtin("OutputGroupInfo"),
                OwnerProviderWitness::Native(ProviderValue::OutputGroupInfo(
                    OutputGroupInfo::new([("tools", group_files)]).unwrap(),
                )),
            );
            let slots = if reverse {
                [projected, groups, native]
            } else {
                [native, groups, projected]
            };
            OwnerDependencyProviderWitnesses::mixed(slots.into_iter().collect())
        };
        let baseline = mixed(first, false, info.files().clone());
        let reordered = mixed(first, true, info.files().clone());
        let split = mixed(independent, true, info.files().clone());
        let rows = [(&baseline, Some(info.files_to_run())), (&baseline, None)];
        let same = [rows[0], (&reordered, None)];
        let copied = [rows[0], (&split, None)];
        let foreign = DefaultInfo::from_source_file_target(label, None);
        let wrong_executable = [(&baseline, Some(foreign.files_to_run())), rows[1]];
        let independent_group = mixed(first, false, foreign.files().clone());
        let wrong_group = [rows[0], (&independent_group, None)];
        type Row<'a> = (
            &'a OwnerDependencyProviderWitnesses,
            Option<&'a FilesToRunProvider>,
        );
        let with_budgets = |rows: &[Row<'_>], bytes, scratch| {
            let mut budget = WitnessBudget::new(16 << 10, bytes);
            let mut writer = WitnessWriter::new(&mut budget, b"mixed-source-test-v1").unwrap();
            write_mixed_source_dependency_values(
                &mut writer,
                rows.iter().copied(),
                &native,
                2,
                4096,
                scratch,
            )
            .unwrap();
            writer.finish()
        };
        // Ordinary owner writing spends part of this same MiB before offering
        // the graph a one-MiB scratch ceiling. Only actual storage is charged.
        let witness = |rows: &[Row<'_>]| with_budgets(rows, 1 << 20, 1 << 20);
        assert_eq!(witness(&rows), with_budgets(&rows, 64 << 10, 4 << 10));
        let equal = |others: &[Row<'_>]| {
            publication_eq_owner_dependency_inputs(
                rows.iter().copied().zip(others.iter().copied()),
                (&native, &native),
            )
        };
        assert!(equal(&same));
        assert_eq!(witness(&rows), witness(&same));
        for changed in [copied, wrong_executable, wrong_group] {
            assert!(!equal(&changed));
            assert_ne!(witness(&rows), witness(&changed));
        }
    }

    #[test]
    fn sealed_occurrence_ordinals_share_exact_imported_aliases() {
        let root = mixed(7);
        let PublishedNode::List(edges) = root.node() else {
            panic!("expected list");
        };
        let edges = root.arena().edges(*edges).unwrap();
        let local = root.arena().resolve(edges.get(0).unwrap()).unwrap();
        let imported = root.arena().resolve(edges.get(1).unwrap()).unwrap();
        assert!(!local.same_original(&imported));

        let bytes =
            SmallMap::<PublishedArenaIdentity, OccurrenceSlots>::storage_bytes_for_capacity(2)
                .unwrap()
                + SmallMap::<NonZeroUsize, ()>::storage_bytes_for_capacity(2).unwrap();
        assert!(SealedOccurrenceResolver::new(2, 3, bytes - 1).is_err());
        let mut occurrences = SealedOccurrenceResolver::new(2, 3, bytes).unwrap();
        let first = occurrences.identify(&local).unwrap().unwrap();
        assert_eq!(first.ordinal(), 0);
        assert_eq!(occurrences.identify(&imported).unwrap(), Some(first));
        assert_eq!(occurrences.identify(&root).unwrap().unwrap().ordinal(), 1);
        assert!(matches!(
            occurrences.identify(&local),
            Err(PublishedValueError::Limit(
                "receipt original occurrence work"
            ))
        ));
    }

    #[test]
    fn reserved_occurrence_frontier_keeps_initial_limits_and_committed_aliases() {
        let mut draft = PublishedValueArenaBuilder::new();
        let nodes = [0, 1, 2, 3, 0].map(|value| integer(&mut draft, value));
        let arena = seal(draft, &[1, 2, 3, 4, 1]);
        let [first, second, third, fresh, alias] = nodes.map(|node| arena.value(node).unwrap());
        let bytes = SmallMap::<PublishedArenaIdentity, OccurrenceSlots>::storage_bytes_for_capacity(
            1,
        )
        .unwrap()
            + SmallMap::<NonZeroUsize, ()>::storage_bytes_for_capacity(3).unwrap();
        assert!(matches!(
            SealedOccurrenceResolver::with_reserved_ordinal_frontier(1, 3, 20, bytes - 1),
            Err(PublishedValueError::Limit("receipt original occurrence bytes"))
        ));
        let mut resolver =
            SealedOccurrenceResolver::with_reserved_ordinal_frontier(1, 3, 20, bytes).unwrap();
        let first_id = resolver.identify(&first).unwrap();
        let limit = Err(PublishedValueError::Limit("receipt original occurrence entries"));
        assert_eq!(resolver.identify(&second), limit);
        assert_eq!(resolver.identify(&alias).unwrap(), first_id);

        assert!(resolver.open_reserved_ordinal_prefix(4).is_err());
        assert_eq!(resolver.identify(&second), limit);
        resolver.open_reserved_ordinal_prefix(2).unwrap();
        let second_id = resolver.identify(&second).unwrap();
        assert_eq!(second_id.unwrap().ordinal(), 1);
        assert!(resolver.open_reserved_ordinal_prefix(1).is_err());
        assert_eq!(resolver.identify(&third), limit);
        resolver.open_reserved_ordinal_frontier();
        let checkpoint = resolver.ordinal_checkpoint();
        assert_eq!(resolver.identify(&third).unwrap().unwrap().ordinal(), 2);
        assert_eq!(resolver.identify(&fresh), limit);
        resolver.discard_ordinals_after(checkpoint);
        assert_eq!(resolver.identify(&fresh).unwrap().unwrap().ordinal(), 2);
        assert_eq!(resolver.identify(&alias).unwrap(), first_id);
        assert_eq!(resolver.identify(&second).unwrap(), second_id);
        assert_eq!(
            resolver.identify(&mixed(7)),
            Err(PublishedValueError::Limit("receipt original occurrence arenas"))
        );
    }

    #[test]
    fn reserved_occurrence_frontier_pays_tombstone_rebuild_without_growing() {
        // A 56-entry reservation uses 64 buckets. Fill a contiguous run,
        // then roll back the last insertion so it leaves a tombstone.
        const FRONTIER: usize = 56;
        let mut slots = [0; FRONTIER + 1];
        for identity in 1..65_536 {
            let key = NonZeroUsize::new(identity).unwrap();
            let bucket = (Hashed::new(key).hash().promote() & 63) as usize;
            if let Some(slot) = slots.get_mut(bucket) {
                if *slot == 0 {
                    *slot = identity;
                }
            }
        }
        assert!(slots.iter().all(|&identity| identity != 0));
        let mut draft = PublishedValueArenaBuilder::new();
        let nodes = slots.map(|identity| integer(&mut draft, identity as i64));
        let arena = seal(draft, &slots);
        let values = nodes.map(|node| arena.value(node).unwrap());
        let mut resolver =
            SealedOccurrenceResolver::with_reserved_ordinal_frontier(1, FRONTIER, 1024, 16 << 10)
                .unwrap();
        resolver.open_reserved_ordinal_frontier();
        let storage = resolver.ordinals.retained_storage_bytes_upper_bound();
        for value in &values[..FRONTIER - 1] {
            assert!(resolver.identify(value).unwrap().is_some());
        }
        let checkpoint = resolver.ordinal_checkpoint();
        let trial = &values[FRONTIER - 1];
        resolver.identify(trial).unwrap();
        resolver.discard_ordinals_after(checkpoint);
        let work = resolver.remaining_work();
        assert_eq!(
            resolver.identify(trial).unwrap().unwrap().ordinal(),
            FRONTIER as u32 - 1,
        );
        let retry_work = work - resolver.remaining_work();
        assert!(retry_work > 1, "the tombstone must require a paid rebuild");
        assert_eq!(resolver.ordinals.retained_storage_bytes_upper_bound(), storage);
        resolver.discard_ordinals_after(checkpoint);
        resolver.remaining_work = retry_work - 1;
        assert_eq!(
            resolver.identify(&values[FRONTIER]),
            Err(PublishedValueError::Limit("receipt original occurrence work"))
        );
        assert_eq!(resolver.ordinal_checkpoint(), checkpoint);
        assert_eq!(resolver.ordinals.retained_storage_bytes_upper_bound(), storage);
        assert_eq!(
            resolver.identify(&values[0]).unwrap().unwrap().ordinal(),
            0,
        );
    }

    #[test]
    fn same_frozen_value_across_imports_keeps_aliases_and_checks_both_descriptors() {
        let reused = mixed(7);
        let shared = local(false);
        assert!(reused.publication_eq(&shared));
        assert!(shared.publication_eq(&reused));
        assert!(!reused.publication_eq(&local(true)));
        assert!(!mixed(8).publication_eq(&shared));
    }
}

#[test]
fn indexed_primary_reuses_one_prefix_for_ordered_companions() {
    let storage = [0u8; 307];
    let key = |index: usize| NonZeroUsize::new(std::ptr::from_ref(&storage[index]).addr()).unwrap();
    let mut resolver = SealedOccurrenceResolver::new(300, 65_536, 262_144).unwrap();
    resolver.allow_late_ordinal_suffix(4).unwrap();
    for i in 0..302 {
        assert_eq!(resolver.frozen_ordinal(key(i)).unwrap().ordinal(), i as u32);
    }
    let primary_keys = [key(302)];
    let bytes = resolver.prepared_frozen_prefix_index_bytes().unwrap();
    let (primary, prefix) = resolver.prepare_indexed_frozen_primary(
        &primary_keys, &mut 2048, bytes,
    ).unwrap();
    let prefix = prefix.unwrap();
    let first = [key(0), key(302), key(303)];
    assert!(resolver.prepare_indexed_frozen_companion(&prefix, &first, &mut 64).is_err());
    resolver.extend_final_ordinals(350, 0, 0).unwrap();
    resolver.with_prepared_frozen_ordinal_trial(primary, &primary_keys, &mut 64, |ordinals| {
        assert_eq!(ordinals[0].ordinal(), 302);
        Ok::<_, ()>(())
    }).unwrap().unwrap();
    for (keys, expected) in [(first, [0, 302, 303]), ([key(303), key(302), key(304)], [303, 302, 304])] {
        // A fresh scan of the 302 prior rows cannot fit this allowance.
        let mut available = 96;
        let row = resolver.prepare_indexed_frozen_companion(&prefix, &keys, &mut available).unwrap();
        assert!(resolver.prepare_indexed_frozen_companion(&prefix, &keys, &mut 96).is_err());
        resolver.with_prepared_frozen_ordinal_trial(row, &keys, &mut available, |ordinals| {
            assert!(ordinals.iter().map(|ordinal| ordinal.ordinal()).eq(expected));
            Ok::<_, ()>(())
        }).unwrap().unwrap();
    }
    let before = resolver.terminal_frontier();
    let keys = [key(305)];
    let row = resolver.prepare_indexed_frozen_companion(&prefix, &keys, &mut 96).unwrap();
    let refused = resolver.with_prepared_frozen_ordinal_trial(row, &keys, &mut 96, |_| {
        Err::<(), _>("writer refused")
    });
    assert_eq!(refused, Ok(Err("writer refused")));
    assert_eq!(resolver.terminal_frontier(), before);
    let row = resolver.prepare_indexed_frozen_companion(&prefix, &keys, &mut 96).unwrap();
    resolver.with_prepared_frozen_ordinal_trial(row, &keys, &mut 96, |ordinals| {
        assert_eq!(ordinals[0].ordinal(), 305);
        Ok::<_, ()>(())
    }).unwrap().unwrap();
}

#[test]
fn borrowed_frozen_key_lookup_reuses_only_exact_committed_arena() {
    use std::any::Any;
    use std::sync::Arc;
    use crate::published_value::{PublishedNodeId, PublishedOriginalBinding,
        PublishedRootSlot, PublishedValueArena, PublishedValueArenaBuilder};

    #[derive(Debug)]
    struct Dense(usize);
    impl PublishedOriginalBinding for Dense {
        fn as_any(&self) -> &dyn Any { self }
        fn root_count(&self) -> usize { 3 }
        fn imported_arenas(&self) -> &[PublishedValueArena] { &[] }
        fn anchored_occurrence(&self, _: PublishedRootSlot) -> Option<NonZeroUsize> { None }
        fn occurrence_decode_peak_bytes(&self) -> Option<usize> {
            Some(3 * std::mem::size_of::<Option<NonZeroUsize>>())
        }
        fn decode_occurrences(
            &self,
            _: &PublishedValueArena,
            charge: &mut dyn FnMut(usize) -> Result<(), PublishedValueError>,
        ) -> Result<Option<Box<[Option<NonZeroUsize>]>>, PublishedValueError> {
            charge(3)?;
            Ok(Some(Box::new([NonZeroUsize::new(self.0), NonZeroUsize::new(self.0 + 1), None])))
        }
    }
    let build = |key| {
        let mut draft = PublishedValueArenaBuilder::new();
        for slot in 0..3 {
            let row = draft.reserve().unwrap();
            let leaf = draft.none_leaf().unwrap();
            draft.set_node(row, leaf).unwrap();
            draft.set_original_slot(row, PublishedRootSlot::new(slot).unwrap()).unwrap();
        }
        draft.seal(Arc::new(Dense(key))).unwrap()
    };
    let a = build(100);
    let b = build(200);
    let foreign = build(300);
    let value = |arena: &PublishedValueArena, id| arena.value(PublishedNodeId::new(id).unwrap()).unwrap();
    let mut resolver = SealedOccurrenceResolver::new(16, 4096, 65_536).unwrap();
    resolver.identify(&value(&a, 0)).unwrap().unwrap();
    resolver.identify(&value(&b, 0)).unwrap().unwrap();
    let values = [value(&a, 0), value(&a, 1), value(&a, 1), value(&a, 2),
        value(&b, 0), value(&b, 1), value(&b, 1), value(&foreign, 0), value(&a, 1)];
    let expected = [Some(100), Some(101), Some(101), None, Some(200), Some(201), Some(201), None, Some(101)];
    let before = resolver.terminal_frontier();
    let mut scalar_work = 4096;
    for (value, expected) in values.iter().zip(expected) {
        let key = resolver.resolved_frozen_key_with_work(value, &mut |amount| spend_receipt_work(&mut scalar_work, amount)).unwrap();
        assert_eq!(key.map(NonZeroUsize::get), expected);
    }
    let run = |allowance| {
        let mut work = allowance;
        let mut lookup = resolver.borrow_frozen_key_lookup();
        let result = (|| {
            for (value, expected) in values.iter().zip(expected) {
                assert_eq!(lookup.resolved_frozen_key_with_work(value, &mut work)?.map(NonZeroUsize::get), expected);
            }
            Ok::<(), PublishedValueError>(())
        })();
        assert_eq!(resolver.terminal_frontier(), before);
        (result, allowance - work)
    };
    let (result, spent) = run(4096);
    result.unwrap();
    assert!(spent < 4096 - scalar_work);
    assert_eq!(run(spent), (Ok(()), spent));
    assert!(matches!(run(spent - 1).0,
        Err(PublishedValueError::Limit("receipt original occurrence work"))));
}
