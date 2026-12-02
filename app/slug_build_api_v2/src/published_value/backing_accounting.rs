//! Compose exact immutable source mappings, feature models and file stores.
use super::file_backing_accounting::FileBackings;
use super::*;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Backing {
    Mapping(usize),
    FeatureModel(usize),
    FileStore(usize),
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct SharedBackingVisits {
    pub(super) mapping_rows: usize,
    feature_visits: usize,
    file_visits: usize,
}

impl SharedBackingVisits {
    pub(super) fn remove_from(self, raw: usize) -> Option<usize> {
        raw.checked_sub(self.mapping_rows)?
            .checked_sub(self.feature_visits)?
            .checked_sub(self.file_visits)
    }

    fn repeat(&mut self, backing: Backing, facts: usize) -> Result<(), PublishedValueError> {
        let repeated = match backing {
            Backing::Mapping(_) => &mut self.mapping_rows,
            Backing::FeatureModel(_) => &mut self.feature_visits,
            Backing::FileStore(_) => &mut self.file_visits,
        };
        *repeated = repeated
            .checked_add(facts)
            .ok_or(PublishedValueError::Limit("shared backing visits"))?;
        Ok(())
    }
}

#[derive(Debug, Default)]
pub(super) struct RetainedBackings {
    // The active/accepted arena and local row guards keep every address live.
    seen: fxhash::FxHashMap<Backing, usize>,
    pub(super) imported: SharedBackingVisits,
    pub(super) scratch_bytes: usize,
}

impl PublishedValueArenaBuilder {
    pub(super) fn cached_import_visits(&self) -> Option<usize> {
        self.retained_backings
            .imported
            .remove_from(self.import_visits)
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

    pub(super) fn count_import_backing_reuse(
        &mut self,
        arena: &PublishedValueArena,
    ) -> Result<SharedBackingVisits, PublishedValueError> {
        let before = self.visits;
        let result = (|| {
            let mut shared = self.retained_backings.imported;
            self.count_mapping_reuse(arena.sources(), &mut shared)?;
            self.count_file_reuse(&arena.0.file_backings, &mut shared)?;
            for id in &arena.0.feature_atoms {
                self.charge_visit()?;
                let (backing, facts) = feature_backing(arena.node(*id)?)?;
                self.charge_visit()?;
                self.admit_backing(&mut shared, backing, facts)?;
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
        file_backings: &FileBackings,
    ) -> Result<SharedBackingVisits, PublishedValueError> {
        // The sealed source list is per arena, including a local authority
        // also present in an import. Its own identity facts remain local.
        let mut shared = self.retained_backings.imported;
        self.count_mapping_reuse(sources, &mut shared)?;
        self.count_file_reuse(file_backings, &mut shared)?;
        if self.feature_atoms.len() <= 1 && self.import_visits == 0 {
            return Ok(shared);
        }
        let atoms = std::mem::take(&mut self.feature_atoms);
        let result = (|| {
            for id in &atoms {
                self.charge_visit()?;
                let (backing, facts) = feature_backing(self.node(*id)?)?;
                self.charge_visit()?;
                self.admit_backing(&mut shared, backing, facts)?;
            }
            Ok(shared)
        })();
        self.feature_atoms = atoms;
        result
    }

    fn count_mapping_reuse(
        &mut self,
        sources: &[CallableSourceAuthority],
        shared: &mut SharedBackingVisits,
    ) -> Result<(), PublishedValueError> {
        for source in sources {
            self.charge_visit()?;
            for mapping in source.mapping_backings() {
                self.charge_visit()?;
                let backing = Backing::Mapping(Arc::as_ptr(mapping).cast::<()>() as usize);
                self.admit_backing(shared, backing, mapping.len())?;
            }
        }
        Ok(())
    }

    fn count_file_reuse(
        &mut self,
        files: &FileBackings,
        shared: &mut SharedBackingVisits,
    ) -> Result<(), PublishedValueError> {
        if files.stores.is_empty() {
            return Ok(());
        }
        self.charge_visit()?;
        shared.file_visits = shared
            .file_visits
            .checked_add(files.repeated_visits)
            .ok_or(PublishedValueError::Limit("shared file backing visits"))?;
        for file in &files.stores {
            self.charge_visit()?;
            self.admit_backing(shared, Backing::FileStore(file.key), file.visits as usize)?;
        }
        Ok(())
    }

    fn admit_backing(
        &mut self,
        shared: &mut SharedBackingVisits,
        backing: Backing,
        facts: usize,
    ) -> Result<(), PublishedValueError> {
        if facts == 0 {
            return Ok(());
        }
        if let Some(prior) = self.retained_backings.seen.get(&backing) {
            if *prior != facts {
                return Err(PublishedValueError::Invalid("shared backing visit proof"));
            }
            return shared.repeat(backing, facts);
        }

        self.charge_visit()?;
        let map = &self.retained_backings.seen;
        if map.len() == map.capacity() {
            // Pay each new table before growth while the old table is live.
            // Only this producer memo drops before retained publication.
            let buckets = ((map.len() + 1) * 4).next_power_of_two().max(4);
            let scratch = buckets * (std::mem::size_of::<(Backing, usize)>() + 1) + 32;
            self.producer_scratch().charge_bytes(scratch)?;
            self.retained_backings.scratch_bytes += scratch;
            self.retained_backings.seen.reserve(1);
        }
        self.retained_backings.seen.insert(backing, facts);
        Ok(())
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
