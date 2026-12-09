//! Canonical retained records, independent of the producer's inspection history.
use super::edge_backing::EdgeView;
use super::*;

#[path = "retained_facts/checked_backing.rs"]
mod checked_backing;
#[path = "retained_facts/metadata.rs"]
mod metadata;
#[path = "retained_facts/row_summary.rs"]
mod row_summary;
#[path = "retained_facts/sources.rs"]
mod sources;
pub(super) use checked_backing::CertificationPhase;
pub(super) use checked_backing::checked_local_visits;
pub(super) use checked_backing::prepare_checked_draft;
pub(super) use row_summary::DraftRows;
pub(super) use row_summary::InspectedRow;
pub(super) use row_summary::RowFacts;

/// Successful canonical local contributions, not a physical allocation partition.
#[derive(Clone, Copy, Debug)]
pub(super) struct LocalRetainedFacts {
    pub(super) total: usize,
    pub(super) source: usize,
    pub(super) native: usize,
}
impl LocalRetainedFacts {
    pub(super) fn other(self) -> usize {
        // Each subset is committed only after its disjoint successful total add.
        self.total - self.source - self.native
    }
}

struct Meter<'a> {
    work: &'a mut usize,
    work_limit: usize,
    bytes: &'a mut usize,
    scratch: &'a mut usize,
    failed: &'a mut bool,
    retained: usize,
    source: usize,
    native: usize,
}
impl Meter<'_> {
    fn facts(&self) -> LocalRetainedFacts {
        LocalRetainedFacts {
            total: self.retained,
            source: self.source,
            native: self.native,
        }
    }

    fn work(&mut self) -> Result<(), PublishedValueError> {
        if *self.failed || *self.work >= self.work_limit {
            *self.failed = true;
            return Err(PublishedValueError::Limit("retained certificate work"));
        }
        *self.work += 1;
        Ok(())
    }
    fn add(&mut self, count: usize) -> Result<(), PublishedValueError> {
        match self
            .retained
            .checked_add(count)
            .filter(|n| *n <= RETAINED_FACT_LIMIT)
        {
            Some(next) if !*self.failed => {
                self.retained = next;
                Ok(())
            }
            _ => {
                *self.failed = true;
                Err(PublishedValueError::Limit("retained facts"))
            }
        }
    }
    fn record(&mut self) -> Result<(), PublishedValueError> {
        self.work()?;
        self.add(1)
    }
    fn bytes(&mut self, count: usize) -> Result<(), PublishedValueError> {
        self.byte_parts(count, 0)
    }
    fn byte_parts(&mut self, retained: usize, scratch: usize) -> Result<(), PublishedValueError> {
        let next = retained
            .checked_add(scratch)
            .and_then(|count| self.bytes.checked_add(count))
            .filter(|n| *n <= BYTE_LIMIT)
            .zip(self.scratch.checked_add(scratch));
        match next {
            Some((bytes, scratch)) if !*self.failed => {
                *self.bytes = bytes;
                *self.scratch = scratch;
                Ok(())
            }
            _ => {
                *self.failed = true;
                Err(PublishedValueError::Limit("retained certificate bytes"))
            }
        }
    }
    /// Immutable array metadata supplies the FULL record count. The new
    /// constant operation is paid even for empty arrays, before reading len.
    fn count_records<T>(&mut self, records: &[T]) -> Result<(), PublishedValueError> {
        self.count_record_groups(records, 1)
    }
    fn count_record_groups<T>(
        &mut self,
        records: &[T],
        records_per_element: usize,
    ) -> Result<(), PublishedValueError> {
        self.work()?;
        self.bytes(std::mem::size_of::<usize>())?;
        self.add(records.len().saturating_mul(records_per_element))
    }
    fn native(&mut self, count: usize) -> Result<(), PublishedValueError> {
        self.work()?; // Read a private, successful complete strict-audit certificate.
        self.bytes(std::mem::size_of::<NativeCertificate>())?;
        self.add(count)?;
        self.native += count; // Bounded by the successful total <= F.
        Ok(())
    }
    fn source(&mut self, count: usize) -> Result<(), PublishedValueError> {
        self.add(count)?;
        self.source += count; // Bounded by the successful total <= F.
        Ok(())
    }
}

pub(super) struct Draft<'a> {
    pub(super) rows: &'a [Option<PublishedNode>],
    pub(super) edges: EdgeView<'a>,
    pub(super) depset_inputs: &'a [u64],
    pub(super) imports: &'a [PublishedValueArena],
}
impl Draft<'_> {
    fn edge(&self, edge: PublishedEdge, meter: &mut Meter<'_>) -> Result<(), PublishedValueError> {
        meter.record()?;
        self.check_edge(edge)
    }
    fn check_edge(&self, edge: PublishedEdge) -> Result<(), PublishedValueError> {
        match edge {
            PublishedEdge::Local(id) if id.index() < self.rows.len() => Ok(()),
            PublishedEdge::Imported { arena, node } => self
                .imports
                .get(arena.index())
                .ok_or(PublishedValueError::Invalid("retained import"))?
                .node(node)
                .map(|_| ()),
            _ => Err(PublishedValueError::Invalid("retained edge")),
        }
    }
    fn range(
        &self,
        range: PublishedEdgeRange,
        meter: &mut Meter<'_>,
    ) -> Result<(), PublishedValueError> {
        let edges = self
            .edges
            .resolve(range)
            .ok_or(PublishedValueError::Invalid("retained range"))?;
        // Stored array entries are counted by the backing pass. Inline
        // destinations live in the row record and still need valid node IDs.
        for edge in edges.iter().take(range.inline_len()) {
            meter.work()?;
            self.check_edge(edge)?;
        }
        Ok(())
    }
    fn optional_edge(
        &self,
        edge: Option<PublishedEdge>,
        meter: &mut Meter<'_>,
    ) -> Result<(), PublishedValueError> {
        if let Some(edge) = edge {
            self.edge(edge, meter)?;
        }
        Ok(())
    }
}

/// The only source-table insertion paths are local code set_node and prior-arena
/// closure audit. Both fields stay private. Failed owner/import walks poison
/// sealing; successful walks retain that prior DAG. Thus dropping an imported-
/// only convenience guard cannot discard its last owner. No second DFS is needed.
#[allow(clippy::too_many_arguments)]
pub(super) fn local_visits(
    rows: &[Option<PublishedNode>],
    edges: &[PublishedEdge],
    slots: &[Option<PublishedRootSlot>],
    imports: &[PublishedValueArena],
    owner_count: usize,
    root_count: usize,
    work: &mut usize,
    bytes: &mut usize,
    scratch: &mut usize,
    failed: &mut bool,
) -> Result<(LocalRetainedFacts, Vec<CallableSourceAuthority>), PublishedValueError> {
    raw_local_visits(
        Draft {
            rows,
            edges: EdgeView::Stored(edges),
            depset_inputs: &[],
            imports,
        },
        slots,
        owner_count,
        root_count,
        work,
        bytes,
        scratch,
        failed,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn raw_local_visits(
    draft: Draft<'_>,
    slots: &[Option<PublishedRootSlot>],
    owner_count: usize,
    root_count: usize,
    work: &mut usize,
    bytes: &mut usize,
    scratch: &mut usize,
    failed: &mut bool,
) -> Result<(LocalRetainedFacts, Vec<CallableSourceAuthority>), PublishedValueError> {
    let mut phase = CertificationPhase::SourceSetup;
    local_visits_with::<checked_backing::Raw>(
        draft,
        slots,
        owner_count,
        (root_count, root_count),
        work,
        NODE_LIMIT,
        bytes,
        scratch,
        failed,
        &mut phase,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn local_visits_with<B: checked_backing::Backing>(
    draft: Draft<'_>,
    slots: &[Option<PublishedRootSlot>],
    owner_count: usize,
    (root_count, retained_root_records): (usize, usize),
    work: &mut usize,
    work_limit: usize,
    bytes: &mut usize,
    scratch: &mut usize,
    failed: &mut bool,
    phase: &mut CertificationPhase,
    checked_rows: Option<&DraftRows>,
) -> Result<(LocalRetainedFacts, Vec<CallableSourceAuthority>), PublishedValueError> {
    let mut meter = Meter {
        work,
        work_limit,
        bytes,
        scratch,
        failed,
        retained: 0,
        source: 0,
        native: 0,
    };
    let result = (|| {
        let Draft { rows, imports, .. } = draft;
        *phase = CertificationPhase::SourceSetup;
        let source_bound = checked_rows.map_or(rows.len(), DraftRows::deferred_count);
        let mut sources = sources::LocalSources::new(source_bound, &mut meter)?;
        *phase = CertificationPhase::Rows;
        if let Some(checked) = checked_rows {
            checked.certify::<B>(&draft, &mut sources, &mut meter)?;
        } else {
            for row in rows {
                certify_row::<B>(row, &draft, &mut sources, &mut meter)?;
            }
        }
        // Both paths retain the FULL backing, including unused entries.
        *phase = CertificationPhase::BackingEdges;
        B::count(&draft, &mut meter)?;
        *phase = CertificationPhase::RootSlots;
        if slots.len() != rows.len() {
            return Err(PublishedValueError::Invalid("retained root slots"));
        }
        B::slots(slots, root_count, &mut meter)?;
        // These immutable length fields certify stored reference counts; there
        // is no per-reference inspection in these former counting-only loops.
        // Payloads remain covered by the guarded owner/arena walk and source
        // certificates above. Keep their FULL canonical retained counts.
        *phase = CertificationPhase::StoredReferences;
        count_stored_references(
            &mut meter,
            imports.len(),
            owner_count,
            retained_root_records,
        )?;
        *phase = CertificationPhase::SourceCount;
        let source_count = sources.values().len();
        if source_count != 0 {
            meter.work()?;
            meter.bytes(std::mem::size_of::<usize>())?;
            meter.add(source_count)?;
        }
        Ok((meter.facts(), sources.finish()))
    })();
    if result.is_err() {
        *meter.failed = true;
    }
    result
}

fn count_stored_references(
    meter: &mut Meter<'_>,
    imports: usize,
    owners: usize,
    roots: usize,
) -> Result<(), PublishedValueError> {
    let references = imports
        .checked_add(owners)
        .and_then(|count| count.checked_add(roots))
        .ok_or(PublishedValueError::Limit("retained reference count"))?;
    if references != 0 {
        meter.work()?;
        meter.bytes(3 * std::mem::size_of::<usize>())?;
        meter.add(references)?;
    }
    Ok(())
}

fn certify_row<B: checked_backing::Backing>(
    row: &Option<PublishedNode>,
    draft: &Draft<'_>,
    sources: &mut sources::LocalSources,
    meter: &mut Meter<'_>,
) -> Result<(), PublishedValueError> {
    meter.record()?;
    let row = row
        .as_ref()
        .ok_or(PublishedValueError::Invalid("incomplete row"))?;
    metadata::row::<B>(row, draft, sources, meter)
}

#[cfg(test)]
#[path = "retained_facts/tests.rs"]
pub(super) mod tests;
