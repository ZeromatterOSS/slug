//! Adopt the native source payload in its first row and reference it thereafter.
use std::mem::size_of;

use super::row_backing_accounting::source_artifact_visits;
use super::*;
use crate::AnalysisValue;

impl PublishedValueArenaBuilder {
    pub fn set_source_artifact(
        &mut self,
        id: PublishedNodeId,
        value: &AnalysisValue,
    ) -> Result<(), PublishedValueError> {
        self.charge_visit()?;
        let result = self.install_source_artifact(id, value);
        if result.is_err() {
            self.failed_budget = true;
        }
        result
    }

    fn install_source_artifact(
        &mut self,
        id: PublishedNodeId,
        value: &AnalysisValue,
    ) -> Result<(), PublishedValueError> {
        let (key, label) = value
            .source_artifact_backing()
            .ok_or(PublishedValueError::Invalid("source artifact leaf"))?;
        if let Some(&anchor) = self.source_artifact_rows.get(&key) {
            return self.set_node(
                id,
                PublishedNode::SourceArtifact(PublishedSourceArtifact(
                    SourceArtifactStorage::Local(anchor),
                )),
            );
        }
        let certificate = self.native_root_certificate(value)?;
        let facts = source_artifact_visits(label);
        if certificate.visits() != facts as usize || certificate.ordinary_depth() != 0 {
            return Err(PublishedValueError::Invalid("source artifact certificate"));
        }
        self.charge_visit()?;
        let index = &self.source_artifact_rows;
        if index.len() == index.capacity() {
            let buckets = ((index.len() + 1) * 4).next_power_of_two();
            self.producer_scratch()
                .charge_bytes(buckets * (size_of::<(usize, PublishedNodeId)>() + 1) + 32)?;
            self.source_artifact_rows.reserve(1);
        }
        self.set_node(
            id,
            PublishedNode::SourceArtifact(PublishedSourceArtifact(SourceArtifactStorage::Anchor {
                value: value.clone(),
                body_facts: facts as u8,
            })),
        )?;
        self.source_artifact_rows.insert(key, id);
        Ok(())
    }
}
