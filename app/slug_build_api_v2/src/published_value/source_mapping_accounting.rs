//! Count shared immutable mapping storage at retained-closure completion.
use super::*;

impl PublishedValueArenaBuilder {
    /// Returns repeated mapping rows and the paid temporary table bytes. Each
    /// complete source certificate still pays for its own identity records.
    pub(super) fn measure_shared_source_mappings(
        &mut self,
    ) -> Result<(usize, usize), PublishedValueError> {
        if self.sources.is_empty() {
            return Ok((0, 0));
        }
        // Moving the owning guards lets us charge work and scratch without
        // cloning them. All backing addresses stay live throughout the census.
        let sources = std::mem::take(&mut self.sources);
        let result = (|| {
            let mut count = 0usize;
            for source in &sources {
                self.charge_visit()?;
                let (mappings, _) = source.mapping_backings().size_hint();
                count = count
                    .checked_add(mappings)
                    .filter(|count| *count <= NODE_LIMIT)
                    .ok_or(PublishedValueError::Limit("source mapping references"))?;
            }
            if count <= 1 {
                return Ok((0, 0));
            }
            // At most one entry per backing reference. This covers the table
            // minimum, control bytes and alignment with no growth during use.
            let buckets = (count * 2).next_power_of_two().max(4);
            let scratch = buckets * (std::mem::size_of::<usize>() + 1) + 32;
            self.producer_scratch().charge_bytes(scratch)?;
            let mut seen = fxhash::FxHashSet::with_capacity_and_hasher(count, Default::default());
            let mut shared_rows = 0usize;
            for source in &sources {
                for mapping in source.mapping_backings() {
                    self.charge_visit()?;
                    if !seen.insert(Arc::as_ptr(mapping).cast::<()>() as usize) {
                        shared_rows = shared_rows
                            .checked_add(mapping.len())
                            .ok_or(PublishedValueError::Limit("shared source mapping rows"))?;
                    }
                }
            }
            Ok((shared_rows, scratch))
        })();
        self.sources = sources;
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }
}
