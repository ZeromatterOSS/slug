//! Account for immutable bodies by their exact owning guards.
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
    arenas: fxhash::FxHashSet<PublishedArenaIdentity>,
    owners: fxhash::FxHashMap<usize, SeenOwner>,
    shared: fxhash::FxHashMap<usize, SharedPublicationInput>,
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
        if self.contains(body) || already_paid(body) {
            return Ok(());
        }
        let bytes = match body {
            RegionBody::Arena(arena) => arena.0.local_shape.bytes,
            RegionBody::Owner(owner) => owner.intrinsic_shape().bytes,
            RegionBody::Shared(shared) => shared.intrinsic_shape().bytes,
        };
        self.record(body, |work, table_bytes| {
            charge(
                work,
                bytes
                    .checked_add(table_bytes)
                    .ok_or(PublishedValueError::Limit("closure storage bytes"))?,
            )
        })?;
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
            RegionBody::Arena(arena) => self.arenas.contains(&arena.identity()),
            RegionBody::Owner(owner) => self.owners.contains_key(&owner.storage_identity()),
            RegionBody::Shared(shared) => self.shared.contains_key(&shared.storage_identity()),
        }
    }

    pub(super) fn record(
        &mut self,
        body: RegionBody<'_>,
        charge: impl FnOnce(usize, usize) -> Result<(), PublishedValueError>,
    ) -> Result<(), PublishedValueError> {
        let growth = |len: usize, capacity, cell| {
            if len == capacity {
                ((len + 1) * 4).next_power_of_two() * (cell + 1) + 32
            } else {
                0
            }
        };
        let bytes = match body {
            RegionBody::Arena(_) => growth(
                self.arenas.len(),
                self.arenas.capacity(),
                size_of::<PublishedArenaIdentity>(),
            ),
            RegionBody::Owner(_) => growth(
                self.owners.len(),
                self.owners.capacity(),
                size_of::<(usize, SeenOwner)>(),
            ),
            RegionBody::Shared(_) => growth(
                self.shared.len(),
                self.shared.capacity(),
                size_of::<(usize, SharedPublicationInput)>(),
            ),
        };
        charge(1, bytes)?;
        match body {
            RegionBody::Arena(arena) => {
                self.arenas.insert(arena.identity());
            }
            RegionBody::Owner(owner) => {
                self.owners
                    .insert(owner.storage_identity(), SeenOwner::new(owner));
            }
            RegionBody::Shared(shared) => {
                self.shared
                    .insert(shared.storage_identity(), shared.clone());
            }
        }
        Ok(())
    }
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
        shape: PublicationShape,
    ) -> Result<(), PublishedValueError> {
        let paid = self
            .region_body_payments
            .as_ref()
            .is_some_and(|paid| paid.contains(RegionBody::Arena(arena)));
        self.adopt_regional_shape(shape, paid)
    }

    pub(super) fn adopt_regional_shape(
        &mut self,
        shape: PublicationShape,
        paid: bool,
    ) -> Result<(), PublishedValueError> {
        let charge = crate::DepsetStorageCharge {
            nodes: shape.nodes,
            edges: shape.edges,
            bytes: shape.bytes,
            visits: 0,
        };
        if paid {
            self.retain_relocated_bytes(shape.bytes)?;
            self.charge_storage_shape(charge)?;
        } else {
            self.charge_storage(charge)?;
        }
        self.owner_nodes -= shape.nodes;
        self.owner_edges -= shape.edges;
        self.imported_nodes += shape.nodes;
        self.imported_edges += shape.edges;
        self.import_bytes += shape.bytes;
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
        let work = self.charged_visits();
        let mut work_left = NODE_LIMIT - work;
        let mut bytes_left = BYTE_LIMIT - self.bytes;
        let result = payments.admit_closure(
            RegionBody::Arena(arena),
            0,
            &|body| match body {
                RegionBody::Arena(arena) => self.closure_seen.contains(&arena.identity()),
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
        let admitted_work = NODE_LIMIT - work_left - work;
        self.visits += admitted_work;
        self.closure_walk_visits += admitted_work;
        self.bytes += admitted_bytes;
        self.producer_scratch_bytes += admitted_bytes;
        self.region_body_payments = Some(payments);
        result
    }

    pub(super) fn take_region_body_payments(
        &mut self,
    ) -> Result<Box<RegionBodyPayments>, PublishedValueError> {
        self.retained_backings.inherited_arena_memos = 0;
        let prior = RegionBodyPayments {
            arenas: std::mem::take(&mut self.closure_seen),
            owners: std::mem::take(&mut self.owner_seen),
            shared: std::mem::take(&mut self.shared_seen),
        };
        let Some(mut payments) = self.region_body_payments.take() else {
            self.producer_scratch()
                .charge_bytes(size_of::<RegionBodyPayments>())?;
            return Ok(Box::new(prior));
        };
        for body in prior
            .arenas
            .iter()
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
            if !payments.contains(body) {
                payments.record(body, |_, bytes| {
                    self.charge_closure_visit()?;
                    self.producer_scratch().charge_bytes(bytes)
                })?;
            }
        }
        Ok(payments)
    }

    pub(super) fn charge_region_body_storage(
        &mut self,
        body: RegionBody<'_>,
        charge: crate::DepsetStorageCharge,
    ) -> Result<(), PublishedValueError> {
        let Some(mut payments) = self.region_body_payments.take() else {
            return self.charge_storage(charge);
        };
        let result = (|| {
            self.charge_closure_visit()?;
            if payments.contains(body) {
                self.retain_relocated_bytes(charge.bytes)?;
                return self.charge_storage_shape(charge);
            }
            self.charge_storage(charge)?;
            payments.record(body, |work, bytes| {
                for _ in 0..work {
                    self.charge_closure_visit()?;
                }
                self.producer_scratch().charge_bytes(bytes)
            })
        })();
        self.region_body_payments = Some(payments);
        result
    }
}
