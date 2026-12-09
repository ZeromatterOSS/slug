use super::owner_accounting::DeclarationEdge;
use super::*;
use crate::published_value::owner::OwnerSharedAudit;

// The caller prepays the reference check before reading a child handle.
// Only a new body enters the recursive frame and pays the remaining allowance.
const SHARED_REFERENCE_BYTES: usize = std::mem::size_of::<PublicationShape>()
    + std::mem::size_of::<(&SharedPublicationInput, usize, usize, bool)>();
const SHARED_FRAME_BYTES: usize = std::mem::size_of::<PublicationShape>() * 8
    + std::mem::size_of::<(&SharedPublicationInput, usize, bool)>() * 8;

enum SharedAdmission<'a> {
    Raw(&'a SharedPublicationInput),
    Owner(OwnerSharedAudit<'a>),
}
impl PublishedValueArenaBuilder {
    // Raw inputs never self-certify, even when their public trait returns a
    // cached shape. Only actual owner declarations can supply the private borrow.
    pub(in crate::published_value) fn audit_shared_input(
        &mut self,
        input: &SharedPublicationInput,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        self.audit_shared(SharedAdmission::Raw(input), depth)
    }
    pub(super) fn audit_owner_shared_input(
        &mut self,
        input: OwnerSharedAudit<'_>,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        self.audit_shared(SharedAdmission::Owner(input), depth)
    }
    fn audit_shared(
        &mut self,
        admission: SharedAdmission<'_>,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        let (input, certified, source) = match admission {
            SharedAdmission::Raw(input) => (input, false, DeclarationEdge::Local),
            SharedAdmission::Owner(witness) => (
                witness.input(),
                !self.strict_shared_audit,
                DeclarationEdge::Owner,
            ),
        };
        let result = self
            .charge_shared_reference()
            .and_then(|()| self.audit_shared_reference(input, depth, certified, source));
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }
    fn charge_shared_reference(&mut self) -> Result<(), PublishedValueError> {
        self.charge_closure_visit()?;
        self.charge_bytes(SHARED_REFERENCE_BYTES)
    }
    fn audit_shared_reference(
        &mut self,
        input: &SharedPublicationInput,
        depth: usize,
        certified: bool,
        source: DeclarationEdge,
    ) -> Result<(), PublishedValueError> {
        self.charge_declaration_edge(source)?;
        let full = input.retained_shape();
        self.observe_closure_depth(
            depth
                .checked_add(full.depth)
                .ok_or(PublishedValueError::Limit("closure depth"))?,
        )?;
        let key = input.storage_identity();
        if self.shared_seen.contains_key(&key) || self.inherited_guard(ClosureKey::Shared(key))? {
            // A paid raw body is never promoted/refunded by a later owner path.
            return Ok(());
        }
        self.charge_closure_visit()?;
        self.charge_bytes(SHARED_FRAME_BYTES - SHARED_REFERENCE_BYTES)?;
        self.audit_new_shared_body(input, key, depth, certified)
    }
    fn audit_new_shared_body(
        &mut self,
        input: &SharedPublicationInput,
        key: usize,
        depth: usize,
        certified: bool,
    ) -> Result<(), PublishedValueError> {
        let shape = input.intrinsic_shape();
        if shape.visits > NODE_LIMIT {
            return Err(PublishedValueError::Limit("storage visits"));
        }
        // The private owner witness covers every immutable descendant, so
        // only raw and strict replays need their own active cycle detector.
        if !certified {
            self.check_raw_shared_body(key)?;
        }
        // Preserve the existing owning completed-entry forecast. The parent
        // guard remains borrowed until successful postorder insertion.
        self.charge_bytes(std::mem::size_of::<(usize, SharedPublicationInput)>() * 3)?;
        if !certified {
            self.shared_active.insert(key);
        }
        let result = (|| {
            let shared_visits = self
                .shared_payload
                .visits
                .checked_add(shape.visits)
                .filter(|facts| *facts <= NODE_LIMIT)
                .ok_or(PublishedValueError::Limit("shared visits"))?;
            let certified_totals = if certified {
                let adjusted_imports = self.cached_import_visits();
                let adjusted_owners = self.cached_owner_visits();
                let certified_shared = self.certified_shared_visits.checked_add(shape.visits);
                let checked_total = retained_fact_refusal::checked_cached_total(
                    adjusted_imports,
                    adjusted_owners,
                    certified_shared,
                );
                let facts = certified_shared
                    .filter(|_| checked_total.is_some_and(|n| n <= RETAINED_CLOSURE_FACT_LIMIT))
                    .ok_or_else(|| {
                        PublishedValueError::SharedCertificateVisitBudget(Box::new(
                            PublicationSharedCertificateVisitRefusal {
                                adjusted_imports,
                                adjusted_owners,
                                prior_shared_facts: self.shared_payload.visits,
                                prior_certified_shared_facts: self.certified_shared_visits,
                                incoming_shared_facts: shape.visits,
                                adjusted_certified_shared_facts: certified_shared,
                                checked_total_facts: checked_total,
                                limit_facts: RETAINED_CLOSURE_FACT_LIMIT,
                            },
                        ))
                    })?;
                self.visits
                    .checked_add(shape.visits)
                    .ok_or(PublishedValueError::Limit("complete visits"))?;
                Some(facts)
            } else {
                None
            };
            self.charge_region_body_storage(
                region_body_accounting::RegionBody::Shared(input),
                crate::DepsetStorageCharge {
                    nodes: shape.nodes,
                    edges: shape.edges,
                    bytes: shape.bytes,
                    visits: if certified { 0 } else { shape.visits },
                },
            )
            .map_err(|error| match error {
                PublishedValueError::Limit("visits") => {
                    PublishedValueError::Limit("shared body visits")
                }
                other => other
                    .with_byte_context(PublicationByteContext::SharedBody)
                    .with_edge_context(PublicationEdgeContext::SharedBody),
            })?;
            self.shared_payload.nodes += shape.nodes;
            self.shared_payload.edges += shape.edges;
            self.shared_payload.bytes += shape.bytes;
            self.shared_payload.visits = shared_visits;
            if let Some(facts) = certified_totals {
                // Full body storage passed. Pair V/C with the full S commit;
                // no live work or byte credit is refunded on later failure.
                self.commit_certified_body_visits(shape.visits)?;
                self.certified_shared_visits = facts;
            }
            // Commit each admitted positive body before descendants. A later
            // failure keeps all paid charges but cannot publish completion.
            let child_depth = depth
                .checked_add(1)
                .ok_or(PublishedValueError::Limit("closure depth"))?;
            let children = input.shared_inputs();
            let mut index = 0;
            while index < children.len() {
                self.charge_shared_reference()?;
                let child = &children[index];
                self.audit_shared_reference(
                    child,
                    child_depth,
                    certified,
                    DeclarationEdge::Shared,
                )?;
                index += 1;
            }
            self.shared_seen.insert(key, input.clone());
            self.record_closure_key(ClosureKey::Shared(key));
            Ok(())
        })();
        if !certified {
            self.shared_active.remove(&key);
        }
        result
    }

    fn check_raw_shared_body(&mut self, key: usize) -> Result<(), PublishedValueError> {
        if self.shared_active.contains(&key) {
            return Err(PublishedValueError::Invalid("shared input cycle"));
        }
        // Fixed descriptor credit covers capacity and length reads. Pay for
        // minimum bucket/control allocation and old/new coexistence before growth.
        let capacity = self.shared_active.capacity();
        if self.shared_active.len() == capacity {
            let growth = capacity
                .checked_add(1)
                .and_then(|n| n.checked_mul(8))
                .and_then(|n| n.checked_mul(std::mem::size_of::<usize>() + 1))
                .and_then(|n| n.checked_add(32 + std::mem::size_of::<fxhash::FxHashSet<usize>>()))
                .ok_or(PublishedValueError::Limit("shared active bytes"))?;
            self.producer_scratch().charge_bytes(growth)?;
            self.shared_active_scratch_bytes += growth;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "shared_input_accounting_tests.rs"]
mod tests;
