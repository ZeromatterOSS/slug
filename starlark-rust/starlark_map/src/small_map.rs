/*
 * Copyright 2019 The Starlark in Rust Authors.
 * Copyright (c) Facebook, Inc. and its affiliates.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     https://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! A Map with deterministic iteration order that specializes its storage based on the number of
//! entries to optimize memory. This is essentially `IndexMap` with two changes:
//! * no index is created for small maps
//! * short hashes are stored next to keys

use std::fmt;
use std::fmt::Debug;
use std::hash::Hash;
use std::hash::Hasher;
use std::marker::PhantomData;
use std::mem;

use allocative::Allocative;
use dupe::Dupe;
use equivalent::Equivalent;
#[cfg(feature = "pagable")]
use pagable::Pagable;
#[cfg(feature = "pagable")]
use pagable::PagableDeserialize;
#[cfg(feature = "pagable")]
use pagable::PagableSerialize;
use serde::Deserialize;
use serde::Serialize;

use crate::StarlarkHashValue;
use crate::hashed::Hashed;
pub use crate::small_map::iter::IntoIter;
pub use crate::small_map::iter::IntoIterHashed;
pub use crate::small_map::iter::IntoKeys;
pub use crate::small_map::iter::IntoValues;
pub use crate::small_map::iter::Iter;
pub use crate::small_map::iter::IterHashed;
pub use crate::small_map::iter::IterMut;
pub use crate::small_map::iter::IterMutUnchecked;
pub use crate::small_map::iter::Keys;
pub use crate::small_map::iter::Values;
pub use crate::small_map::iter::ValuesMut;
use crate::vec_map::VecMap;
use crate::vec2::Vec2AllocationError;

mod index;
mod iter;
use index::Index;

/// Max size of a map when we do not create an index.
/// 32 is the value where `slug cquery some-target` is the fastest and consumes the least memory.
/// Note the test was performed for slug-specific patterns.
/// On nightly we use SIMD to speed up the search, so use 16 on stable to be safe.
#[cfg(rust_nightly)]
const NO_INDEX_THRESHOLD: usize = 32;
#[cfg(not(rust_nightly))]
const NO_INDEX_THRESHOLD: usize = 16;

const ORDERED_HASH_BUCKET_BITS: u32 = 7;
const ORDERED_HASH_BUCKETS_PER_PARTITION: usize = 1 << ORDERED_HASH_BUCKET_BITS;
const ORDERED_HASH_BUCKETS: usize = 2 * ORDERED_HASH_BUCKETS_PER_PARTITION;
const ORDERED_HASHES_PER_VISIT: usize = 4;

fn ordered_hash_batch_partition(hash: StarlarkHashValue) -> usize {
    let promoted = hash.promote();
    // Keep all eight bits of the old bucket across the two indices. The
    // second index adds the six highest bits to bit seven of the old bucket.
    let old_bucket = promoted as u8 as usize;
    let high_bits = (promoted >> (u64::BITS - (ORDERED_HASH_BUCKET_BITS - 1))) as usize;
    old_bucket | (high_bits << (ORDERED_HASH_BUCKET_BITS + 1))
}

/// A bounded construction failure. No partial map is returned.
#[derive(Debug, PartialEq, Eq)]
pub enum BoundedMapError<E> {
    /// The caller's row production, comparison or admission failed.
    Operation(E),
    /// The requested layout or cumulative allocation size overflowed.
    SizeOverflow,
    /// A fallible host allocation failed.
    AllocationFailed,
    /// The input produced a different number of rows than declared.
    RowCountMismatch,
}

/// A map with deterministic iteration order.
///
/// This map is similar to [`indexmap::IndexMap`](https://docs.rs/indexmap)
/// with the following differences:
/// - [Small hashes](StarlarkHashValue) are stored next to keys
/// - Index is not created for small maps
#[repr(C)]
#[derive(Clone, Allocative)]
pub struct SmallMap<K, V> {
    entries: VecMap<K, V>,
    /// Map a key to the index in `entries`.
    /// This field is initialized when the size of the map exceeds `NO_INDEX_THRESHOLD`.
    index: Option<Box<Index>>,
}

/// A paid append into existing capacity. Dropping it leaves the map unchanged.
#[doc(hidden)]
#[repr(transparent)]
pub struct PreparedReservedAppend<'a, K, V>(&'a mut SmallMap<K, V>);

impl<K, V> PreparedReservedAppend<'_, K, V> {
    /// Append a canonically hashed key already proved absent from this map.
    pub fn commit(self, key: Hashed<K>, value: V) {
        let map = self.0;
        let len = map.len();
        if let Some(index) = &mut map.index {
            index.insert_reserved_prepaid(key.hash().promote(), len);
        }
        map.entries.insert_hashed_unique_unchecked(key, value);
    }
}

impl<K, V> Default for SmallMap<K, V> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Debug, V: Debug> Debug for SmallMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl<K, V> SmallMap<K, V> {
    /// Empty map.
    #[inline]
    pub const fn new() -> Self {
        Self {
            entries: VecMap::new(),
            index: None,
        }
    }

    /// Create an empty map with specified capacity.
    #[inline]
    pub fn with_capacity(n: usize) -> Self {
        if n <= NO_INDEX_THRESHOLD {
            SmallMap {
                entries: VecMap::with_capacity(n),
                index: None,
            }
        } else {
            SmallMap {
                entries: VecMap::with_capacity(n),
                index: Some(Box::new(Index::with_capacity(n))),
            }
        }
    }

    /// Build an ordinary insertion-ordered map from validated unique rows.
    ///
    /// Each key must be unique and carry its existing canonical hash. Row
    /// production and payloads must already be admitted by the caller.
    /// `charge` receives work units and requested host allocation bytes
    /// before either is used. A failure drops all local entries and storage.
    pub fn try_from_unique_hashed_rows<E>(
        count: usize,
        rows: impl IntoIterator<Item = (Hashed<K>, V)>,
        charge: impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<Self, BoundedMapError<E>> {
        Self::try_from_unique_hashed_fallible_rows(count, rows.into_iter().map(Ok), charge)
    }

    /// Admit the ordered map before requesting fallible, prehashed unique rows.
    /// Stop on the first failed row. Row construction owns its work and payloads.
    pub fn try_from_unique_hashed_fallible_rows<E>(
        count: usize,
        rows: impl IntoIterator<Item = Result<(Hashed<K>, V), E>>,
        mut charge: impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<Self, BoundedMapError<E>> {
        let mut map = Self::try_with_capacity_bounded(count, &mut charge)?;
        let mut rows = rows.into_iter();
        for _ in 0..count {
            charge(1, 0).map_err(BoundedMapError::Operation)?;
            let (key, value) = rows
                .next()
                .ok_or(BoundedMapError::RowCountMismatch)?
                .map_err(BoundedMapError::Operation)?;
            map.push_fresh_hashed_row(key, value, &mut charge)?;
        }
        charge(1, 0).map_err(BoundedMapError::Operation)?;
        if rows.next().is_some() {
            return Err(BoundedMapError::RowCountMismatch);
        }
        Ok(map)
    }

    /// Append an absent key with its canonical hash after admitting storage and
    /// probe work. Failed admission leaves existing entries and storage intact.
    /// The caller must establish absence and admit production of the new row.
    pub fn try_insert_unique_hashed_bounded<E>(
        &mut self,
        key: Hashed<K>,
        value: V,
        mut charge: impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<(), BoundedMapError<E>>
    where
        K: Dupe,
        V: Dupe,
    {
        let len = self.len();
        let next_len = len.checked_add(1).ok_or(BoundedMapError::SizeOverflow)?;
        let capacity = self.entries.capacity();
        let index_has_room = self
            .index
            .as_ref()
            .map_or(next_len <= NO_INDEX_THRESHOLD, |index| {
                index.has_spare_capacity()
            });
        charge(1, 0).map_err(BoundedMapError::Operation)?;
        if next_len <= capacity && index_has_room {
            if let Some(index) = &mut self.index {
                index.insert_reserved_bounded(key.hash().promote(), len, &mut charge)?;
            }
            self.entries.insert_hashed_unique_unchecked(key, value);
            return Ok(());
        }

        let capacity = if next_len > capacity {
            capacity
                .checked_mul(2)
                .ok_or(BoundedMapError::SizeOverflow)?
                .max(next_len)
        } else {
            capacity
        };
        // Walk, copy and retire guard handles using their existing canonical hashes.
        charge(len, 0).map_err(BoundedMapError::Operation)?;
        let mut grown = Self::try_with_capacity_bounded(capacity, &mut charge)?;
        for (existing, value) in self.iter_hashed() {
            grown.push_fresh_hashed_row(existing.cloned(), value.dupe(), &mut charge)?;
        }
        grown.push_fresh_hashed_row(key, value, &mut charge)?;
        *self = grown;
        Ok(())
    }

    /// Prepay one append of a known absent key without changing the map.
    /// The exclusive borrow protects the reserved row and index capacity
    /// until the caller can commit its other work.
    #[doc(hidden)]
    pub fn prepare_unique_reserved_append<E>(
        &mut self,
        mut charge: impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<PreparedReservedAppend<'_, K, V>, BoundedMapError<E>> {
        let len = self.len();
        if len == self.entries.capacity() {
            return Err(BoundedMapError::SizeOverflow);
        }
        charge(2, 0).map_err(BoundedMapError::Operation)?;
        if let Some(index) = &self.index {
            if !index.has_spare_capacity() {
                return Err(BoundedMapError::SizeOverflow);
            }
            index.charge_lookup_probe(&mut charge)?;
        } else if len == NO_INDEX_THRESHOLD {
            return Err(BoundedMapError::SizeOverflow);
        }
        Ok(PreparedReservedAppend(self))
    }

    /// Append a known absent key using existing row and index capacity.
    /// Reserve probe work for the insertion and a possible immediate pop.
    /// A capacity or work refusal leaves the map unchanged.
    #[doc(hidden)]
    pub fn try_push_reversible_reserved<E>(
        &mut self,
        key: Hashed<K>,
        value: V,
        mut charge: impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<(), BoundedMapError<E>> {
        let len = self.len();
        if len == self.entries.capacity() {
            return Err(BoundedMapError::SizeOverflow);
        }
        charge(2, 0).map_err(BoundedMapError::Operation)?;
        if let Some(index) = &mut self.index {
            if !index.has_spare_capacity() {
                return Err(BoundedMapError::SizeOverflow);
            }
            index.charge_reserved_pop(&mut charge)?;
            index.insert_reserved_bounded(key.hash().promote(), len, &mut charge)?;
        } else if len == NO_INDEX_THRESHOLD {
            return Err(BoundedMapError::SizeOverflow);
        }
        self.entries.insert_hashed_unique_unchecked(key, value);
        Ok(())
    }

    /// Build an insertion-ordered map from fallible rows with canonical hashes.
    /// An equal key keeps its original slot and key and receives the last value.
    ///
    /// `charge` admits storage, row advances and lookup work. `keys_equal` must
    /// agree with the canonical hashes. Admit row production and input-dependent
    /// work in `keys_equal` separately.
    /// The iterator must yield exactly `count` successful rows on success.
    pub fn try_from_hashed_rows<E>(
        count: usize,
        rows: impl IntoIterator<Item = Result<(Hashed<K>, V), E>>,
        mut keys_equal: impl FnMut(&K, &K) -> Result<bool, E>,
        mut charge: impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<Self, BoundedMapError<E>> {
        let mut map = Self::try_with_capacity_bounded(count, &mut charge)?;
        let mut rows = rows.into_iter();
        for _ in 0..count {
            charge(1, 0).map_err(BoundedMapError::Operation)?;
            let (key, value) = rows
                .next()
                .ok_or(BoundedMapError::RowCountMismatch)?
                .map_err(BoundedMapError::Operation)?;
            let existing = map.find_hashed_bounded(
                key.hash(),
                |existing| keys_equal(existing, key.key()),
                &mut charge,
            )?;
            if let Some(i) = existing {
                // SAFETY: The lookup returned a live row of this map.
                *unsafe { map.entries.get_unchecked_mut(i).1 } = value;
            } else {
                map.push_fresh_hashed_row(key, value, &mut charge)?;
            }
        }
        charge(1, 0).map_err(BoundedMapError::Operation)?;
        if rows
            .next()
            .transpose()
            .map_err(BoundedMapError::Operation)?
            .is_some()
        {
            return Err(BoundedMapError::RowCountMismatch);
        }
        Ok(map)
    }

    fn fresh_index_allocation(count: usize) -> Option<(usize, usize)> {
        if count > NO_INDEX_THRESHOLD {
            Index::fresh_allocation(count)
        } else {
            Some((0, 0))
        }
    }

    fn fresh_allocation(count: usize) -> Option<(usize, usize)> {
        let (work, index) = Self::fresh_index_allocation(count)?;
        Some((
            work,
            VecMap::<K, V>::checked_backing_bytes(count)?.checked_add(index)?,
        ))
    }

    /// Whether two fresh reservations use the same index bytes and initialization work.
    #[doc(hidden)]
    pub fn same_reserved_index_capacity(before: usize, after: usize) -> bool {
        Self::fresh_index_allocation(before)
            .zip(Self::fresh_index_allocation(after))
            .is_some_and(|(before, after)| before == after)
    }

    /// Initialization work and backing storage for a fresh capacity reservation.
    #[doc(hidden)]
    pub fn fresh_reservation_quote(count: usize) -> Option<(usize, usize)> {
        Self::fresh_allocation(count)
    }

    /// Backing storage for a fresh capacity reservation, excluding key/value payloads.
    #[doc(hidden)]
    pub fn storage_bytes_for_capacity(count: usize) -> Option<usize> {
        Self::fresh_allocation(count).map(|(_, bytes)| bytes)
    }

    /// Reserve an empty map after admitting its exact allocation and initialization.
    #[doc(hidden)]
    pub fn try_with_capacity_bounded<E>(
        count: usize,
        charge: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<Self, BoundedMapError<E>> {
        let (work, bytes) = Self::fresh_allocation(count).ok_or(BoundedMapError::SizeOverflow)?;
        charge(work, bytes).map_err(BoundedMapError::Operation)?;

        let entries = VecMap::try_with_capacity(count).map_err(|error| match error {
            Vec2AllocationError::SizeOverflow => BoundedMapError::SizeOverflow,
            Vec2AllocationError::AllocationFailed => BoundedMapError::AllocationFailed,
        })?;
        let index = (count > NO_INDEX_THRESHOLD)
            .then(|| Index::try_with_capacity::<E>(count))
            .transpose()?;
        Ok(Self { entries, index })
    }

    fn push_fresh_hashed_row<E>(
        &mut self,
        key: Hashed<K>,
        value: V,
        charge: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<(), BoundedMapError<E>> {
        if let Some(index) = &mut self.index {
            index.insert_fresh(key.hash().promote(), self.entries.len(), charge)?;
        }
        self.entries.insert_hashed_unique_unchecked(key, value);
        Ok(())
    }

    /// Find the insertion-order index while paying the same probes as a value lookup.
    #[doc(hidden)]
    pub fn find_hashed_bounded<E>(
        &self,
        hash: StarlarkHashValue,
        mut keys_equal: impl FnMut(&K) -> Result<bool, E>,
        charge: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<Option<usize>, BoundedMapError<E>> {
        if let Some(index) = &self.index {
            index.charge_lookup_probe(charge)?;
        } else {
            charge(self.entries.len(), 0).map_err(BoundedMapError::Operation)?;
        }
        let mut failure = None;
        let slot = self.get_index_of_hashed_raw(hash, |existing| {
            match charge(1, 0).and_then(|()| keys_equal(existing)) {
                Ok(equal) => equal,
                Err(error) => {
                    // Stop the underlying bool-only lookup immediately and
                    // return the refusal before using the lookup result.
                    failure = Some(error);
                    true
                }
            }
        });
        match failure {
            Some(error) => Err(BoundedMapError::Operation(error)),
            None => Ok(slot),
        }
    }

    /// The control-probe debit of one bounded hash lookup, before any
    /// candidate equality checks. Inspecting the quote does not probe the map.
    #[doc(hidden)]
    pub fn bounded_lookup_scan_work(&self) -> Option<usize> {
        let Some(index) = &self.index else {
            return Some(self.entries.len());
        };
        let mut visits = 0;
        index.charge_lookup_probe(&mut |work, _| {
            visits = work;
            Ok::<(), std::convert::Infallible>(())
        }).ok()?;
        Some(visits)
    }

    /// Fixed scratch for one exact scan of the existing ordered full hashes.
    #[doc(hidden)]
    pub const fn ordered_hash_batch_control_bytes<const N: usize>() -> usize {
        mem::size_of::<[u32; ORDERED_HASH_BUCKETS]>() + mem::size_of::<[Option<usize>; N]>()
            + mem::size_of::<[usize; 8]>()
    }

    /// Fixed work for a full ordered scan with at least one active hash.
    /// Each four-word group covers two fixed mask probes per stored hash.
    /// Surviving candidates are charged separately as they are checked.
    /// An empty map or zero-width batch only pays the key-count pass.
    #[doc(hidden)]
    pub fn ordered_hash_batch_scan_work<const N: usize>(&self) -> Option<usize> {
        if N > u32::BITS as usize {
            return None;
        }
        if N == 0 || self.is_empty() {
            return Some(N);
        }
        Some(ORDERED_HASH_BUCKETS + 2 * N + self.len().div_ceil(ORDERED_HASHES_PER_VISIT))
    }

    /// Probe up to 32 keys using the existing insertion-order full-hash lane.
    /// Pay before each fixed group of up to four stored hashes, including
    /// two mask probes per hash, and before each surviving candidate check.
    /// A returned miss proves absence from the entire borrowed map.
    #[doc(hidden)]
    pub fn find_hashed_ordered_batch<const N: usize, E>(
        &self,
        hashes: &[Option<StarlarkHashValue>; N],
        mut keys_equal: impl FnMut(usize, &K) -> Result<bool, E>,
        charge: &mut impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<[Option<usize>; N], BoundedMapError<E>> {
        if N > u32::BITS as usize {
            return Err(BoundedMapError::SizeOverflow);
        }
        charge(N, 0).map_err(BoundedMapError::Operation)?;
        let mut result = [None; N];
        if self.is_empty() || hashes.iter().all(Option::is_none) {
            return Ok(result);
        }
        // Initialization pays for the same 256 mask cells and the bounded
        // request pass, which writes at most two cells per active request.
        charge(ORDERED_HASH_BUCKETS + N, 0).map_err(BoundedMapError::Operation)?;
        let mut buckets = [[0u32; ORDERED_HASH_BUCKETS_PER_PARTITION]; 2];
        let mut active = 0u32;
        for (position, hash) in hashes.iter().enumerate() {
            if let Some(hash) = hash {
                let partition = ordered_hash_batch_partition(*hash);
                let bit = 1 << position;
                buckets[0][partition & (ORDERED_HASH_BUCKETS_PER_PARTITION - 1)] |= bit;
                buckets[1][partition >> ORDERED_HASH_BUCKET_BITS] |= bit;
                active |= bit;
            }
        }
        for (group, stored) in self
            .entries
            .stored_hashes()
            .chunks(ORDERED_HASHES_PER_VISIT)
            .enumerate()
        {
            charge(1, 0).map_err(BoundedMapError::Operation)?;
            for (offset, &hash) in stored.iter().enumerate() {
                let partition = ordered_hash_batch_partition(hash);
                let mut candidates = buckets[0][partition & (ORDERED_HASH_BUCKETS_PER_PARTITION - 1)]
                    & buckets[1][partition >> ORDERED_HASH_BUCKET_BITS]
                    & active;
                while candidates != 0 {
                    charge(1, 0).map_err(BoundedMapError::Operation)?;
                    let candidate = candidates.trailing_zeros() as usize;
                    let bit = 1 << candidate;
                    candidates &= !bit;
                    if hashes[candidate] != Some(hash) {
                        continue;
                    }
                    let row = group * ORDERED_HASHES_PER_VISIT + offset;
                    let (key, _) = self.entries.get_index(row).expect("ordered stored hash row");
                    if keys_equal(candidate, key).map_err(BoundedMapError::Operation)? {
                        result[candidate] = Some(row);
                        active &= !bit;
                    }
                }
                if active == 0 {
                    return Ok(result);
                }
            }
        }
        Ok(result)
    }

    /// Find a prehashed key after admitting control scans and candidate checks.
    /// Key hashing and any input-dependent equality work are caller-owned.
    pub fn get_hashed_bounded<E>(
        &self,
        hash: StarlarkHashValue,
        keys_equal: impl FnMut(&K) -> Result<bool, E>,
        mut charge: impl FnMut(usize, usize) -> Result<(), E>,
    ) -> Result<Option<&V>, BoundedMapError<E>> {
        let slot = self.find_hashed_bounded(hash, keys_equal, &mut charge)?;
        // SAFETY: The lookup returned a live row of this map.
        Ok(slot.map(|index| unsafe { self.entries.get_unchecked(index).1 }))
    }

    /// Verify that the map is internally consistent.
    #[cfg(test)]
    fn assert_invariants(&self)
    where
        K: Eq,
    {
        if let Some(index) = &self.index {
            assert_eq!(index.len(), self.entries.len());
            for (i, (k, _)) in self.entries.iter_hashed().enumerate() {
                let j = *index
                    .find(k.hash().promote(), |j| {
                        &self.entries.get_index(*j).unwrap().0 == k.key()
                    })
                    .unwrap();
                assert_eq!(i, j);
            }
        } else {
            assert!(self.entries.len() <= NO_INDEX_THRESHOLD);
        }
    }

    /// Drop the index if the map is too small, and the index is not really needed.
    ///
    /// We don't allocate index prematurely when we add entries the map,
    /// but we keep it allocated when we remove entries from the map.
    ///
    /// This function allows to reclaim memory after some entries are removed.
    pub fn maybe_drop_index(&mut self) {
        if self.entries.len() <= NO_INDEX_THRESHOLD {
            self.index = None;
        }
    }

    /// Key references iterator.
    #[inline]
    pub fn keys(&self) -> Keys<'_, K, V> {
        Keys {
            iter: self.entries.keys(),
        }
    }

    /// Value references iterator.
    #[inline]
    pub fn values(&self) -> Values<'_, K, V> {
        Values {
            iter: self.entries.values(),
        }
    }

    /// Key owned iterator.
    #[inline]
    pub fn into_keys(self) -> IntoKeys<K, V> {
        IntoKeys {
            iter: self.entries.into_iter(),
        }
    }

    /// Value owned iterator.
    #[inline]
    pub fn into_values(self) -> IntoValues<K, V> {
        IntoValues {
            iter: self.entries.into_iter(),
        }
    }

    /// Mutable value references iterator.
    #[inline]
    pub fn values_mut(&mut self) -> ValuesMut<'_, K, V> {
        ValuesMut {
            iter: self.entries.values_mut(),
        }
    }

    /// Entry references iterator.
    #[inline]
    pub fn iter(&self) -> Iter<'_, K, V> {
        Iter {
            iter: self.entries.iter(),
        }
    }

    /// Entry references with hashes iterator.
    #[inline]
    pub fn iter_hashed(&self) -> IterHashed<'_, K, V> {
        IterHashed {
            iter: self.entries.iter_hashed(),
        }
    }

    /// Entries with hashes iterator.
    #[inline]
    pub fn into_iter_hashed(self) -> IntoIterHashed<K, V> {
        IntoIterHashed {
            iter: self.entries.into_iter_hashed(),
        }
    }

    /// Mutable entry references iterator.
    #[inline]
    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        IterMut {
            iter: self.entries.iter_mut(),
        }
    }

    /// Mutable entry references iterator, with mutable key references.
    ///
    /// This operation is memory safe, but otherwise no guarantees
    /// if keys are mutated inconsistently (hash or equality changes).
    #[inline]
    pub fn iter_mut_unchecked(&mut self) -> IterMutUnchecked<'_, K, V> {
        IterMutUnchecked {
            iter: self.entries.iter_mut_unchecked(),
        }
    }

    /// Entries iterator.
    #[inline]
    fn into_iter(self) -> IntoIter<K, V> {
        IntoIter {
            iter: self.entries.into_iter(),
        }
    }

    /// Query the map by a prehashed key.
    #[inline]
    pub fn get_hashed<Q>(&self, key: Hashed<&Q>) -> Option<&V>
    where
        Q: Equivalent<K> + ?Sized,
    {
        self.get_index_of_hashed(key)
            .map(|index| unsafe { self.entries.get_unchecked(index).1 })
    }

    /// Same as `get_hashed`, byt takes key by value instead of by reference.
    /// Sometimes it generates slightly better code for small values.
    #[inline]
    pub fn get_hashed_by_value<Q>(&self, key: Hashed<Q>) -> Option<&V>
    where
        Q: Equivalent<K>,
    {
        self.get_index_of_hashed_by_value(key)
            .map(|index| unsafe { self.entries.get_unchecked(index).1 })
    }

    /// Query the map by a given key.
    #[inline]
    pub fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        Q: Hash + Equivalent<K> + ?Sized,
    {
        self.get_hashed(Hashed::new(key))
    }

    /// Query the map by a given key, return an index of the entry
    /// along with the entry key and value.
    #[inline]
    pub fn get_full<Q>(&self, key: &Q) -> Option<(usize, &K, &V)>
    where
        Q: Hash + Equivalent<K> + ?Sized,
    {
        self.get_full_hashed(Hashed::new(key))
    }

    /// Query the map by a given key, return an index of the entry
    /// along with the entry key and value.
    #[inline]
    pub fn get_full_hashed<Q>(&self, key: Hashed<&Q>) -> Option<(usize, &K, &V)>
    where
        Q: Equivalent<K> + ?Sized,
    {
        self.get_index_of_hashed(key).map(|index| {
            let (key, value) = unsafe { self.entries.get_unchecked(index) };
            (index, *key.key(), value)
        })
    }

    #[inline]
    fn get_index_of_hashed_raw_with_index(
        &self,
        hash: StarlarkHashValue,
        mut eq: impl FnMut(&K) -> bool,
        index: &Index,
    ) -> Option<usize> {
        index
            .find(hash.promote(), |&index| unsafe {
                eq(self.entries.get_unchecked(index).0.key())
            })
            .copied()
    }

    #[inline]
    pub(crate) fn get_index_of_hashed_raw(
        &self,
        hash: StarlarkHashValue,
        eq: impl FnMut(&K) -> bool,
    ) -> Option<usize> {
        match &self.index {
            None => self.entries.get_index_of_hashed_raw(hash, eq),
            Some(index) => self.get_index_of_hashed_raw_with_index(hash, eq, index),
        }
    }

    /// Find the index of the given hashed key.
    #[inline]
    pub fn get_index_of_hashed<Q>(&self, key: Hashed<&Q>) -> Option<usize>
    where
        Q: Equivalent<K> + ?Sized,
    {
        self.get_index_of_hashed_raw(key.hash(), |k| key.key().equivalent(k))
    }

    /// Get the index of the entry given a hashed key.
    #[inline]
    pub fn get_index_of_hashed_by_value<Q>(&self, key: Hashed<Q>) -> Option<usize>
    where
        Q: Equivalent<K>,
    {
        self.get_index_of_hashed_raw(key.hash(), |k| key.key().equivalent(k))
    }

    /// Find an entry by an index.
    #[inline]
    pub fn get_index(&self, index: usize) -> Option<(&K, &V)> {
        self.entries.get_index(index)
    }

    /// Borrow a value by its already resolved insertion-order index.
    #[doc(hidden)]
    pub fn get_index_value_mut(&mut self, index: usize) -> Option<&mut V> {
        self.entries.get_index_value_mut(index)
    }

    /// The an entry index by a given key.
    #[inline]
    pub fn get_index_of<Q>(&self, key: &Q) -> Option<usize>
    where
        Q: Hash + Equivalent<K> + ?Sized,
    {
        self.get_index_of_hashed(Hashed::new(key))
    }

    /// Find a mutable value by a hashed key.
    #[inline]
    pub fn get_mut_hashed<Q>(&mut self, key: Hashed<&Q>) -> Option<&mut V>
    where
        Q: Equivalent<K> + ?Sized,
    {
        let i = self.get_index_of_hashed(key)?;
        debug_assert!(i < self.entries.len());
        Some(unsafe { self.entries.get_unchecked_mut(i).1 })
    }

    /// Find the entry by a given key.
    #[inline]
    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        Q: Hash + Equivalent<K> + ?Sized,
    {
        self.get_mut_hashed(Hashed::new(key))
    }

    /// Find if an entry by a given prehashed key exists.
    #[inline]
    pub fn contains_key_hashed<Q>(&self, key: Hashed<&Q>) -> bool
    where
        Q: Equivalent<K> + ?Sized,
    {
        self.get_index_of_hashed(key).is_some()
    }

    /// Find if an entry by a given hashed key exists.
    #[inline]
    pub fn contains_key_hashed_by_value<Q>(&self, key: Hashed<Q>) -> bool
    where
        Q: Equivalent<K>,
    {
        self.get_index_of_hashed_by_value(key).is_some()
    }

    /// Find if an entry by a given key exists.
    #[inline]
    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        Q: Hash + Equivalent<K> + ?Sized,
    {
        self.contains_key_hashed(Hashed::new(key))
    }

    /// Reserve capacity for at least `additional` more elements to be inserted.
    #[inline]
    pub fn reserve(&mut self, additional: usize) {
        self.entries.reserve(additional);
        if let Some(index) = &mut self.index {
            index.reserve(additional, Self::hasher(&self.entries));
        } else if self.len() + additional > NO_INDEX_THRESHOLD {
            self.create_index(self.len() + additional);
        }
    }

    /// Preserve a pre-reserved allocation across one unique append. Tombstones
    /// can exhaust index growth credit despite spare entry capacity.
    #[doc(hidden)]
    pub fn prepare_reserved_append<E>(
        &mut self,
        charge_rebuild: impl FnOnce(usize) -> Result<(), E>,
    ) -> Result<(), BoundedMapError<E>> {
        if self.len() == self.entries.capacity() {
            return Err(BoundedMapError::SizeOverflow);
        }
        let len = self.len();
        let Some(index) = &mut self.index else {
            return if len < NO_INDEX_THRESHOLD {
                Ok(())
            } else {
                Err(BoundedMapError::SizeOverflow)
            };
        };
        if index.has_spare_capacity() {
            return Ok(());
        }
        if index.len() == 0 {
            return index.recover_empty_for_append(charge_rebuild);
        }
        let work = index
            .rebuild_work_for_append()
            .ok_or(BoundedMapError::SizeOverflow)?;
        charge_rebuild(work).map_err(BoundedMapError::Operation)?;
        self.rebuild_index();
        debug_assert!(self.index.as_ref().unwrap().has_spare_capacity());
        Ok(())
    }

    /// Grow only the ordered backing while the existing index covers the result.
    /// `headroom` pays the complete new backing during its overlap with the
    /// old one. Return its retained increment after the old backing retires.
    #[doc(hidden)]
    pub fn try_grow_reserved_ordered_rows<E>(
        &mut self,
        requested: usize,
        headroom: usize,
        charge_copy: impl FnOnce(usize) -> Result<(), E>,
    ) -> Result<Option<usize>, BoundedMapError<E>> {
        let Some(index) = &self.index else {
            return Ok(None);
        };
        let old_capacity = self.entries.capacity();
        let maximum = requested.min(index.reserved_capacity());
        if maximum <= old_capacity {
            return Ok(None);
        }
        let mut fits = old_capacity;
        let mut above = maximum.checked_add(1).ok_or(BoundedMapError::SizeOverflow)?;
        while above - fits > 1 {
            let candidate = fits + (above - fits) / 2;
            if VecMap::<K, V>::checked_backing_bytes(candidate).is_some_and(|bytes| bytes <= headroom) {
                fits = candidate;
            } else {
                above = candidate;
            }
        }
        if fits == old_capacity {
            return Ok(None);
        }
        let old_bytes = VecMap::<K, V>::checked_backing_bytes(old_capacity)
            .ok_or(BoundedMapError::SizeOverflow)?;
        let new_bytes = VecMap::<K, V>::checked_backing_bytes(fits)
            .ok_or(BoundedMapError::SizeOverflow)?;
        let retained = new_bytes.checked_sub(old_bytes).ok_or(BoundedMapError::SizeOverflow)?;
        charge_copy(self.entries.len()).map_err(BoundedMapError::Operation)?;
        let entries = VecMap::try_with_capacity(fits).map_err(|error| match error {
            Vec2AllocationError::SizeOverflow => BoundedMapError::SizeOverflow,
            Vec2AllocationError::AllocationFailed => BoundedMapError::AllocationFailed,
        })?;
        let old_entries = mem::replace(&mut self.entries, entries);
        for (key, value) in old_entries.into_iter_hashed() {
            // The unchanged index names these same insertion-order positions.
            self.entries.insert_hashed_unique_unchecked(key, value);
        }
        Ok(Some(retained))
    }

    /// Current map capacity.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.entries.capacity()
    }

    /// Conservative retained backing bytes, excluding inline `Self` and
    /// element-owned payloads. Includes spare entry capacity and the complete
    /// optional index allocation, even after removal or an empty clone.
    /// This borrowed query allocates nothing; arithmetic/layout overflow is
    /// reported as `None`.
    pub fn retained_storage_bytes_upper_bound(&self) -> Option<usize> {
        let entries = VecMap::<K, V>::checked_backing_bytes(self.entries.capacity())?;
        entries.checked_add(match &self.index {
            Some(index) => index.retained_storage_bytes_upper_bound()?,
            None => 0,
        })
    }

    /// Returns a reference to the first key-value pair.
    pub fn first(&self) -> Option<(&K, &V)> {
        self.iter().next()
    }

    /// Returns a reference to the last key-value pair.
    pub fn last(&self) -> Option<(&K, &V)> {
        self.iter().next_back()
    }

    #[cold]
    fn create_index(&mut self, capacity: usize) {
        debug_assert!(self.index.is_none());
        debug_assert!(capacity >= self.entries.len());
        let mut index = Index::with_capacity(capacity);
        for (i, (k, _)) in self.entries.iter_hashed().enumerate() {
            index.insert_unique(k.hash().promote(), i, |_| {
                unreachable!("Must have enough capacity")
            });
        }
        self.index = Some(Box::new(index));
    }

    /// Rebuild the index after entries are reordered or removed.
    fn rebuild_index(&mut self) {
        if let Some(index) = &mut self.index {
            index.clear();
            for (i, (k, _)) in self.entries.iter_hashed().enumerate() {
                index.insert_unique(k.hash().promote(), i, |_| {
                    unreachable!("Must have enough capacity")
                });
            }
        }
    }

    /// Hasher for index resize.
    #[inline(always)]
    fn hasher(entries: &VecMap<K, V>) -> impl Fn(&usize) -> u64 + '_ {
        move |&index| {
            debug_assert!(index < entries.len());
            unsafe { entries.get_unchecked(index).0.hash().promote() }
        }
    }

    /// Insert an entry into the map without checking for a duplicate key.
    #[inline]
    pub fn insert_hashed_unique_unchecked(&mut self, key: Hashed<K>, val: V) -> (&K, &mut V) {
        let hash = key.hash();
        let entry_index = self.entries.len();
        self.entries.insert_hashed_unique_unchecked(key, val);
        if let Some(index) = &mut self.index {
            index.insert_unique(hash.promote(), entry_index, Self::hasher(&self.entries));
        } else if self.entries.len() == NO_INDEX_THRESHOLD + 1 {
            self.create_index(self.entries.len());
        } else {
            debug_assert!(self.entries.len() < NO_INDEX_THRESHOLD + 1);
        }
        // SAFETY: We've just inserted an entry, so we know entries is not empty.
        unsafe {
            let (key, value) = self.entries.get_unchecked_mut(self.entries.len() - 1);
            (key.key(), value)
        }
    }

    /// Insert a key-value pair into the map.
    #[inline]
    pub fn insert_hashed(&mut self, key: Hashed<K>, val: V) -> Option<V>
    where
        K: Eq,
    {
        match self.get_index_of_hashed_raw(key.hash(), |k| key.key().equivalent(k)) {
            None => {
                self.insert_hashed_unique_unchecked(key, val);
                None
            }
            Some(i) => unsafe {
                debug_assert!(i < self.entries.len());
                Some(mem::replace(self.entries.get_unchecked_mut(i).1, val))
            },
        }
    }

    /// Insert a key-value pair into the map.
    #[inline]
    pub fn insert(&mut self, key: K, val: V) -> Option<V>
    where
        K: Hash + Eq,
    {
        self.insert_hashed(Hashed::new(key), val)
    }

    /// Insert a key-value pair into the map without checking for a duplicate key.
    #[inline]
    pub fn insert_unique_unchecked(&mut self, key: K, val: V) -> (&K, &mut V)
    where
        K: Hash,
    {
        self.insert_hashed_unique_unchecked(Hashed::new(key), val)
    }

    /// Remove the entry for the key.
    ///
    /// Time complexity of this operation is *O(N)* where *N* is the number of entries in the map.
    pub fn shift_remove_hashed<Q>(&mut self, key: Hashed<&Q>) -> Option<V>
    where
        Q: ?Sized + Equivalent<K>,
    {
        self.shift_remove_hashed_entry(key).map(|(_k, v)| v)
    }

    /// Remove the entry for the key.
    ///
    /// Time complexity of this operation is *O(N)* where *N* is the number of entries in the map.
    pub fn shift_remove_hashed_entry<Q>(&mut self, key: Hashed<&Q>) -> Option<(K, V)>
    where
        Q: ?Sized + Equivalent<K>,
    {
        let hash = key.hash();
        if let Some(index) = &mut self.index {
            let entries = &self.entries;
            let i = index.remove(hash.promote(), |&i| unsafe {
                key.key().equivalent(entries.get_unchecked(i).0.key())
            })?;
            // No need to update the index when the last entry is removed.
            if i != self.entries.len() - 1 {
                for bucket in index.iter_mut() {
                    debug_assert!(*bucket != i);
                    if *bucket > i {
                        *bucket -= 1;
                    }
                }
            }
            let (key, value) = self.entries.remove(i);
            Some((key.into_key(), value))
        } else {
            self.entries.remove_hashed_entry(key)
        }
    }

    /// Remove the entry by index. This is *O(N)* operation.
    pub fn shift_remove_index_hashed(&mut self, i: usize) -> Option<(Hashed<K>, V)> {
        if i >= self.len() {
            return None;
        }
        if let Some(index) = &mut self.index {
            let mut removed = false;
            index.retain(|j| {
                if *j == i {
                    debug_assert!(!removed);
                    removed = true;
                    false
                } else if *j > i {
                    *j -= 1;
                    true
                } else {
                    true
                }
            });
            debug_assert!(removed);
        }
        Some(self.entries.remove(i))
    }

    /// Remove the entry by index. This is *O(N)* operation.
    pub fn shift_remove_index(&mut self, i: usize) -> Option<(K, V)> {
        let (key, value) = self.shift_remove_index_hashed(i)?;
        Some((key.into_key(), value))
    }

    /// Remove the entry for the key.
    ///
    /// Time complexity of this operation is *O(N)* where *N* is the number of entries in the map.
    pub fn shift_remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        Q: ?Sized + Hash + Equivalent<K>,
    {
        self.shift_remove_hashed(Hashed::new(key))
    }

    /// Remove the entry for the key.
    ///
    /// Time complexity of this operation is *O(N)* where *N* is the number of entries in the map.
    pub fn shift_remove_entry<Q>(&mut self, key: &Q) -> Option<(K, V)>
    where
        Q: ?Sized + Hash + Equivalent<K>,
    {
        self.shift_remove_hashed_entry(Hashed::new(key))
    }

    /// Get the entry (occupied or not) for the key.
    #[inline]
    pub fn entry_hashed(&mut self, key: Hashed<K>) -> Entry<'_, K, V>
    where
        K: Eq,
    {
        match self.get_index_of_hashed_raw(key.hash(), |k| key.key().equivalent(k)) {
            Some(i) => {
                let (key, value) = unsafe { self.entries.get_unchecked_mut(i) };
                Entry::Occupied(OccupiedEntry {
                    key: key.key(),
                    value,
                })
            }
            None => Entry::Vacant(VacantEntry { key, map: self }),
        }
    }

    /// Remove the last element.
    pub fn pop(&mut self) -> Option<(K, V)> {
        match self.entries.pop() {
            None => None,
            Some((key, value)) => {
                if let Some(index) = &mut self.index {
                    match index.remove(key.hash().promote(), |&i| i == self.entries.len()) {
                        Some(removed) => {
                            debug_assert!(removed == self.entries.len());
                        }
                        None => {
                            if cfg!(debug_assertions) {
                                unreachable!("The entry must be in the index")
                            }
                        }
                    }
                }
                Some((key.into_key(), value))
            }
        }
    }

    /// Get the entry (occupied or not) for the key.
    #[inline]
    pub fn entry(&mut self, key: K) -> Entry<'_, K, V>
    where
        K: Eq + Hash,
    {
        self.entry_hashed(Hashed::new(key))
    }

    /// Is the map empty?
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Get the number of elements in the map.
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Remove all elements from the map.
    ///
    /// Retain the capacity.
    #[inline]
    pub fn clear(&mut self) {
        self.entries.clear();
        if let Some(index) = &mut self.index {
            // Note we are keeping the `index` object initialized here.
            // So next insert will have to update the index.
            // Which is probably suboptimal (hard to say),
            // but `clear` is rare operation anyway.
            index.clear();
        }
    }

    /// Basic check the map invariants are hold.
    #[cfg(test)]
    fn state_check(&self) {
        if let Some(index) = &self.index {
            assert_eq!(self.entries.len(), index.len());
            let mut set_fields = vec![false; self.entries.len()];
            for bucket in index.iter() {
                let i = *bucket;
                let prev = mem::replace(&mut set_fields[i], true);
                assert!(!prev);
            }
        } else {
            assert!(self.entries.len() <= NO_INDEX_THRESHOLD);
        }
    }

    fn is_sorted_by_key(&self) -> bool
    where
        K: Ord,
    {
        self.entries.is_sorted_by_key()
    }

    /// Sort entries by key.
    pub fn sort_keys(&mut self)
    where
        K: Ord,
    {
        // Check if sorted first, otherwise we may need to rebuild the index
        // even if the map is already sorted.
        if self.is_sorted_by_key() {
            return;
        }

        // Rebuild index on drop to make this code panic-safe.
        struct RebuildIndexOnDrop<'a, K, V> {
            map: &'a mut SmallMap<K, V>,
        }

        impl<K, V> Drop for RebuildIndexOnDrop<'_, K, V> {
            fn drop(&mut self) {
                self.map.rebuild_index();
            }
        }

        let map = RebuildIndexOnDrop { map: self };
        map.map.entries.sort_keys();
    }

    /// Equal if the keys and values are equal in the iteration order.
    pub fn eq_ordered(&self, other: &Self) -> bool
    where
        K: PartialEq,
        V: PartialEq,
    {
        self.entries.eq_ordered(&other.entries)
    }

    /// Hash entries in the iteration order.
    ///
    /// Note, keys are not hashed, but previously computed hashes are hashed instead.
    pub fn hash_ordered<H: Hasher>(&self, state: &mut H)
    where
        K: Hash,
        V: Hash,
    {
        self.entries.hash_ordered(state)
    }

    /// Reverse the iteration order of the map.
    pub fn reverse(&mut self) {
        self.entries.reverse();
        if let Some(index) = &mut self.index {
            let len = self.entries.len();
            for entry in index.iter_mut() {
                *entry = len - 1 - *entry;
            }
        }
    }

    /// Quote an in-place ordered suffix retirement and prove capacity for
    /// later inserts, including possible deletion tombstones.
    #[doc(hidden)]
    pub fn ordered_suffix_retirement_work(
        &self,
        keep: usize,
        append_capacity: usize,
    ) -> Option<usize> {
        let removed = self.len().checked_sub(keep)?;
        if append_capacity > self.entries.capacity() {
            return None;
        }
        let index_work = match &self.index {
            Some(index) => index.ordered_suffix_retirement_work(removed, append_capacity)?,
            None if append_capacity <= NO_INDEX_THRESHOLD => 0,
            None => return None,
        };
        index_work.checked_add(removed.checked_mul(2)?)
    }

    /// Drop only the ordered suffix, retaining its original storage and the
    /// prefix ordinals. The caller pays the complete work before mutation.
    #[doc(hidden)]
    pub fn try_retire_ordered_suffix<E>(
        &mut self,
        keep: usize,
        append_capacity: usize,
        charge: impl FnOnce(usize) -> Result<(), E>,
    ) -> Result<(), BoundedMapError<E>> {
        let work = self.ordered_suffix_retirement_work(keep, append_capacity)
            .ok_or(BoundedMapError::SizeOverflow)?;
        charge(work).map_err(BoundedMapError::Operation)?;
        if keep != self.len() {
            if let Some(index) = &mut self.index {
                index.retain(|position| *position < keep);
            }
            self.entries.truncate(keep);
        }
        Ok(())
    }

    /// Retains only the elements specified by the predicate.
    pub fn retain<F>(&mut self, f: F)
    where
        F: FnMut(&K, &mut V) -> bool,
    {
        struct RebuildIndexOnDrop<'a, K, V> {
            original_len: usize,
            map: &'a mut SmallMap<K, V>,
        }

        impl<K, V> Drop for RebuildIndexOnDrop<'_, K, V> {
            fn drop(&mut self) {
                debug_assert!(self.map.entries.len() <= self.original_len);
                if self.map.len() < self.original_len {
                    self.map.rebuild_index();
                }
            }
        }

        let work = RebuildIndexOnDrop {
            original_len: self.len(),
            map: self,
        };

        work.map.entries.retain(f);
    }
}

/// Reference to the actual entry in the map.
pub struct OccupiedEntry<'a, K, V> {
    /// Pointer to the key in the map.
    key: &'a K,
    /// Pointer to the value in the map.
    value: &'a mut V,
}

/// Reference to a vacant entry in the map.
///
/// This can be used to insert an entry into the map.
pub struct VacantEntry<'a, K, V> {
    key: Hashed<K>,
    map: &'a mut SmallMap<K, V>,
}

/// Occupied or vacant entry.
pub enum Entry<'a, K, V> {
    /// Occupied entry.
    Occupied(OccupiedEntry<'a, K, V>),
    /// No entry for given key.
    Vacant(VacantEntry<'a, K, V>),
}

impl<'a, K, V> OccupiedEntry<'a, K, V> {
    /// Key for this entry.
    #[inline]
    pub fn key(&self) -> &K {
        self.key
    }

    /// Value for this entry.
    #[inline]
    pub fn get(&self) -> &V {
        self.value
    }

    /// Mutable reference to the value in the entry.
    #[inline]
    pub fn get_mut(&mut self) -> &mut V {
        self.value
    }

    /// Get a reference to the value in the entry with map lifetime.
    #[inline]
    pub fn into_mut(self) -> &'a mut V {
        self.value
    }

    #[inline]
    pub(crate) fn into_mut_entry(self) -> (&'a K, &'a mut V) {
        (self.key, self.value)
    }

    /// Get access to both the key and the value in the entry
    #[inline]
    pub fn as_key_and_mut_value(&mut self) -> (&K, &mut V) {
        (self.key, self.value)
    }
}

impl<'a, K, V> VacantEntry<'a, K, V>
where
    K: Eq,
{
    /// Key for this entry.
    #[inline]
    pub fn key(&self) -> &K {
        self.key.key()
    }

    /// Insert the value into the entry.
    #[inline]
    pub fn insert(self, value: V) -> &'a mut V {
        self.insert_entry(value).1
    }

    #[inline]
    pub(crate) fn insert_entry(self, value: V) -> (&'a K, &'a mut V) {
        self.map.insert_hashed_unique_unchecked(self.key, value)
    }
}

impl<'a, K, V> Entry<'a, K, V>
where
    K: Eq,
{
    /// Key for this entry.
    #[inline]
    pub fn key(&self) -> &K {
        match self {
            Entry::Occupied(e) => e.key(),
            Entry::Vacant(e) => e.key(),
        }
    }

    /// Insert if vacant.
    #[inline]
    pub fn or_insert(self, default: V) -> &'a mut V {
        self.or_insert_with(|| default)
    }

    /// Insert if vacant.
    #[inline]
    pub fn or_insert_with(self, default: impl FnOnce() -> V) -> &'a mut V {
        self.or_insert_entry_with(default).1
    }

    /// Insert if vacant.
    #[inline]
    pub fn or_default(self) -> &'a mut V
    where
        V: Default,
    {
        #[allow(clippy::unwrap_or_default)] // defining or_default
        self.or_insert_with(V::default)
    }

    #[inline]
    pub(crate) fn or_insert_entry_with(self, default: impl FnOnce() -> V) -> (&'a K, &'a mut V) {
        match self {
            Entry::Occupied(e) => e.into_mut_entry(),
            Entry::Vacant(e) => e.insert_entry(default()),
        }
    }

    /// Modify if present
    #[inline]
    pub fn and_modify<F>(self, f: F) -> Self
    where
        F: FnOnce(&mut V),
    {
        match self {
            Entry::Occupied(mut entry) => {
                f(entry.get_mut());
                Entry::Occupied(entry)
            }
            Entry::Vacant(entry) => Entry::Vacant(entry),
        }
    }
}

impl<K, V> FromIterator<(K, V)> for SmallMap<K, V>
where
    K: Hash + Eq,
{
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let mut mp = Self::with_capacity(iter.size_hint().0);
        for (k, v) in iter {
            mp.insert(k, v);
        }
        mp
    }
}

impl<K, V> FromIterator<(Hashed<K>, V)> for SmallMap<K, V>
where
    K: Eq,
{
    fn from_iter<I: IntoIterator<Item = (Hashed<K>, V)>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let mut mp = Self::with_capacity(iter.size_hint().0);
        for (k, v) in iter {
            mp.insert_hashed(k, v);
        }
        mp
    }
}

impl<K, V> IntoIterator for SmallMap<K, V> {
    type Item = (K, V);
    type IntoIter = IntoIter<K, V>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.into_iter()
    }
}

impl<'a, K, V> IntoIterator for &'a SmallMap<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, K, V> IntoIterator for &'a mut SmallMap<K, V> {
    type Item = (&'a K, &'a mut V);
    type IntoIter = IterMut<'a, K, V>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl<K: Eq, V: PartialEq> PartialEq for SmallMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter_hashed()
                .all(|(k, v)| other.get_hashed(k) == Some(v))
    }
}

impl<K: Eq, V: Eq> Eq for SmallMap<K, V> {}

impl<K, V> Extend<(K, V)> for SmallMap<K, V>
where
    K: Hash + Eq,
{
    fn extend<T: IntoIterator<Item = (K, V)>>(&mut self, iter: T) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

/// Create a [`SmallMap`](SmallMap) from a list of key-value pairs.
///
/// ## Example
///
/// ```
/// use starlark_map::smallmap;
///
/// let map = smallmap! {
///     "a" => 1,
///     "b" => 2,
/// };
/// assert_eq!(map.get("a"), Some(&1));
/// assert_eq!(map.get("b"), Some(&2));
/// assert_eq!(map.get("c"), None);
/// ```
#[macro_export]
macro_rules! smallmap {
    (@single $($x:tt)*) => (());
    (@count $($rest:expr),*) => (<[()]>::len(&[$(smallmap!(@single $rest)),*]));

    ($($key:expr => $value:expr,)+) => { smallmap!($($key => $value),+) };
    ($($key:expr => $value:expr),*) => {
        {
            let cap = smallmap!(@count $($key),*);
            #[allow(unused_mut)]
            let mut map = $crate::small_map::SmallMap::with_capacity(cap);
            $(
                map.insert($key, $value);
            )*
            map
        }
    };
}

#[cfg(feature = "pagable")]
impl<K: Pagable, V: Pagable> PagableSerialize for SmallMap<K, V> {
    fn pagable_serialize<S: pagable::PagableSerializer>(
        &self,
        serializer: &mut S,
    ) -> pagable::__internal::anyhow::Result<()> {
        self.entries.pagable_serialize(serializer)
    }
}

#[cfg(feature = "pagable")]
impl<'de, K: Pagable, V: Pagable> PagableDeserialize<'de> for SmallMap<K, V> {
    fn pagable_deserialize<D: pagable::PagableDeserializer<'de>>(
        deserializer: &mut D,
    ) -> pagable::Result<Self> {
        let entries =
            <VecMap<K, V> as pagable::PagableDeserialize>::pagable_deserialize(deserializer)?;
        let mut this = Self {
            entries,
            index: None,
        };
        this.create_index(this.entries.len());
        Ok(this)
    }
}

impl<K: Serialize, V: Serialize> Serialize for SmallMap<K, V> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.collect_map(self.iter())
    }
}

impl<'de, K, V> Deserialize<'de> for SmallMap<K, V>
where
    K: Deserialize<'de> + Hash + Eq,
    V: Deserialize<'de>,
{
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct MapVisitor<K, V> {
            marker: PhantomData<SmallMap<K, V>>,
        }

        impl<'de, K, V> serde::de::Visitor<'de> for MapVisitor<K, V>
        where
            K: Deserialize<'de> + Hash + Eq,
            V: Deserialize<'de>,
        {
            type Value = SmallMap<K, V>;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a map")
            }

            #[inline]
            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut values = SmallMap::with_capacity(map.size_hint().unwrap_or(0));
                while let Some((key, value)) = map.next_entry()? {
                    values.insert(key, value);
                }
                Ok(values)
            }
        }

        let visitor = MapVisitor {
            marker: PhantomData,
        };
        deserializer.deserialize_map(visitor)
    }
}

#[cfg(test)]
#[path = "small_map/bounded_construction_tests.rs"]
mod bounded_construction_tests;

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;
    use std::panic::AssertUnwindSafe;
    use std::panic::catch_unwind;

    use super::*;

    #[test]
    fn prepaid_indexed_append_charges_only_the_insertion_and_commits_at_original_slot() {
        const COUNT: usize = NO_INDEX_THRESHOLD + 1;
        let make_map = || {
            let mut map = SmallMap::with_capacity(COUNT + 1);
            for row in 0..COUNT {
                map.insert(row, 2 * row);
            }
            map
        };
        let key = || Hashed::new(COUNT);
        let mut map = make_map();
        let capacity = map.capacity();
        let mut insertion_work = 0;
        let pending = map
            .prepare_unique_reserved_append(|work, bytes| {
                assert_eq!(bytes, 0);
                insertion_work += work;
                Ok::<_, ()>(())
            })
            .unwrap();
        drop(pending);
        assert_eq!(map.len(), COUNT);
        assert_eq!(map.get_index_of(&COUNT), None);

        let mut reference = make_map();
        let mut rollback_work = 0;
        reference.index.as_ref().unwrap().charge_reserved_pop(&mut |work, bytes| {
            assert_eq!(bytes, 0);
            rollback_work = work;
            Ok::<_, ()>(())
        }).unwrap();
        let mut reversible_work = 0;
        reference.try_push_reversible_reserved(key(), COUNT * 2, |work, bytes| {
            assert_eq!(bytes, 0);
            reversible_work += work;
            Ok::<_, ()>(())
        }).unwrap();
        assert!(rollback_work > 0);
        assert_eq!(insertion_work + rollback_work, reversible_work);

        let mut one_short = insertion_work - 1;
        assert!(matches!(
            map.prepare_unique_reserved_append(|work, _| {
                one_short = one_short.checked_sub(work).ok_or(())?;
                Ok(())
            }),
            Err(BoundedMapError::Operation(()))
        ));
        assert_eq!(map.len(), COUNT);
        assert_eq!(map.get_index_of(&COUNT), None);

        let mut exact = insertion_work;
        map.prepare_unique_reserved_append(|work, bytes| {
            assert_eq!(bytes, 0);
            exact = exact.checked_sub(work).ok_or(())?;
            Ok::<(), ()>(())
        })
        .unwrap()
        .commit(key(), COUNT * 2);
        assert_eq!(exact, 0);
        assert_eq!(map.capacity(), capacity);
        assert_eq!(map.get_index_of(&COUNT), Some(COUNT));
        assert_eq!(map.iter().collect::<Vec<_>>(), reference.iter().collect::<Vec<_>>());
    }

    #[test]
    fn empty_map() {
        let m = SmallMap::<i8, &str>::new();
        assert_eq!(m.is_empty(), true);
        assert_eq!(m.len(), 0);
        assert_eq!(m.iter().next(), None);
    }

    #[test]
    #[allow(clippy::map_identity)]
    fn few_entries() {
        let entries1 = [(0, 'a'), (1, 'b')];
        let m1 = entries1.iter().copied().collect::<SmallMap<_, _>>();

        let entries2 = [(1, 'b'), (0, 'a')];
        let m2 = entries2.iter().copied().collect::<SmallMap<_, _>>();
        assert_eq!(m1.is_empty(), false);
        assert_eq!(m1.len(), 2);
        assert_eq!(m2.is_empty(), false);
        assert_eq!(m2.len(), 2);

        assert_eq!(m1.iter().eq(entries1.iter().map(|(k, v)| (k, v))), true);
        assert_eq!(m2.iter().eq(entries2.iter().map(|(k, v)| (k, v))), true);
        assert_eq!(m1.iter().eq(m2.iter()), false);
        assert_eq!(m1.eq(&m1), true);
        assert_eq!(m2.eq(&m2), true);
        assert_eq!(m1, m2);

        assert_eq!(m1.get(&0), Some(&'a'));
        assert_eq!(m1.get(&3), None);
        assert_eq!(m2.get(&1), Some(&'b'));
        assert_eq!(m2.get(&3), None);

        assert_eq!(m1.get_index(0), Some((&0, &'a')));
        assert_eq!(m1.get_index(1), Some((&1, &'b')));
        assert_eq!(m1.get_index(2), None);

        assert_ne!(m1, smallmap! { 0 => 'a', 1 => 'c' });

        let iter = m1.iter();
        let (values1, values2): (Vec<_>, Vec<_>) = (iter.clone().collect(), iter.collect());
        assert_eq!(values1, values2);
    }

    #[test]
    fn many_entries() {
        let numbers = 0..26;
        let letters = 'a'..='z';

        let entries1 = numbers.zip(letters);
        let m1 = entries1.clone().collect::<SmallMap<_, _>>();

        let numbers = (0..26).rev();
        let letters = ('a'..='z').rev();
        let entries2 = numbers.zip(letters);
        let m2 = entries2.clone().collect::<SmallMap<_, _>>();
        assert_eq!(m1.is_empty(), false);
        assert_eq!(m1.len(), 26);
        assert_eq!(m2.is_empty(), false);
        assert_eq!(m2.len(), 26);

        assert_eq!(m1.clone().into_iter().eq(entries1), true);
        assert_eq!(m2.clone().into_iter().eq(entries2), true);
        assert_eq!(m1.iter().eq(m2.iter()), false);
        assert_eq!(m1.eq(&m1), true);
        assert_eq!(m2.eq(&m2), true);
        assert_eq!(m1, m2);

        assert_eq!(m1.get(&1), Some(&'b'));
        assert_eq!(m1.get(&30), None);
        assert_eq!(m2.get(&0), Some(&'a'));
        assert_eq!(m2.get(&30), None);
        assert_eq!(m2.get_full(&0), Some((25, &0, &'a')));
        assert_eq!(m2.get_full(&25), Some((0, &25, &'z')));
        assert_eq!(m2.get_full(&29), None);

        let not_m1 = {
            let mut m = m1.clone();
            m.shift_remove(&1);
            m
        };
        assert_ne!(m1, not_m1);

        let iter = m1.iter();
        let (values1, values2): (Vec<_>, Vec<_>) = (iter.clone().collect(), iter.collect());
        assert_eq!(values1, values2);
    }

    #[test]
    fn test_smallmap_macro() {
        let map = smallmap![1 => "a", 3 => "b"];
        let mut i = map.into_iter();
        assert_eq!(i.next(), Some((1, "a")));
        assert_eq!(i.next(), Some((3, "b")));
        assert_eq!(i.next(), None);
    }

    #[test]
    fn test_clone() {
        let map = smallmap![1 => "a", 3 => "b"];
        let iter = map.iter();
        let values1: Vec<_> = iter.clone().collect();
        let values2: Vec<_> = iter.collect();
        assert_eq!(vec![(&1, &"a"), (&3, &"b")], values1);
        assert_eq!(values1, values2);

        let iter = map.keys();
        let values1: Vec<_> = iter.clone().collect();
        let values2: Vec<_> = iter.collect();
        assert_eq!(vec![&1, &3], values1);
        assert_eq!(values1, values2);

        let iter = map.values();
        let values1: Vec<_> = iter.clone().collect();
        let values2: Vec<_> = iter.collect();
        assert_eq!(vec![&"a", &"b"], values1);
        assert_eq!(values1, values2);
    }

    #[test]
    fn test_duplicate_hashes() {
        // A type which always gives hash collisions
        #[derive(PartialEq, Eq, Debug)]
        struct K(i32);
        #[allow(clippy::derived_hash_with_manual_eq)]
        impl Hash for K {
            fn hash<H: Hasher>(&self, _state: &mut H) {}
        }

        let mut map = smallmap![K(1) => "test", K(3) => "more"];
        assert_eq!(map.get(&K(1)), Some(&"test"));
        assert_eq!(map.get(&K(2)), None);
        assert_eq!(map.get(&K(3)), Some(&"more"));

        assert_eq!(map.insert(K(2), "magic"), None);
        assert_eq!(map.get(&K(2)), Some(&"magic"));

        assert_eq!(map.shift_remove(&K(1)), Some("test"));
        assert_eq!(map.get(&K(1)), None);
        assert_eq!(map.keys().collect::<Vec<_>>(), vec![&K(3), &K(2)]);
    }

    #[test]
    fn test_smallmap_debug() {
        let s = format!("{:?}", smallmap![1 => "test", 2 => "more"]);
        assert_eq!(s, "{1: \"test\", 2: \"more\"}")
    }

    #[test]
    fn entry() {
        let mut map = SmallMap::new();
        for i in 0..100 {
            match map.entry(i) {
                Entry::Vacant(e) => {
                    e.insert(i * 2);
                }
                Entry::Occupied(..) => panic!(),
            }
            match map.entry(i) {
                Entry::Occupied(..) => {}
                Entry::Vacant(..) => panic!(),
            }
        }
    }

    #[test]
    fn test_pop_small() {
        let mut map = SmallMap::new();
        for i in 0..=5 {
            map.insert(i, i * 10);
        }
        for i in (0..=5).rev() {
            assert_eq!((i, i * 10), map.pop().unwrap());
            map.state_check();
        }
        assert!(map.is_empty());
    }

    #[test]
    fn test_pop_large() {
        let mut map = SmallMap::new();
        for i in 0..=500 {
            map.insert(i, i * 10);
        }
        for i in (0..=500).rev() {
            assert_eq!((i, i * 10), map.pop().unwrap());
            if i % 100 == 0 {
                map.state_check();
            }
        }
        assert!(map.is_empty());
    }

    #[test]
    fn test_first() {
        let mut map = SmallMap::new();
        map.insert(1, 10);
        assert_eq!(map.first(), Some((&1, &10)));
        map.insert(2, 20);
        assert_eq!(map.first(), Some((&1, &10)));
        map.shift_remove(&1);
        assert_eq!(map.first(), Some((&2, &20)));
    }

    #[test]
    fn test_last() {
        let mut map = SmallMap::new();
        map.insert(1, 10);
        assert_eq!(map.last(), Some((&1, &10)));
        map.insert(2, 20);
        assert_eq!(map.last(), Some((&2, &20)));
        map.insert(1, 100);
        assert_eq!(map.last(), Some((&2, &20)));
    }

    #[test]
    fn test_sort_keys_no_index() {
        let mut map = SmallMap::new();
        map.insert(2, 20);
        map.insert(1, 10);
        map.insert(3, 30);
        map.sort_keys();
        assert_eq!(
            vec![(&1, &10), (&2, &20), (&3, &30)],
            map.iter().collect::<Vec<_>>()
        );
        assert_eq!(&10, map.get(&1).unwrap());
        assert_eq!(&20, map.get(&2).unwrap());
        assert_eq!(&30, map.get(&3).unwrap());
    }

    #[test]
    fn test_sort_keys_with_index() {
        let mut map = SmallMap::new();
        for i in 1..=100 {
            map.insert(i, i * 10);
        }
        map.sort_keys();
        assert_eq!(
            (1..=100).map(|i| (i, i * 10)).collect::<Vec<_>>(),
            map.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>()
        );
        for i in 1..=100 {
            assert_eq!(i * 10, *map.get(&i).unwrap());
        }
    }

    #[test]
    fn test_sort_keys_updates_index_on_panic() {
        #[derive(Hash, PartialEq, Eq, Debug)]
        struct Key(u32);

        impl PartialOrd for Key {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }

        impl Ord for Key {
            fn cmp(&self, other: &Self) -> Ordering {
                if self.0 < 10 && other.0 < 10 {
                    panic!("panic in Ord::cmp")
                }
                self.0.cmp(&other.0)
            }
        }

        let mut map = SmallMap::new();
        for i in (1..=100).rev() {
            map.insert(Key(i), i * 10);
        }
        catch_unwind(AssertUnwindSafe(|| map.sort_keys())).unwrap_err();
        // If index is not updated on panic, the following assertion will fail.
        map.assert_invariants();
    }

    #[test]
    fn test_eq_ordered() {
        let m0 = SmallMap::from_iter([(1, 2), (3, 4)]);
        let m1 = SmallMap::from_iter([(1, 2), (3, 4)]);
        let m2 = SmallMap::from_iter([(3, 4), (1, 2)]);
        let m3 = SmallMap::from_iter([(3, 4)]);
        assert!(m0.eq_ordered(&m0));
        assert!(m0.eq_ordered(&m1));
        assert!(!m0.eq_ordered(&m2));
        assert!(!m0.eq_ordered(&m3));
    }

    #[test]
    fn test_shift_remove() {
        // Large enough so the index is used.
        let mut m = (0..100).map(|i| (i, i * 10)).collect::<SmallMap<_, _>>();
        assert_eq!(Some((1, 10)), m.shift_remove_entry(&1));
        assert_eq!(Some(&30), m.get(&3));
        m.assert_invariants();
    }

    #[test]
    fn test_shift_remove_last() {
        // Large enough so the index is used.
        let mut m = (0..100).map(|i| (i, i * 10)).collect::<SmallMap<_, _>>();
        assert_eq!(Some((99, 990)), m.shift_remove_entry(&99));
        assert_eq!(Some(&980), m.get(&98));
        m.assert_invariants();
    }

    #[test]
    fn test_shift_remove_index() {
        let mut m = (0..100).map(|i| (i, i * 10)).collect::<SmallMap<_, _>>();
        m.shift_remove_index(5);
        assert_eq!(Some(&40), m.get(&4));
        assert_eq!(None, m.get(&5));
        assert_eq!(Some(&60), m.get(&6));
        m.assert_invariants();
    }

    #[test]
    fn test_json() {
        let mp = smallmap! {"a".to_owned() => 1, "b".to_owned() => 2};
        let expected = serde_json::json!({
            "a": 1,
            "b": 2,
        });
        assert_eq!(serde_json::to_value(&mp).unwrap(), expected);
        assert_eq!(
            serde_json::from_value::<SmallMap<String, i32>>(expected).unwrap(),
            mp
        );
    }

    #[test]
    fn test_reverse_small() {
        let mut map = SmallMap::new();
        map.insert("a".to_owned(), "b".to_owned());
        map.insert("c".to_owned(), "d".to_owned());
        map.reverse();

        assert_eq!(Some("b"), map.get("a").map(|s| s.as_str()));
        assert_eq!(Some("d"), map.get("c").map(|s| s.as_str()));
        assert_eq!(
            vec![
                ("c".to_owned(), "d".to_owned()),
                ("a".to_owned(), "b".to_owned())
            ],
            map.into_iter().collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_reverse_large() {
        let mut map = SmallMap::new();
        for i in 0..100 {
            map.insert(i.to_string(), (i * 10).to_string());
        }

        let expected = map
            .iter()
            .rev()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<Vec<_>>();

        map.reverse();

        for i in 0..100 {
            assert_eq!(Some(&(i * 10).to_string()), map.get(&i.to_string()));
        }

        assert_eq!(
            expected,
            map.iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_retain() {
        let mut map = SmallMap::new();
        for i in 0..100 {
            map.insert(i.to_string(), i);
        }
        map.retain(|_, v| {
            let res = *v % 2 == 0;
            *v += 3;
            res
        });
        assert_eq!(map.len(), 50);
        assert_eq!(map.get("7"), None);
        assert_eq!(map.get("8"), Some(&11));
    }

    #[test]
    fn test_and_modify() {
        let mut map = SmallMap::new();
        map.insert("key1", 10);
        map.insert("key3", 100);

        let value1 = map.entry("key1").and_modify(|v| *v += 5).or_insert(0);
        assert_eq!(*value1, 15);
        assert_eq!(map.get("key1"), Some(&15));

        let value2 = map.entry("key2").and_modify(|v| *v += 5).or_insert(10);
        assert_eq!(*value2, 10);
        assert_eq!(map.get("key2"), Some(&10));

        let value3 = map
            .entry("key3")
            .and_modify(|v| *v *= 2)
            .and_modify(|v| *v += 10)
            .or_insert(0);
        assert_eq!(*value3, 210);
        assert_eq!(map.get("key3"), Some(&210));
    }
}
