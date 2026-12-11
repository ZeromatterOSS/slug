//! Additive native control forecasts. These pure values prove neither body
//! coverage nor IO authority. Callers must separately retain exact allocation
//! owners; uncovered/foreign values still require the original full forecasts.
use super::*;

fn without_payload(
    storage: RepositoryWorkspaceStoragePartition,
    payload: usize,
) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
    RepositoryWorkspaceStoragePartition::new(
        storage
            .owned_bytes()
            .checked_sub(payload)
            .ok_or(RepositoryWorkspaceError::RetentionLimit)?,
        storage.source_state_bytes(),
    )
}

fn payload_bytes(
    mut walk: impl FnMut(
        &mut dyn FnMut(&RepositoryWorkspaceBody) -> Result<(), RepositoryWorkspaceError>,
    ) -> Result<(), RepositoryWorkspaceError>,
) -> Result<usize, RepositoryWorkspaceError> {
    let mut bytes = 0;
    walk(&mut |body| {
        bytes = add(bytes, body.len())?;
        Ok(())
    })?;
    Ok(bytes)
}

fn retained_payload(
    transcript: &RepositoryWorkspaceTranscript,
) -> Result<usize, RepositoryWorkspaceError> {
    usize::try_from(transcript.retention.body_bytes)
        .map_err(|_| RepositoryWorkspaceError::RetentionLimit)
}

impl RepositoryWorkspaceOperation {
    /// Visits only payloads charged by the canonical body ledger. Execute
    /// outputs and external read-view states remain in their original partitions.
    #[doc(hidden)]
    pub fn try_visit_body_allocations<'body, E>(
        &'body self,
        visit: &mut impl FnMut(&'body RepositoryWorkspaceBody) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::File { body, .. } => visit(body)?,
            Self::Template {
                body, source_body, ..
            } => {
                visit(body)?;
                visit(source_body)?;
            }
            Self::Symlink { .. }
            | Self::Read(_)
            | Self::Exists(_)
            | Self::Archive(_)
            | Self::Delete(_)
            | Self::Execute(_) => {}
        }
        Ok(())
    }
}

impl RepositoryWorkspaceResult {
    /// Execute stdout/stderr stay fully charged as metadata, including their
    /// payloads. They are intentionally absent from this visitor.
    #[doc(hidden)]
    pub fn try_visit_body_allocations<'body, E>(
        &'body self,
        visit: &mut impl FnMut(&'body RepositoryWorkspaceBody) -> Result<(), E>,
    ) -> Result<(), E> {
        match self {
            Self::Read(body) => visit(body)?,
            Self::Unit
            | Self::Exists(_)
            | Self::Archive(_)
            | Self::Delete(_)
            | Self::Execute(_) => {}
        }
        Ok(())
    }
}

impl RepositoryWorkspaceState {
    #[doc(hidden)]
    pub fn try_visit_body_allocations<'body, E>(
        &'body self,
        visit: &mut impl FnMut(&'body RepositoryWorkspaceBody) -> Result<(), E>,
    ) -> Result<(), E> {
        for entry in self.entries() {
            if let RepositoryWorkspaceNode::File(body) = entry.node() {
                visit(body)?;
            }
        }
        Ok(())
    }

    /// Requires independent coverage of every visited actual allocation.
    /// Conservative Arc headers/padding and all source partitions stay charged.
    #[doc(hidden)]
    pub fn body_covered_storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let full = self.storage_partition()?;
        let payload = payload_bytes(|visit| self.try_visit_body_allocations(&mut |b| visit(b)))?;
        without_payload(full, payload)
    }
}

impl RepositoryWorkspaceRequest {
    #[doc(hidden)]
    pub fn try_visit_body_allocations<E>(
        &self,
        visit: &mut impl FnMut(&RepositoryWorkspaceBody) -> Result<(), E>,
    ) -> Result<(), E> {
        self.predecessor.try_visit_body_allocations(visit)?;
        self.operation.try_visit_body_allocations(visit)
    }

    /// Requires actual allocation coverage, independently of request equality.
    #[doc(hidden)]
    pub fn body_covered_storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let full = self.storage_partition()?;
        let payload = payload_bytes(|visit| self.try_visit_body_allocations(&mut |b| visit(b)))?;
        without_payload(full, payload)
    }
}

impl RepositoryWorkspaceTranscript {
    /// Visits all retained canonical-body positions, including deleted history.
    /// Occurrences may repeat; this is not an allocation-identity certificate.
    #[doc(hidden)]
    pub fn try_visit_body_allocations<'body, E>(
        &'body self,
        visit: &mut impl FnMut(&'body RepositoryWorkspaceBody) -> Result<(), E>,
    ) -> Result<(), E> {
        self.initial.try_visit_body_allocations(visit)?;
        for record in self.records.iter() {
            record.next.try_visit_body_allocations(visit)?;
        }
        for record in self.records.iter() {
            record.request.operation.try_visit_body_allocations(visit)?;
            record.result.try_visit_body_allocations(visit)?;
        }
        Ok(())
    }

    /// Removes only the existing exact canonical history payload counter.
    /// Headers, full metadata and all historical construction forecasts remain.
    #[doc(hidden)]
    pub fn body_covered_storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        without_payload(self.storage_partition()?, retained_payload(self)?)
    }

    /// The protocol forecast must also succeed before using this supplied-graph
    /// visitor. Foreign incoming request guards remain independently required.
    #[doc(hidden)]
    pub fn try_visit_completion_body_allocations<E>(
        &self,
        request: &RepositoryWorkspaceRequest,
        result: &RepositoryWorkspaceResult,
        entries: &[RepositoryWorkspaceEntry],
        visit: &mut impl FnMut(&RepositoryWorkspaceBody) -> Result<(), E>,
    ) -> Result<(), E> {
        self.try_visit_body_allocations(visit)?;
        request.operation.try_visit_body_allocations(visit)?;
        result.try_visit_body_allocations(visit)?;
        for entry in entries {
            if let RepositoryWorkspaceNode::File(body) = entry.node() {
                visit(body)?;
            }
        }
        Ok(())
    }

    /// The successor produced by `complete` shares this history's immutable
    /// reservation, initial state and record allocations. The old handle
    /// table remains separately live through replacement.
    #[doc(hidden)]
    pub fn shared_completion_history_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        let old_table = array_bytes::<Arc<RepositoryWorkspaceRecord>>(self.records.len())?;
        self.retention
            .metadata_bytes
            .checked_sub(old_table)
            .ok_or(RepositoryWorkspaceError::RetentionLimit)
    }

    /// This is allocation identity, not just equal replay contents.
    #[doc(hidden)]
    pub fn shares_completed_history(&self, next: &Self) -> bool {
        self.records.len().checked_add(1) == Some(next.records.len())
            && Arc::ptr_eq(&self.reservation, &next.reservation)
            && Arc::ptr_eq(&self.initial, &next.initial)
            && self
                .records
                .iter()
                .zip(next.records.iter())
                .all(|(prior, next)| Arc::ptr_eq(prior, next))
    }

    #[doc(hidden)]
    pub fn completion_body_covered_storage_partition(
        &self,
        request: &RepositoryWorkspaceRequest,
        result: &RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        entries: &[RepositoryWorkspaceEntry],
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let (storage, scratch) =
            self.completion_body_covered_storage_parts(request, result, mode, entries)?;
        storage.add_owned(scratch)
    }

    #[doc(hidden)]
    pub fn completion_body_covered_storage_parts(
        &self,
        request: &RepositoryWorkspaceRequest,
        result: &RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        entries: &[RepositoryWorkspaceEntry],
    ) -> Result<(RepositoryWorkspaceStoragePartition, usize), RepositoryWorkspaceError> {
        let (full, scratch) = self.completion_storage_parts(request, result, mode, entries)?;
        let mut payload = retained_payload(self)?;
        let mut visit = |body: &RepositoryWorkspaceBody| -> Result<(), RepositoryWorkspaceError> {
            payload = add(payload, body.len())?;
            Ok(())
        };
        request.operation.try_visit_body_allocations(&mut visit)?;
        result.try_visit_body_allocations(&mut visit)?;
        for entry in entries {
            if let RepositoryWorkspaceNode::File(body) = entry.node() {
                visit(body)?;
            }
        }
        Ok((without_payload(full, payload)?, scratch))
    }

    #[doc(hidden)]
    pub fn realization_body_covered_storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        without_payload(
            self.realization_storage_partition()?,
            retained_payload(self)?,
        )
    }
}

impl RepositoryWorkspaceRealization {
    #[doc(hidden)]
    pub fn try_visit_body_allocations<E>(
        &self,
        visit: &mut impl FnMut(&RepositoryWorkspaceBody) -> Result<(), E>,
    ) -> Result<(), E> {
        self.transcript.try_visit_body_allocations(visit)?;
        if let Some(marker) = self.created_repo_boundary() {
            let RepositoryWorkspaceNode::File(body) = marker.node() else {
                unreachable!("derived boundary must be an empty regular file");
            };
            visit(body)?;
        }
        Ok(())
    }

    #[doc(hidden)]
    pub fn body_covered_storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        without_payload(
            self.storage_partition()?,
            retained_payload(&self.transcript)?,
        )
    }
}

impl RepositoryWorkspaceEpoch {
    /// Returns the complete next native charge and the old metadata that
    /// must be covered separately while both projections are live.
    #[doc(hidden)]
    pub fn reserve_body_covered_epoch_transition(
        &self,
        reservation: &RepositoryWorkspaceReservation,
        root_mode: u16,
    ) -> Result<(usize, usize), RepositoryWorkspaceError> {
        let successor = self.reserve_body_covered_storage_partition(reservation, root_mode)?;
        Ok((
            successor.owned_bytes(),
            self.epoch_transition_overlap(None)?,
        ))
    }

    /// Keeps semantic ceilings and source/body coverage checks independent
    /// from native admission of the overlap.
    #[doc(hidden)]
    pub fn publish_body_covered_epoch_transition(
        &self,
        transcript: &RepositoryWorkspaceTranscript,
        completion_scratch: usize,
        live: &dyn Fn() -> bool,
    ) -> Result<(usize, usize), RepositoryWorkspaceError> {
        let successor = self.publish_body_covered_storage_partition_while(
            transcript,
            completion_scratch,
            live,
        )?;
        let slot = self.publish_slot(transcript)?;
        Ok((
            successor.owned_bytes(),
            self.epoch_transition_overlap(Some((slot, transcript)))?,
        ))
    }

    fn epoch_transition_overlap(
        &self,
        replacing: Option<(usize, &RepositoryWorkspaceTranscript)>,
    ) -> Result<usize, RepositoryWorkspaceError> {
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        // update clones every unchanged slot into a new table. Its forecast
        // already contains the new Vec/table transfer and all old history.
        let previous_table = add(
            std::mem::size_of::<Self>(),
            array_bytes::<RepositoryWorkspaceTranscript>(active.transcripts.len())?,
        )?;
        let Some((slot, successor)) = replacing else {
            return Ok(previous_table);
        };
        let prior = &active.transcripts[slot];
        // Structural prefix equality permits publication. Only the actual
        // shared allocation graph permits carrying forward its native credit.
        let shared = Arc::ptr_eq(&prior.reservation, &successor.reservation)
            && Arc::ptr_eq(&prior.initial, &successor.initial)
            && prior
                .records
                .iter()
                .zip(successor.records.iter())
                .all(|(prior, next)| Arc::ptr_eq(prior, next));
        let replaced_storage = if shared {
            array_bytes::<Arc<RepositoryWorkspaceRecord>>(prior.records.len())?
        } else {
            prior.retention.metadata_bytes
        };
        add(previous_table, replaced_storage)
    }

    fn body_payload_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        let mut payload = 0;
        if let Some(active) = &self.active {
            for transcript in active.transcripts.iter() {
                payload = add(payload, retained_payload(transcript)?)?;
            }
        }
        Ok(payload)
    }

    #[doc(hidden)]
    pub fn try_visit_body_allocations<E>(
        &self,
        visit: &mut impl FnMut(&RepositoryWorkspaceBody) -> Result<(), E>,
    ) -> Result<(), E> {
        if let Some(active) = &self.active {
            for transcript in active.transcripts.iter() {
                transcript.try_visit_body_allocations(visit)?;
            }
        }
        Ok(())
    }

    #[doc(hidden)]
    pub fn body_covered_storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        without_payload(self.storage_partition()?, self.body_payload_bytes()?)
    }

    #[doc(hidden)]
    pub fn reserve_body_covered_storage_partition(
        &self,
        reservation: &RepositoryWorkspaceReservation,
        root_mode: u16,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        without_payload(
            self.reserve_storage_partition(reservation, root_mode)?,
            self.body_payload_bytes()?,
        )
    }

    /// Validates the same reservation forecast before visiting its unchanged
    /// history. The new genesis contributes no body allocation.
    #[doc(hidden)]
    pub fn try_visit_reserve_body_allocations<E>(
        &self,
        reservation: &RepositoryWorkspaceReservation,
        root_mode: u16,
        visit: &mut impl FnMut(&RepositoryWorkspaceBody) -> Result<(), E>,
    ) -> Result<Result<(), RepositoryWorkspaceError>, E> {
        if let Err(error) = self.reserve_storage_partition(reservation, root_mode) {
            return Ok(Err(error));
        }
        self.try_visit_body_allocations(visit)?;
        Ok(Ok(()))
    }

    #[doc(hidden)]
    pub fn publish_body_covered_storage_partition(
        &self,
        transcript: &RepositoryWorkspaceTranscript,
        completion_scratch: usize,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        self.publish_body_covered_storage_partition_while(transcript, completion_scratch, &|| true)
    }

    fn publish_body_covered_storage_partition_while(
        &self,
        transcript: &RepositoryWorkspaceTranscript,
        completion_scratch: usize,
        live: &dyn Fn() -> bool,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let full =
            self.publish_storage_with_completion_scratch(transcript, completion_scratch, live)?;
        let slot = self.publish_slot(transcript)?;
        let mut payload = retained_payload(transcript)?;
        if let Some(active) = &self.active {
            for (index, old) in active.transcripts.iter().enumerate() {
                if index != slot {
                    payload = add(payload, retained_payload(old)?)?;
                }
            }
        }
        without_payload(full, payload)
    }

    #[doc(hidden)]
    pub fn try_visit_publish_body_allocations<E>(
        &self,
        transcript: &RepositoryWorkspaceTranscript,
        visit: &mut impl FnMut(&RepositoryWorkspaceBody) -> Result<(), E>,
    ) -> Result<Result<(), RepositoryWorkspaceError>, E> {
        if let Err(error) = self.publish_storage_partition(transcript) {
            return Ok(Err(error));
        }
        let slot = match self.publish_slot(transcript) {
            Ok(slot) => slot,
            Err(error) => return Ok(Err(error)),
        };
        if let Some(active) = &self.active {
            for (index, old) in active.transcripts.iter().enumerate() {
                if index != slot {
                    old.try_visit_body_allocations(visit)?;
                }
            }
        }
        transcript.try_visit_body_allocations(visit)?;
        Ok(Ok(()))
    }
}
