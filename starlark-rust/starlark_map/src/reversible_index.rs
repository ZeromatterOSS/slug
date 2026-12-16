//! Paid ordered hash slots with exact reverse-insertion rollback.

use std::mem::size_of;

use crate::Hashed;

const PROBES_PER_UNIT: usize = 4;
const MAX_BUCKETS: usize = u16::MAX as usize + 1;

struct Row<K> {
    key: Hashed<K>,
    bucket: u16,
}

/// A reserved insertion-order index. Clearing a suffix clears each slot only
/// after removing all later insertions that might depend on that slot.
pub struct ReversibleIndex<K, const CELLS_PER_ROW: usize, const CELLS_PER_WORD: usize = 1> {
    rows: Vec<Row<K>>,
    // The default keeps one cell per physical record. A caller may choose a
    // wider record so each initialization write establishes several empty cells.
    buckets: Vec<[u16; CELLS_PER_WORD]>,
}

/// An exact match or a vacancy scoped to the inspected key and table.
pub enum Entry<'a, K, const CELLS_PER_ROW: usize, const CELLS_PER_WORD: usize = 1> {
    /// The insertion-order position of the existing key.
    Found(usize),
    /// The first empty bucket on this key's probe path.
    Vacant(Vacant<'a, K, CELLS_PER_ROW, CELLS_PER_WORD>),
}

/// An absent prehashed key with its exact destination in the reserved table.
pub struct Vacant<'a, K, const CELLS_PER_ROW: usize, const CELLS_PER_WORD: usize = 1> {
    index: &'a mut ReversibleIndex<K, CELLS_PER_ROW, CELLS_PER_WORD>,
    key: Hashed<K>,
    bucket: usize,
}

impl<K, const CELLS_PER_ROW: usize, const CELLS_PER_WORD: usize>
    Vacant<'_, K, CELLS_PER_ROW, CELLS_PER_WORD>
{
    /// Recover the key without adding a row, for example to try another tier.
    pub fn into_key(self) -> Hashed<K> {
        self.key
    }

    /// Append after the caller admits the row and its eventual reverse removal.
    /// A full table or a refused charge leaves the original index unchanged.
    pub fn insert<E>(self, admit: impl FnOnce() -> Result<(), E>) -> Result<Option<usize>, E> {
        let position = self.index.rows.len();
        if position == self.index.rows.capacity() {
            return Ok(None);
        }
        admit()?;
        let cell =
            &mut self.index.buckets[self.bucket / CELLS_PER_WORD][self.bucket % CELLS_PER_WORD];
        debug_assert_eq!(*cell, 0);
        self.index.rows.push(Row {
            key: self.key,
            bucket: self.bucket as u16,
        });
        *cell = (position + 1) as u16;
        Ok(Some(position))
    }
}

enum Probe {
    Found(usize),
    Empty(usize),
}

impl<K: Eq, const CELLS_PER_ROW: usize, const CELLS_PER_WORD: usize>
    ReversibleIndex<K, CELLS_PER_ROW, CELLS_PER_WORD>
{
    /// Maximum rows with this load bound and its compact slot representation.
    pub const MAX_CAPACITY: usize = if CELLS_PER_ROW >= 2
        && CELLS_PER_WORD.is_power_of_two()
        && CELLS_PER_WORD <= MAX_BUCKETS
    {
        MAX_BUCKETS / CELLS_PER_ROW
    } else {
        0
    };

    fn bucket_count(capacity: usize) -> Option<usize> {
        if capacity == 0 {
            return Some(0);
        }
        if capacity > Self::MAX_CAPACITY {
            return None;
        }
        capacity
            .checked_mul(CELLS_PER_ROW)?
            .checked_next_power_of_two()
            .filter(|&count| count <= MAX_BUCKETS)
    }

    fn word_count(buckets: usize) -> Option<usize> {
        if CELLS_PER_WORD == 0 {
            return None;
        }
        Some(buckets.div_ceil(CELLS_PER_WORD))
    }

    /// Physical zero writes and exact requested allocation bytes.
    pub fn quote(capacity: usize) -> Option<(usize, usize)> {
        let words = Self::word_count(Self::bucket_count(capacity)?)?;
        let bytes = capacity
            .checked_mul(size_of::<Row<K>>())?
            .checked_add(words.checked_mul(size_of::<[u16; CELLS_PER_WORD]>())?)?;
        Some((words, bytes))
    }

    /// Number of power-of-two bucket geometries that selection inspects.
    pub fn geometry_count(maximum: usize) -> Option<usize> {
        let buckets = Self::bucket_count(maximum)?;
        Some(if buckets == 0 {
            0
        } else {
            buckets.trailing_zeros() as usize
        })
    }

    /// Pick the most usable ordered rows after the admitted initialization.
    /// The caller has prepaid `geometry_count(maximum)` selection visits.
    #[doc(hidden)]
    pub fn useful_capacity(
        maximum: usize,
        bytes: usize,
        work: usize,
        setup_work: usize,
        work_per_row: usize,
    ) -> Option<usize> {
        if work_per_row == 0 {
            return None;
        }
        let mut best = 0;
        for power in 1..=Self::geometry_count(maximum)? {
            let buckets = 1usize << power;
            let words = Self::word_count(buckets)?;
            if words > setup_work {
                continue;
            }
            let index_bytes = words.checked_mul(size_of::<[u16; CELLS_PER_WORD]>())?;
            let Some(row_bytes) = bytes.checked_sub(index_bytes) else {
                continue;
            };
            let Some(row_work) = work.checked_sub(words) else {
                continue;
            };
            let usable = maximum
                .min(buckets / CELLS_PER_ROW)
                .min(row_bytes / size_of::<Row<K>>())
                .min(row_work / work_per_row);
            best = best.max(usable);
        }
        Some(best)
    }

    /// Allocate exclusively the capacity covered by the caller's quote.
    pub fn try_new(capacity: usize) -> Option<Self> {
        let count = Self::word_count(Self::bucket_count(capacity)?)?;
        let mut buckets = Vec::new();
        buckets.try_reserve_exact(count).ok()?;
        if buckets.capacity() != count {
            return None;
        }
        let mut rows = Vec::new();
        rows.try_reserve_exact(capacity).ok()?;
        if rows.capacity() != capacity {
            return None;
        }
        buckets.resize(count, [0; CELLS_PER_WORD]);
        Some(Self { rows, buckets })
    }

    /// Ordered row capacity reserved at construction.
    pub fn capacity(&self) -> usize {
        self.rows.capacity()
    }

    /// Current number of exact keys.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether the index has no keys.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Read a key from its insertion-order position.
    pub fn key(&self, position: usize) -> Option<&K> {
        self.rows.get(position).map(|row| row.key.key())
    }

    fn probe<E>(
        &self,
        key: Hashed<&K>,
        mut charge: impl FnMut() -> Result<(), E>,
        mut inspected: Option<&mut usize>,
    ) -> Result<Probe, E> {
        let mut finish = |buckets, outcome| {
            if let Some(inspected) = inspected.as_deref_mut() {
                *inspected = buckets;
            }
            outcome
        };
        if self.buckets.is_empty() {
            return finish(0, Ok(Probe::Empty(0)));
        }
        let hash = key.hash().promote();
        let cells = if CELLS_PER_WORD == 1 {
            self.buckets.len()
        } else {
            Self::bucket_count(self.rows.capacity()).expect("reserved reversible capacity")
        };
        let mask = cells - 1;
        let mut bucket = hash as usize & mask;
        let step = (hash >> 32) as usize | 1;
        for probe in 0..cells {
            if probe % PROBES_PER_UNIT == 0
                && let Err(error) = charge()
            {
                return finish(probe, Err(error));
            }
            let entry = self.buckets[bucket / CELLS_PER_WORD][bucket % CELLS_PER_WORD];
            if entry == 0 {
                return finish(probe + 1, Ok(Probe::Empty(bucket)));
            }
            let position = usize::from(entry - 1);
            let row = &self.rows[position];
            if row.key.hash() == key.hash() && row.key.key() == *key.key() {
                return finish(probe + 1, Ok(Probe::Found(position)));
            }
            bucket = bucket.wrapping_add(step) & mask;
        }
        unreachable!("bounded load leaves a vacant bucket")
    }

    /// Maximum charged probe groups with at most this many live rows.
    pub const fn lookup_work_upper_bound(occupied: usize) -> usize {
        occupied / PROBES_PER_UNIT + 1
    }

    /// Look up a prehashed key, charging before each group of bucket probes.
    pub fn find<E>(
        &self,
        key: Hashed<&K>,
        charge: impl FnMut() -> Result<(), E>,
    ) -> Result<Option<usize>, E> {
        Ok(match self.probe(key, charge, None)? {
            Probe::Found(position) => Some(position),
            Probe::Empty(_) => None,
        })
    }

    /// Look up and retain the vacant bucket without a second probe on append.
    pub fn entry<E>(
        &mut self,
        key: Hashed<K>,
        charge: impl FnMut() -> Result<(), E>,
    ) -> Result<Entry<'_, K, CELLS_PER_ROW, CELLS_PER_WORD>, E> {
        self.entry_inner(key, charge, None)
    }

    /// Return exact buckets inspected, including work before a refused charge.
    #[doc(hidden)]
    pub fn entry_with_probe_count<E>(
        &mut self,
        key: Hashed<K>,
        charge: impl FnMut() -> Result<(), E>,
    ) -> (
        Result<Entry<'_, K, CELLS_PER_ROW, CELLS_PER_WORD>, E>,
        usize,
    ) {
        let mut inspected = 0;
        let result = self.entry_inner(key, charge, Some(&mut inspected));
        (result, inspected)
    }

    fn entry_inner<E>(
        &mut self,
        key: Hashed<K>,
        charge: impl FnMut() -> Result<(), E>,
        inspected: Option<&mut usize>,
    ) -> Result<Entry<'_, K, CELLS_PER_ROW, CELLS_PER_WORD>, E> {
        Ok(match self.probe(key.as_ref(), charge, inspected)? {
            Probe::Found(position) => Entry::Found(position),
            Probe::Empty(bucket) => Entry::Vacant(Vacant { index: self, key, bucket }),
        })
    }

    /// Undo previously admitted appends, in reverse order, without tombstones.
    pub fn truncate(&mut self, length: usize) {
        while self.rows.len() > length {
            let row = self.rows.pop().unwrap();
            let bucket = usize::from(row.bucket);
            self.buckets[bucket / CELLS_PER_WORD][bucket % CELLS_PER_WORD] = 0;
        }
    }
}

#[test]
fn collision_append_and_reverse_truncate_respect_exact_work_and_old_ordinals() {
    use crate::StarlarkHashValue;

    let mut table = ReversibleIndex::<u32, 2>::try_new(8).unwrap();
    let key = |key| Hashed::new_unchecked(StarlarkHashValue::new_unchecked(71), key);
    let append = |table: &mut ReversibleIndex<u32, 2>, key, mut left: usize| {
        let entry = table.entry(key, || {
            left = left.checked_sub(1).ok_or(())?;
            Ok(())
        })?;
        match entry {
            Entry::Found(index) => Ok(Some(index)),
            Entry::Vacant(vacant) => vacant.insert(|| {
                left = left.checked_sub(2).ok_or(())?;
                Ok(())
            }),
        }
    };
    for i in 0..4 {
        assert_eq!(append(&mut table, key(i), 3), Ok(Some(i as usize)));
    }
    for i in 5..10 {
        assert_eq!(append(&mut table, key(i), 1), Err(()));
        assert_eq!(append(&mut table, key(i), 3), Err(()));
        assert_eq!(table.len(), 4);
        assert_eq!(append(&mut table, key(i), 4), Ok(Some(4)));
        assert_eq!(append(&mut table, key(i + 1), 4), Ok(Some(5)));
        assert_eq!(append(&mut table, key(i + 1), 2), Ok(Some(5)));
        table.truncate(4);
        let (hit, inspected) = table.entry_with_probe_count(key(3), || Ok::<(), ()>(()));
        assert!(matches!(hit, Ok(Entry::Found(3))));
        assert_eq!(inspected, 4);
        let mut units = 1usize;
        let (refused, inspected) = table.entry_with_probe_count(key(i), || {
            units = units.checked_sub(1).ok_or(())?;
            Ok(())
        });
        assert!(matches!(refused, Err(())));
        assert_eq!(inspected, 4);
        assert_eq!(append(&mut table, key(3), 1), Ok(Some(3)));
        assert_eq!(table.key(4), None);
    }
}

#[test]
fn packed_bucket_geometry_preserves_bytes_and_prefers_usable_rows() {
    type Legacy = ReversibleIndex<u64, 2>;
    type Packed = ReversibleIndex<u64, 2, 4>;

    let (writes, bytes) = Packed::quote(8).unwrap();
    assert_eq!((writes, bytes), (4, Legacy::quote(8).unwrap().1));
    assert_eq!(Packed::geometry_count(8), Some(4));
    assert_eq!(Packed::geometry_count(Packed::MAX_CAPACITY), Some(16));
    assert_eq!(Packed::useful_capacity(8, bytes, 44, 4, 5), Some(8));
    assert_eq!(Packed::useful_capacity(8, bytes - 1, 44, 4, 5), Some(7));
    assert_eq!(Packed::useful_capacity(8, bytes, 43, 4, 5), Some(7));
    assert_eq!(Packed::useful_capacity(8, bytes, 44, 3, 5), Some(4));
    // Treat geometry visits as already charged, as in the resolver. At the
    // observed order of work, more advertised cells would reduce usable rows.
    let work = 43_417;
    let setup = 21_700;
    assert_eq!(
        Legacy::useful_capacity(Legacy::MAX_CAPACITY, 1 << 20, work, setup, 5),
        Some(5_406)
    );
    assert_eq!(
        Packed::useful_capacity(Packed::MAX_CAPACITY, 1 << 20, work, setup, 5),
        Some(7_864)
    );
    assert_eq!(Packed::quote(7_864).unwrap().0, 4_096);
    assert_eq!(Packed::quote(8_193).unwrap().0, 8_192);
}

#[test]
fn packed_geometry_matches_exhaustive_useful_capacity() {
    type Index = ReversibleIndex<u64, 2, 4>;
    for maximum in [0, 1, 3, 8, 13, 32] {
        for work in [0, 4, 7, 44, 125] {
            for bytes in [0, 31, 59, 127, 1_024] {
                let setup = work / 2;
                let expected = (1..=maximum)
                    .rev()
                    .find(|&rows| {
                        let (init, storage) = Index::quote(rows).unwrap();
                        storage <= bytes && init <= setup && init + 5 * rows <= work
                    })
                    .unwrap_or(0);
                assert_eq!(
                    Index::useful_capacity(maximum, bytes, work, setup, 5),
                    Some(expected)
                );
            }
        }
    }
}

#[test]
fn packed_bucket_collisions_cross_words_and_rollback_exactly() {
    use crate::StarlarkHashValue;

    let mut table = ReversibleIndex::<u32, 2, 4>::try_new(8).unwrap();
    // Same hash means the exact same probe path. Choose a start and stride
    // that exercise different words and wrap the logical bucket boundary.
    let hash = StarlarkHashValue::new_unchecked(1_267);
    assert_eq!(hash.promote() & 15, 15);
    assert_eq!(((hash.promote() >> 32) | 1) & 15, 1);
    let key = |value| Hashed::new_unchecked(hash, value);
    for value in 0..5 {
        let Entry::Vacant(entry) = table.entry(key(value), || Ok::<_, ()>(())).unwrap() else {
            panic!("fresh colliding key");
        };
        assert_eq!(
            entry.insert(|| Ok::<_, ()>(())).unwrap(),
            Some(value as usize)
        );
    }
    let (result, probes) = table.entry_with_probe_count(key(4), || Ok::<_, ()>(()));
    assert!(matches!(result, Ok(Entry::Found(4))));
    assert_eq!(probes, 5);
    let mut work = 1usize;
    let (result, probes) = table.entry_with_probe_count(key(4), || {
        work = work.checked_sub(1).ok_or(())?;
        Ok(())
    });
    assert!(matches!(result, Err(())));
    assert_eq!(probes, 4);
    table.truncate(2);
    assert_eq!(table.find(key(4).as_ref(), || Ok::<_, ()>(())), Ok(None));
    assert_eq!(table.find(key(1).as_ref(), || Ok::<_, ()>(())), Ok(Some(1)));
    let Entry::Vacant(entry) = table.entry(key(4), || Ok::<_, ()>(())).unwrap() else {
        panic!("rolled-back key must leave a vacancy");
    };
    assert_eq!(entry.insert(|| Err::<(), _>(())), Err(()));
    assert_eq!(table.len(), 2);
    let Entry::Vacant(entry) = table.entry(key(4), || Ok::<_, ()>(())).unwrap() else {
        panic!("refused append must leave the vacancy");
    };
    assert_eq!(entry.insert(|| Ok::<_, ()>(())).unwrap(), Some(2));
}
