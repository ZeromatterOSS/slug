//! One conservative phase ledger for descriptor owners and projection work.
use std::hash::Hash;

use starlark_map::small_map::BoundedMapError;

use super::*;

#[derive(Default)]
pub(super) struct ProjectionBudget {
    used: usize,
    resident: usize,
    memo: usize,
    temporary: usize,
    storage: PublishedProjectionStorage,
    failed: bool,
}
impl ProjectionBudget {
    fn byte_refusal(&self, phase: &str, requested: usize) -> String {
        format!(
            "combined native projection byte limit ({phase}, retained={}, resident={}, outward={}, memo={}, temporary={}, requested={requested})",
            self.used,
            self.resident,
            self.used - self.resident - self.memo,
            self.memo,
            self.temporary,
        )
    }

    #[cfg(test)]
    pub(super) fn used(&self) -> usize {
        self.used
    }

    pub(super) fn poison(&mut self) {
        self.failed = true;
    }
    pub(super) fn charge(&mut self, bytes: usize) -> Result<(), String> {
        match self
            .used
            .checked_add(bytes)
            .filter(|n| *n <= BYTE_LIMIT - self.temporary && !self.failed)
        {
            Some(next) => {
                self.used = next;
                Ok(())
            }
            None => {
                self.failed = true;
                Err(self.byte_refusal("outward retained storage", bytes))
            }
        }
    }
    fn admission<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.failed {
            return Err("poisoned native projection budget".into());
        }
        let result = f(self);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    pub(super) fn admit_arena(&mut self, arena: &PublishedValueArena) -> Result<(), String> {
        self.admission(|budget| {
            let bytes = budget
                .storage
                .admit(arena, BYTE_LIMIT - budget.used - budget.temporary)
                .map_err(|error| match error {
                    PublishedValueError::Limit("projection storage bytes") => {
                        budget.byte_refusal("resident arena admission", arena.shape().bytes)
                    }
                    other => other.to_string(),
                })?;
            budget.charge(bytes)?;
            budget.resident += bytes;
            Ok(())
        })
    }
    pub(super) fn reserve_memo<K: Hash, V>(
        &mut self,
        map: &mut UnorderedMap<K, V>,
        additional: usize,
    ) -> Result<(), String> {
        self.admission(|budget| {
            let old = map
                .append_only_storage_bytes()
                .ok_or("projection memo storage overflow")?;
            let live = map
                .try_reserve_append_only_bounded(additional, |requested| {
                    // The existing table is still charged while reserve allocates its replacement.
                    if requested <= BYTE_LIMIT - budget.used - budget.temporary {
                        Ok(())
                    } else {
                        Err(budget.byte_refusal("projection memo growth", requested))
                    }
                })
                .map_err(|error| match error {
                    BoundedMapError::Operation(error) => error,
                    BoundedMapError::AllocationFailed => "projection memo allocation failed".into(),
                    _ => "projection memo storage overflow".into(),
                })?;
            budget.used = budget.used - old + live;
            budget.memo = budget.memo - old + live;
            Ok(())
        })
    }

    /// Nested batches compete for the same live budget until their own
    /// traversal arrays have been dropped.
    pub(super) fn reserve_temporary(
        &mut self,
        credit: &mut usize,
        forecast: impl FnOnce() -> Result<usize, String>,
    ) -> Result<(), String> {
        self.admission(|budget| {
            let bytes = forecast()?;
            let growth = bytes.saturating_sub(*credit);
            let temporary = budget
                .temporary
                .checked_add(growth)
                .filter(|total| *total <= BYTE_LIMIT - budget.used)
                .ok_or_else(|| budget.byte_refusal("temporary construction storage", growth))?;
            budget.temporary = temporary;
            *credit += growth;
            Ok(())
        })
    }

    pub(super) fn release_temporary(&mut self, credit: usize) {
        self.temporary -= credit;
    }

    /// Transfer the completed allocation out of its construction reservation.
    /// Unused credit remains temporary until the construction scope ends.
    pub(super) fn retain_temporary(
        &mut self,
        credit: &mut usize,
        bytes: usize,
    ) -> Result<(), String> {
        self.admission(|budget| {
            *credit = credit
                .checked_sub(bytes)
                .ok_or("native projection construction forecast undercount")?;
            budget.release_temporary(bytes);
            budget.used += bytes;
            Ok(())
        })
    }
}

/// Pinned hashbrown0.14.5: load/rounding use <4*N buckets (minimum4);
/// old+new rehash allocations plus controls/alignment fit the conservative8*N
/// cells below. Inline table header and small/empty minima are included.
pub(in crate::analysis_value::published) fn map_peak<K, V>(count: usize) -> Result<usize, String> {
    let cell = std::mem::size_of::<(K, V)>()
        .checked_add(16)
        .and_then(|n| n.checked_add(std::mem::align_of::<(K, V)>()))
        .ok_or("projection map forecast")?;
    count
        .max(4)
        .checked_mul(8)
        .and_then(|n| n.checked_mul(cell))
        .and_then(|n| n.checked_add(std::mem::size_of::<UnorderedMap<K, V>>()))
        .ok_or_else(|| "projection map forecast".into())
}
pub(in crate::analysis_value::published) fn vec_peak<T>(count: usize) -> Result<usize, String> {
    count
        .max(4)
        .checked_mul(4)
        .and_then(|n| n.checked_mul(std::mem::size_of::<T>()))
        .and_then(|n| n.checked_add(std::mem::size_of::<Vec<T>>()))
        .ok_or_else(|| "projection vector forecast".into())
}
/// Caller arrays released with the checked depset construction batch.
pub(super) fn caller_temporary_peak(nodes: usize, edges: usize) -> Result<usize, String> {
    let mut total = 0usize;
    let frames = nodes.checked_add(edges).ok_or("projection frame count")?;
    for cost in [
        vec_peak::<(PublishedValueRef, bool)>(frames)?,
        map_peak::<PublishedValueIdentity, usize>(nodes)?,
        map_peak::<PublishedValueIdentity, ()>(nodes)?,
        vec_peak::<PublishedValueRef>(nodes)?,
        vec_peak::<AnalysisDepsetGraphNode>(nodes)?,
        vec_peak::<AnalysisDepsetGraphInput>(edges)?,
        nodes
            .checked_mul(std::mem::size_of::<Vec<AnalysisDepsetGraphInput>>())
            .ok_or("projection segmented inputs")?,
    ] {
        total = total
            .checked_add(cost)
            .ok_or("projection caller forecast")?;
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    #[derive(Debug)]
    struct Originals(usize);
    impl PublishedOriginalBinding for Originals {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn root_count(&self) -> usize {
            self.0
        }
        fn imported_arenas(&self) -> &[PublishedValueArena] {
            &[]
        }
    }
    fn arena() -> PublishedValueArena {
        let mut b = PublishedValueArenaBuilder::new();
        let node = b.reserve().unwrap();
        let atom = b.native_atom(AnalysisValue::none()).unwrap();
        b.set_node(node, PublishedNode::Native(atom)).unwrap();
        b.set_original_slot(node, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        b.seal(Arc::new(Originals(1))).unwrap()
    }
    fn memo_storage<K: Hash, V>(rows: usize) -> usize {
        UnorderedMap::<K, V>::new()
            .try_reserve_append_only_bounded(rows, |_| Ok::<_, ()>(()))
            .unwrap()
    }
    #[test]
    fn phase_budget_counts_arena_once_and_distinct_equal_arena_again() {
        let first = arena();
        let second = arena();
        let mut b = ProjectionBudget::default();
        b.admit_arena(&first).unwrap();
        let used = b.used;
        b.admit_arena(&first.clone()).unwrap();
        assert_eq!(b.used, used);
        b.admit_arena(&second).unwrap();
        assert_eq!(b.used - used, second.shape().bytes);
    }
    fn list_with_imported_leaf() -> (PublishedValueRef, PublishedValueArena) {
        let child = arena();
        let mut b = PublishedValueArenaBuilder::new();
        let import = b.import(child.clone()).unwrap();
        let root = b.reserve().unwrap();
        let edges = b
            .append_edges(&[PublishedEdge::Imported {
                arena: import,
                node: PublishedNodeId::new(0).unwrap(),
            }])
            .unwrap();
        b.set_node(root, PublishedNode::List(edges)).unwrap();
        b.set_original_slot(root, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        #[derive(Debug)]
        struct ImportedOriginals(PublishedValueArena);
        impl PublishedOriginalBinding for ImportedOriginals {
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
            fn root_count(&self) -> usize {
                1
            }
            fn imported_arenas(&self) -> &[PublishedValueArena] {
                std::slice::from_ref(&self.0)
            }
        }
        let parent = b.seal(Arc::new(ImportedOriginals(child.clone()))).unwrap();
        (parent.value(root).unwrap(), child)
    }

    #[test]
    fn projection_covers_an_imported_child_with_the_admitted_root_closure() {
        let (original, child) = list_with_imported_leaf();
        let temporary = size_of::<AnalysisValue>();
        let retained = 3 * AnalysisValue::storage_allocation_bytes()
            + arc_bytes::<AnalysisValue>(1).unwrap()
            + memo_storage::<PublishedValueIdentity, AnalysisValue>(2);
        for accepts in [true, false] {
            let mut projector = Projector::default();
            projector.budget.admit_arena(original.arena()).unwrap();
            let headroom = retained + temporary - usize::from(!accepts);
            projector
                .budget
                .charge(BYTE_LIMIT - projector.budget.used - headroom)
                .unwrap();
            let result = projector.value(&original);
            if accepts {
                let projected = result.unwrap();
                assert!(
                    matches!(projected.kind(), AnalysisValueKind::List(values) if values.len() == 1)
                );
                projector.budget.admit_arena(&child).unwrap();
                assert_eq!(projector.budget.used, BYTE_LIMIT - temporary);
                projector.value(&original).unwrap();
                assert_eq!(projector.budget.used, BYTE_LIMIT - temporary);
            } else {
                assert!(result.is_err());
                assert!(projector.value(&original).is_err());
            }
            assert_eq!(projector.budget.temporary, 0);
        }
    }

    #[test]
    fn owner_admission_pays_independent_projected_allocations_after_projector_drop() {
        let (original, child) = list_with_imported_leaf();
        let (first, alias, independent) = {
            let mut projector = Projector::default();
            let mut other = Projector::default();
            (
                projector.value(&original).unwrap(),
                projector.value(&original).unwrap(),
                other.value(&original).unwrap(),
            )
        };
        assert!(first.shares_storage_with(&alias));
        assert!(!first.shares_storage_with(&independent));
        assert!(first.publication_eq(&independent));
        let AnalysisValueKind::List(items) = independent.kind() else {
            panic!("expected projected list");
        };
        let independent_leaf = &items[0];
        assert_eq!(
            independent_leaf
                .original_origin()
                .unwrap()
                .arena()
                .identity(),
            child.identity()
        );

        let seeded = || {
            let mut owner = PublishedValueArenaBuilder::new();
            owner.audit_owner_native(&first).unwrap();
            owner
        };
        let retain = |owner: &mut PublishedValueArenaBuilder, value: &AnalysisValue| {
            let before = owner.owner_draft_shape().bytes;
            owner.audit_owner_native(value).unwrap();
            owner.owner_draft_shape().bytes - before
        };
        let mut owner = seeded();
        let origins = owner
            .imports()
            .iter()
            .map(PublishedValueArena::identity)
            .collect::<Vec<_>>();
        assert!(origins.contains(&original.arena().identity()));
        let alias_bytes = retain(&mut owner, &alias);
        let before = owner.charged_bytes();
        let independent_bytes = retain(&mut owner, &independent);
        let admission_bytes = owner.charged_bytes() - before;
        assert!(
            owner
                .imports()
                .iter()
                .map(PublishedValueArena::identity)
                .eq(origins)
        );

        let mut child_paid = seeded();
        retain(&mut child_paid, independent_leaf);
        let root_bytes = retain(&mut child_paid, &independent);
        assert!(root_bytes > alias_bytes);
        assert!(independent_bytes > root_bytes);

        for deficit in 0..=1 {
            let mut owner = seeded();
            retain(&mut owner, &alias);
            owner
                .charge_bytes(BYTE_LIMIT - owner.charged_bytes() - admission_bytes + deficit)
                .unwrap();
            let result = owner.audit_owner_native(&independent);
            if deficit == 0 {
                result.unwrap();
                assert_eq!(owner.charged_bytes(), BYTE_LIMIT);
            } else {
                assert!(matches!(result, Err(PublishedValueError::ByteBudget(_))));
                assert!(owner.charge_bytes(0).is_err());
            }
        }
    }

    #[test]
    fn memo_growth_pays_overlap_with_old_table_and_scratch_then_releases_old_table() {
        let next = memo_storage::<usize, usize>(65);
        for deficit in [0, 1] {
            let mut budget = ProjectionBudget::default();
            let mut map = UnorderedMap::new();
            let mut scratch = 0;
            budget.reserve_memo(&mut map, 1).unwrap();
            map.insert(0usize, 0usize);
            let old = map.append_only_storage_bytes().unwrap();
            assert!(next > old && old > 0);
            budget.reserve_temporary(&mut scratch, || Ok(64)).unwrap();
            budget
                .charge(BYTE_LIMIT - old - scratch - next + deficit)
                .unwrap();
            let result = budget.reserve_memo(&mut map, 64);
            if deficit == 0 {
                result.unwrap();
                assert_eq!(budget.memo, next);
                assert_eq!(budget.used + budget.temporary, BYTE_LIMIT - old);
                assert_eq!(map.append_only_storage_bytes().unwrap(), next);
                budget.charge(old).unwrap();
            } else {
                let error = result.unwrap_err();
                assert!(error.contains("projection memo growth"));
                assert!(error.contains(&format!("memo={old}")));
                assert_eq!(budget.memo, old);
                assert_eq!(map.append_only_storage_bytes().unwrap(), old);
                assert!(budget.failed);
            }
            assert_eq!(map.get(&0), Some(&0));
            assert_eq!(budget.temporary, scratch);
        }
    }
    #[test]
    fn released_temporary_batches_leave_only_live_and_retained_storage() {
        let mut budget = ProjectionBudget::default();
        budget.charge(BYTE_LIMIT - 1024).unwrap();
        let mut outer = 0;
        let mut nested = 0;
        budget.reserve_temporary(&mut outer, || Ok(512)).unwrap();
        budget.reserve_temporary(&mut nested, || Ok(256)).unwrap();
        budget.charge(128).unwrap();
        budget.release_temporary(nested);
        let mut next = 0;
        budget.reserve_temporary(&mut next, || Ok(384)).unwrap();
        assert_eq!(budget.used + budget.temporary, BYTE_LIMIT);
        budget.release_temporary(next);
        budget.release_temporary(outer);
        assert_eq!(budget.temporary, 0);
        assert_eq!(budget.used, BYTE_LIMIT - 896);
    }

    #[test]
    fn independent_depsets_share_construction_headroom() {
        let mut builder = PublishedValueArenaBuilder::new();
        let roots = [0, 1].map(|slot| {
            let node = builder.reserve().unwrap();
            builder
                .set_depset(
                    node,
                    DepsetOrder::Default,
                    AnalysisValueType::Empty,
                    1,
                    AnalysisDepsetOccurrence::new(),
                    &[],
                )
                .unwrap();
            builder
                .set_original_slot(node, PublishedRootSlot::new(slot).unwrap())
                .unwrap();
            node
        });
        let arena = builder.seal(Arc::new(Originals(roots.len()))).unwrap();
        let mut projector = Projector::default();
        projector.budget.admit_arena(&arena).unwrap();
        let initial = projector.budget.used;
        let first = projector.value(&arena.value(roots[0]).unwrap()).unwrap();
        let AnalysisValueKind::Depset(native) = first.kind() else {
            panic!("expected an empty depset");
        };
        let wrapper = 2 * AnalysisValue::storage_allocation_bytes();
        let retained = memo_storage::<PublishedValueIdentity, AnalysisDepset>(1)
            + memo_storage::<PublishedValueIdentity, AnalysisValue>(1)
            + wrapper
            + native.local_store_bytes();
        assert_eq!(projector.budget.used, initial + retained);
        assert_eq!(projector.budget.temporary, 0);

        let construction = AnalysisDepset::local_graph_storage_upper_bound(1, 0).unwrap();
        let second_peak = caller_temporary_peak(1, 0).unwrap() + construction;
        projector
            .budget
            .charge(BYTE_LIMIT - projector.budget.used - second_peak)
            .unwrap();
        let second = projector.value(&arena.value(roots[1]).unwrap()).unwrap();
        let AnalysisValueKind::Depset(other) = second.kind() else {
            panic!("expected another empty depset");
        };
        assert!(!native.shares_store_with(other));
        assert_eq!(
            projector.budget.used,
            BYTE_LIMIT - second_peak + wrapper + other.local_store_bytes()
        );
        assert_eq!(projector.budget.temporary, 0);
    }
    #[test]
    fn failed_forecast_poison_refuses_cached_value_and_prior_arena() {
        let arena = arena();
        let original = arena.value(PublishedNodeId::new(0).unwrap()).unwrap();
        let mut projector = Projector::default();
        projector.value(&original).unwrap();
        assert!(
            projector
                .budget
                .reserve_memo(&mut projector.values, usize::MAX)
                .is_err()
        );
        assert!(projector.budget.failed);
        assert!(projector.budget.admit_arena(&arena).is_err());
        assert!(projector.value(&original).is_err());
    }
    #[test]
    fn caller_forecast_covers_empty_small_allocations_and_checked_overflow() {
        let empty = caller_temporary_peak(0, 0).unwrap();
        assert!(empty > 0);
        assert!(caller_temporary_peak(1, 0).unwrap() >= empty);
        assert!(caller_temporary_peak(0, 1).unwrap() >= empty);
        assert!(caller_temporary_peak(usize::MAX, 1).is_err());
        assert!(map_peak::<PublishedValueIdentity, AnalysisValue>(0).unwrap() > 0);
        assert!(map_peak::<PublishedValueIdentity, AnalysisValue>(usize::MAX).is_err());
        assert!(
            map_peak::<PublishedValueIdentity, AnalysisDepset>(1).unwrap()
                > 4 * std::mem::size_of::<(PublishedValueIdentity, AnalysisDepset)>()
        );
    }
    #[test]
    fn joint_projection_budget_accepts_former_limit_and_checks_exact_overflow_and_poison() {
        assert_eq!(BYTE_LIMIT, 128 * 1024 * 1024);
        let arena = arena();
        let mut budget = ProjectionBudget::default();
        budget.admit_arena(&arena).unwrap();
        let original = budget.used;
        assert!(
            original > arena.shape().bytes,
            "the arena map shares the ledger"
        );
        budget.charge(64 * 1024 * 1024 - original).unwrap();
        assert_eq!(budget.used, 64 * 1024 * 1024);
        budget.charge(512).unwrap();
        budget.charge(256).unwrap();
        budget.charge(BYTE_LIMIT - budget.used).unwrap();
        assert_eq!(budget.used, BYTE_LIMIT);
        budget.admit_arena(&arena).unwrap();
        assert!(budget.charge(1).is_err());
        assert_eq!(budget.used, BYTE_LIMIT);
        assert!(budget.admit_arena(&arena).is_err());
        assert!(budget.charge(0).is_err());

        let mut overflow = ProjectionBudget::default();
        overflow.admit_arena(&arena).unwrap();
        let before = overflow.used;
        assert!(overflow.charge(usize::MAX).is_err());
        assert_eq!(overflow.used, before);
        assert!(overflow.admit_arena(&arena).is_err());
    }
}
