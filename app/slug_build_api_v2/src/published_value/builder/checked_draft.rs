//! Borrowed construction-checked domains, minted only by consuming builder seal.
use super::*;

/// append_edges validates before copying and set_node validates before installing
/// each immutable row. Rows/imports only grow, and imported arenas are immutable,
/// so the exact checked edge indices remain valid. The row facts are borrowed
/// from the same builder as the rows that supplied them.
pub(in crate::published_value) struct CheckedDraft<'a> {
    pub(super) rows: &'a [Option<PublishedNode>],
    pub(super) edges: &'a [PublishedEdge],
    pub(super) imports: &'a [PublishedValueArena],
    pub(super) row_facts: &'a retained_facts::DraftRows,
}
impl<'a> CheckedDraft<'a> {
    pub(in crate::published_value) fn rows(&self) -> &'a [Option<PublishedNode>] {
        self.rows
    }
    pub(in crate::published_value) fn edges(&self) -> &'a [PublishedEdge] {
        self.edges
    }
    pub(in crate::published_value) fn imports(&self) -> &'a [PublishedValueArena] {
        self.imports
    }
    pub(in crate::published_value::builder) fn row_facts(&self) -> &'a retained_facts::DraftRows {
        self.row_facts
    }
}

#[cfg(test)]
#[path = "checked_draft/tests.rs"]
mod tests;
