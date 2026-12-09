//! Account for immutable bodies by their exact owning guards.
use std::collections::hash_map::Entry;
use std::hash::Hash;
use std::mem::size_of;

use super::backing_accounting::PrepaidArenaBacking;
use super::backing_accounting::prepaid_arena_backing_work;
use super::backing_accounting::visit_prepaid_arena_backings;
use super::owner_accounting::SeenOwner;
use super::region_publication::DeferredImportWork;
use super::*;

const IMMUTABLE_CLOSURE_PROOF_WORK_LIMIT: usize = 524_288;

#[derive(Clone, Copy)]
pub(super) enum RegionBody<'a> {
    Arena(&'a PublishedValueArena),
    Owner(&'a FunctionEvaluationOwner),
    Shared(&'a SharedPublicationInput),
}

#[derive(Debug, Default)]
pub(in crate::published_value) struct RegionBodyPayments {
    // These guards carry payments made by the draft and earlier regions.
    // Each region still builds its own closure certificate from the bodies.
    arenas: fxhash::FxHashMap<PublishedArenaIdentity, ()>,
    owners: fxhash::FxHashMap<usize, SeenOwner>,
    shared: fxhash::FxHashMap<usize, SharedPublicationInput>,
    deferred_import_prepaid_bytes: usize,
    deferred_import_proof_work: usize,
    arena_backings: ArenaBackingPayments,
}

#[derive(Debug, Default)]
struct ArenaBackingPayments {
    // Every successful payment keeps its exact arena alive in `arenas`.
    paid: fxhash::FxHashMap<PrepaidArenaBacking, usize>,
    arena_rows: usize,
    reused_bytes: usize,
}

impl ArenaBackingPayments {
    fn reusable_bytes(
        &mut self,
        arena: &PublishedValueArena,
        charge: &mut impl FnMut(&'static str, usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<usize, PublishedValueError> {
        let mut reused = 0usize;
        charge("backing forecast", prepaid_arena_backing_work(arena), 0)?;
        visit_prepaid_arena_backings(arena, |key, bytes| {
            reused = reused
                .checked_add(self.record_backing(key, bytes, charge)?)
                .ok_or(PublishedValueError::Limit("retained backing bytes"))?;
            Ok(())
        })?;
        Ok(reused)
    }

    fn record_backing(
        &mut self,
        key: PrepaidArenaBacking,
        bytes: usize,
        charge: &mut impl FnMut(&'static str, usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<usize, PublishedValueError> {
        charge("backing lookup", 1, 0)?;
        let growth = payment_growth_bytes(&self.paid);
        let prior = if growth != 0 {
            // Probe a full table before any insertion that might grow it.
            if let Some(&prior) = self.paid.get(&key) {
                prior
            } else {
                charge("backing insert", 1, growth)?;
                self.paid.insert(key, bytes);
                return Ok(0);
            }
        } else {
            match self.paid.entry(key) {
                Entry::Occupied(slot) => *slot.get(),
                Entry::Vacant(slot) => {
                    slot.insert(bytes);
                    return Ok(0);
                }
            }
        };
        if prior != bytes {
            return Err(PublishedValueError::Invalid("retained backing byte proof"));
        }
        Ok(bytes)
    }
}

/// Live storage held by a projection across all of its sealed roots.
#[derive(Default)]
pub struct PublishedProjectionStorage {
    payments: RegionBodyPayments,
    work: usize,
    failed: bool,
}

impl PublishedProjectionStorage {
    /// Admit the union of owned bodies using the caller's remaining byte budget.
    pub fn admit(
        &mut self,
        arena: &PublishedValueArena,
        available: usize,
    ) -> Result<usize, PublishedValueError> {
        if self.failed {
            return Err(PublishedValueError::Invalid("poisoned projection storage"));
        }
        let limit = available.min(BYTE_LIMIT);
        let mut remaining = limit;
        let result = self.payments.admit_union(
            RegionBody::Arena(arena),
            &|_| false,
            &mut |_, work, bytes| {
                self.work = self
                    .work
                    .checked_add(work)
                    .filter(|n| *n <= IMMUTABLE_CLOSURE_PROOF_WORK_LIMIT)
                    .ok_or(PublishedValueError::Limit("projection storage traversal"))?;
                remaining = remaining
                    .checked_sub(bytes)
                    .ok_or(PublishedValueError::Limit("projection storage bytes"))?;
                Ok(())
            },
        );
        self.failed = result.is_err();
        result.map(|()| limit - remaining)
    }
}

impl RegionBodyPayments {
    fn admit_union(
        &mut self,
        body: RegionBody<'_>,
        already_paid: &impl Fn(RegionBody<'_>) -> bool,
        charge: &mut impl FnMut(&'static str, usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        let mut backings = std::mem::take(&mut self.arena_backings);
        let result = self.admit_closure(body, 0, already_paid, &mut backings, charge);
        if result.is_err() {
            // A rejected arena can have staged keys without an owning guard.
            backings.paid = fxhash::FxHashMap::default();
        }
        self.arena_backings = backings;
        result
    }

    fn admit_closure(
        &mut self,
        body: RegionBody<'_>,
        depth: usize,
        already_paid: &impl Fn(RegionBody<'_>) -> bool,
        backings: &mut ArenaBackingPayments,
        charge: &mut impl FnMut(&'static str, usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        // Charge every declaration encounter, including hits. The sealed
        // closure already checked the graph structure and complete depths.
        if depth > DEPTH_LIMIT {
            return Err(PublishedValueError::Limit("closure storage depth"));
        }
        charge("body lookup", 1, 0)?;
        let new_payment = self.record_if_absent(body, |work, table_bytes| {
            if already_paid(body) {
                return Ok(false);
            }
            let (bytes, arena_rows, reused) = match body {
                RegionBody::Arena(arena) => {
                    let raw = arena.0.local_shape.bytes;
                    let arena_rows = arena.0.rows.len();
                    let reused = backings.reusable_bytes(arena, charge)?;
                    let bytes = raw
                        .checked_sub(reused)
                        .ok_or(PublishedValueError::Invalid("retained arena backing bytes"))?;
                    (bytes, arena_rows, reused)
                }
                RegionBody::Owner(owner) => (owner.intrinsic_shape().bytes, 0, 0),
                RegionBody::Shared(shared) => (shared.intrinsic_shape().bytes, 0, 0),
            };
            charge(
                "body admission",
                work,
                bytes
                    .checked_add(table_bytes)
                    .ok_or(PublishedValueError::Limit("closure storage bytes"))?,
            )?;
            backings.arena_rows = backings.arena_rows.saturating_add(arena_rows);
            backings.reused_bytes = backings.reused_bytes.saturating_add(reused);
            Ok(true)
        })?;
        if !new_payment {
            return Ok(());
        }
        let mut admit_child =
            |body| self.admit_closure(body, depth + 1, already_paid, backings, charge);
        match body {
            RegionBody::Arena(arena) => {
                for owner in arena.owners() {
                    admit_child(RegionBody::Owner(owner))?;
                }
                for imported in arena.imports() {
                    admit_child(RegionBody::Arena(imported))?;
                }
            }
            RegionBody::Owner(owner) => {
                for shared in owner.shared_inputs() {
                    admit_child(RegionBody::Shared(shared))?;
                }
                for dependency in owner.retained_owners() {
                    admit_child(RegionBody::Owner(dependency))?;
                }
                for imported in owner.imported_arenas() {
                    admit_child(RegionBody::Arena(imported))?;
                }
            }
            RegionBody::Shared(shared) => {
                for child in shared.shared_inputs() {
                    admit_child(RegionBody::Shared(child))?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arena_backing_payment_uses_one_probe_until_growth() {
        use super::super::import_accounting::tests::finish;

        let mut draft = PublishedValueArenaBuilder::new();
        let leaf = draft.reserve().unwrap();
        let none = draft.none_leaf().unwrap();
        draft.set_node(leaf, none).unwrap();
        draft
            .set_original_slot(leaf, PublishedRootSlot::new(0).unwrap())
            .unwrap();
        let values = PublishedEdgeRange::pack_inline(&[PublishedEdge::Local(leaf)]).unwrap();
        for index in 1..=8 {
            let row = draft.reserve().unwrap();
            let names = Arc::from([format!("field{index}").into()]);
            draft
                .set_node(row, PublishedNode::Struct { names, values })
                .unwrap();
            draft
                .set_original_slot(row, PublishedRootSlot::new(index).unwrap())
                .unwrap();
        }
        let arena = finish(draft).unwrap();
        let mut items = Vec::new();
        visit_prepaid_arena_backings(&arena, |key, bytes| {
            items.push((key, bytes));
            Ok(())
        })
        .unwrap();
        let mut items = items.into_iter();
        let record = |payments: &mut ArenaBackingPayments, (key, bytes)| {
            let mut charges = Vec::new();
            let result = payments.record_backing(key, bytes, &mut |_, work, bytes| {
                charges.push((work, bytes));
                Ok(())
            });
            (result, charges)
        };
        let mut payments = ArenaBackingPayments::default();
        let first = items.next().unwrap();
        let cold = payment_growth_bytes(&payments.paid);
        let (result, charges) = record(&mut payments, first);
        assert_eq!(result.unwrap(), 0);
        assert_eq!(charges, [(1, 0), (1, cold)]);
        while payments.paid.len() < payments.paid.capacity() {
            let (result, charges) = record(&mut payments, items.next().unwrap());
            assert_eq!(result.unwrap(), 0);
            assert_eq!(charges, [(1, 0)]);
        }
        let (result, charges) = record(&mut payments, first);
        assert_eq!(result.unwrap(), first.1);
        assert_eq!(charges, [(1, 0)]);
        assert!(matches!(
            record(&mut payments, (first.0, first.1 + 1)).0,
            Err(PublishedValueError::Invalid("retained backing byte proof"))
        ));
        let next = items.next().unwrap();
        let growth = payment_growth_bytes(&payments.paid);
        assert!(
            payments
                .record_backing(next.0, next.1, &mut |_, _, bytes| {
                    if bytes == 0 {
                        Ok(())
                    } else {
                        Err(PublishedValueError::Limit("backing growth test"))
                    }
                })
                .is_err()
        );
        assert!(!payments.paid.contains_key(&next.0));
        let (result, charges) = record(&mut payments, next);
        assert_eq!(result.unwrap(), 0);
        assert_eq!(charges, [(1, 0), (1, growth)]);
    }

    #[test]
    fn missing_payment_uses_the_paid_bucket_and_grows_only_after_admission() {
        use super::super::import_accounting::tests::leaf;

        let first = leaf(4);
        let second = leaf(4);
        let mut payments = RegionBodyPayments::default();
        let first = RegionBody::Arena(&first);
        let second = RegionBody::Arena(&second);

        let refused = payments.record_if_absent(first, |work, bytes| {
            assert_eq!(work, 1);
            assert!(bytes > 0);
            Err(PublishedValueError::Limit("payment test"))
        });
        assert!(matches!(
            refused,
            Err(PublishedValueError::Limit("payment test"))
        ));
        assert_eq!(payments.arenas.capacity(), 0);
        assert!(!payments.contains(first));
        assert!(payments.record_if_absent(first, |_, _| Ok(true)).unwrap());
        let capacity = payments.arenas.capacity();
        assert!(
            !payments
                .record_if_absent(first, |_, _| panic!("already paid"))
                .unwrap()
        );
        assert!(
            payments
                .record_if_absent(second, |work, bytes| {
                    assert_eq!((work, bytes), (0, 0));
                    Ok(true)
                })
                .unwrap()
        );
        assert!(payments.contains(second));
        assert_eq!(payments.arenas.capacity(), capacity);
    }

    #[test]
    fn deferred_import_pays_the_body_before_certifying_its_facts() {
        use super::super::import_accounting::tests::finish;
        use super::super::import_accounting::tests::leaf;

        let prior = leaf(4096);
        let build = |regional| {
            let mut draft = PublishedValueArenaBuilder::new();
            if regional {
                draft.track_retention_regions().unwrap();
            }
            let arena = draft.import(prior.clone()).unwrap();
            if regional {
                let (visits, bytes) = (draft.charged_visits(), draft.charged_bytes());
                assert_eq!(draft.import(prior.clone()).unwrap(), arena);
                assert_eq!(draft.charged_visits(), visits + 1);
                assert_eq!(draft.charged_bytes(), bytes);
            }
            let edges = draft
                .append_edges(&[PublishedEdge::Imported {
                    arena,
                    node: PublishedNodeId::new(0).unwrap(),
                }])
                .unwrap();
            let root = draft.reserve().unwrap();
            draft.set_node(root, PublishedNode::List(edges)).unwrap();
            draft
                .set_original_slot(root, PublishedRootSlot::new(0).unwrap())
                .unwrap();
            draft
        };
        let deferred = build(true);
        assert_eq!(deferred.import_visits, 0);
        assert!(deferred.charged_bytes() >= prior.0.local_shape.bytes);
        let deferred = finish(deferred).unwrap();
        let dense = finish(build(false)).unwrap();
        assert_eq!(deferred.shape().visits, dense.shape().visits);
        assert_eq!(deferred.shape().nodes, dense.shape().nodes);
        assert_eq!(deferred.imports()[0].identity(), prior.identity());

        let mut paying = PublishedValueArenaBuilder::new();
        paying.track_retention_regions().unwrap();
        paying.import(deferred.clone()).unwrap();
        let region_body_payments = Some(paying.take_region_body_payments().unwrap());
        let bytes = paying.charged_bytes();
        let mut prepaid = PublishedValueArenaBuilder {
            bytes,
            producer_scratch_bytes: bytes,
            region_body_payments,
            ..PublishedValueArenaBuilder::default()
        };
        prepaid.audit_prepaid_arena_closure(&deferred).unwrap();
        prepaid.register_import(&deferred).unwrap();
        let mut ordinary = PublishedValueArenaBuilder::new();
        ordinary.import(deferred).unwrap();
        let prepaid = finish(prepaid).unwrap();
        let ordinary = finish(ordinary).unwrap();
        assert_eq!(prepaid.shape().nodes, ordinary.shape().nodes);
        assert_eq!(prepaid.shape().edges, ordinary.shape().edges);
        assert_eq!(prepaid.shape().visits, ordinary.shape().visits);
        assert_eq!(prepaid.shape().depth, ordinary.shape().depth);
    }

    #[test]
    fn configured_deferred_import_uses_its_own_exact_work_allowance() {
        use super::super::import_accounting::tests::leaf;

        let prior = leaf(4096);
        let capture = |proof_work| {
            let mut draft = PublishedValueArenaBuilder::new_configured_capture();
            draft.track_retention_regions().unwrap();
            draft
                .producer_scratch()
                .charge_bytes(size_of::<RegionBodyPayments>())
                .unwrap();
            draft.region_body_payments = Some(Box::new(RegionBodyPayments {
                deferred_import_proof_work: proof_work,
                ..RegionBodyPayments::default()
            }));
            draft
        };
        let mut measured = capture(0);
        measured.import(prior.clone()).unwrap();
        let proof_work = measured
            .region_body_payments
            .as_ref()
            .unwrap()
            .deferred_import_proof_work;
        assert!(proof_work > 1);
        let exact_start = IMMUTABLE_CLOSURE_PROOF_WORK_LIMIT - proof_work;

        let mut exact = capture(exact_start);
        let active = exact.remaining_producer_work();
        let id = exact.import(prior.clone()).unwrap();
        assert_eq!(exact.remaining_producer_work(), active - 1);
        assert_eq!(exact.closure_walk_visits, 0);
        assert!(exact.matches_import(id, &prior));
        let payments = exact.region_body_payments.as_ref().unwrap();
        assert!(payments.contains(RegionBody::Arena(&prior)));
        assert_eq!(
            payments.deferred_import_proof_work,
            IMMUTABLE_CLOSURE_PROOF_WORK_LIMIT
        );
        let paid = exact.charged_bytes();
        assert_eq!(paid, measured.charged_bytes());
        assert_eq!(exact.import(prior.clone()).unwrap(), id);
        assert_eq!(exact.remaining_producer_work(), active - 2);
        assert_eq!(exact.charged_bytes(), paid);

        let mut refused = capture(exact_start + 1);
        let error = refused.import(prior.clone()).unwrap_err();
        assert!(error.is_limit());
        let PublishedValueError::RegionalWork(report) = error else {
            panic!("expected the deferred import work receipt");
        };
        assert_eq!(
            report.source(),
            &PublishedValueError::Limit("region publication visits")
        );
        assert!(
            report
                .to_string()
                .contains("body admission bank=immutable closure")
        );
        assert_eq!(refused.remaining_producer_work(), active - 1);
        assert!(refused.imports().is_empty());
        assert!(
            !refused
                .region_body_payments
                .as_ref()
                .unwrap()
                .contains(RegionBody::Arena(&prior))
        );
        assert!(refused.charge_visit().is_err());
    }

    #[test]
    fn regional_import_reuses_only_the_exact_paid_body() {
        let prior = super::super::import_accounting::tests::leaf(4096);
        let distinct = super::super::import_accounting::tests::leaf(4096);
        let owner = crate::published_value::tests::counted_owner();
        let mut draft = PublishedValueArenaBuilder::new();
        draft.import(prior.clone()).unwrap();
        draft.audit_owner_shape(&owner).unwrap();
        let paid = BYTE_LIMIT - 4096;
        let make_child = |payments| PublishedValueArenaBuilder {
            bytes: paid,
            producer_scratch_bytes: paid,
            region_body_payments: payments,
            ..PublishedValueArenaBuilder::default()
        };
        let mut payments = Some(draft.take_region_body_payments().unwrap());
        for _ in 0..2 {
            let mut child = make_child(payments);
            child.import(prior.clone()).unwrap();
            child.audit_owner_shape(&owner).unwrap();
            assert_eq!(child.import_bytes, draft.import_bytes);
            assert_eq!(child.import_visits, draft.import_visits);
            assert_eq!(child.owner_payload.bytes, draft.owner_payload.bytes);
            assert_eq!(child.owner_payload.visits, draft.owner_payload.visits);
            assert_eq!(
                child.charged_local_bytes() - child.producer_scratch_bytes,
                draft.charged_local_bytes() - draft.producer_scratch_bytes
            );
            assert!(child.charged_bytes() < BYTE_LIMIT);
            payments = child.region_body_payments.take();
        }
        let mut child = make_child(payments);
        assert!(matches!(
            child.import(distinct),
            Err(PublishedValueError::ByteBudget(_))
        ));
    }
}

impl RegionBodyPayments {
    fn contains(&self, body: RegionBody<'_>) -> bool {
        match body {
            RegionBody::Arena(arena) => self.arenas.contains_key(&arena.identity()),
            RegionBody::Owner(owner) => self.owners.contains_key(&owner.storage_identity()),
            RegionBody::Shared(shared) => self.shared.contains_key(&shared.storage_identity()),
        }
    }

    pub(super) fn record_new_arena(
        &mut self,
        arena: &PublishedValueArena,
        charge: impl FnOnce(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        charge(1, payment_growth_bytes(&self.arenas))?;
        let prior = self.arenas.insert(arena.identity(), ());
        debug_assert!(prior.is_none());
        Ok(())
    }

    /// The caller pays for the first probe. Admit a missing guard before
    /// publishing it, or return false when the body needs no new payment.
    fn record_if_absent(
        &mut self,
        body: RegionBody<'_>,
        admit: impl FnOnce(usize, usize) -> Result<bool, PublishedValueError>,
    ) -> Result<bool, PublishedValueError> {
        match body {
            RegionBody::Arena(arena) => {
                insert_payment(&mut self.arenas, arena.identity(), || (), admit)
            }
            RegionBody::Owner(owner) => insert_payment(
                &mut self.owners,
                owner.storage_identity(),
                || SeenOwner::new(owner),
                admit,
            ),
            RegionBody::Shared(shared) => insert_payment(
                &mut self.shared,
                shared.storage_identity(),
                || shared.clone(),
                admit,
            ),
        }
    }
}

fn payment_growth_bytes<K, V>(table: &fxhash::FxHashMap<K, V>) -> usize {
    if table.len() == table.capacity() {
        ((table.len() + 1) * 4).next_power_of_two() * (size_of::<(K, V)>() + 1) + 32
    } else {
        0
    }
}

fn insert_payment<K: Eq + Hash, V>(
    table: &mut fxhash::FxHashMap<K, V>,
    key: K,
    guard: impl FnOnce() -> V,
    admit: impl FnOnce(usize, usize) -> Result<bool, PublishedValueError>,
) -> Result<bool, PublishedValueError> {
    let growth = payment_growth_bytes(table);
    if growth != 0 {
        // Entry lookup may grow a full table. Probe first and pay both the
        // reservation and the insertion probe before modifying the table.
        if table.contains_key(&key) || !admit(1, growth)? {
            return Ok(false);
        }
        table.insert(key, guard());
        return Ok(true);
    }
    let Entry::Vacant(slot) = table.entry(key) else {
        return Ok(false);
    };
    if !admit(0, 0)? {
        return Ok(false);
    }
    slot.insert(guard());
    Ok(true)
}

impl PublishedValueArenaBuilder {
    pub(super) fn check_prepaid_arena(
        &mut self,
        arena: &PublishedValueArena,
    ) -> Result<(), PublishedValueError> {
        self.charge_closure_visit()?;
        if self
            .region_body_payments
            .as_ref()
            .is_some_and(|payments| payments.contains(RegionBody::Arena(arena)))
        {
            Ok(())
        } else {
            Err(PublishedValueError::Invalid("unpaid regional arena"))
        }
    }

    pub(super) fn adopt_regional_import_shape(
        &mut self,
        arena: &PublishedValueArena,
    ) -> Result<(), PublishedValueError> {
        let paid = self
            .region_body_payments
            .as_ref()
            .is_some_and(|paid| paid.contains(RegionBody::Arena(arena)));
        self.adopt_regional_shape(
            arena.shape(),
            arena.0.resident_nodes as usize,
            arena.0.projection_rows,
            paid,
        )
    }

    pub(super) fn adopt_regional_shape(
        &mut self,
        shape: PublicationShape,
        resident_nodes: usize,
        projection_rows: usize,
        paid: bool,
    ) -> Result<(), PublishedValueError> {
        let charge = crate::DepsetStorageCharge {
            nodes: resident_nodes,
            edges: shape.edges,
            bytes: shape.bytes,
            visits: 0,
        };
        let storage = if paid {
            self.retain_relocated_bytes(shape.bytes)
        } else {
            self.charge_bytes(shape.bytes)
        };
        storage
            .and_then(|()| self.charge_import_storage_shape(charge))
            .map_err(|error| {
                error.with_storage_node_context(PublicationStorageNodeContext::RegionalSeed {
                    logical_nodes: shape.nodes,
                })
            })?;
        self.record_import_storage(shape.nodes, projection_rows, charge)?;
        self.import_visits += shape.visits;
        self.import_depth = self.import_depth.max(shape.depth);
        Ok(())
    }

    pub(super) fn pay_deferred_import(
        &mut self,
        arena: &PublishedValueArena,
    ) -> Result<(), PublishedValueError> {
        self.charge_bytes(0)?;
        let mut payments = match self.region_body_payments.take() {
            Some(payments) => payments,
            None => {
                self.producer_scratch()
                    .charge_bytes(size_of::<RegionBodyPayments>())?;
                Box::default()
            }
        };
        let (bank, work_limit, entry_work) = if self.configured_capture_work {
            (
                "immutable closure",
                IMMUTABLE_CLOSURE_PROOF_WORK_LIMIT,
                payments.deferred_import_proof_work,
            )
        } else {
            (
                "producer",
                self.producer_work_limit(),
                self.charged_visits(),
            )
        };
        let available_work = work_limit.saturating_sub(entry_work);
        let mut work_left = available_work;
        let mut bytes_left = BYTE_LIMIT - self.bytes;
        let mut refused = None;
        let result = payments.admit_union(
            RegionBody::Arena(arena),
            &|body| match body {
                RegionBody::Arena(arena) => self.closure_seen.contains_key(&arena.identity()),
                RegionBody::Owner(owner) => self.owner_seen.contains_key(&owner.storage_identity()),
                RegionBody::Shared(shared) => {
                    self.shared_seen.contains_key(&shared.storage_identity())
                }
            },
            &mut |phase, work, bytes| {
                let result =
                    region_publication::debit(&mut work_left, &mut bytes_left, work, bytes);
                if matches!(
                    result,
                    Err(PublishedValueError::Limit("region publication visits"))
                ) {
                    refused = Some((phase, work, bytes));
                }
                result
            },
        );
        let admitted_bytes = BYTE_LIMIT - bytes_left - self.bytes;
        let admitted_work = available_work - work_left;
        if self.configured_capture_work {
            payments.deferred_import_proof_work += admitted_work;
        } else {
            self.visits += admitted_work;
            self.closure_walk_visits += admitted_work;
        }
        self.bytes += admitted_bytes;
        self.producer_scratch_bytes += admitted_bytes;
        payments.deferred_import_prepaid_bytes += admitted_bytes;
        let result = match refused {
            Some((phase, work, bytes)) => result.map_err(|cause| {
                let shape = arena.shape();
                PublicationRegionalWorkRefusal::deferred_import(
                    cause,
                    entry_work,
                    DeferredImportWork {
                        bank,
                        phase,
                        work_limit,
                        remaining: (work_left, bytes_left),
                        requested: (work, bytes),
                        guard: (
                            arena.0.rows.len(),
                            arena.imports().len(),
                            shape.visits,
                            shape.bytes,
                        ),
                        paid: (
                            payments.arenas.len(),
                            payments.arena_backings.arena_rows,
                            payments.deferred_import_prepaid_bytes,
                            payments.arena_backings.reused_bytes,
                        ),
                    },
                )
            }),
            None => result,
        };
        self.region_body_payments = Some(payments);
        result
    }

    pub(super) fn deferred_import_prepaid_bytes(&self) -> usize {
        self.region_body_payments
            .as_ref()
            .map_or(0, |payments| payments.deferred_import_prepaid_bytes)
    }

    pub(super) fn deferred_import_backing_census(&self) -> [usize; 2] {
        self.region_body_payments
            .as_ref()
            .map_or([0; 2], |payments| {
                let backings = &payments.arena_backings;
                [backings.arena_rows, backings.reused_bytes]
            })
    }

    pub(super) fn take_region_body_payments(
        &mut self,
    ) -> Result<Box<RegionBodyPayments>, PublishedValueError> {
        self.retained_backings.inherited_arena_memos = 0;
        let prior = RegionBodyPayments {
            arenas: std::mem::take(&mut self.closure_seen),
            owners: std::mem::take(&mut self.owner_seen),
            shared: std::mem::take(&mut self.shared_seen),
            deferred_import_prepaid_bytes: 0,
            deferred_import_proof_work: 0,
            arena_backings: ArenaBackingPayments::default(),
        };
        let Some(mut payments) = self.region_body_payments.take() else {
            self.producer_scratch()
                .charge_bytes(size_of::<RegionBodyPayments>())?;
            return Ok(Box::new(prior));
        };
        // Binding consumes the paid arena guards and composes its own
        // independent backing proof. The capture-only key table ends here.
        payments.arena_backings.paid = fxhash::FxHashMap::default();
        for body in prior
            .arenas
            .keys()
            .map(|arena| RegionBody::Arena(&arena.0))
            .chain(
                prior
                    .owners
                    .values()
                    .map(|seen| RegionBody::Owner(&seen.owner)),
            )
            .chain(prior.shared.values().map(RegionBody::Shared))
        {
            self.charge_closure_visit()?;
            payments.record_if_absent(body, |work, bytes| {
                self.admit_payment_entry(work, bytes)?;
                Ok(true)
            })?;
        }
        Ok(payments)
    }

    pub(super) fn charge_region_body_storage(
        &mut self,
        body: RegionBody<'_>,
        charge: crate::DepsetStorageCharge,
    ) -> Result<(), PublishedValueError> {
        let charge_shape = |builder: &mut Self| match body {
            RegionBody::Arena(_) => builder.charge_import_storage_shape(charge),
            RegionBody::Owner(_) | RegionBody::Shared(_) => builder.charge_storage_shape(charge),
        };
        let charge_fresh_body = |builder: &mut Self| {
            builder.charge_bytes(charge.bytes)?;
            charge_shape(builder)
        };
        let Some(mut payments) = self.region_body_payments.take() else {
            return charge_fresh_body(self);
        };
        let result = (|| {
            self.charge_closure_visit()?;
            let new_payment = payments.record_if_absent(body, |work, bytes| {
                charge_fresh_body(self)?;
                self.admit_payment_entry(work, bytes)?;
                Ok(true)
            })?;
            if !new_payment {
                self.retain_relocated_bytes(charge.bytes)?;
                charge_shape(self)?;
            }
            Ok(())
        })();
        self.region_body_payments = Some(payments);
        result
    }

    fn admit_payment_entry(
        &mut self,
        work: usize,
        bytes: usize,
    ) -> Result<(), PublishedValueError> {
        for _ in 0..work {
            self.charge_closure_visit()?;
        }
        self.producer_scratch().charge_bytes(bytes)
    }
}
