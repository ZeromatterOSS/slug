//! Left-biased union of already validated immutable observation epochs.
use starlark_map::Hashed;
use starlark_map::small_map::SmallMap;

use super::*;

mod accumulator;
pub use accumulator::PathObservationAccumulator;

impl PathObservationEpoch {
    /// Assign the exact left-biased union after validating every overlap.
    /// Returned errors preserve all original facts and the map owner. This API
    /// promises valid storage and owner retirement on unwind, not panic rollback;
    /// callers must discard unwound attempt scratch rather than publish it.
    pub fn try_union_assign(&mut self, other: &Self) -> Result<(), PathObservationEpochError> {
        match self.union_plan(other)? {
            UnionPlan::Left => {}
            UnionPlan::Right => *self = other.dupe(),
            UnionPlan::Growth { capacity } => {
                if let Some(map) = Arc::get_mut(&mut self.observations) {
                    // Allocate before taking any LEFT owner. Returned errors
                    // have already been ruled out by the complete plan pass.
                    let mut merged = SmallMap::with_capacity(capacity);
                    let mut left = std::mem::take(map).into_iter().peekable();
                    let mut right = other.observations.iter().peekable();
                    // Both epochs are sorted and unique. The merge emits one
                    // row per key, keeping the exact left row on equality.
                    while let (Some((left_demand, _)), Some((right_demand, _))) =
                        (left.peek(), right.peek())
                    {
                        let row = match left_demand.cmp(right_demand) {
                            Ordering::Less => left.next().expect("peeked left row"),
                            Ordering::Greater => {
                                let (demand, result) = right.next().expect("peeked right row");
                                (demand.dupe(), result.dupe())
                            }
                            Ordering::Equal => {
                                right.next();
                                left.next()
                                    .expect("equal demand retains the complete left row")
                            }
                        };
                        merged.insert_unique_unchecked(row.0, row.1);
                        #[cfg(test)]
                        assignment_inserted_for_test();
                    }
                    for (demand, result) in left {
                        merged.insert_unique_unchecked(demand, result);
                        #[cfg(test)]
                        assignment_inserted_for_test();
                    }
                    for (demand, result) in right {
                        merged.insert_unique_unchecked(demand.dupe(), result.dupe());
                        #[cfg(test)]
                        assignment_inserted_for_test();
                    }
                    debug_assert_eq!(merged.len(), capacity);
                    *map = SortedMap::from(merged);
                } else {
                    // Shared/Weak maps retain the original clone-growth path,
                    // using this plan without a second validation/allocation.
                    *self = self.union_growth(other, capacity);
                }
            }
        }
        Ok(())
    }

    /// Retain every fact from both epochs, refusing the first sorted conflicting
    /// demand. Equal duplicates retain the complete left key/result pair, which
    /// can own different image credits from an equal right-hand observation.
    /// Empty, shared-owner and right-subset unions reuse an existing epoch.
    /// A proper right superset can also be reused when every left key/result
    /// retains exactly the same owners in that already complete right map.
    pub fn try_union(&self, other: &Self) -> Result<Self, PathObservationEpochError> {
        match self.union_plan(other)? {
            UnionPlan::Left => Ok(self.dupe()),
            UnionPlan::Right => Ok(other.dupe()),
            UnionPlan::Growth { capacity } => Ok(self.union_growth(other, capacity)),
        }
    }

    fn union_plan(&self, other: &Self) -> Result<UnionPlan, PathObservationEpochError> {
        if other.observations.is_empty() || Arc::ptr_eq(&self.observations, &other.observations) {
            return Ok(UnionPlan::Left);
        }
        if self.observations.is_empty() {
            return Ok(UnionPlan::Right);
        }

        plan_union(self.observations.len(), other, |demand| {
            self.observations.get_key_value(demand.into_key())
        })
    }

    fn union_growth(&self, other: &Self, capacity: usize) -> Self {
        let mut merged = SmallMap::with_capacity(capacity);
        let mut left = self.observations.iter().peekable();
        let mut right = other.observations.iter().peekable();
        while let (Some((left_demand, _)), Some((right_demand, _))) = (left.peek(), right.peek()) {
            let row = match left_demand.cmp(right_demand) {
                Ordering::Less => left.next().expect("peeked left row"),
                Ordering::Greater => right.next().expect("peeked right row"),
                Ordering::Equal => {
                    right.next();
                    left.next()
                        .expect("equal demand retains the complete left row")
                }
            };
            merged.insert_unique_unchecked(row.0.dupe(), row.1.dupe());
        }
        for (demand, result) in left.chain(right) {
            merged.insert_unique_unchecked(demand.dupe(), result.dupe());
        }
        debug_assert_eq!(merged.len(), capacity);
        // SortedMap's existing sorted-key guard avoids sorting/reindexing this
        // already ordered map. There is no intermediate concatenation Vec.
        Self {
            observations: Arc::new(SortedMap::from(merged)),
        }
    }
}

enum UnionPlan {
    Left,
    Right,
    Growth { capacity: usize },
}

fn plan_union<'a>(
    left_len: usize,
    right: &PathObservationEpoch,
    mut lookup: impl FnMut(
        Hashed<&PathObservationDemand>,
    ) -> Option<(&'a PathObservationDemand, &'a Arc<PathObservationResult>)>,
) -> Result<UnionPlan, PathObservationEpochError> {
    // Both inputs have already passed the operation/image checks. Validate all
    // overlaps before changing the left table, in sorted conflict order.
    let mut additions = 0;
    let mut compatible_superset = right.observations.len() > left_len;
    for (demand, result) in right.observations.iter_hashed() {
        match lookup(demand) {
            Some((_, original))
                if !Arc::ptr_eq(original, result) && original.as_ref() != result.as_ref() =>
            {
                return Err(PathObservationEpochError::ConflictingDemand(
                    demand.into_key().dupe(),
                ));
            }
            Some((original_demand, original)) => {
                if compatible_superset {
                    compatible_superset = Arc::ptr_eq(original, result)
                        && original_demand.same_retention_owners(demand.into_key());
                }
            }
            None => additions += 1,
        }
    }
    if additions == 0 {
        return Ok(UnionPlan::Left);
    }
    if compatible_superset && right.observations.len() - additions == left_len {
        return Ok(UnionPlan::Right);
    }
    // Both inputs consist of live allocations with positive-size rows.
    let capacity = left_len
        .checked_add(additions)
        .expect("live observation maps have addressable combined rows");
    Ok(UnionPlan::Growth { capacity })
}

// Test-local fault only: the selected insertion completes before one fixed
// unwind. Disarm before panicking so retirement cannot trigger it again.
#[cfg(test)]
std::thread_local! {
    static ASSIGNMENT_UNWIND_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
struct AssignmentUnwindForTest;

#[cfg(test)]
impl Drop for AssignmentUnwindForTest {
    fn drop(&mut self) {
        ASSIGNMENT_UNWIND_AFTER.with(|remaining| remaining.set(None));
    }
}

#[cfg(test)]
fn assignment_unwind_after_for_test(insertions: usize) -> AssignmentUnwindForTest {
    assert!(insertions > 0);
    ASSIGNMENT_UNWIND_AFTER.with(|remaining| {
        assert!(remaining.get().is_none());
        remaining.set(Some(insertions));
    });
    AssignmentUnwindForTest
}

#[cfg(test)]
fn assignment_inserted_for_test() {
    let unwind = ASSIGNMENT_UNWIND_AFTER.with(|remaining| match remaining.get() {
        Some(1) => {
            remaining.set(None);
            true
        }
        Some(n) => {
            remaining.set(Some(n - 1));
            false
        }
        None => false,
    });
    if unwind {
        panic!("test-only observation assignment unwind");
    }
}

#[cfg(test)]
#[path = "union_tests.rs"]
mod tests;
