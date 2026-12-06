//! Adopt the native source payload in its first row and reference it thereafter.
use std::collections::hash_map::Entry;
use std::collections::hash_map::VacantEntry;
use std::mem::size_of;

use slug_identity_v2::CanonicalLabel;

use super::row_backing_accounting::source_artifact_visits;
use super::source_alias_rows::SourceAliasPacking;
use super::*;
use crate::AnalysisValue;

pub(super) enum SourceEntry<'a> {
    Present(PublishedNodeId),
    Vacant(VacantEntry<'a, usize, PublishedNodeId>),
}

impl SourceEntry<'_> {
    pub(super) fn anchor(&self) -> Option<PublishedNodeId> {
        match self {
            Self::Present(anchor) => Some(*anchor),
            Self::Vacant(_) => None,
        }
    }

    pub(super) fn install(
        self,
        builder: &mut PublishedValueArenaBuilder,
        id: PublishedNodeId,
        value: &AnalysisValue,
        label: &CanonicalLabel,
    ) -> Result<(), PublishedValueError> {
        match self {
            Self::Present(anchor) => builder.set_node(
                id,
                PublishedNode::SourceArtifact(PublishedSourceArtifact(
                    SourceArtifactStorage::Local(anchor),
                )),
            ),
            Self::Vacant(entry) => {
                builder.set_node(
                    id,
                    PublishedNode::SourceArtifact(PublishedSourceArtifact(
                        SourceArtifactStorage::Anchor {
                            value: value.clone(),
                            body_facts: source_artifact_visits(label) as u8,
                            packed_alias: 0,
                        },
                    )),
                )?;
                entry.insert(id);
                Ok(())
            }
        }
    }
}

impl PublishedValueArenaBuilder {
    pub(super) fn admit_source_alias_packing(
        &mut self,
    ) -> Result<Option<SourceAliasPacking>, PublishedValueError> {
        let Some(packing) = SourceAliasPacking::select(self.rows.len(), self.source_rows) else {
            return Ok(None);
        };
        let bytes = packing.bytes();
        if bytes > BYTE_LIMIT - self.charged_bytes() {
            return Ok(None);
        }
        // This replaces the prepaid row move. The single pass reads each
        // checked row and emits fewer records, including the index words.
        // Pay both live arrays until the draft's storage is released.
        self.charge_bytes(bytes)?;
        self.producer_scratch_bytes += self.rows.len() * size_of::<PublishedNode>();
        Ok(Some(packing))
    }

    pub(super) fn admit_source_artifact_storage(
        &mut self,
        row: &PublishedNode,
        relocated: bool,
    ) -> Result<(), PublishedValueError> {
        let PublishedNode::SourceArtifact(PublishedSourceArtifact(SourceArtifactStorage::Anchor {
            value,
            body_facts,
            ..
        })) = row
        else {
            return Ok(());
        };
        let (_, label) = value
            .source_artifact_backing()
            .ok_or(PublishedValueError::Invalid("source artifact backing"))?;
        if source_artifact_visits(label) != u32::from(*body_facts) {
            return Err(PublishedValueError::Invalid("source artifact facts"));
        }
        let (edges, bytes) = super::super::native::label_storage(label);
        let bytes = size_of::<AnalysisValue>() + bytes;
        self.charge_owner_edges(edges)?;
        if relocated {
            self.retain_relocated_bytes(bytes)
        } else {
            self.charge_bytes(bytes)
        }
    }

    pub(in crate::published_value) fn reuse_checked_source_file(
        &mut self,
        value: &AnalysisValue,
        depth: usize,
    ) -> Result<bool, PublishedValueError> {
        if self.strict_replayed_visits.is_none() || self.source_artifact_rows.is_empty() {
            return Ok(false);
        }
        let Some((key, label)) = value.source_artifact_backing() else {
            return Ok(false);
        };
        self.charge_closure_visit()?;
        let Some(&id) = self.source_artifact_rows.get(&key) else {
            return Ok(false);
        };
        let PublishedNode::SourceArtifact(PublishedSourceArtifact(SourceArtifactStorage::Anchor {
            value: anchor,
            body_facts,
            ..
        })) = self.node(id)?
        else {
            return Err(PublishedValueError::Invalid("source file proof anchor"));
        };
        if anchor.source_artifact_backing().map(|(key, _)| key) != Some(key) {
            return Err(PublishedValueError::Invalid("source file proof guard"));
        }
        let body_facts = usize::from(*body_facts);
        self.observe_depth(depth)?;
        self.charge_bytes(size_of::<AnalysisValue>())?;
        super::super::native::charge_label_storage(self, label)?;
        self.record_strict_native_visits(body_facts)?;
        Ok(true)
    }

    pub fn set_source_artifact(
        &mut self,
        id: PublishedNodeId,
        value: &AnalysisValue,
    ) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        self.with_source_entry(
            value,
            |builder, entry, label| entry.install(builder, id, value, label),
            std::convert::identity,
        )
    }

    pub(super) fn with_source_entry<T, E>(
        &mut self,
        value: &AnalysisValue,
        use_entry: impl FnOnce(&mut Self, SourceEntry<'_>, &CanonicalLabel) -> Result<T, E>,
        error: impl Fn(PublishedValueError) -> E,
    ) -> Result<T, E> {
        let Some((key, label)) = value.source_artifact_backing() else {
            self.failed_budget = true;
            return Err(error(PublishedValueError::Invalid("source artifact leaf")));
        };
        let mut index = std::mem::take(&mut self.source_artifact_rows);
        let result = (|| {
            // HashMap::entry can grow before returning a vacant entry. A
            // full table needs a separate probe and admission before growth.
            if index.len() == index.capacity() {
                if let Some(&anchor) = index.get(&key) {
                    return use_entry(self, SourceEntry::Present(anchor), label);
                }
                let buckets = ((index.len() + 1) * 4).next_power_of_two();
                self.charge_visit().map_err(&error)?;
                self.producer_scratch()
                    .charge_bytes(buckets * (size_of::<(usize, PublishedNodeId)>() + 1) + 32)
                    .map_err(&error)?;
                index.reserve(1);
            }
            let entry = match index.entry(key) {
                Entry::Occupied(entry) => SourceEntry::Present(*entry.get()),
                Entry::Vacant(entry) => SourceEntry::Vacant(entry),
            };
            use_entry(self, entry, label)
        })();
        self.source_artifact_rows = index;
        self.failed_budget |= result.is_err();
        result
    }
}
