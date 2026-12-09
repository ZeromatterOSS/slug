//! A construction-bound backing count; arbitrary drafts retain full validation.
use super::super::checked_draft::CheckedDraft;
use super::*;

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(in crate::published_value::builder) enum CertificationPhase {
    ViewPrepay,
    SourceSetup,
    Rows,
    BackingEdges,
    RootSlots,
    StoredReferences,
    SourceCount,
}
impl CertificationPhase {
    pub(in crate::published_value::builder) fn label(self) -> &'static str {
        match self {
            Self::ViewPrepay => "viewPrepay",
            Self::SourceSetup => "sourceSetup",
            Self::Rows => "rows",
            Self::BackingEdges => "backingEdges",
            Self::RootSlots => "rootSlots",
            Self::StoredReferences => "storedReferences",
            Self::SourceCount => "sourceCount",
        }
    }
}

/// Four parent-field borrows, four accessor reads, entry control and Draft
/// assembly. The two view copies, resulting Draft and ten words cover their
/// simultaneous borrowed/control stack storage, not a retained allocation.
pub(in crate::published_value::builder) fn prepare_checked_draft(
    work: &mut usize,
    work_limit: usize,
    bytes: &mut usize,
    scratch: &mut usize,
    failed: &mut bool,
) -> Result<(), PublishedValueError> {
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
    for _ in 0..10 {
        meter.work()?;
    }
    meter.byte_parts(
        0,
        2 * std::mem::size_of::<CheckedDraft<'_>>()
            + std::mem::size_of::<Draft<'_>>()
            + 10 * std::mem::size_of::<usize>(),
    )
}

impl PublishedValueArenaBuilder {
    pub(in crate::published_value::builder) fn certify_counted_rows(
        &mut self,
        retained_root_records: usize,
        work: &mut usize,
        phase: &mut CertificationPhase,
    ) -> Result<Option<LocalRetainedFacts>, PublishedValueError> {
        if self.row_facts.deferred_count() != 0 {
            return Ok(None);
        }
        let mut meter = Meter {
            work,
            work_limit: self.producer_work_limit(),
            bytes: &mut self.bytes,
            scratch: &mut self.producer_scratch_bytes,
            failed: &mut self.failed_budget,
            retained: 0,
            source: 0,
            native: 0,
        };
        let result = (|| {
            // The dispatch proved that installation counted every row it
            // accepted. This path reads only the summary and scalar lengths.
            meter.work()?;
            // The sealed arena owns the empty source slice's Arc header.
            meter.byte_parts(
                2 * std::mem::size_of::<usize>(),
                std::mem::size_of::<usize>(),
            )?;
            *phase = CertificationPhase::Rows;
            let rows = self.rows.len();
            self.row_facts.count_installed(rows, &mut meter)?;
            *phase = CertificationPhase::BackingEdges;
            count_checked_edges(&mut meter, || match &self.relocated_edges {
                Some(edges) => edges.records(),
                None => self.edges.len(),
            })?;
            *phase = CertificationPhase::RootSlots;
            if self.slots.len() != rows {
                return Err(PublishedValueError::Invalid("retained root slots"));
            }
            // The final slot map still checks each slot's range and presence.
            meter.count_records(&self.slots)?;
            *phase = CertificationPhase::StoredReferences;
            count_stored_references(
                &mut meter,
                self.imports.len(),
                self.owner_roots.len(),
                retained_root_records,
            )?;
            Ok(meter.facts())
        })();
        if result.is_err() {
            *meter.failed = true;
        }
        result.map(Some)
    }
}

fn count_checked_edges(
    meter: &mut Meter<'_>,
    records: impl FnOnce() -> usize,
) -> Result<(), PublishedValueError> {
    meter.work()?;
    meter.bytes(std::mem::size_of::<usize>())?;
    meter.add(records())
}

pub(super) trait Backing {
    fn count(draft: &Draft<'_>, meter: &mut Meter<'_>) -> Result<(), PublishedValueError>;
    fn paired_edges<T>(
        draft: &Draft<'_>,
        records: &[T],
        edge: impl Fn(&T) -> PublishedEdge,
        meter: &mut Meter<'_>,
    ) -> Result<(), PublishedValueError>;
    fn slots(
        slots: &[Option<PublishedRootSlot>],
        root_count: usize,
        meter: &mut Meter<'_>,
    ) -> Result<(), PublishedValueError>;
}
pub(super) struct Raw;
impl Backing for Raw {
    fn count(draft: &Draft<'_>, meter: &mut Meter<'_>) -> Result<(), PublishedValueError> {
        let EdgeView::Stored(edges) = draft.edges else {
            return Err(PublishedValueError::Invalid("raw edge backing"));
        };
        for edge in edges {
            draft.edge(*edge, meter)?;
        }
        Ok(())
    }
    fn paired_edges<T>(
        draft: &Draft<'_>,
        records: &[T],
        edge: impl Fn(&T) -> PublishedEdge,
        meter: &mut Meter<'_>,
    ) -> Result<(), PublishedValueError> {
        for record in records {
            meter.record()?;
            draft.edge(edge(record), meter)?;
        }
        Ok(())
    }
    fn slots(
        slots: &[Option<PublishedRootSlot>],
        root_count: usize,
        meter: &mut Meter<'_>,
    ) -> Result<(), PublishedValueError> {
        for slot in slots {
            meter.record()?;
            if slot.is_some_and(|slot| slot.index() >= root_count) {
                return Err(PublishedValueError::Invalid("original slot"));
            }
        }
        Ok(())
    }
}
struct Checked;
impl Backing for Checked {
    fn count(draft: &Draft<'_>, meter: &mut Meter<'_>) -> Result<(), PublishedValueError> {
        // The consumed same-builder view alone admits this path. Append already
        // checked each copied edge; row/import domains only grow. This removes
        // the second index scan, not facts or work that is still performed.
        count_checked_edges(meter, || draft.edges.records())
    }
    fn paired_edges<T>(
        _draft: &Draft<'_>,
        records: &[T],
        _edge: impl Fn(&T) -> PublishedEdge,
        meter: &mut Meter<'_>,
    ) -> Result<(), PublishedValueError> {
        // set_node validates the exact immutable rows before installing them.
        // Each element retains one payload record and one checked inline edge.
        meter.count_record_groups(records, 2)
    }
    fn slots(
        slots: &[Option<PublishedRootSlot>],
        _root_count: usize,
        meter: &mut Meter<'_>,
    ) -> Result<(), PublishedValueError> {
        // Charge the complete draft here. Seal validates range and required
        // presence before replacing the draft with its retained mapping.
        meter.count_records(slots)
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::published_value::builder) fn checked_local_visits(
    view: CheckedDraft<'_>,
    slots: &[Option<PublishedRootSlot>],
    owner_count: usize,
    root_counts: (usize, usize),
    work: &mut usize,
    work_limit: usize,
    bytes: &mut usize,
    scratch: &mut usize,
    failed: &mut bool,
    phase: &mut CertificationPhase,
) -> Result<(LocalRetainedFacts, Vec<CallableSourceAuthority>), PublishedValueError> {
    // Parent prepay precedes minting the view and its borrowed reads.
    let draft = Draft {
        rows: view.rows(),
        edges: view.edges(),
        // Each packed depset range was counted against its checked backing at installation.
        depset_inputs: &[],
        imports: view.imports(),
    };
    local_visits_with::<Checked>(
        draft,
        slots,
        owner_count,
        root_counts,
        work,
        work_limit,
        bytes,
        scratch,
        failed,
        phase,
        Some(view.row_facts()),
    )
}

#[cfg(test)]
#[path = "checked_backing/tests.rs"]
mod tests;
