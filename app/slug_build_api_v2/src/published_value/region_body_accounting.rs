//! Account for immutable bodies by their exact owning guards.
use std::collections::hash_map::Entry;
use std::hash::Hash;
use std::mem::size_of;

use super::owner_accounting::SeenOwner;
use super::*;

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
        let result = self.payments.admit_closure(
            RegionBody::Arena(arena),
            0,
            &|_| false,
            &mut |work, bytes| {
                self.work = self
                    .work
                    .checked_add(work)
                    .filter(|n| *n <= EDGE_LIMIT)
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
    fn admit_closure(
        &mut self,
        body: RegionBody<'_>,
        depth: usize,
        already_paid: &impl Fn(RegionBody<'_>) -> bool,
        charge: &mut impl FnMut(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        // Charge every declaration encounter, including hits. The sealed
        // closure already checked the graph structure and complete depths.
        if depth > DEPTH_LIMIT {
            return Err(PublishedValueError::Limit("closure storage depth"));
        }
        charge(1, 0)?;
        let new_payment = self.record_if_absent(body, |work, table_bytes| {
            if already_paid(body) {
                return Ok(false);
            }
            let bytes = match body {
                RegionBody::Arena(arena) => arena.0.local_shape.bytes,
                RegionBody::Owner(owner) => owner.intrinsic_shape().bytes,
                RegionBody::Shared(shared) => shared.intrinsic_shape().bytes,
            };
            charge(
                work,
                bytes
                    .checked_add(table_bytes)
                    .ok_or(PublishedValueError::Limit("closure storage bytes"))?,
            )?;
            Ok(true)
        })?;
        if !new_payment {
            return Ok(());
        }
        let depth = depth + 1;
        match body {
            RegionBody::Arena(arena) => {
                for owner in arena.owners() {
                    self.admit_closure(RegionBody::Owner(owner), depth, already_paid, charge)?;
                }
                for imported in arena.imports() {
                    self.admit_closure(RegionBody::Arena(imported), depth, already_paid, charge)?;
                }
            }
            RegionBody::Owner(owner) => {
                for shared in owner.shared_inputs() {
                    self.admit_closure(RegionBody::Shared(shared), depth, already_paid, charge)?;
                }
                for dependency in owner.retained_owners() {
                    self.admit_closure(RegionBody::Owner(dependency), depth, already_paid, charge)?;
                }
                for imported in owner.imported_arenas() {
                    self.admit_closure(RegionBody::Arena(imported), depth, already_paid, charge)?;
                }
            }
            RegionBody::Shared(shared) => {
                for child in shared.shared_inputs() {
                    self.admit_closure(RegionBody::Shared(child), depth, already_paid, charge)?;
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
        self.adopt_regional_shape(arena.shape(), arena.0.resident_nodes as usize, paid)
    }

    pub(super) fn adopt_regional_shape(
        &mut self,
        shape: PublicationShape,
        resident_nodes: usize,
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
        self.record_import_storage(shape.nodes, charge)?;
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
        let available_work = self.remaining_producer_work();
        let mut work_left = available_work;
        let mut bytes_left = BYTE_LIMIT - self.bytes;
        let result = payments.admit_closure(
            RegionBody::Arena(arena),
            0,
            &|body| match body {
                RegionBody::Arena(arena) => self.closure_seen.contains_key(&arena.identity()),
                RegionBody::Owner(owner) => self.owner_seen.contains_key(&owner.storage_identity()),
                RegionBody::Shared(shared) => {
                    self.shared_seen.contains_key(&shared.storage_identity())
                }
            },
            &mut |work, bytes| {
                region_publication::debit(&mut work_left, &mut bytes_left, work, bytes)
            },
        );
        let admitted_bytes = BYTE_LIMIT - bytes_left - self.bytes;
        let admitted_work = available_work - work_left;
        self.visits += admitted_work;
        self.closure_walk_visits += admitted_work;
        self.bytes += admitted_bytes;
        self.producer_scratch_bytes += admitted_bytes;
        payments.deferred_import_prepaid_bytes += admitted_bytes;
        self.region_body_payments = Some(payments);
        result
    }

    pub(super) fn deferred_import_prepaid_bytes(&self) -> usize {
        self.region_body_payments
            .as_ref()
            .map_or(0, |payments| payments.deferred_import_prepaid_bytes)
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
        };
        let Some(mut payments) = self.region_body_payments.take() else {
            self.producer_scratch()
                .charge_bytes(size_of::<RegionBodyPayments>())?;
            return Ok(Box::new(prior));
        };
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
