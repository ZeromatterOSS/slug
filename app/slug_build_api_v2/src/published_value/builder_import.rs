//! One bounded immutable owner/arena retention graph. Identity keys own guards.
use super::owner_accounting::DeclarationEdge;
use super::*;

impl PublishedValueArenaBuilder {
    /// Check a resolved import coordinate against its exact owning arena.
    pub fn matches_import(&self, id: PublishedImportId, arena: &PublishedValueArena) -> bool {
        self.imports
            .get(id.index())
            .is_some_and(|prior| Arc::ptr_eq(&prior.0, &arena.0))
    }

    pub fn import(
        &mut self,
        arena: PublishedValueArena,
    ) -> Result<PublishedImportId, PublishedValueError> {
        let result = (|| {
            if self.capture_regions.is_some() {
                self.observe_closure_depth(arena.shape().depth)?;
                return self.register_import_with_storage(&arena, true);
            }
            self.audit_arena_closure(&arena, 0)?;
            self.register_import(&arena)
        })();
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }

    pub(super) fn complete_deferred_imports(&mut self) -> Result<(), PublishedValueError> {
        if self.capture_regions.is_some() {
            for id in 0..self.imports.len() {
                let arena = self.imports[id].clone();
                self.audit_arena_closure(&arena, 0)?;
            }
        }
        Ok(())
    }

    pub(super) fn register_import(
        &mut self,
        arena: &PublishedValueArena,
    ) -> Result<PublishedImportId, PublishedValueError> {
        self.register_import_with_storage(arena, false)
    }

    fn register_import_with_storage(
        &mut self,
        arena: &PublishedValueArena,
        deferred: bool,
    ) -> Result<PublishedImportId, PublishedValueError> {
        self.charge_visit()?;
        let identity = arena.identity();
        if let Some(&id) = self.import_lookup.get(&identity) {
            // The existing coordinate already accounts for the stored declaration.
            self.closure_walk_visits += 1;
            return Ok(id);
        }
        if deferred {
            self.pay_deferred_import(arena)?;
        }
        self.charge_bytes(
            std::mem::size_of::<PublishedValueArena>() * 2
                + std::mem::size_of::<(PublishedArenaIdentity, PublishedImportId)>() * 3,
        )?;
        let id = self.append_import(arena)?;
        self.import_lookup.insert(identity, id);
        Ok(id)
    }

    pub(super) fn append_import(
        &mut self,
        arena: &PublishedValueArena,
    ) -> Result<PublishedImportId, PublishedValueError> {
        let id = PublishedImportId::new(self.imports.len())?;
        // The import table owns this declaration independently of proof walks.
        self.charge_owner_edge()?;
        self.retained_root_depth = self
            .retained_root_depth
            .max(arena.shape().depth.saturating_add(1));
        self.max_import_rows = self.max_import_rows.max(arena.0.rows.len());
        self.imports.push(arena.clone());
        Ok(id)
    }

    pub(in crate::published_value) fn audit_arena_closure(
        &mut self,
        arena: &PublishedValueArena,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        self.audit_arena_closure_storage(arena, depth, false, None)
    }

    pub(in crate::published_value) fn audit_owner_arena_declaration(
        &mut self,
        arena: &PublishedValueArena,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        self.audit_arena_closure_storage(arena, depth, false, Some(DeclarationEdge::Local))
    }

    /// Cite a prior import of the emitting draft or an already bound sibling.
    /// Their arena bodies and all imported arena bodies were paid before
    /// certification. Owners still follow their ordinary proof path.
    pub(super) fn audit_prepaid_arena_closure(
        &mut self,
        arena: &PublishedValueArena,
    ) -> Result<(), PublishedValueError> {
        self.audit_arena_closure_storage(arena, 0, true, None)
    }

    pub(super) fn audit_arena_closure_storage(
        &mut self,
        arena: &PublishedValueArena,
        depth: usize,
        prepaid: bool,
        declaration: Option<DeclarationEdge>,
    ) -> Result<(), PublishedValueError> {
        self.charge_closure_visit()?;
        let key = arena.identity();
        let seen = self.closure_seen.contains_key(&key);
        let inherited = !seen && self.inherited_guard(ClosureKey::Arena(&key))?;
        // An exact current or inherited hit already accounts for this body.
        // A new prepaid root must prove its payment before claiming storage.
        // Its imported descendants follow the root's paid closure.
        if prepaid && depth == 0 && !seen && !inherited {
            self.check_prepaid_arena(arena)?;
        }
        // Traversal is paid work. Each containing arena already owns and
        // charges its import declarations in its intrinsic edge shape.
        // An owner's structural part declares its arena reference separately.
        if let Some(source) = declaration {
            self.charge_declaration_edge(source)?;
        }
        self.observe_closure_depth(depth.saturating_add(arena.shape().depth))?;
        if seen {
            return Ok(());
        }
        if inherited {
            // This exact body was included in the admitted seed. Keep the
            // resolved identity only when the current table has paid room.
            if self.closure_seen.len() < self.closure_seen.capacity() {
                self.closure_seen.insert(key, ());
                self.retained_backings.inherited_arena_memos += 1;
            }
            return Ok(());
        }
        if self.arena_active.contains(&key) {
            return Err(PublishedValueError::Invalid("owner arena cycle"));
        }
        // This private count was certified by the completed prior seal. It is
        // retained closure data, not another traversal of that immutable body.
        let shape = arena.0.local_shape;
        let next_import_visits = self
            .import_visits
            .checked_add(shape.visits)
            .ok_or_else(|| {
                self.refuse_import_visits(shape.visits, None, self.cached_owner_visits(), None)
            })?;
        let check_visits = |this: &mut Self, shared: backing_accounting::SharedBackingReuse| {
            let adjusted_imports = shared.remove_from(next_import_visits);
            let adjusted_owners = this.cached_owner_visits();
            let checked_total = retained_fact_refusal::checked_cached_total(
                adjusted_imports,
                adjusted_owners,
                Some(this.certified_shared_visits),
            );
            if checked_total.is_some_and(|cached| cached <= RETAINED_CLOSURE_FACT_LIMIT) {
                Ok(())
            } else {
                Err(this.refuse_import_visits(
                    shape.visits,
                    adjusted_imports,
                    adjusted_owners,
                    checked_total,
                ))
            }
        };
        let has_backings = !arena.sources().is_empty()
            || !arena.0.feature_atoms.is_empty()
            || !arena.0.row_backings.is_empty()
            || !arena.0.name_rows.is_empty()
            || matches!(&arena.0.rows, ArenaRows::Packed(rows) if !rows.literals.is_empty())
            || matches!(&arena.0.edges, ArenaEdges::Packed(edges) if edges.has_shared_backing());
        let mut shared = self.retained_backings.imported;
        if !has_backings {
            check_visits(self, shared)?;
        }
        self.charge_bytes(std::mem::size_of::<PublishedArenaIdentity>() * 3)?;
        self.arena_active.insert(key.clone());
        if has_backings {
            // Keep the arena owning every address added to the memo, including
            // on a refusal. A failed admission poisons the enclosing builder.
            shared = self.admit_import_backings(arena).inspect_err(|_| {
                self.failed_budget = true;
            })?;
            check_visits(self, shared)?;
        }
        // Keep raw local bytes in the sealed arena so every later closure can
        // charge the first guard independently of its import order.
        let reused = shared.additional_backing_bytes(self.retained_backings.imported)?;
        let retained_bytes = shape
            .bytes
            .checked_sub(reused)
            .ok_or(PublishedValueError::Invalid("import backing byte proof"))?;
        let repeated_descriptors =
            shared.additional_descriptor_rows(self.retained_backings.imported)?;
        let resident_nodes = (arena.0.local_resident_nodes as usize)
            .checked_sub(repeated_descriptors)
            .ok_or(PublishedValueError::Invalid(
                "import descriptor reuse proof",
            ))?;
        let storage = crate::DepsetStorageCharge {
            nodes: resident_nodes,
            edges: shape.edges,
            bytes: retained_bytes,
            visits: 0,
        };
        let paid = if prepaid {
            self.retain_relocated_bytes(storage.bytes)
                .and_then(|()| self.charge_import_storage_shape(storage))
        } else {
            self.charge_region_body_storage(
                region_body_accounting::RegionBody::Arena(arena),
                storage,
            )
        };
        paid.map_err(|error| {
            error
                .with_byte_context(PublicationByteContext::ImportBody)
                .with_edge_context(PublicationEdgeContext::ImportBody)
                .with_storage_node_context(PublicationStorageNodeContext::ImportBody {
                    depth,
                    logical_nodes: shape.nodes,
                    certified_resident_nodes: arena.0.local_resident_nodes as usize,
                    reused_descriptors: repeated_descriptors,
                })
        })?;
        self.record_import_storage(shape.nodes, arena.0.rows.len(), storage)?;
        // Commit only after the complete body storage admission. A later
        // descendant failure poisons the builder; accepted charges stay paid.
        self.import_visits = next_import_visits;
        self.retained_backings.imported = shared;
        self.import_depth = self.import_depth.max(depth.saturating_add(shape.depth));
        for owner in arena.owners() {
            self.walk_owner(owner, depth.saturating_add(1), None)?;
        }
        for imported in arena.imports() {
            self.audit_arena_closure_storage(imported, depth.saturating_add(1), prepaid, None)?;
        }
        self.charge_bytes(std::mem::size_of::<PublishedArenaIdentity>() * 3)?;
        self.arena_active.remove(&key);
        self.record_admitted_arena(key);
        Ok(())
    }
}

#[cfg(test)]
#[path = "sealed_import_tests.rs"]
pub(super) mod tests;
