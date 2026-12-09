//! One checked record encounter with an optional reservation on its paid owner.
use super::PublishedNodeId;
use super::PublishedRootSlot;
use super::PublishedScalar;
use super::PublishedValueArenaBuilder;
use super::PublishedValueError;
use crate::AnalysisValue;

pub enum PublishedSourceRecord {
    Existing(PublishedNodeId),
    Anchor(PublishedNodeId),
    Alias(PublishedNodeId),
}

/// A borrow-scoped, single-use admission for one publication record.
///
/// The builder remains exclusively borrowed through storage admission and any
/// additional alias lookup. Callers cannot detach the paid admission.
/// Dropping a record keeps its paid visit and reserves no row.
#[must_use]
pub struct PublicationRecord<'a> {
    builder: &'a mut PublishedValueArenaBuilder,
}

impl PublishedValueArenaBuilder {
    /// Observe depth and pay for one record before inspecting its memo entry.
    /// An optional row reservation through the returned record shares this unit.
    #[track_caller]
    pub fn begin_record(
        &mut self,
        depth: usize,
    ) -> Result<PublicationRecord<'_>, PublishedValueError> {
        self.observe_depth(depth)?;
        self.charge_visit()?;
        Ok(PublicationRecord { builder: self })
    }
}

impl PublicationRecord<'_> {
    /// Admit caller storage before allocating it or reserving the optional row.
    #[track_caller]
    pub fn charge_bytes(&mut self, bytes: usize) -> Result<(), PublishedValueError> {
        self.builder.charge_bytes(bytes)
    }

    /// Borrow byte-only classification for storage dropped before publication.
    pub fn producer_scratch(&mut self) -> super::PublicationScratch<'_> {
        self.builder.producer_scratch()
    }

    /// Pay a second lookup when an occurrence differs from its native anchor.
    #[track_caller]
    pub fn charge_alias_lookup(&mut self) -> Result<(), PublishedValueError> {
        self.builder.charge_visit()
    }

    /// Share one backing lookup between occurrence checks and row assignment.
    /// The resolver gets the anchor and the most recent alias. It may admit
    /// the caller's arrays before a new row is reserved.
    pub fn source_artifact<E>(
        self,
        value: &AnalysisValue,
        leaf_depth: usize,
        resolve: impl FnOnce(
            &mut PublicationRecord<'_>,
            Option<(PublishedNodeId, Option<PublishedRootSlot>)>,
            Option<(PublishedNodeId, Option<PublishedRootSlot>)>,
        ) -> Result<Option<PublishedNodeId>, E>,
        error: impl Fn(PublishedValueError) -> E,
    ) -> Result<PublishedSourceRecord, E> {
        self.builder.with_source_entry(
            value,
            |builder, mut entry, label| {
                use super::PublishedNode;
                use super::PublishedSourceArtifact;
                use super::SourceArtifactStorage;

                let anchor = entry.anchor().map(|id| (id, builder.slots[id.index()]));
                let alias = entry
                    .recent_alias()
                    .map(|id| (id, builder.slots[id.index()]));
                let mut record = PublicationRecord { builder };
                if let Some(id) = resolve(&mut record, anchor, alias)? {
                    let known = anchor.is_some_and(|(anchor, _)| id == anchor)
                        || alias.is_some_and(|(alias, _)| id == alias);
                    if !known
                        && !anchor.is_some_and(|(anchor, _)| {
                            matches!(record.builder.node(id),
                                Ok(PublishedNode::SourceArtifact(PublishedSourceArtifact(
                                    SourceArtifactStorage::Local(known_anchor)
                                ))) if *known_anchor == anchor)
                        })
                    {
                        return Err(error(PublishedValueError::Invalid(
                            "source occurrence memo",
                        )));
                    }
                    record.retain(id).map_err(&error)?;
                    if !known {
                        entry.remember_alias(id);
                    }
                    return Ok(PublishedSourceRecord::Existing(id));
                }

                // Only a newly encountered original needs the leaf admission.
                record.builder.observe_depth(leaf_depth).map_err(&error)?;
                let id = record
                    .builder
                    .reserve_impl(false, anchor.map(|(node, _)| node), None)
                    .map_err(&error)?;
                entry
                    .install(record.builder, id, value, label)
                    .map_err(&error)?;
                Ok(if anchor.is_some() {
                    PublishedSourceRecord::Alias(id)
                } else {
                    PublishedSourceRecord::Anchor(id)
                })
            },
            &error,
        )
    }

    /// Consume this paid encounter to reserve one row on the same builder.
    /// A failed reservation poisons the unpublished builder, without a refund.
    pub fn reserve(self) -> Result<PublishedNodeId, PublishedValueError> {
        let result = self.builder.reserve_impl(false, None, None);
        if result.is_err() {
            self.builder.failed_budget = true;
        }
        result
    }

    /// Write a closed scalar in the paid row reservation after admitting its
    /// depth and storage, including all string bytes before the copy.
    pub fn reserve_scalar(
        self,
        scalar: PublishedScalar<'_>,
        depth: usize,
    ) -> Result<PublishedNodeId, PublishedValueError> {
        self.builder.observe_depth(depth)?;
        let result = self.builder.reserve_impl(false, None, Some(scalar));
        if result.is_err() {
            self.builder.failed_budget = true;
        }
        result
    }

    /// Consume a memo encounter to associate the active retention group.
    pub fn retain(self, node: PublishedNodeId) -> Result<(), PublishedValueError> {
        self.builder.record_retained_row(node)
    }

    /// Abandon an unsuccessful encounter and poison its builder without refund.
    /// Successful memo hits instead drop the record without calling this method.
    pub fn abort(self) {
        self.builder.failed_budget = true;
    }
}

#[cfg(test)]
#[path = "record/tests.rs"]
mod tests;
