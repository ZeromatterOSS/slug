//! Checked local and closure edge admission with fixed refusal context.
use super::*;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum EdgeDebit {
    Backing,
    Row,
    Owner,
    Import,
}

impl EdgeDebit {
    fn apply(self, counter: Self, used: usize, requested: usize) -> Option<usize> {
        used.checked_add(if self == counter { requested } else { 0 })
    }
}

pub(super) struct EdgeTotals {
    checked_owner: Option<usize>,
    checked_local: Option<usize>,
    checked_joint: Option<usize>,
}

impl EdgeTotals {
    pub(super) fn fits(&self) -> bool {
        self.checked_local.is_some_and(|total| total <= EDGE_LIMIT)
            && self
                .checked_joint
                .is_some_and(|total| total <= RETAINED_CLOSURE_EDGE_LIMIT)
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum PublicationEdgeContext {
    Local,
    RowReferences,
    DirectBacking,
    ImportBody,
    OwnerBody,
    SharedBody,
}

/// Local admission includes the active edge backing and every local reference.
/// Joint admission includes logical references in the local and imported bodies.
/// Body fields describe subsets of owner edges within both totals.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PublicationEdgeRefusal {
    context: PublicationEdgeContext,
    used_owner_edges: usize,
    requested_edges: usize,
    local_limit_edges: usize,
    joint_limit_edges: usize,
    checked_owner_total: Option<usize>,
    direct_edges: usize,
    inline_edges: usize,
    imported_edges: usize,
    checked_local_before: Option<usize>,
    checked_local_total: Option<usize>,
    checked_joint_before: Option<usize>,
    checked_joint_total: Option<usize>,
    prior_poisoned: bool,
    owner_body_edges: usize,
    shared_body_edges: usize,
}
impl PublicationEdgeRefusal {
    pub fn context(&self) -> PublicationEdgeContext {
        self.context
    }
    pub fn used_owner_edges(&self) -> usize {
        self.used_owner_edges
    }
    pub fn requested_edges(&self) -> usize {
        self.requested_edges
    }
    /// Maximum active backing and local reference edges.
    pub fn limit_edges(&self) -> usize {
        self.local_limit_edges
    }
    /// Maximum logical references in the active and imported bodies combined.
    pub fn joint_limit_edges(&self) -> usize {
        self.joint_limit_edges
    }
    pub fn checked_owner_total(&self) -> Option<usize> {
        self.checked_owner_total
    }
    pub fn direct_edges(&self) -> usize {
        self.direct_edges
    }
    pub fn inline_edges(&self) -> usize {
        self.inline_edges
    }
    pub fn imported_edges(&self) -> usize {
        self.imported_edges
    }
    pub fn checked_local_before(&self) -> Option<usize> {
        self.checked_local_before
    }
    pub fn checked_local_total(&self) -> Option<usize> {
        self.checked_local_total
    }
    pub fn checked_joint_before(&self) -> Option<usize> {
        self.checked_joint_before
    }
    pub fn checked_joint_total(&self) -> Option<usize> {
        self.checked_joint_total
    }
    pub fn prior_poisoned(&self) -> bool {
        self.prior_poisoned
    }
    pub fn owner_body_edges(&self) -> usize {
        self.owner_body_edges
    }
    pub fn shared_body_edges(&self) -> usize {
        self.shared_body_edges
    }
}
impl PublishedValueArenaBuilder {
    pub(super) fn edge_totals(&self, debit: EdgeDebit, requested: usize) -> EdgeTotals {
        let direct = debit.apply(EdgeDebit::Backing, self.edge_view().len(), requested);
        let rows = debit.apply(EdgeDebit::Row, self.inline_edges, requested);
        let checked_owner = debit.apply(EdgeDebit::Owner, self.owner_edges, requested);
        let imports = debit.apply(EdgeDebit::Import, self.imported_edges, requested);
        let local_references = rows.and_then(|rows| rows.checked_add(checked_owner?));
        EdgeTotals {
            checked_owner,
            checked_local: local_references.and_then(|local| local.checked_add(direct?)),
            checked_joint: local_references.and_then(|local| local.checked_add(imports?)),
        }
    }

    // Only called after the refusal arm has poisoned this builder.
    pub(super) fn edge_refusal_for(
        &self,
        debit: EdgeDebit,
        requested: usize,
        prior_poisoned: bool,
    ) -> PublishedValueError {
        let before = self.edge_totals(debit, 0);
        let after = self.edge_totals(debit, requested);
        PublishedValueError::EdgeBudget(Box::new(PublicationEdgeRefusal {
            context: match debit {
                EdgeDebit::Backing => PublicationEdgeContext::DirectBacking,
                EdgeDebit::Row => PublicationEdgeContext::RowReferences,
                EdgeDebit::Owner => PublicationEdgeContext::Local,
                EdgeDebit::Import => PublicationEdgeContext::ImportBody,
            },
            used_owner_edges: self.owner_edges,
            requested_edges: requested,
            local_limit_edges: EDGE_LIMIT,
            joint_limit_edges: RETAINED_CLOSURE_EDGE_LIMIT,
            checked_owner_total: after.checked_owner,
            direct_edges: self.edge_view().len(),
            inline_edges: self.inline_edges,
            imported_edges: self.imported_edges,
            checked_local_before: before.checked_local,
            checked_local_total: after.checked_local,
            checked_joint_before: before.checked_joint,
            checked_joint_total: after.checked_joint,
            prior_poisoned,
            owner_body_edges: self.owner_payload.edges,
            shared_body_edges: self.shared_payload.edges,
        }))
    }
}
impl PublishedValueError {
    pub(super) fn with_edge_context(mut self, context: PublicationEdgeContext) -> Self {
        if let Self::EdgeBudget(refusal) = &mut self {
            if refusal.context == PublicationEdgeContext::Local {
                refusal.context = context;
            }
        }
        self
    }
}
#[cfg(test)]
#[path = "edge_refusal/tests.rs"]
mod tests;
