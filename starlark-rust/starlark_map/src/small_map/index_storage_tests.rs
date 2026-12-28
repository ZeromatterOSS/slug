use std::alloc::Layout;
use std::mem;

use hashbrown::raw::RawTable;

use super::Index;
use crate::Hashed;
use crate::StarlarkHashValue;
use crate::small_map::BoundedMapError;
use crate::small_map::SmallMap;
use crate::small_set::SmallSet;

#[test]
fn ordered_hash_batch_pays_one_scan_and_exact_collision_checks() {
    const PRIMARY: usize = 4096;
    const EXACT: usize = 3 + 256 + 3 + PRIMARY / 4 + 4;
    let collision = StarlarkHashValue::new_unchecked(7);
    let other = (8..1024).map(StarlarkHashValue::new_unchecked)
        .find(|hash| hash.promote() as u8 != collision.promote() as u8)
        .unwrap();
    let mut map = SmallMap::with_capacity(PRIMARY);
    for row in 0..PRIMARY {
        let hash = if matches!(row, 10 | 3000) { collision } else { other };
        map.insert_hashed_unique_unchecked(Hashed::new_unchecked(hash, row), ());
    }
    assert_eq!(map.ordered_hash_batch_scan_work::<3>(), Some(EXACT - 4));
    assert_eq!(map.ordered_hash_batch_scan_work::<25>(), Some(1330));
    assert_eq!(map.ordered_hash_batch_scan_work::<33>(), None);
    assert_eq!(SmallMap::<u32, ()>::new().ordered_hash_batch_scan_work::<3>(), Some(3));
    let hashes = [Some(collision), Some(collision), None];
    let probe = |mut work: usize| {
        let result = map.find_hashed_ordered_batch(
            &hashes,
            |query, key| Ok(*key == [3000, PRIMARY][query]),
            &mut |cost, bytes| {
                assert_eq!(bytes, 0);
                work = work.checked_sub(cost).ok_or("ordered hash work")?;
                Ok(())
            },
        );
        (result, work)
    };
    assert_eq!(probe(4507), (Ok([Some(3000), None, None]), 4507 - EXACT));
    assert_eq!(probe(EXACT), (Ok([Some(3000), None, None]), 0));
    assert_eq!(
        probe(EXACT - 1),
        (Err(BoundedMapError::Operation("ordered hash work")), 0),
    );
    assert_eq!(map.len(), PRIMARY);
    assert_eq!(map.get_index(3000).map(|(key, _)| *key), Some(3000));
}

#[test]
fn ordered_hash_batch_intersects_mask_partitions_before_paid_candidates() {
    use crate::small_map::ORDERED_HASH_BUCKET_BITS;
    use crate::small_map::ordered_hash_batch_partition;

    const FIXED: usize = 5 + 256 + 5 + 3;
    const CANDIDATES: usize = 4 + 4 + 3 + 1 + 1;
    const EXACT: usize = FIXED + CANDIDATES;
    let query = StarlarkHashValue::new_unchecked(7);
    let low_only = StarlarkHashValue::new_unchecked(263);
    let high_only = StarlarkHashValue::new_unchecked(206);
    let both = StarlarkHashValue::new_unchecked(36615);
    let partitions = |hash| {
        let word = ordered_hash_batch_partition(hash);
        (
            word & ((1 << ORDERED_HASH_BUCKET_BITS) - 1),
            word >> ORDERED_HASH_BUCKET_BITS,
        )
    };
    let (low, high) = partitions(query);
    assert_eq!(query.promote() as u8, low_only.promote() as u8);
    assert_eq!(partitions(low_only).0, low);
    assert_ne!(partitions(low_only).1, high);
    assert_ne!(partitions(high_only).0, low);
    assert_eq!(partitions(high_only).1, high);
    assert_eq!(partitions(both), (low, high));
    assert_ne!(both, query);

    let mut map = SmallMap::new();
    for (row, hash) in [
        low_only, high_only, both, query, query, low_only, both, high_only, query,
    ]
    .into_iter()
    .enumerate()
    {
        map.insert_hashed_unique_unchecked(Hashed::new_unchecked(hash, row), ());
    }
    assert_eq!(map.ordered_hash_batch_scan_work::<5>(), Some(FIXED));
    let hashes = [Some(query), Some(query), Some(query), Some(query), None];

    let probe = |mut work: usize| {
        let mut checks = Vec::new();
        let result = map.find_hashed_ordered_batch(
            &hashes,
            |position, key| {
                checks.push((position, *key));
                Ok(*key == [4, 4, 3, usize::MAX][position])
            },
            &mut |cost, bytes| {
                assert_eq!(bytes, 0);
                work = work.checked_sub(cost).ok_or("ordered hash work")?;
                Ok(())
            },
        );
        (result, work, checks)
    };
    let expected = [
        (0, 3),
        (1, 3),
        (2, 3),
        (3, 3),
        (0, 4),
        (1, 4),
        (3, 4),
        (3, 8),
    ];
    let (result, work, checks) = probe(EXACT);
    assert_eq!(result, Ok([Some(4), Some(4), Some(3), None, None]));
    assert_eq!(work, 0);
    assert_eq!(checks.as_slice(), &expected);
    let (result, work, checks) = probe(EXACT - 1);
    assert_eq!(result, Err(BoundedMapError::Operation("ordered hash work")));
    assert_eq!(work, 0);
    assert_eq!(checks.as_slice(), &expected[..expected.len() - 1]);
    assert!(map.keys().copied().eq(0..9));
}

#[test]
fn fresh_index_forecast_covers_the_pinned_requested_capacity_layout() {
    for count in [1, 3, 7, 8, 17, 29, 56, 57, 65, 128] {
        let actual = RawTable::<usize>::try_with_capacity(count).unwrap();
        let (_, layout) = actual.allocation_info();
        let (_, forecast) = Index::fresh_allocation(count).unwrap();
        assert!(
            forecast >= layout.size() + mem::size_of::<Index>(),
            "{count}"
        );
    }
}

#[test]
fn collision_probe_refusal_precedes_inserting_the_fresh_slot() {
    let count = 29;
    let mut index = Index::try_with_capacity::<()>(count).unwrap();
    for i in 0..count - 1 {
        index
            .insert_fresh(0, i, &mut |_, _| Ok::<_, ()>(()))
            .unwrap();
    }

    let charge = (count - 1) / 4 + 2;
    assert_eq!(
        index.insert_fresh(0, count - 1, &mut |work, bytes| {
            assert_eq!((work, bytes), (charge, 0));
            Err(())
        }),
        Err(BoundedMapError::Operation(())),
    );
    assert_eq!(index.len(), count - 1);
    assert_eq!(index.find(0, |value| *value == count - 1), None);
    index
        .insert_fresh(0, count - 1, &mut |work, bytes| {
            assert_eq!((work, bytes), (charge, 0));
            Ok::<_, ()>(())
        })
        .unwrap();
    assert_eq!(
        index.find(0, |value| *value == count - 1),
        Some(&(count - 1))
    );
}

#[test]
fn sparse_reserved_insert_uses_the_occupied_control_group_bound() {
    let mut index = Index::with_capacity(65);
    let mut remaining = 1usize;
    let mut charge = |work, bytes| {
        assert_eq!(bytes, 0);
        remaining = remaining.checked_sub(work).ok_or("work")?;
        Ok(())
    };
    assert_eq!(
        index.insert_reserved_bounded(7, 12, &mut charge),
        Err(BoundedMapError::Operation("work"))
    );
    assert_eq!(index.len(), 0);

    let mut remaining = 2usize;
    index
        .insert_reserved_bounded(7, 12, &mut |work, bytes| -> Result<(), &'static str> {
            assert_eq!(bytes, 0);
            remaining = remaining.checked_sub(work).ok_or("work")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(remaining, 0);
    assert_eq!(index.find(7, |value| *value == 12), Some(&12));
}

#[test]
fn empty_reserved_clone_keeps_hidden_index_storage_certificate() {
    let empty = SmallSet::<usize>::new();
    assert_eq!(empty.retained_storage_bytes_upper_bound(), Some(0));

    let reserved = SmallSet::<usize>::with_capacity(4096);
    let cloned = reserved.clone();
    assert!(cloned.is_empty());
    assert_eq!(cloned.capacity(), 0);
    assert!(cloned.retained_storage_bytes_upper_bound().unwrap() > 4096 * mem::size_of::<usize>());
    assert!(
        reserved.retained_storage_bytes_upper_bound() > cloned.retained_storage_bytes_upper_bound()
    );

    let map = SmallMap::<usize, ()>::with_capacity(4096);
    let cloned = map.clone();
    let original_index = map.index.as_ref().unwrap();
    let cloned_index = cloned.index.as_ref().unwrap();
    assert_eq!(
        cloned_index.full_capacity_high_water,
        original_index.full_capacity_high_water
    );
    assert_eq!(
        cloned.retained_storage_bytes_upper_bound(),
        cloned_index.retained_storage_bytes_upper_bound()
    );
}

#[test]
fn tombstones_growth_clear_and_rebuild_preserve_index_certificate() {
    let mut index = Index::with_capacity(64);
    let initial_capacity = index.full_capacity_high_water;
    for value in 0..initial_capacity {
        index.insert_unique(0, value, |_| 0);
    }
    let initial_bound = index.retained_storage_bytes_upper_bound().unwrap();
    index
        .charge_lookup_probe(&mut |work, bytes| {
            assert_eq!((work, bytes), (index.len() / 4 + 2, 0));
            Ok::<_, ()>(())
        })
        .unwrap();
    // A long collision run forces deleted control bytes rather than releasing
    // backing storage, so the current capacity ceases to certify that storage.
    for value in 0..initial_capacity / 2 {
        assert_eq!(
            index.remove(0, |candidate| *candidate == value),
            Some(value)
        );
    }
    assert!(index.table.capacity() < initial_capacity);
    assert_eq!(index.full_capacity_high_water, initial_capacity);
    index
        .charge_lookup_probe(&mut |work, bytes| {
            assert_eq!((work, bytes), (2 * (initial_capacity + 1) / 4 + 2, 0));
            Ok::<_, ()>(())
        })
        .unwrap();
    assert_eq!(
        index.retained_storage_bytes_upper_bound(),
        Some(initial_bound)
    );
    let mut cloned = index.clone();
    assert_eq!(cloned.full_capacity_high_water, initial_capacity);
    assert_eq!(
        cloned.retained_storage_bytes_upper_bound(),
        Some(initial_bound)
    );
    cloned.reserve(initial_capacity * 4, |_| 0);
    assert!(cloned.full_capacity_high_water > initial_capacity);
    assert!(cloned.retained_storage_bytes_upper_bound().unwrap() > initial_bound);
    let grown_bound = cloned.retained_storage_bytes_upper_bound();
    cloned.clear();
    assert_eq!(cloned.retained_storage_bytes_upper_bound(), grown_bound);

    let mut inserted = Index::with_capacity(1);
    let small_capacity = inserted.full_capacity_high_water;
    for value in 0..=small_capacity {
        inserted.insert_unique(0, value, |_| 0);
    }
    assert!(inserted.full_capacity_high_water > small_capacity);

    let mut map = SmallMap::<usize, usize>::with_capacity(64);
    for value in 0..64 {
        map.insert(value, value * 2);
    }
    let old_high_water = map.index.as_ref().unwrap().full_capacity_high_water;
    map.retain(|key, _| *key % 3 == 0);
    map.assert_invariants();
    assert_eq!(
        map.index.as_ref().unwrap().full_capacity_high_water,
        old_high_water
    );
    for value in (0..64).step_by(3) {
        assert_eq!(map.get(&value), Some(&(value * 2)));
    }
    let before_clear = map.retained_storage_bytes_upper_bound();
    map.clear();
    assert_eq!(map.retained_storage_bytes_upper_bound(), before_clear);
    assert!(map.clone().retained_storage_bytes_upper_bound().unwrap() > 0);
}

#[test]
fn storage_certificate_uses_vec2_layout_and_checked_index_arithmetic() {
    let map = SmallMap::<[u8; 3], u64>::with_capacity(3);
    assert!(map.index.is_none());
    let entries = Layout::array::<([u8; 3], u64)>(map.capacity()).unwrap();
    let hashes = Layout::array::<StarlarkHashValue>(map.capacity()).unwrap();
    assert_eq!(
        map.retained_storage_bytes_upper_bound(),
        Some(entries.extend(hashes).unwrap().0.size())
    );
    // The extra scalar lives in the optional boxed index, not every map.
    assert_eq!(
        mem::size_of::<SmallMap<usize, usize>>(),
        mem::size_of::<crate::vec_map::VecMap<usize, usize>>()
            + mem::size_of::<Option<Box<Index>>>()
    );
    let mut index = Index::with_capacity(0);
    index.full_capacity_high_water = usize::MAX;
    assert_eq!(index.retained_storage_bytes_upper_bound(), None);
}

// 112 entries fill the pinned index's 128-bucket growth allowance.
fn hashes_for_contiguous_index() -> [StarlarkHashValue; 112] {
    let mut hashes = [None; 112];
    for raw in 0..65_536 {
        let hash = StarlarkHashValue::new_unchecked(raw);
        let bucket = (hash.promote() & 127) as usize;
        if bucket < hashes.len() {
            hashes[bucket] = Some(hash);
        }
        if hashes.iter().all(Option::is_some) {
            break;
        }
    }
    hashes.map(|hash| hash.expect("select one hash per bucket"))
}

#[test]
fn reserved_append_recovers_a_deleted_slot_without_growing_either_backing() {
    let mut map = SmallMap::<u32, ()>::with_capacity(112);
    let hashes = hashes_for_contiguous_index();
    for bucket in (0..112).filter(|&bucket| bucket != 56).chain([56]) {
        map.insert_hashed_unique_unchecked(
            Hashed::new_unchecked(hashes[bucket], bucket as u32),
            (),
        );
    }
    let bytes = map.retained_storage_bytes_upper_bound();
    assert_eq!(map.pop(), Some((56, ())));
    // The rolled-back last row was physically in the middle of a full run.
    assert!(!map.index.as_ref().unwrap().has_spare_capacity());
    let mut required = 0;
    assert_eq!(
        map.prepare_reserved_append(|work| {
            required = work;
            Err("work")
        }),
        Err(BoundedMapError::Operation("work")),
    );
    assert!(required > 111);
    assert!(!map.index.as_ref().unwrap().has_spare_capacity());
    map.prepare_reserved_append(|work| {
        assert_eq!(work, required);
        Ok::<_, ()>(())
    })
    .unwrap();
    map.insert_hashed_unique_unchecked(Hashed::new_unchecked(hashes[56], 56), ());
    assert_eq!(map.retained_storage_bytes_upper_bound(), bytes);
    assert_eq!(map.last(), Some((&56, &())));
    map.assert_invariants();
}

#[test]
fn reserved_append_recovers_empty_tombstone_index_at_exact_work() {
    let hashes = hashes_for_contiguous_index();
    let mut map = SmallMap::<u32, ()>::with_capacity(hashes.len());
    for (ordinal, hash) in hashes.into_iter().enumerate() {
        map.insert_hashed_unique_unchecked(Hashed::new_unchecked(hash, ordinal as u32), ());
    }
    let bytes = map.retained_storage_bytes_upper_bound();
    let first_slot = map
        .index
        .as_ref()
        .unwrap()
        .find(hashes[0].promote(), |&ordinal| ordinal == 0)
        .unwrap() as *const usize;

    for ordinal in (0..hashes.len()).rev() {
        assert_eq!(map.pop(), Some((ordinal as u32, ())));
    }
    assert!(map.is_empty());
    // The contiguous run remains nonempty in the control table after
    // removing every row. No growth credit is available for an empty slot.
    assert_eq!(map.index.as_ref().unwrap().table.capacity(), 0);

    const WORK: usize = 2 * (128 + 16);
    let debit = |remaining: &mut usize, work| {
        assert_eq!(work, WORK);
        *remaining = remaining.checked_sub(work).ok_or("work")?;
        Ok::<_, &'static str>(())
    };
    let mut remaining = WORK - 1;
    assert_eq!(
        map.prepare_reserved_append(|work| debit(&mut remaining, work)),
        Err(BoundedMapError::Operation("work")),
    );
    assert_eq!(remaining, WORK - 1);
    assert_eq!(map.index.as_ref().unwrap().table.capacity(), 0);
    assert_eq!(map.retained_storage_bytes_upper_bound(), bytes);
    assert!(map.is_empty());

    remaining += 1;
    map.prepare_reserved_append(|work| debit(&mut remaining, work))
        .unwrap();
    assert_eq!(remaining, 0);
    assert_eq!(map.index.as_ref().unwrap().table.capacity(), hashes.len());
    map.insert_hashed_unique_unchecked(Hashed::new_unchecked(hashes[0], 0), ());
    assert_eq!(map.get_index(0), Some((&0, &())));
    let restored_slot = map
        .index
        .as_ref()
        .unwrap()
        .find(hashes[0].promote(), |&ordinal| ordinal == 0)
        .unwrap() as *const usize;
    assert_eq!(restored_slot, first_slot);
    assert_eq!(map.retained_storage_bytes_upper_bound(), bytes);
    map.assert_invariants();
}

#[test]
fn ordered_suffix_retirement_keeps_colliding_prefix_without_growing() {
    let make = || {
        let mut map = SmallMap::<u32, ()>::with_capacity(64);
        for key in 0..12 {
            // Deliberately collide every stored key; the index must retain
            // only exact numeric prefix positions even with tombstones.
            map.insert_hashed_unique_unchecked(
                Hashed::new_unchecked(StarlarkHashValue::new_unchecked(0), key), (),
            );
        }
        map
    };
    let mut map = make();
    let quote = map.ordered_suffix_retirement_work(5, 64).unwrap();
    let physical = map.retained_storage_bytes_upper_bound();
    assert_eq!(
        map.try_retire_ordered_suffix(5, 64, |work| {
            assert_eq!(work, quote);
            (work < quote).then_some(()).ok_or("one short")
        }),
        Err(BoundedMapError::Operation("one short"))
    );
    assert_eq!(map.len(), 12);
    assert!(map.ordered_suffix_retirement_work(13, 64).is_none());
    assert!(map.ordered_suffix_retirement_work(5, 65).is_none());
    map.try_retire_ordered_suffix(5, 64, |work| {
        assert_eq!(work, quote);
        Ok::<(), ()>(())
    }).unwrap();
    assert_eq!(map.len(), 5);
    let hash = StarlarkHashValue::new_unchecked(0);
    let lookup = |map: &SmallMap<u32, ()>, key| {
        map.get_index_of_hashed_raw(hash, |candidate| *candidate == key)
    };
    for key in 0..12 {
        assert_eq!(lookup(&map, key), (key < 5).then_some(key as usize));
    }
    for key in 12..71 {
        map.insert_hashed_unique_unchecked(Hashed::new_unchecked(hash, key), ());
    }
    assert_eq!(map.len(), 64);
    assert_eq!(lookup(&map, 12), Some(5));
    assert_eq!(lookup(&map, 70), Some(63));
    assert_eq!(map.retained_storage_bytes_upper_bound(), physical);

    // Target the middle of a 64-bucket contiguous occupied region so the
    // retirement really leaves tombstones on each supported group geometry.
    let hashes = hashes_for_contiguous_index();
    let mut map = SmallMap::<u32, ()>::with_capacity(64);
    for key in 0..64u32 {
        let bucket = (key % 2 * 32 + key / 2) as usize;
        map.insert_hashed_unique_unchecked(Hashed::new_unchecked(hashes[bucket], key), ());
    }
    let before = map.index.as_ref().unwrap().table.capacity();
    let layout = map.retained_storage_bytes_upper_bound();
    map.try_retire_ordered_suffix(56, 64, |_| Ok::<(), ()>(())).unwrap();
    assert!(map.index.as_ref().unwrap().table.capacity() < before);
    for key in 0..56u32 {
        let bucket = (key % 2 * 32 + key / 2) as usize;
        assert_eq!(map.get_index_of_hashed(Hashed::new_unchecked(hashes[bucket], &key)),
                   Some(key as usize));
    }
    for (offset, hash) in hashes[64..72].iter().copied().enumerate() {
        map.insert_hashed_unique_unchecked(Hashed::new_unchecked(hash, 64 + offset as u32), ());
    }
    assert_eq!(map.len(), 64);
    assert_eq!(map.retained_storage_bytes_upper_bound(), layout);
    map.assert_invariants();
}
