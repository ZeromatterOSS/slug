//! Scalar contributions at retained-fact admission gates.
use super::*;

/// Where an import exceeded the retained-fact budget during a regional bind.
#[derive(Debug, Clone, Eq, PartialEq)]
pub enum PublicationRegionalImportPhase {
    PriorSeed,
    RepeatedSeed,
    GroupedSeed,
    Binding {
        region: usize,
        consumers: u64,
        import: usize,
        import_count: usize,
        sibling: bool,
        guard_facts: usize,
        guard_imports: usize,
        guard_owners: usize,
        guard_sources: usize,
    },
}

/// Scalar context for a prospective import rejected before committing its body.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PublicationImportVisitRefusal {
    pub prior_raw_imports: usize,
    pub incoming_local_facts: usize,
    pub adjusted_imports: Option<usize>,
    pub raw_owner_facts: usize,
    pub adjusted_owners: Option<usize>,
    pub certified_shared_facts: usize,
    pub checked_total_facts: Option<usize>,
    pub limit_facts: usize,
    pub regional_phase: Option<PublicationRegionalImportPhase>,
    pub regional_census: Option<String>,
}

impl fmt::Display for PublicationImportVisitRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "total {:?}/{}, imports {}+{} adjusted {:?}, owners {} adjusted {:?}, shared {}",
            self.checked_total_facts,
            self.limit_facts,
            self.prior_raw_imports,
            self.incoming_local_facts,
            self.adjusted_imports,
            self.raw_owner_facts,
            self.adjusted_owners,
            self.certified_shared_facts,
        )?;
        match &self.regional_phase {
            Some(PublicationRegionalImportPhase::Binding {
                region,
                consumers,
                import,
                import_count,
                sibling,
                guard_facts,
                guard_imports,
                guard_owners,
                guard_sources,
            }) => {
                let kind = if *sibling { "sibling" } else { "prior" };
                write!(
                    f,
                    ", region {region} mask {consumers:#x} {kind} {import}/{import_count}, guard {guard_facts} facts, {guard_imports}/{guard_owners}/{guard_sources} imports/owners/sources"
                )?;
            }
            Some(phase) => write!(f, ", regional phase {phase:?}")?,
            None => {}
        }
        if let Some(census) = &self.regional_census {
            write!(f, ", {census}")?;
        }
        Ok(())
    }
}

/// Prospective retained facts at a certified owner body admission.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PublicationOwnerCertificateVisitRefusal {
    pub domain: FunctionOwnerDomain,
    pub prior_raw_imports: usize,
    pub adjusted_imports: Option<usize>,
    pub prior_raw_owner_facts: usize,
    pub incoming_owner_facts: usize,
    pub adjusted_owners: Option<usize>,
    pub certified_shared_facts: usize,
    pub checked_total_facts: Option<usize>,
    pub checked_legacy_visits: Option<usize>,
    pub limit_facts: usize,
}

/// Prospective retained facts at a certified shared input admission.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PublicationSharedCertificateVisitRefusal {
    pub adjusted_imports: Option<usize>,
    pub adjusted_owners: Option<usize>,
    pub prior_shared_facts: usize,
    pub prior_certified_shared_facts: usize,
    pub incoming_shared_facts: usize,
    pub adjusted_certified_shared_facts: Option<usize>,
    pub checked_total_facts: Option<usize>,
    pub limit_facts: usize,
}

pub(super) fn checked_cached_total(
    imports: Option<usize>,
    owners: Option<usize>,
    certified_shared: Option<usize>,
) -> Option<usize> {
    imports?
        .checked_add(owners?)?
        .checked_add(certified_shared?)
}

/// Admission-origin facts, not unique physical storage or producer history.
/// C is a subset of shared_facts. The final total counts a shared source
/// mapping backing once across imported and local source bodies.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PublicationRetainedFactRefusal {
    imported_facts: usize,
    owner_facts: usize,
    shared_facts: usize,
    local_facts: usize,
    local_source_facts: usize,
    local_native_facts: usize,
    local_other_facts: usize,
    producer_work: usize,
    certified_shared_facts: usize,
    shared_mapping_rows: usize,
    checked_total_facts: Option<usize>,
    limit_facts: usize,
}
impl PublicationRetainedFactRefusal {
    pub fn imported_facts(&self) -> usize {
        self.imported_facts
    }
    pub fn owner_facts(&self) -> usize {
        self.owner_facts
    }
    pub fn shared_facts(&self) -> usize {
        self.shared_facts
    }
    pub fn local_facts(&self) -> usize {
        self.local_facts
    }
    pub fn local_source_facts(&self) -> usize {
        self.local_source_facts
    }
    pub fn local_native_facts(&self) -> usize {
        self.local_native_facts
    }
    pub fn local_other_facts(&self) -> usize {
        self.local_other_facts
    }
    pub fn producer_work(&self) -> usize {
        self.producer_work
    }
    pub fn certified_shared_facts(&self) -> usize {
        self.certified_shared_facts
    }
    pub fn checked_total_facts(&self) -> Option<usize> {
        self.checked_total_facts
    }
    pub fn limit_facts(&self) -> usize {
        self.limit_facts
    }
}
pub(super) fn checked_total(i: usize, o: usize, s: usize, l: usize) -> Option<usize> {
    i.checked_add(o)
        .and_then(|n| n.checked_add(s))
        .and_then(|n| n.checked_add(l))
}
impl PublishedValueArenaBuilder {
    pub(super) fn refuse_import_visits(
        &mut self,
        incoming_local_facts: usize,
        adjusted_imports: Option<usize>,
        adjusted_owners: Option<usize>,
        checked_total_facts: Option<usize>,
    ) -> PublishedValueError {
        self.failed_budget = true;
        PublishedValueError::ImportRetainedVisitBudget(Box::new(PublicationImportVisitRefusal {
            prior_raw_imports: self.import_visits,
            incoming_local_facts,
            adjusted_imports,
            raw_owner_facts: self.owner_payload.visits,
            adjusted_owners,
            certified_shared_facts: self.certified_shared_visits,
            checked_total_facts,
            limit_facts: RETAINED_CLOSURE_FACT_LIMIT,
            regional_phase: None,
            regional_census: None,
        }))
    }

    // Only the final gate calls this, after successful local audit and poisoning.
    pub(super) fn retained_fact_refusal(
        &self,
        local: retained_facts::LocalRetainedFacts,
        work: usize,
        shared_mapping_rows: usize,
        checked_total: Option<usize>,
    ) -> PublishedValueError {
        PublishedValueError::RetainedFactBudget(Box::new(PublicationRetainedFactRefusal {
            imported_facts: self.import_visits,
            owner_facts: self.owner_payload.visits,
            shared_facts: self.shared_payload.visits,
            local_facts: local.total,
            local_source_facts: local.source,
            local_native_facts: local.native,
            local_other_facts: local.other(),
            producer_work: work,
            certified_shared_facts: self.certified_shared_visits,
            shared_mapping_rows,
            checked_total_facts: checked_total,
            limit_facts: RETAINED_CLOSURE_FACT_LIMIT,
        }))
    }
}
#[cfg(test)]
#[path = "retained_fact_refusal/tests.rs"]
mod tests;
