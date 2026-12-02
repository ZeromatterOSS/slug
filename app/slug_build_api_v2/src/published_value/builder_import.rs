//! One bounded immutable owner/arena retention graph. Identity keys own guards.
use super::*;
impl PublishedValueArenaBuilder {
    pub fn import(
        &mut self,
        arena: PublishedValueArena,
    ) -> Result<PublishedImportId, PublishedValueError> {
        let result = (|| {
            self.audit_arena_closure(&arena, 0)?;
            self.register_import(&arena)
        })();
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }
    pub(super) fn register_import(
        &mut self,
        arena: &PublishedValueArena,
    ) -> Result<PublishedImportId, PublishedValueError> {
        self.charge_visit()?;
        let identity = arena.identity();
        if let Some(id) = self.import_lookup.get(&identity) {
            return Ok(*id);
        }
        self.charge_bytes(
            std::mem::size_of::<PublishedValueArena>() * 2
                + std::mem::size_of::<(PublishedArenaIdentity, PublishedImportId)>() * 3,
        )?;
        self.charge_owner_edge()?;
        let id = PublishedImportId::new(self.imports.len())?;
        self.import_lookup.insert(identity, id);
        self.retained_root_depth = self
            .retained_root_depth
            .max(arena.shape().depth.saturating_add(1));
        self.imports.push(arena.clone());
        Ok(id)
    }
    pub(in crate::published_value) fn audit_arena_closure(
        &mut self,
        arena: &PublishedValueArena,
        depth: usize,
    ) -> Result<(), PublishedValueError> {
        self.charge_closure_visit()?;
        self.charge_owner_edge()?;
        self.observe_closure_depth(depth.saturating_add(arena.shape().depth))?;
        let key = arena.identity();
        if self.closure_seen.contains(&key) {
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
            let checked_total = adjusted_imports
                .zip(adjusted_owners)
                .and_then(|(imports, owners)| imports.checked_add(owners))
                .and_then(|facts| facts.checked_add(this.certified_shared_visits));
            if checked_total.is_some_and(|cached| cached <= RETAINED_FACT_LIMIT) {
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
            || !arena.0.file_backings.is_empty()
            || !arena.0.name_rows.is_empty();
        let mut shared = self.retained_backings.imported;
        if !has_backings {
            check_visits(self, shared)?;
        }
        self.charge_bytes(std::mem::size_of::<PublishedArenaIdentity>() * 3)?;
        self.arena_active.insert(key.clone());
        if has_backings {
            // Keep the arena owning every address added to the memo, including
            // on a refusal. A failed admission poisons the enclosing builder.
            shared = self.count_import_backing_reuse(arena).inspect_err(|_| {
                self.failed_budget = true;
            })?;
            check_visits(self, shared)?;
        }
        // Keep raw local bytes in the sealed arena so every later closure can
        // charge the first guard independently of its import order.
        let reused = shared.additional_mapping_bytes(self.retained_backings.imported)?;
        let retained_bytes = shape
            .bytes
            .checked_sub(reused)
            .ok_or(PublishedValueError::Invalid("import mapping byte proof"))?;
        self.charge_storage(crate::DepsetStorageCharge {
            nodes: shape.nodes,
            edges: shape.edges,
            bytes: retained_bytes,
            visits: 0,
        })
        .map_err(|error| {
            error
                .with_byte_context(PublicationByteContext::ImportBody)
                .with_edge_context(PublicationEdgeContext::ImportBody)
        })?;
        self.owner_nodes -= shape.nodes;
        self.owner_edges -= shape.edges;
        self.imported_nodes += shape.nodes;
        self.imported_edges += shape.edges;
        self.import_bytes += retained_bytes;
        // Commit only after the complete body storage admission. A later
        // descendant failure poisons the builder; accepted charges stay paid.
        self.import_visits = next_import_visits;
        self.retained_backings.imported = shared;
        self.import_depth = self.import_depth.max(depth.saturating_add(shape.depth));
        for owner in arena.owners() {
            self.walk_owner(owner, depth.saturating_add(1))?;
        }
        for imported in arena.imports() {
            self.audit_arena_closure(imported, depth.saturating_add(1))?;
        }
        for source in arena.sources() {
            self.charge_closure_visit()?;
            let identity = source.storage_identity();
            if !self.source_seen.contains_key(&identity) {
                self.charge_bytes(SOURCE_REFERENCE_BYTES)?;
                self.source_seen.insert(identity, false);
                self.sources.push(source.clone());
            }
        }
        self.charge_bytes(std::mem::size_of::<PublishedArenaIdentity>() * 3)?;
        self.arena_active.remove(&key);
        self.closure_seen.insert(key);
        Ok(())
    }
}

#[cfg(test)]
#[path = "sealed_import_tests.rs"]
pub(super) mod tests;
