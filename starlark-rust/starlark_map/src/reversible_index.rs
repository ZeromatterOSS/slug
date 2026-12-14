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
pub struct ReversibleIndex<K, const CELLS_PER_ROW: usize> {
    rows: Vec<Row<K>>,
    buckets: Vec<u16>,
}

/// An exact match or a vacancy scoped to the inspected key and table.
pub enum Entry<'a, K, const CELLS_PER_ROW: usize> {
    /// The insertion-order position of the existing key.
    Found(usize),
    /// The first empty bucket on this key's probe path.
    Vacant(Vacant<'a, K, CELLS_PER_ROW>),
}

/// An absent prehashed key with its exact destination in the reserved table.
pub struct Vacant<'a, K, const CELLS_PER_ROW: usize> {
    index: &'a mut ReversibleIndex<K, CELLS_PER_ROW>,
    key: Hashed<K>,
    bucket: usize,
}

impl<K, const CELLS_PER_ROW: usize> Vacant<'_, K, CELLS_PER_ROW> {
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
        debug_assert_eq!(self.index.buckets[self.bucket], 0);
        self.index.rows.push(Row {
            key: self.key,
            bucket: self.bucket as u16,
        });
        self.index.buckets[self.bucket] = (position + 1) as u16;
        Ok(Some(position))
    }
}

enum Probe {
    Found(usize),
    Empty(usize),
}

impl<K: Eq, const CELLS_PER_ROW: usize> ReversibleIndex<K, CELLS_PER_ROW> {
    /// Maximum rows with this load bound and its compact slot representation.
    pub const MAX_CAPACITY: usize = if CELLS_PER_ROW >= 2 {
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

    /// Bucket initialization work and exact requested allocation bytes.
    pub fn quote(capacity: usize) -> Option<(usize, usize)> {
        let buckets = Self::bucket_count(capacity)?;
        let bytes = capacity.checked_mul(size_of::<Row<K>>())?
            .checked_add(buckets.checked_mul(size_of::<u16>())?)?;
        Some((buckets, bytes))
    }

    /// Allocate exclusively the capacity covered by the caller's quote.
    pub fn try_new(capacity: usize) -> Option<Self> {
        let count = Self::bucket_count(capacity)?;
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
        buckets.resize(count, 0);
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
        let mask = self.buckets.len() - 1;
        let mut bucket = hash as usize & mask;
        let step = (hash >> 32) as usize | 1;
        for probe in 0..self.buckets.len() {
            if probe % PROBES_PER_UNIT == 0
                && let Err(error) = charge()
            {
                return finish(probe, Err(error));
            }
            let entry = self.buckets[bucket];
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
    ) -> Result<Entry<'_, K, CELLS_PER_ROW>, E> {
        self.entry_inner(key, charge, None)
    }

    /// Return exact buckets inspected, including work before a refused charge.
    #[doc(hidden)]
    pub fn entry_with_probe_count<E>(
        &mut self,
        key: Hashed<K>,
        charge: impl FnMut() -> Result<(), E>,
    ) -> (Result<Entry<'_, K, CELLS_PER_ROW>, E>, usize) {
        let mut inspected = 0;
        let result = self.entry_inner(key, charge, Some(&mut inspected));
        (result, inspected)
    }

    fn entry_inner<E>(
        &mut self,
        key: Hashed<K>,
        charge: impl FnMut() -> Result<(), E>,
        inspected: Option<&mut usize>,
    ) -> Result<Entry<'_, K, CELLS_PER_ROW>, E> {
        Ok(match self.probe(key.as_ref(), charge, inspected)? {
            Probe::Found(position) => Entry::Found(position),
            Probe::Empty(bucket) => Entry::Vacant(Vacant { index: self, key, bucket }),
        })
    }

    /// Undo previously admitted appends, in reverse order, without tombstones.
    pub fn truncate(&mut self, length: usize) {
        while self.rows.len() > length {
            let row = self.rows.pop().unwrap();
            self.buckets[usize::from(row.bucket)] = 0;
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
