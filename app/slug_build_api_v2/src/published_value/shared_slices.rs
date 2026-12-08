//! Weak reuse of checked immutable slices within a workspace.

use std::mem::size_of;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::Weak;

#[derive(Debug)]
pub(super) struct SharedSlices<T> {
    state: Mutex<SliceState<T>>,
    byte_limit: usize,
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
    bytes: usize,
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

    fn prune(&mut self) {
        self.entries.retain(|_, entry| {
            if entry.slice.strong_count() == 0 {
                self.slice_bytes -= entry.bytes;
                false
            } else {
                true
            }
        });
        self.until_prune = self.entries.len();
    }
}

impl<T> SharedSlices<T> {
    pub(super) fn new(byte_limit: usize) -> Self {
        Self {
            state: Mutex::default(),
            byte_limit,
        }
    }

    pub(super) fn share(
        &self,
        hash: u64,
        bytes: usize,
        equal: impl FnOnce(&[T]) -> bool,
        create: impl FnOnce() -> Arc<[T]>,
    ) -> Option<Arc<[T]>> {
        let mut state = self.state.lock().expect("publication slice storage");
        if let Some(entry) = state.entries.get(&hash) {
            if let Some(prior) = entry.slice.upgrade() {
                return equal(&prior).then_some(prior);
            }
            state.slice_bytes -= state.entries.remove(&hash).expect("present entry").bytes;
        }
        if !state.fits(bytes, self.byte_limit) {
            if state.until_prune != 0 {
                state.until_prune -= 1;
                return None;
            }
            state.prune();
            if !state.fits(bytes, self.byte_limit) {
                return None;
            }
        }
        let growth = state.growth_bytes();
        if growth != 0 {
            state.entries.try_reserve(1).ok()?;
            state.table_bytes = state.table_bytes.max(growth);
        }
        let slice = create();
        state.entries.insert(
            hash,
            SliceEntry {
                slice: Arc::downgrade(&slice),
                bytes,
            },
        );
        state.slice_bytes += bytes;
        Some(slice)
    }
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
