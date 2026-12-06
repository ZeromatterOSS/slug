//! Adopt the native source payload in its first row and reference it thereafter.
use std::collections::hash_map::Entry;
use std::collections::hash_map::VacantEntry;
use std::mem::size_of;
use std::num::NonZeroU32;

use slug_identity_v2::CanonicalLabel;

use super::row_backing_accounting::source_artifact_visits;
use super::source_alias_rows::SourceAliasPacking;
use super::*;
use crate::AnalysisValue;

#[derive(Debug)]
pub(super) struct SourceOccurrences {
    anchor: PublishedNodeId,
    // This uses the tail padding of the old (address, node) bucket on 64-bit.
    recent_alias: Option<NonZeroU32>,
}

impl SourceOccurrences {
    fn remember_alias(&mut self, id: PublishedNodeId) {
        self.recent_alias = NonZeroU32::new(id.0 + 1);
    }
}

pub(super) enum SourceEntry<'a> {
    Present(&'a mut SourceOccurrences),
    Vacant(VacantEntry<'a, usize, SourceOccurrences>),
}

impl SourceEntry<'_> {
    pub(super) fn anchor(&self) -> Option<PublishedNodeId> {
        match self {
            Self::Present(entries) => Some(entries.anchor),
            Self::Vacant(_) => None,
        }
    }

    pub(super) fn recent_alias(&self) -> Option<PublishedNodeId> {
        match self {
            Self::Present(entries) => entries.recent_alias.map(|id| PublishedNodeId(id.get() - 1)),
            Self::Vacant(_) => None,
        }
    }

    pub(super) fn remember_alias(&mut self, id: PublishedNodeId) {
        if let Self::Present(entries) = self {
            entries.remember_alias(id);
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
            Self::Present(entries) => {
                builder.set_node(
                    id,
                    PublishedNode::SourceArtifact(PublishedSourceArtifact(
                        SourceArtifactStorage::Local(entries.anchor),
                    )),
                )?;
                entries.remember_alias(id);
                Ok(())
            }
            Self::Vacant(entry) => {
                builder.set_node(
                    id,
                    PublishedNode::SourceArtifact(PublishedSourceArtifact(
                        SourceArtifactStorage::Anchor {
                            value: value.clone(),
                            body_facts: source_artifact_visits(label) as u8,
                            sealed: false,
                        },
                    )),
                )?;
                entry.insert(SourceOccurrences {
                    anchor: id,
                    recent_alias: None,
                });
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
            sealed,
        })) = row
        else {
            return Ok(());
        };
        // A packed arena lends the same descriptor for an anchor and its
        // aliases. A new draft must establish its own source occurrence.
        if *sealed {
            return Err(PublishedValueError::Invalid(
                "sealed source artifact descriptor",
            ));
        }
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
        let Some(entries) = self.source_artifact_rows.get(&key) else {
            return Ok(false);
        };
        let PublishedNode::SourceArtifact(PublishedSourceArtifact(SourceArtifactStorage::Anchor {
            value: anchor,
            body_facts,
            ..
        })) = self.node(entries.anchor)?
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
                if let Some(entries) = index.get_mut(&key) {
                    return use_entry(self, SourceEntry::Present(entries), label);
                }
                let buckets = ((index.len() + 1) * 4).next_power_of_two();
                self.charge_visit().map_err(&error)?;
                self.producer_scratch()
                    .charge_bytes(buckets * (size_of::<(usize, SourceOccurrences)>() + 1) + 32)
                    .map_err(&error)?;
                index.reserve(1);
            }
            let entry = match index.entry(key) {
                Entry::Occupied(entry) => SourceEntry::Present(entry.into_mut()),
                Entry::Vacant(entry) => SourceEntry::Vacant(entry),
            };
            use_entry(self, entry, label)
        })();
        self.source_artifact_rows = index;
        self.failed_budget |= result.is_err();
        result
    }
}
