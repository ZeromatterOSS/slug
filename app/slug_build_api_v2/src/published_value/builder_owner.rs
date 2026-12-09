//! Cached local owner counts share the arena budget; scratch keys retain owners.
use super::*;

#[path = "owner_completion.rs"]
pub(in crate::published_value) mod owner_completion;

#[derive(Debug, Allocative)]
pub(super) struct SeenOwner {
    pub(super) owner: FunctionEvaluationOwner,
    rooted: bool,
    pub(super) explicit_root: bool,
}

impl SeenOwner {
    pub(super) fn new(owner: &FunctionEvaluationOwner) -> Self {
        Self {
            owner: owner.clone(),
            rooted: false,
            explicit_root: false,
        }
    }
}

/// The body that retains an independently charged declaration reference.
#[derive(Clone, Copy)]
pub(super) enum DeclarationEdge {
    Local,
    Owner,
    Shared,
}

impl PublishedValueArenaBuilder {
    pub(super) fn charge_declaration_edge(
        &mut self,
        source: DeclarationEdge,
    ) -> Result<(), PublishedValueError> {
        self.charge_owner_edge()?;
        // These counters are subsets of owner_edges. Keep recursive
        // declarations with the body that retains them at arena seal.
        match source {
            DeclarationEdge::Local => {}
            DeclarationEdge::Owner => self.owner_payload.edges += 1,
            DeclarationEdge::Shared => self.shared_payload.edges += 1,
        }
        Ok(())
    }

    pub fn charge_storage(
        &mut self,
        c: crate::DepsetStorageCharge,
    ) -> Result<(), PublishedValueError> {
        self.charge_bytes(c.bytes)?;
        self.charge_storage_shape(c)
    }
    pub(super) fn charge_storage_shape(
        &mut self,
        c: crate::DepsetStorageCharge,
    ) -> Result<(), PublishedValueError> {
        self.charge_storage_shape_in_scope(c, false)
    }

    pub(super) fn charge_import_storage_shape(
        &mut self,
        c: crate::DepsetStorageCharge,
    ) -> Result<(), PublishedValueError> {
        self.charge_storage_shape_in_scope(c, true)
    }

    fn charge_storage_shape_in_scope(
        &mut self,
        c: crate::DepsetStorageCharge,
        imported: bool,
    ) -> Result<(), PublishedValueError> {
        if imported {
            self.check_edge_capacity(edge_refusal::EdgeDebit::Import, c.edges)?;
        } else {
            self.charge_owner_edges(c.edges)?;
        }
        if c.visits > NODE_LIMIT {
            self.failed_budget = true;
            return Err(PublishedValueError::Limit("storage visits"));
        }
        for _ in 0..c.visits {
            self.charge_visit()?;
        }
        let local_rows = self.rows.len();
        let local_nodes = local_rows.checked_add(self.owner_nodes);
        let local_limit_exceeded = local_nodes
            .and_then(|nodes| nodes.checked_add(if imported { 0 } else { c.nodes }))
            .is_none_or(|nodes| nodes > NODE_LIMIT);
        let checked_joint_total = local_nodes
            .and_then(|nodes| nodes.checked_add(self.imported_resident_nodes))
            .and_then(|nodes| nodes.checked_add(c.nodes));
        if local_limit_exceeded
            || checked_joint_total.is_none_or(|nodes| nodes > MAX_CERTIFIED_RESIDENT_NODES)
        {
            self.failed_budget = true;
            return Err(PublishedValueError::StorageNodeBudget(Box::new(
                PublicationStorageNodeRefusal {
                    context: PublicationStorageNodeContext::Storage,
                    local_rows,
                    owner_nodes: self.owner_nodes,
                    imported_logical_nodes: self.imported_nodes,
                    imported_resident_nodes: self.imported_resident_nodes,
                    requested_nodes: c.nodes,
                    checked_joint_total,
                    limit_nodes: if local_limit_exceeded {
                        NODE_LIMIT
                    } else {
                        MAX_CERTIFIED_RESIDENT_NODES
                    },
                },
            )));
        }
        // The import caller records verified residents with the logical
        // count. Only local bodies consume the local owner allowance.
        if !imported {
            self.owner_nodes += c.nodes;
        }
        Ok(())
    }

    pub(super) fn fits_resident_nodes(&self, local_rows: usize) -> bool {
        local_rows.saturating_add(self.owner_nodes) <= NODE_LIMIT
            && self
                .checked_resident_node_count(local_rows)
                .is_some_and(|nodes| nodes <= MAX_CERTIFIED_RESIDENT_NODES)
    }

    pub(super) fn checked_resident_node_count(&self, local_rows: usize) -> Option<usize> {
        local_rows
            .checked_add(self.owner_nodes)?
            .checked_add(self.imported_resident_nodes)
    }

    // Commit the preflighted resident and edge charges after the complete body
    // is paid.
    pub(super) fn record_import_storage(
        &mut self,
        logical_nodes: usize,
        projection_rows: usize,
        charge: crate::DepsetStorageCharge,
    ) -> Result<(), PublishedValueError> {
        let imported_nodes = self
            .imported_nodes
            .checked_add(logical_nodes)
            .ok_or_else(|| {
                self.failed_budget = true;
                PublishedValueError::Limit("logical import nodes")
            })?;
        self.imported_projection_rows = self
            .imported_projection_rows
            .checked_add(projection_rows)
            .ok_or_else(|| {
                self.failed_budget = true;
                PublishedValueError::Limit("import projection rows")
            })?;
        self.imported_nodes = imported_nodes;
        self.imported_resident_nodes += charge.nodes;
        self.imported_edges += charge.edges;
        self.import_bytes += charge.bytes;
        Ok(())
    }
    pub(in crate::published_value) fn charge_accounted_depset_storage(
        &mut self,
        retained: crate::DepsetStorageCharge,
        extra_work: usize,
    ) -> Result<(), PublishedValueError> {
        self.charge_storage(retained)?;
        for _ in 0..extra_work {
            self.charge_closure_visit()?;
        }
        Ok(())
    }

    pub fn local_shape(&self) -> PublicationShape {
        PublicationShape {
            nodes: self.rows.len().saturating_add(self.owner_nodes),
            edges: self
                .edge_view()
                .len()
                .saturating_add(self.inline_edges)
                .saturating_add(self.owner_edges),
            bytes: self.charged_local_bytes(),
            visits: self.visits,
            depth: self.maximum_depth.max(self.closure_depth),
        }
    }
    /// Body accounting excluding declared owners, shared leaves and imported arenas.
    pub fn intrinsic_shape(&self) -> PublicationShape {
        let local = self.local_shape();
        PublicationShape {
            nodes: local.nodes - self.owner_payload.nodes - self.shared_payload.nodes,
            edges: local.edges - self.owner_payload.edges - self.shared_payload.edges,
            bytes: local.bytes - self.owner_payload.bytes - self.shared_payload.bytes,
            visits: local.visits - self.owner_payload.visits - self.shared_payload.visits,
            depth: self.maximum_depth,
        }
    }
    /// Intrinsic shape for an owner draft that declares its audited guards.
    /// The constructor counts their retained bodies and reference cells. This
    /// draft has already paid the temporary work of walking those closures.
    pub fn owner_draft_shape(&self) -> PublicationShape {
        let mut shape = self.intrinsic_shape();
        shape.visits = shape.visits - self.closure_walk_visits
            + self.owner_backing_draft.certified_mapping_visits;
        shape.bytes -= self.retained_backings.scratch_bytes
            + self.configuration_scratch_bytes
            + self.owner_projection_scratch_bytes
            + self.owner_file_stores.scratch_bytes
            + self.owner_backing_draft.scratch_bytes
            + self.shared_active_scratch_bytes;
        shape
    }

    #[track_caller]
    pub(super) fn charge_closure_visit(&mut self) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        self.closure_walk_visits += 1;
        Ok(())
    }

    /// Add certified body facts to the live total after the storage admission
    /// has paid its own producer work.
    pub(super) fn commit_certified_body_visits(
        &mut self,
        body_visits: usize,
    ) -> Result<(), PublishedValueError> {
        self.visits = self.visits.checked_add(body_visits).ok_or_else(|| {
            self.failed_budget = true;
            PublishedValueError::Limit("complete visits")
        })?;
        Ok(())
    }

    /// Admit one exact immutable canonical byte allocation in this draft.
    pub(in crate::published_value) fn audit_configuration_bytes(
        &mut self,
        configuration: &slug_configuration_v2::SlugConfiguration,
    ) -> Result<(), PublishedValueError> {
        self.audit_configuration_backing(configuration.canonical_bytes_backing(), false)
    }

    /// Admit the configured input's canonical allocation and its owner fact.
    pub fn audit_owner_configuration_bytes(
        &mut self,
        configuration: &slug_configuration_v2::SlugConfiguration,
    ) -> Result<(), PublishedValueError> {
        self.audit_configuration_backing(configuration.canonical_bytes_backing(), true)
    }

    pub(in crate::published_value) fn audit_configuration_backing(
        &mut self,
        bytes: &Arc<[u8]>,
        owner_fact: bool,
    ) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        let key = bytes.as_ptr() as usize;
        if let Some(prior) = self.configuration_backings.get_mut(&key) {
            // The guard owns the allocation for the full lifetime of the memo.
            debug_assert!(Arc::ptr_eq(&prior.bytes, bytes));
            let first_owner_fact = owner_fact && !prior.owner_fact;
            prior.owner_fact |= owner_fact;
            self.closure_walk_visits += usize::from(!first_owner_fact);
            return Ok(());
        }
        // The first configured input contributes one body fact. Native alias
        // checks and all memo insertions remain in the producer-work budget.
        self.closure_walk_visits += usize::from(!owner_fact);
        self.charge_closure_visit()?;
        let memo = &self.configuration_backings;
        let scratch = if memo.len() == memo.capacity() {
            let buckets = ((memo.len() + 1) * 4).next_power_of_two().max(4);
            buckets * (std::mem::size_of::<(usize, AuditedConfiguration)>() + 1) + 32
        } else {
            0
        };
        // First admission carries the existing body forecast and prepays any
        // table growth. Repeat lookups only reuse the allocation's own bytes.
        self.producer_scratch().charge_parts(bytes.len(), scratch)?;
        self.configuration_body_bytes += bytes.len();
        self.configuration_scratch_bytes += scratch;
        self.configuration_backings.insert(
            key,
            AuditedConfiguration {
                bytes: Arc::clone(bytes),
                owner_fact,
            },
        );
        Ok(())
    }

    pub(in crate::published_value) fn complete_shape(
        &mut self,
    ) -> Result<PublicationShape, PublishedValueError> {
        if self.strict_shared_audit && self.certified_shared_visits != 0 {
            self.failed_budget = true;
            return Err(PublishedValueError::Invalid("strict shared audit"));
        }
        let visits = self.visits.checked_add(self.import_visits).ok_or_else(|| {
            self.failed_budget = true;
            PublishedValueError::Limit("complete visits")
        })?;
        let nodes = self
            .rows
            .len()
            .checked_add(self.owner_nodes)
            .and_then(|local| local.checked_add(self.imported_nodes))
            .ok_or_else(|| {
                self.failed_budget = true;
                PublishedValueError::Limit("logical closure nodes")
            })?;
        Ok(PublicationShape {
            nodes,
            edges: self.edge_view().len()
                + self.inline_edges
                + self.owner_edges
                + self.imported_edges,
            bytes: self.bytes,
            visits,
            depth: self
                .maximum_depth
                .max(self.closure_depth)
                .max(self.import_depth)
                .max(self.retained_root_depth),
        })
    }
    /// Enforce closure depth without folding it into the intrinsic body shape.
    pub fn observe_closure_depth(&mut self, depth: usize) -> Result<(), PublishedValueError> {
        if self.failed_budget || depth > DEPTH_LIMIT {
            self.failed_budget = true;
            return Err(PublishedValueError::Limit("closure depth"));
        }
        self.closure_depth = self.closure_depth.max(depth);
        Ok(())
    }
    pub fn audit_owner_shape(
        &mut self,
        owner: &FunctionEvaluationOwner,
    ) -> Result<(), PublishedValueError> {
        self.audit_owner_shape_at_depth(owner, 0)
    }
    /// Recheck complete depth on every occurrence, including a memo hit.
    pub fn audit_owner_shape_at_depth(
        &mut self,
        owner: &FunctionEvaluationOwner,
        enclosing_depth: usize,
    ) -> Result<(), PublishedValueError> {
        self.audit_owner_root(owner, enclosing_depth, true)
    }

    /// Preflight the owner of a function row before capturing its descriptor.
    /// A regional publication retains this owner with the rows that name it.
    pub fn audit_function_row_owner_at_depth(
        &mut self,
        owner: &FunctionEvaluationOwner,
        enclosing_depth: usize,
    ) -> Result<(), PublishedValueError> {
        if self.capture_regions.is_some() {
            // Capture keeps the already sealed guard in the function row.
            // Check the occurrence depth now and admit its closure where that
            // row will actually be retained.
            self.charge_closure_visit()?;
            return self.observe_closure_depth(
                enclosing_depth.saturating_add(owner.retained_shape().depth),
            );
        }
        self.audit_owner_root(owner, enclosing_depth, false)
    }

    pub(super) fn admit_deferred_function_owner(
        &mut self,
        owner: &FunctionEvaluationOwner,
    ) -> Result<(), PublishedValueError> {
        self.audit_owner_root(owner, 0, false)
    }

    fn audit_owner_root(
        &mut self,
        owner: &FunctionEvaluationOwner,
        enclosing_depth: usize,
        explicit: bool,
    ) -> Result<(), PublishedValueError> {
        let result = (|| {
            // This path names an owner from a new local reference, independently
            // of the owner table declaration installed on the first use.
            let rooted = self.walk_owner(owner, enclosing_depth, Some(DeclarationEdge::Local))?;
            if !rooted {
                // Only the first direct declaration promotes the completed
                // guard and grows the ordered root array.
                self.charge_visit()?;
                self.charge_bytes(std::mem::size_of::<FunctionEvaluationOwner>() * 2)?;
                self.charge_owner_edge()?;
                self.retained_root_depth = self
                    .retained_root_depth
                    .max(owner.retained_shape().depth.saturating_add(1));
                self.owner_roots.push(owner.clone());
                let key = owner.storage_identity();
                if !self.owner_seen.contains_key(&key) {
                    self.charge_bytes(std::mem::size_of::<(usize, SeenOwner)>() * 3)?;
                    self.owner_seen.insert(key, SeenOwner::new(owner));
                    self.record_closure_key(ClosureKey::Owner(key));
                }
            }
            if explicit || !rooted {
                let seen = self.owner_seen.get_mut(&owner.storage_identity()).unwrap();
                seen.rooted = true;
                seen.explicit_root |= explicit;
            }
            Ok(())
        })();
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }
    /// Walk an audited owner body and report whether it is already a direct root.
    /// The caller accounts for any new reference. An imported arena's sealed
    /// edge certificate already includes its declared owner roots.
    pub(super) fn walk_owner(
        &mut self,
        owner: &FunctionEvaluationOwner,
        depth: usize,
        declaration: Option<DeclarationEdge>,
    ) -> Result<bool, PublishedValueError> {
        self.charge_closure_visit()?;
        if let Some(source) = declaration {
            self.charge_declaration_edge(source)?;
        }
        self.observe_closure_depth(depth.saturating_add(owner.retained_shape().depth))?;
        let key = owner.storage_identity();
        if let Some(seen) = self.owner_seen.get(&key) {
            return Ok(seen.rooted);
        }
        if self.inherited_guard(ClosureKey::Owner(key))? {
            return Ok(false);
        }
        if self.owner_active.contains(&key) {
            return Err(PublishedValueError::Invalid("owner arena cycle"));
        }
        // Only the private immutable certificate from a completed Owner::new
        // can use retained admission. Keep actual lookups/children/source paid.
        let shape = owner.intrinsic_shape();
        self.count_owner_backing_reuse(owner.backings())?;
        let owner_visits = self.owner_payload.visits.checked_add(shape.visits);
        let legacy_visits = self.visits.checked_add(shape.visits);
        let adjusted_imports = self.cached_import_visits();
        let adjusted_owners = owner_visits
            .and_then(|visits| self.retained_backings.imported.remove_owner_visits(visits));
        let total = retained_fact_refusal::checked_cached_total(
            adjusted_imports,
            adjusted_owners,
            Some(self.certified_shared_visits),
        );
        let next_owner_visits = owner_visits
            .filter(|_| {
                legacy_visits.is_some()
                    && total.is_some_and(|cached| cached <= RETAINED_CLOSURE_FACT_LIMIT)
            })
            .ok_or_else(|| {
                self.failed_budget = true;
                PublishedValueError::OwnerCertificateVisitBudget(Box::new(
                    PublicationOwnerCertificateVisitRefusal {
                        domain: owner.domain(),
                        prior_raw_imports: self.import_visits,
                        adjusted_imports,
                        prior_raw_owner_facts: self.owner_payload.visits,
                        incoming_owner_facts: shape.visits,
                        adjusted_owners,
                        certified_shared_facts: self.certified_shared_visits,
                        checked_total_facts: total,
                        checked_legacy_visits: legacy_visits,
                        limit_facts: RETAINED_CLOSURE_FACT_LIMIT,
                    },
                ))
            })?;
        // The local caller retains the Arc while the bounded recursive frame is
        // active. Completed entries retain independent owning guards.
        self.charge_bytes(std::mem::size_of::<usize>() * 3)?;
        self.owner_active.insert(key);
        self.charge_region_body_storage(
            region_body_accounting::RegionBody::Owner(owner),
            crate::DepsetStorageCharge {
                nodes: shape.nodes,
                edges: shape.edges,
                bytes: shape.bytes,
                visits: 0,
            },
        )
        .map_err(|error| {
            error
                .with_byte_context(PublicationByteContext::OwnerBody)
                .with_edge_context(PublicationEdgeContext::OwnerBody)
        })?;
        self.owner_payload.nodes += shape.nodes;
        self.owner_payload.edges += shape.edges;
        self.owner_payload.bytes += shape.bytes;
        // Full body storage passed: pair the legacy and retained fact commits.
        // Later descendant errors retain these charges only in a failed builder.
        self.commit_certified_body_visits(shape.visits)?;
        self.owner_payload.visits = next_owner_visits;
        for input in owner.certified_shared_inputs() {
            self.audit_owner_shared_input(input, depth.saturating_add(1))?;
        }
        for dependency in owner.retained_owners() {
            self.walk_owner(
                dependency,
                depth.saturating_add(1),
                Some(DeclarationEdge::Owner),
            )?;
        }
        for arena in owner.imported_arenas() {
            self.audit_arena_closure_storage(
                arena,
                depth.saturating_add(1),
                false,
                Some(DeclarationEdge::Owner),
            )?;
            if self.retained_backings.regional_row_overlaps.is_none() {
                // Regional row emission registers every addressed import in
                // order. The retained owner already guards these inputs.
                self.register_import(arena)?;
            }
        }
        self.charge_bytes(std::mem::size_of::<(usize, SeenOwner)>() * 3)?;
        self.owner_active.remove(&key);
        self.owner_seen.insert(key, SeenOwner::new(owner));
        self.record_closure_key(ClosureKey::Owner(key));
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Debug, allocative::Allocative)]
    struct Part;
    impl StructuralFunctionOwnerPart for Part {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn eq_part(&self, other: &dyn StructuralFunctionOwnerPart) -> bool {
            other.as_any().is::<Self>()
        }
        fn hash_part(&self, state: &mut dyn std::hash::Hasher) {
            state.write_u8(0)
        }
        fn retained_bytes(&self) -> usize {
            1
        }
    }
    #[test]
    fn refused_owner_quota_does_not_insert_owning_memo_entry() {
        let owner = FunctionEvaluationOwner::new(
            FunctionOwnerDomain::ConfiguredRule,
            Arc::new(Part),
            Arc::new(Part),
        )
        .unwrap();
        let mut b = PublishedValueArenaBuilder::new();
        b.charge_bytes(BYTE_LIMIT).unwrap();
        assert!(b.audit_owner_shape(&owner).is_err());
        assert!(b.owner_seen.is_empty());
    }
}

#[cfg(test)]
#[path = "owner_certificate_tests.rs"]
mod certificate_tests;
