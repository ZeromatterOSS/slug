//! Weak reuse of checked immutable slices within a workspace.

use std::cell::Cell;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::Weak;

pub(super) struct PackingWork(Cell<usize>);

impl PackingWork {
    pub(super) fn new(remaining: usize) -> Self {
        Self(Cell::new(remaining))
    }

    pub(super) fn remaining(&self) -> usize {
        self.0.get()
    }

    pub(super) fn pay(&self, visits: usize) -> Option<()> {
        self.0.set(self.remaining().checked_sub(visits)?);
        Some(())
    }

    pub(super) fn equal(&self, left: &[u64], right: &[u64]) -> bool {
        std::ptr::eq(left, right)
            || (left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(a, b)| self.pay(1).is_some() && a == b))
    }
}

#[derive(Debug)]
pub(super) struct SharedSlices<T> {
    state: Mutex<SliceState<T>>,
    byte_limit: usize,
    retire_cold: bool,
}

#[derive(Debug)]
struct SliceState<T> {
    entries: fxhash::FxHashMap<u64, SliceEntry<T>>,
    slice_bytes: usize,
    table_bytes: usize,
    until_prune: usize,
}

#[derive(Debug)]
struct SliceEntry<T> {
    slice: Weak<[T]>,
    bytes: u32,
    recently_reused: bool,
}

impl<T> Default for SliceState<T> {
    fn default() -> Self {
        Self {
            entries: fxhash::FxHashMap::default(),
            slice_bytes: 0,
            table_bytes: 0,
            until_prune: 0,
        }
    }
}

impl<T> SliceState<T> {
    fn growth_bytes(&self) -> usize {
        if self.entries.len() < self.entries.capacity() {
            return 0;
        }
        let buckets = ((self.entries.len() + 1) * 4).next_power_of_two();
        buckets * (size_of::<(u64, SliceEntry<T>)>() + 1) + 32
    }

    fn fits(&self, bytes: usize, limit: usize) -> bool {
        self.slice_bytes + self.table_bytes + self.growth_bytes() + bytes <= limit
    }

    fn prune(&mut self, retire_cold: bool) {
        // Leave room for a batch of offers. During a pressure sweep, exact
        // hits protect their entries until the next sweep. Removing a weak
        // entry leaves the owning arenas and their backing proofs intact.
        let reserve = self.slice_bytes / 4;
        let mut freed = 0;
        self.entries.retain(|_, entry| {
            if entry.slice.strong_count() == 0
                || (retire_cold && !entry.recently_reused && freed < reserve)
            {
                freed += entry.bytes as usize;
                false
            } else {
                entry.recently_reused = false;
                true
            }
        });
        self.slice_bytes -= freed;
        self.until_prune = if retire_cold {
            self.entries.capacity().div_ceil(4)
        } else {
            self.entries.len()
        };
    }
}

impl<T> SharedSlices<T> {
    pub(super) fn new(byte_limit: usize) -> Self {
        Self {
            state: Mutex::default(),
            byte_limit,
            retire_cold: false,
        }
    }

    pub(super) fn with_cold_retirement(byte_limit: usize) -> Self {
        Self {
            retire_cold: true,
            ..Self::new(byte_limit)
        }
    }

    pub(super) fn find(&self, hash: u64, equal: impl FnOnce(&[T]) -> bool) -> Option<Arc<[T]>> {
        let mut state = self.state.lock().expect("publication slice storage");
        let entry = state.entries.get_mut(&hash)?;
        let prior = entry.slice.upgrade()?;
        if !equal(&prior) {
            return None;
        }
        entry.recently_reused = true;
        Some(prior)
    }

    pub(super) fn share(
        &self,
        hash: u64,
        bytes: usize,
        equal: impl FnOnce(&[T]) -> bool,
        create: impl FnOnce() -> Arc<[T]>,
    ) -> Option<Arc<[T]>> {
        self.try_share(hash, bytes, equal, || Some(create()))
    }

    pub(super) fn try_share(
        &self,
        hash: u64,
        bytes: usize,
        equal: impl FnOnce(&[T]) -> bool,
        create: impl FnOnce() -> Option<Arc<[T]>>,
    ) -> Option<Arc<[T]>> {
        let entry_bytes = u32::try_from(bytes).ok()?;
        let mut state = self.state.lock().expect("publication slice storage");
        if let Some(entry) = state.entries.get_mut(&hash) {
            if let Some(prior) = entry.slice.upgrade() {
                if equal(&prior) {
                    entry.recently_reused = true;
                    return Some(prior);
                }
                return None;
            }
            state.slice_bytes -= state.entries.remove(&hash).expect("present entry").bytes as usize;
        }
        let delayed_prune = state.until_prune != 0;
        if !state.fits(bytes, self.byte_limit) {
            if bytes > self.byte_limit.saturating_sub(state.table_bytes) {
                return None;
            }
            if delayed_prune {
                state.until_prune -= 1;
                return None;
            }
            state.prune(self.retire_cold);
            if !state.fits(bytes, self.byte_limit) {
                return None;
            }
        } else if self.retire_cold && delayed_prune {
            state.until_prune -= 1;
        }
        let slice = create()?;
        let growth = state.growth_bytes();
        if growth != 0 {
            state.entries.try_reserve(1).ok()?;
            state.table_bytes = state.table_bytes.max(growth);
        }
        state.entries.insert(
            hash,
            SliceEntry {
                slice: Arc::downgrade(&slice),
                bytes: entry_bytes,
                recently_reused: false,
            },
        );
        state.slice_bytes += bytes;
        Some(slice)
    }
}

#[test]
fn pressure_retires_cold_entries_and_keeps_recent_exact_hits() {
    let slices: [Arc<[u64]>; 4] = std::array::from_fn(|value| Arc::from([value as u64; 8]));
    let bytes = std::mem::size_of_val(&*slices[0]) + 2 * size_of::<usize>();
    let limit = SliceState::<u64>::default().growth_bytes() + 3 * bytes;
    let storage = SharedSlices::with_cold_retirement(limit);
    let share = |key: usize| {
        let slice = &slices[key];
        storage.share(
            key as u64,
            bytes,
            |prior| prior == &**slice,
            || slice.clone(),
        )
    };
    for key in 0..3 {
        assert!(Arc::ptr_eq(&share(key).unwrap(), &slices[key]));
    }
    assert!(Arc::ptr_eq(&share(0).unwrap(), &slices[0]));
    assert!(Arc::ptr_eq(&share(3).unwrap(), &slices[3]));
    let state = storage.state.lock().unwrap();
    assert!(state.entries.contains_key(&0));
    assert_eq!(state.entries.len(), 3);
    assert!(state.slice_bytes + state.table_bytes <= limit);
    let retired = (1..3)
        .find(|key| !state.entries.contains_key(&(*key as u64)))
        .unwrap();
    assert_eq!(&*slices[retired], &[retired as u64; 8]);
}

#[test]
fn scoped_slice_pool_checks_exact_equality_and_reclaims_dead_slices() {
    let first: Arc<[u64]> = Arc::from([1; 8]);
    let other: Arc<[u64]> = Arc::from([2; 8]);
    let bytes = std::mem::size_of_val(&*first) + 2 * size_of::<usize>();
    let storage = SharedSlices::new(SliceState::<u64>::default().growth_bytes() + bytes);
    let share = |slice: &Arc<[u64]>, key| {
        storage.share(key, bytes, |prior| prior == &**slice, || slice.clone())
    };
    assert!(Arc::ptr_eq(&share(&first, 1).unwrap(), &first));
    assert!(share(&other, 1).is_none());
    assert!(share(&other, 2).is_none());
    drop(first);
    let recovered = (0..2).find_map(|_| share(&other, 2)).unwrap();
    assert!(Arc::ptr_eq(&recovered, &other));
    assert_eq!(storage.state.lock().unwrap().entries.len(), 1);
}
