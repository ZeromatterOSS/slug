//! Compose exact immutable feature-model backing facts across sealed arenas.
use super::*;

impl PublishedValueArenaBuilder {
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

    /// Returns repeated facts and the price of the temporary lookup table.
    /// Each atom owns its model guard. The proof counts only that shared body.
    pub(super) fn measure_shared_feature_models(
        &mut self,
    ) -> Result<(usize, usize), PublishedValueError> {
        let count = self.feature_atoms.len() + self.imported_feature_atoms;
        if count <= 1 {
            return Ok((0, 0));
        }
        // Each index identifies one of the already admitted local/imported rows.
        let buckets = (count * 2).next_power_of_two().max(4);
        let scratch = buckets * (std::mem::size_of::<(usize, usize)>() + 1) + 32;
        self.producer_scratch().charge_bytes(scratch)?;
        let mut seen = fxhash::FxHashMap::with_capacity_and_hasher(count, Default::default());
        let local = std::mem::take(&mut self.feature_atoms);
        let closure = std::mem::take(&mut self.closure_seen);
        let result = (|| {
            let mut repeated = 0usize;
            for id in &local {
                self.charge_visit()?;
                repeated += record(self.rows[id.index()].as_ref(), &mut seen)?;
            }
            if self.imported_feature_atoms != 0 {
                // Hash iteration also visits empty buckets. Pay its full
                // traversal before reading any imported model index.
                for _ in 0..closure.capacity() * 2 {
                    self.charge_visit()?;
                }
                for identity in &closure {
                    self.charge_visit()?;
                    let arena = &identity.0.0;
                    for id in &arena.feature_atoms {
                        self.charge_visit()?;
                        repeated += record(arena.rows.get(id.index()), &mut seen)?;
                    }
                }
            }
            Ok((repeated, scratch))
        })();
        self.feature_atoms = local;
        self.closure_seen = closure;
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }
}

fn record(
    row: Option<&PublishedNode>,
    seen: &mut fxhash::FxHashMap<usize, usize>,
) -> Result<usize, PublishedValueError> {
    let Some(PublishedNode::Native(atom)) = row else {
        return Err(PublishedValueError::Invalid("feature atom index"));
    };
    let (model, visits) = atom
        .feature_model_backing()
        .ok_or(PublishedValueError::Invalid("feature atom proof"))?;
    match seen.entry(Arc::as_ptr(model) as usize) {
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(visits);
            Ok(0)
        }
        std::collections::hash_map::Entry::Occupied(entry) if *entry.get() == visits => Ok(visits),
        std::collections::hash_map::Entry::Occupied(_) => {
            Err(PublishedValueError::Invalid("feature atom visit proof"))
        }
    }
}
