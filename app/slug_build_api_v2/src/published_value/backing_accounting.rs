//! Compose exact immutable backings guarded by owners and published rows.
use std::collections::hash_map::Entry;

use super::owner_runfiles::OwnerBackingKey;
use super::row_backing_accounting::RowBacking;
use super::row_backing_accounting::RowBackingKind;
use super::row_backing_accounting::RowBackings;
use super::source_preparation::SourceUse;
use super::*;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Backing {
    Mapping(usize),
    SourceChildren(usize),
    SourceBindings(usize),
    SourceReachable(usize),
    FeatureModel(usize),
    Row(RowBackingKind, usize),
    NameTable(usize),
    RunfilesEntries(usize),
    RunfilesPackage(usize),
    OwnerProviders(usize),
    OutputGroupNames(usize),
    DefaultInfoDetails(usize),
    OwnerLabelHeader(usize),
}

#[derive(Clone, Copy)]
enum BackingRoute {
    Arena,
    Owner,
    RootOwner,
}

impl From<&RowBacking> for Backing {
    fn from(row: &RowBacking) -> Self {
        Self::Row(row.body.kind, row.key)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SharedBackingReuse {
    pub(super) mapping_rows: usize,
    source_body_facts: usize,
    feature_visits: usize,
    row_backing_visits: usize,
    name_visits: usize,
    mapping_bytes: usize,
    owner_body_visits: usize,
    root_owner_body_visits: usize,
}

impl SharedBackingReuse {
    pub(super) fn remove_from(self, raw: usize) -> Option<usize> {
        raw.checked_sub(self.mapping_rows)?
            .checked_sub(self.source_body_facts)?
            .checked_sub(self.feature_visits)?
            .checked_sub(self.row_backing_visits)?
            .checked_sub(self.name_visits)
    }

    pub(super) fn remove_owner_visits(self, raw: usize) -> Option<usize> {
        raw.checked_sub(self.owner_body_visits)
    }

    pub(super) fn remove_root_owner_visits(self, raw: usize) -> Option<usize> {
        raw.checked_sub(self.root_owner_body_visits)
    }

    pub(super) fn additional_mapping_bytes(
        self,
        prior: Self,
    ) -> Result<usize, PublishedValueError> {
        self.mapping_bytes
            .checked_sub(prior.mapping_bytes)
            .ok_or(PublishedValueError::Invalid("shared mapping byte proof"))
    }

    fn repeat(
        &mut self,
        backing: Backing,
        facts: usize,
        route: BackingRoute,
    ) -> Result<(), PublishedValueError> {
        let repeated = match (route, backing) {
            (BackingRoute::Owner, _) => &mut self.owner_body_visits,
            (BackingRoute::RootOwner, _) => &mut self.root_owner_body_visits,
            (_, Backing::Mapping(_)) => &mut self.mapping_rows,
            (
                _,
                Backing::SourceChildren(_)
                | Backing::SourceBindings(_)
                | Backing::SourceReachable(_),
            ) => &mut self.source_body_facts,
            (_, Backing::FeatureModel(_)) => &mut self.feature_visits,
            (_, Backing::Row(..)) => &mut self.row_backing_visits,
            (_, Backing::NameTable(_)) => &mut self.name_visits,
            (
                _,
                Backing::RunfilesEntries(_)
                | Backing::RunfilesPackage(_)
                | Backing::OwnerProviders(_)
                | Backing::OutputGroupNames(_)
                | Backing::DefaultInfoDetails(_)
                | Backing::OwnerLabelHeader(_),
            ) => {
                return Err(PublishedValueError::Invalid("native owner backing route"));
            }
        };
        *repeated = repeated
            .checked_add(facts)
            .ok_or(PublishedValueError::Limit("shared backing visits"))?;
        Ok(())
    }

    fn repeat_mapping_authority(
        &mut self,
        rows: u32,
        paid: bool,
    ) -> Result<(), PublishedValueError> {
        let rows = rows as usize;
        self.mapping_rows = self
            .mapping_rows
            .checked_add(rows)
            .ok_or(PublishedValueError::Limit("shared backing visits"))?;
        if paid {
            self.mapping_bytes = self
                .mapping_bytes
                .checked_add(
                    rows * std::mem::size_of::<(
                        slug_identity_v2::ApparentRepoName,
                        slug_identity_v2::CanonicalRepoName,
                    )>(),
                )
                .ok_or(PublishedValueError::Limit("shared mapping bytes"))?;
        }
        Ok(())
    }
}

#[derive(Debug)]
struct BackingProof {
    visits: u32,
    mapping_paid: bool,
}

impl BackingProof {
    fn repeat(
        &mut self,
        shared: &mut SharedBackingReuse,
        backing: Backing,
        facts: usize,
        mapping_bytes: usize,
        route: BackingRoute,
    ) -> Result<(), PublishedValueError> {
        if self.visits as usize != facts {
            return Err(PublishedValueError::Invalid("shared backing visit proof"));
        }
        if self.mapping_paid {
            shared.mapping_bytes = shared
                .mapping_bytes
                .checked_add(mapping_bytes)
                .ok_or(PublishedValueError::Limit("shared mapping bytes"))?;
        } else {
            self.mapping_paid = mapping_bytes != 0;
        }
        shared.repeat(backing, facts, route)
    }
}

#[derive(Debug, Default)]
pub(super) struct RetainedBackings {
    // The active/accepted arena and local row guards keep every address live.
    seen: fxhash::FxHashMap<Backing, BackingProof>,
    has_row_proofs: bool,
    pub(super) imported: SharedBackingReuse,
    pub(super) scratch_bytes: usize,
}

impl PublishedValueArenaBuilder {
    pub(super) fn cached_import_visits(&self) -> Option<usize> {
        self.retained_backings
            .imported
            .remove_from(self.import_visits)
    }

    pub(super) fn cached_owner_visits(&self) -> Option<usize> {
        self.retained_backings
            .imported
            .remove_owner_visits(self.owner_payload.visits)
    }

    /// The draft or completed owner guards each exact backing allocation.
    /// Keep raw owner and producer totals separate from the retained union.
    pub(super) fn count_owner_backing_reuse(
        &mut self,
        backings: &AuditedOwnerBackings,
    ) -> Result<(), PublishedValueError> {
        self.count_owner_backings(backings, BackingRoute::Owner)
    }

    pub(in crate::published_value) fn count_root_owner_backing_reuse(
        &mut self,
        backings: &AuditedOwnerBackings,
    ) -> Result<(), PublishedValueError> {
        self.count_owner_backings(backings, BackingRoute::RootOwner)
    }

    fn count_owner_backings(
        &mut self,
        backings: &AuditedOwnerBackings,
        route: BackingRoute,
    ) -> Result<(), PublishedValueError> {
        let before = self.visits;
        let result = (|| {
            let mut shared = self.retained_backings.imported;
            for (key, mut visits) in backings.native_bodies() {
                self.charge_visit()?;
                let backing = match key {
                    OwnerBackingKey::Entries(key) => Backing::RunfilesEntries(key),
                    OwnerBackingKey::Package(key) => Backing::RunfilesPackage(key),
                    OwnerBackingKey::Providers(key) => Backing::OwnerProviders(key),
                    OwnerBackingKey::OutputGroupNames(key) => Backing::OutputGroupNames(key),
                    OwnerBackingKey::DefaultInfoDetails(key) => Backing::DefaultInfoDetails(key),
                    OwnerBackingKey::Label(key) => {
                        // Configured keys audit the label header. Artifact
                        // certificates independently audit the same text slots.
                        self.charge_visit()?;
                        self.admit_backing(
                            &mut shared,
                            Backing::OwnerLabelHeader(key),
                            1,
                            0,
                            route,
                        )?;
                        visits -= 1;
                        Backing::Row(RowBackingKind::CanonicalLabel, key)
                    }
                };
                self.admit_backing(&mut shared, backing, visits, 0, route)?;
            }
            for store in backings.file_stores() {
                for row in store.backings()? {
                    self.charge_visit()?;
                    self.admit_backing(
                        &mut shared,
                        Backing::from(&row),
                        row.body.visits as usize,
                        0,
                        route,
                    )?;
                }
            }
            self.retained_backings.imported = shared;
            Ok(())
        })();
        self.closure_walk_visits += self.visits - before;
        result
    }

    pub(super) fn index_feature_atom(
        &mut self,
        id: PublishedNodeId,
    ) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        let capacity = self.feature_atoms.capacity();
        if self.feature_atoms.len() == capacity {
            let next = (capacity * 2).max(2);
            let cell = std::mem::size_of::<PublishedNodeId>();
            self.producer_scratch()
                .charge_parts((next - capacity) * cell, capacity * cell)?;
            self.feature_atoms.reserve_exact(next - capacity);
        }
        self.feature_atoms.push(id);
        Ok(())
    }

    pub(super) fn admit_import_backings(
        &mut self,
        arena: &PublishedValueArena,
    ) -> Result<SharedBackingReuse, PublishedValueError> {
        let before = self.visits;
        let result = (|| {
            let mut shared = self.retained_backings.imported;
            for (index, source) in arena.sources().iter().enumerate() {
                self.charge_visit()?;
                let paid = arena.0.source_body_paid.get(index).copied().unwrap_or(true);
                // The active arena owns this authority while both its mapping
                // proof and imported payment guard are admitted.
                let identity = source.storage_identity();
                if !self.source_seen.contains_key(&identity) {
                    self.charge_bytes(SOURCE_REFERENCE_BYTES)?;
                    self.source_seen.insert(identity, SourceUse::default());
                    self.sources.push(source.clone());
                }
                self.count_source_backing_reuse(source, paid, &mut shared)?;
            }
            self.count_imported_rows(&arena.0.row_backings, &mut shared)?;
            for id in &arena.0.name_rows {
                self.charge_visit()?;
                let (key, facts) = name_tables::name_backing(arena.node(*id)?)
                    .ok_or(PublishedValueError::Invalid("import name backing proof"))?;
                self.admit_backing(
                    &mut shared,
                    Backing::NameTable(key),
                    facts,
                    0,
                    BackingRoute::Arena,
                )?;
            }
            for id in &arena.0.feature_atoms {
                self.charge_visit()?;
                let (backing, facts) = feature_backing(arena.node(*id)?)?;
                self.charge_visit()?;
                self.admit_backing(&mut shared, backing, facts, 0, BackingRoute::Arena)?;
            }
            Ok(shared)
        })();
        // The retained owner shape excludes import traversal. The producer
        // still pays every certificate read, lookup and insertion above.
        self.closure_walk_visits += self.visits - before;
        result
    }

    pub(super) fn count_local_backing_reuse(
        &mut self,
        sources: &[CallableSourceAuthority],
        row_backings: &RowBackings,
        name_rows: &[PublishedNodeId],
    ) -> Result<(SharedBackingReuse, Box<[bool]>), PublishedValueError> {
        // The sealed source list preserves each arena's owning references.
        // Reuse below applies to the guarded bodies and their mapping rows.
        let mut shared = self.retained_backings.imported;
        let mut source_body_paid = Vec::new();
        for (index, source) in sources.iter().enumerate() {
            self.charge_visit()?;
            let paid = self
                .source_seen
                .get(&source.storage_identity())
                .ok_or(PublishedValueError::Invalid("local source payment proof"))?
                .paid_locally;
            self.count_source_backing_reuse(source, paid, &mut shared)?;
            if !paid && source_body_paid.is_empty() {
                self.charge_bytes(sources.len() * std::mem::size_of::<bool>())?;
                source_body_paid.reserve_exact(sources.len());
                source_body_paid.resize(index, true);
                source_body_paid.push(false);
            } else if !source_body_paid.is_empty() {
                source_body_paid.push(paid);
            }
        }
        let source_body_paid = source_body_paid.into_boxed_slice();
        self.match_local_rows(row_backings, &mut shared)?;
        if self.import_visits != 0 {
            for id in name_rows {
                self.charge_visit()?;
                let (key, facts) = name_tables::name_backing(self.node(*id)?)
                    .ok_or(PublishedValueError::Invalid("local name backing proof"))?;
                self.admit_backing(
                    &mut shared,
                    Backing::NameTable(key),
                    facts,
                    0,
                    BackingRoute::Arena,
                )?;
            }
        }
        if self.feature_atoms.len() <= 1 && self.import_visits == 0 {
            return Ok((shared, source_body_paid));
        }
        let atoms = std::mem::take(&mut self.feature_atoms);
        let result = (|| {
            for id in &atoms {
                self.charge_visit()?;
                let (backing, facts) = feature_backing(self.node(*id)?)?;
                self.charge_visit()?;
                self.admit_backing(&mut shared, backing, facts, 0, BackingRoute::Arena)?;
            }
            Ok((shared, source_body_paid))
        })();
        self.feature_atoms = atoms;
        result
    }

    fn count_source_backing_reuse(
        &mut self,
        source: &CallableSourceAuthority,
        paid: bool,
        shared: &mut SharedBackingReuse,
    ) -> Result<(), PublishedValueError> {
        let identity = source.storage_identity();
        let previous = self
            .source_seen
            .get(&identity)
            .ok_or(PublishedValueError::Invalid(
                "source mapping authority guard",
            ))?
            .mappings();
        if let Some(previous) = previous {
            // The exact authority guard owns these descriptors. Mapping rows
            // have a separate ledger, including aliases between authorities.
            shared.source_body_facts = source
                .fact_count()
                .checked_sub(previous.rows as usize)
                .and_then(|facts| shared.source_body_facts.checked_add(facts))
                .ok_or(PublishedValueError::Invalid("source body reuse proof"))?;
            if !paid || previous.all_paid {
                // The caller paid this encounter. Every mapping occurrence
                // now repeats, including aliases within this authority.
                return shared.repeat_mapping_authority(previous.rows, paid);
            }
        } else {
            let data = source.data();
            for (backing, facts) in [
                (
                    Backing::SourceChildren(data.direct_children.as_ptr() as usize),
                    data.direct_children.len(),
                ),
                (
                    Backing::SourceBindings(data.environment_bindings.as_ptr() as usize),
                    3 * data.environment_bindings.len(),
                ),
                (
                    Backing::SourceReachable(data.reachable.as_ptr() as usize),
                    data.reachable.len(),
                ),
            ] {
                if facts != 0 {
                    self.charge_visit()?;
                    self.admit_backing(shared, backing, facts, 0, BackingRoute::Arena)?;
                }
            }
        }
        let internal_repeats = source.repeated_mapping_rows();
        let mut rows = internal_repeats as usize;
        for mapping in source.mapping_backings() {
            self.charge_visit()?;
            let backing = Backing::Mapping(Arc::as_ptr(mapping).cast::<()>() as usize);
            // Both source constructors include this fixed slice body in every
            // module's byte forecast. Leave its strings and header charged.
            let bytes = if paid {
                std::mem::size_of_val(mapping.as_ref())
            } else {
                0
            };
            self.admit_backing(shared, backing, mapping.len(), bytes, BackingRoute::Arena)?;
            rows += mapping.len();
        }
        shared.repeat_mapping_authority(internal_repeats, paid)?;
        self.source_seen
            .get_mut(&identity)
            .unwrap()
            .remember_mappings(rows, paid);
        Ok(())
    }

    fn count_imported_rows(
        &mut self,
        rows: &RowBackings,
        shared: &mut SharedBackingReuse,
    ) -> Result<(), PublishedValueError> {
        self.count_repeated_rows(rows, shared)?;
        for row in &rows.entries {
            self.charge_visit()?;
            self.admit_backing(
                shared,
                Backing::from(row),
                row.body.visits as usize,
                0,
                BackingRoute::Arena,
            )?;
        }
        Ok(())
    }

    fn match_local_rows(
        &mut self,
        rows: &RowBackings,
        shared: &mut SharedBackingReuse,
    ) -> Result<(), PublishedValueError> {
        self.count_repeated_rows(rows, shared)?;
        // The consuming seal owns a unique packed proof for each local body.
        // Only earlier owner/import proofs can overlap this list. Its unmatched
        // entries are already retained in the packed list for future consumers.
        if self.retained_backings.has_row_proofs {
            for row in &rows.entries {
                self.charge_visit()?;
                if row.body.visits != 0 {
                    self.reuse_backing(
                        shared,
                        Backing::from(row),
                        row.body.visits as usize,
                        0,
                        BackingRoute::Arena,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn count_repeated_rows(
        &mut self,
        rows: &RowBackings,
        shared: &mut SharedBackingReuse,
    ) -> Result<(), PublishedValueError> {
        if !rows.is_empty() {
            self.charge_visit()?;
            shared.row_backing_visits = shared
                .row_backing_visits
                .checked_add(rows.repeated_visits)
                .ok_or(PublishedValueError::Limit("shared row backing visits"))?;
        }
        Ok(())
    }

    fn admit_backing(
        &mut self,
        shared: &mut SharedBackingReuse,
        backing: Backing,
        facts: usize,
        mapping_bytes: usize,
        route: BackingRoute,
    ) -> Result<(), PublishedValueError> {
        if facts == 0 {
            return Ok(());
        }
        let map = &mut self.retained_backings.seen;
        if map.len() == map.capacity() {
            if let Some(prior) = map.get_mut(&backing) {
                return prior.repeat(shared, backing, facts, mapping_bytes, route);
            }
            // A full table needs an extra probe and a metered reservation
            // before asking for an entry. Hits must never grow the table.
            let buckets = ((map.len() + 1) * 4).next_power_of_two().max(4);
            let scratch = buckets * (std::mem::size_of::<(Backing, BackingProof)>() + 1) + 32;
            self.charge_visit()?;
            self.producer_scratch().charge_bytes(scratch)?;
            self.retained_backings.scratch_bytes += scratch;
            self.retained_backings.seen.reserve(1);
        }
        // The caller paid for this backing encounter. Within paid capacity,
        // matching and installing share one probe of the producer memo.
        match self.retained_backings.seen.entry(backing) {
            Entry::Occupied(mut prior) => {
                prior
                    .get_mut()
                    .repeat(shared, backing, facts, mapping_bytes, route)
            }
            Entry::Vacant(slot) => {
                slot.insert(BackingProof {
                    visits: u32::try_from(facts)
                        .map_err(|_| PublishedValueError::Limit("shared backing visits"))?,
                    mapping_paid: mapping_bytes != 0,
                });
                self.retained_backings.has_row_proofs |= matches!(backing, Backing::Row(..));
                Ok(())
            }
        }
    }

    fn reuse_backing(
        &mut self,
        shared: &mut SharedBackingReuse,
        backing: Backing,
        facts: usize,
        mapping_bytes: usize,
        route: BackingRoute,
    ) -> Result<bool, PublishedValueError> {
        let Some(prior) = self.retained_backings.seen.get_mut(&backing) else {
            return Ok(false);
        };
        prior.repeat(shared, backing, facts, mapping_bytes, route)?;
        Ok(true)
    }
}

fn feature_backing(row: &PublishedNode) -> Result<(Backing, usize), PublishedValueError> {
    let PublishedNode::Native(atom) = row else {
        return Err(PublishedValueError::Invalid("feature atom index"));
    };
    let (model, visits) = atom
        .feature_model_backing()
        .ok_or(PublishedValueError::Invalid("feature atom proof"))?;
    Ok((Backing::FeatureModel(Arc::as_ptr(model) as usize), visits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_authority_reuses_repeats_and_checks_the_first_paid_occurrence() {
        let source = retained_facts::tests::source(16);
        let mapping = &source.data().root.repository_mapping;
        let mapping_bytes = std::mem::size_of_val(mapping.as_ref());
        let mut draft = PublishedValueArenaBuilder::new();
        retained_facts::tests::code(&mut draft, source.clone());
        let mut shared = SharedBackingReuse::default();
        let count =
            |draft: &mut PublishedValueArenaBuilder, shared: &mut SharedBackingReuse, paid| {
                let visits = draft.charged_visits();
                let rows = shared.mapping_rows;
                let bytes = shared.mapping_bytes;
                draft
                    .count_source_backing_reuse(&source, paid, shared)
                    .unwrap();
                (
                    draft.charged_visits() - visits,
                    shared.mapping_rows - rows,
                    shared.mapping_bytes - bytes,
                )
            };
        let (initial, rows, bytes) = count(&mut draft, &mut shared, false);
        assert!(initial >= 2);
        assert_eq!((rows, bytes), (16, 0));
        assert_eq!(count(&mut draft, &mut shared, false), (0, 32, 0));
        assert_eq!(count(&mut draft, &mut shared, true), (1, 32, mapping_bytes));
        assert_eq!(
            count(&mut draft, &mut shared, true),
            (0, 32, 2 * mapping_bytes)
        );

        let distinct = CallableSourceAuthority::new(source.data().clone()).unwrap();
        assert!(!distinct.shares_storage_with(&source));
        retained_facts::tests::code(&mut draft, distinct.clone());
        let visits = draft.charged_visits();
        draft
            .count_source_backing_reuse(&distinct, true, &mut shared)
            .unwrap();
        assert_eq!(draft.charged_visits() - visits, 2);
    }
}
