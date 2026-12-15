use std::cell::Cell;

use async_trait::async_trait;
use dice::DiceComputations;
use dice::InjectedKey;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use starlark_map::Equivalent;
use starlark_map::Hashed;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

use super::*;

mod body_coverage;
#[cfg(test)]
mod body_pool_work;
#[cfg(test)]
mod body_pool_work_tests;

const BODY_INDEX_CONTROL_BYTES: usize = 1024;

struct CompletionBodyIndexes {
    capacity: usize,
    scratch: usize,
}

type BodyIndexes<Key> = (
    SmallMap<Key, ()>,
    SmallSet<RepositoryWorkspaceBodyAllocation>,
);

fn body_index_scratch<Key>(capacity: usize) -> Result<usize, RepositoryWorkspaceError> {
    let bytes = |layout: Option<usize>| layout.ok_or(RepositoryWorkspaceError::RetentionLimit);
    add(
        add(
            bytes(SmallMap::<Key, ()>::storage_bytes_for_capacity(capacity))?,
            bytes(
                SmallMap::<RepositoryWorkspaceBodyAllocation, ()>::storage_bytes_for_capacity(
                    capacity,
                ),
            )?,
        )?,
        BODY_INDEX_CONTROL_BYTES,
    )
}

fn allocate_body_indexes<Key>(
    capacity: usize,
    scratch: usize,
) -> Result<BodyIndexes<Key>, RepositoryWorkspaceError> {
    let mut remaining = scratch
        .checked_sub(BODY_INDEX_CONTROL_BYTES)
        .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
    let mut charge = |_, bytes| -> Result<(), RepositoryWorkspaceError> {
        remaining = remaining
            .checked_sub(bytes)
            .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
        Ok(())
    };
    let contents = SmallMap::try_with_capacity_bounded(capacity, &mut charge)
        .map_err(|_| RepositoryWorkspaceError::RetentionLimit)?;
    let seen = SmallSet::try_with_capacity_bounded(capacity, &mut charge)
        .map_err(|_| RepositoryWorkspaceError::RetentionLimit)?;
    if remaining != 0 || contents.capacity() != capacity || seen.capacity() != capacity {
        return Err(RepositoryWorkspaceError::RetentionLimit);
    }
    Ok((contents, seen))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Allocative, dupe::Dupe)]
pub struct RepositoryWorkspaceRetention {
    state_versions: usize,
    executes: usize,
    metadata_bytes: usize,
    body_bytes: u64,
    body_allocations: usize,
}
impl RepositoryWorkspaceRetention {
    pub fn state_versions(self) -> usize {
        self.state_versions
    }
    pub fn executes(self) -> usize {
        self.executes
    }
    pub fn metadata_bytes(self) -> usize {
        self.metadata_bytes
    }
    pub fn body_bytes(self) -> u64 {
        self.body_bytes
    }
    /// Number of unique canonical body allocations paid by this history.
    #[doc(hidden)]
    pub fn body_allocation_count(self) -> usize {
        self.body_allocations
    }
    fn check(
        self,
        limits: RepositoryWorkspaceRetentionLimits,
        process: bool,
    ) -> Result<(), RepositoryWorkspaceError> {
        let minimum = self
            .state_versions
            .checked_mul(RepositoryWorkspaceState::minimum_metadata_bytes()?)
            .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
        if minimum > self.metadata_bytes
            || self.metadata_bytes > limits.metadata_bytes
            || self.body_bytes > limits.archive_body_bytes
            || (process && self.body_bytes > REPOSITORY_WORKSPACE_PROCESS_BODY_BYTES)
        {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        if self.executes > REPOSITORY_WORKSPACE_EXECUTES {
            return Err(RepositoryWorkspaceError::StateLimit);
        }
        Ok(())
    }

    fn check_completion(
        self,
        limits: RepositoryWorkspaceRetentionLimits,
        process: bool,
        scratch: usize,
    ) -> Result<(), RepositoryWorkspaceError> {
        self.check(limits, process)?;
        if add(self.metadata_bytes, scratch)? > limits.metadata_bytes {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct RepositoryWorkspaceRequest {
    reservation: Arc<RepositoryWorkspaceReservation>,
    index: usize,
    predecessor: Arc<RepositoryWorkspaceState>,
    operation: RepositoryWorkspaceOperation,
}
impl RepositoryWorkspaceRequest {
    /// Exact comparison whose every state edge uses the caller's bounded
    /// comparator. No digest substitutes for structural equality.
    #[doc(hidden)]
    pub fn try_eq_with_states<E>(
        &self,
        other: &Self,
        compare: &mut impl FnMut(
            crate::RepositoryWorkspaceReadViewStateRef<'_>,
            crate::RepositoryWorkspaceReadViewStateRef<'_>,
        ) -> Result<bool, E>,
    ) -> Result<bool, E> {
        let Self {
            reservation,
            index,
            predecessor,
            operation,
        } = self;
        let Self {
            reservation: other_reservation,
            index: other_index,
            predecessor: other_predecessor,
            operation: other_operation,
        } = other;
        if reservation != other_reservation || index != other_index {
            return Ok(false);
        }
        if !compare(
            RepositoryWorkspaceReadViewStateRef::Workspace(predecessor),
            RepositoryWorkspaceReadViewStateRef::Workspace(other_predecessor),
        )? {
            return Ok(false);
        }
        operation.try_eq_with_states(other_operation, compare)
    }

    pub fn reservation(&self) -> &Arc<RepositoryWorkspaceReservation> {
        &self.reservation
    }
    pub fn index(&self) -> usize {
        self.index
    }
    pub fn predecessor(&self) -> &Arc<RepositoryWorkspaceState> {
        &self.predecessor
    }
    pub fn operation(&self) -> &RepositoryWorkspaceOperation {
        &self.operation
    }

    /// Complete conservative native request guard. Equal foreign owners are
    /// charged fully until protocol completion replaces them; sharing may be
    /// overcounted, never silently omitted.
    #[doc(hidden)]
    pub fn storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let mut bytes = add(
            std::mem::size_of::<Self>(),
            add(
                self.reservation.retained_storage_bytes()?,
                add(
                    self.predecessor.storage_partition()?.owned_bytes(),
                    self.operation.metadata()?,
                )?,
            )?,
        )?;
        let mut failure = None;
        self.operation.bodies(&mut |body| {
            if failure.is_none() {
                match add(bytes, body.retained_storage_bytes()) {
                    Ok(next) => bytes = next,
                    Err(error) => failure = Some(error),
                }
            }
        });
        if let Some(error) = failure {
            return Err(error);
        }
        RepositoryWorkspaceStoragePartition::new(
            bytes,
            read_views::source_storage_bytes(|visit| {
                self.visit_read_views(&mut |view| visit(view))
            })?,
        )
    }
    pub fn retained_storage_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        self.storage_partition()?.total_bytes()
    }
    pub fn visit_read_views(&self, visit: &mut impl FnMut(&RepositoryWorkspaceReadView)) {
        self.predecessor.visit_read_views(visit);
        self.operation.visit_read_views(visit)
    }
    /// Prepay the candidate Vec before calling source_candidates; no source body is copied.
    pub fn source_candidates_storage_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        state_sources::BindingSelection::new(
            &self.reservation,
            &[],
            self.predecessor
                .source_bindings()
                .iter()
                .chain(self.operation.direct_source_candidates()),
        )?;
        let count = self
            .predecessor
            .source_bindings()
            .len()
            .checked_add(self.operation.direct_source_candidates().count())
            .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
        let mut bytes = array_bytes::<RepositoryWorkspaceReadView>(count)?;
        for view in self
            .predecessor
            .source_bindings()
            .iter()
            .chain(self.operation.direct_source_candidates())
        {
            bytes = add(bytes, view.storage_partition()?.owned_bytes())?;
        }
        Ok(bytes)
    }
    pub fn source_candidates(
        &self,
    ) -> Result<Vec<RepositoryWorkspaceReadView>, RepositoryWorkspaceError> {
        self.source_candidates_storage_bytes()?;
        let capacity = add(
            self.predecessor.source_bindings().len(),
            self.operation.direct_source_candidates().count(),
        )?;
        let mut rows = Vec::with_capacity(capacity);
        for view in self
            .predecessor
            .source_bindings()
            .iter()
            .chain(self.operation.direct_source_candidates())
        {
            if !rows.iter().any(|old| old == view) {
                rows.push(view.clone());
            }
        }
        Ok(rows)
    }
    pub fn with_symlink_source(
        mut self,
        source: RepositoryWorkspaceReadView,
    ) -> Result<Self, RepositoryWorkspaceError> {
        let RepositoryWorkspaceOperation::Symlink { source: slot, .. } = &mut self.operation else {
            return Err(RepositoryWorkspaceError::InvalidOperation);
        };
        if source.source_state().is_none() {
            return Err(RepositoryWorkspaceError::InvalidOperation);
        }
        *slot = Some(source);
        Self::validate_symlink(&self.reservation, &self.operation)?;
        Ok(self)
    }
    fn validate_symlink(
        reservation: &RepositoryWorkspaceReservation,
        operation: &RepositoryWorkspaceOperation,
    ) -> Result<(), RepositoryWorkspaceError> {
        let RepositoryWorkspaceOperation::Symlink { target, source, .. } = operation else {
            return Ok(());
        };
        if let Some(view) = source {
            state_sources::BindingSelection::new(reservation, &[], std::iter::once(view))?;
            if !target.as_path().starts_with(view.display_root().as_path()) {
                return Err(RepositoryWorkspaceError::InvalidPath);
            }
        } else if !target
            .as_path()
            .starts_with(reservation.display_root().as_path())
        {
            return Err(RepositoryWorkspaceError::InvalidPath);
        }
        Ok(())
    }
    /// Rehome an independently validated equal source projection without
    /// changing argv/env/cwd or copying any source body. Core checks full Eq.
    pub fn with_read_views(
        mut self,
        manifest: RepositoryWorkspaceReadViewManifest,
    ) -> Result<Self, RepositoryWorkspaceError> {
        manifest.validate_for(&self.reservation)?;
        let RepositoryWorkspaceOperation::Execute(execute) = self.operation else {
            return Err(RepositoryWorkspaceError::InvalidOperation);
        };
        self.operation = RepositoryWorkspaceOperation::Execute(execute.with_read_views(manifest)?);
        Ok(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct RepositoryWorkspaceRecord {
    request: RepositoryWorkspaceRequest,
    result: RepositoryWorkspaceResult,
    next: Arc<RepositoryWorkspaceState>,
}
impl RepositoryWorkspaceRecord {
    /// Exact comparison whose every state edge uses the caller's bounded
    /// comparator. No digest substitutes for structural equality.
    #[doc(hidden)]
    pub(super) fn try_eq_with_states<E>(
        &self,
        other: &Self,
        compare: &mut impl FnMut(
            crate::RepositoryWorkspaceReadViewStateRef<'_>,
            crate::RepositoryWorkspaceReadViewStateRef<'_>,
        ) -> Result<bool, E>,
    ) -> Result<bool, E> {
        let Self {
            request,
            result,
            next,
        } = self;
        let Self {
            request: other_request,
            result: other_result,
            next: other_next,
        } = other;
        if !request.try_eq_with_states(other_request, compare)? || result != other_result {
            return Ok(false);
        }
        compare(
            RepositoryWorkspaceReadViewStateRef::Workspace(next),
            RepositoryWorkspaceReadViewStateRef::Workspace(other_next),
        )
    }

    pub fn request(&self) -> &RepositoryWorkspaceRequest {
        &self.request
    }
    pub fn result(&self) -> &RepositoryWorkspaceResult {
        &self.result
    }
    pub fn next(&self) -> &Arc<RepositoryWorkspaceState> {
        &self.next
    }
}

#[derive(Debug, Clone, Allocative, dupe::Dupe)]
pub struct RepositoryWorkspaceTranscript {
    reservation: Arc<RepositoryWorkspaceReservation>,
    initial: Arc<RepositoryWorkspaceState>,
    records: Arc<[Arc<RepositoryWorkspaceRecord>]>,
    retention: RepositoryWorkspaceRetention,
}
impl PartialEq for RepositoryWorkspaceTranscript {
    fn eq(&self, other: &Self) -> bool {
        self.reservation == other.reservation
            && self.retention == other.retention
            && self.initial == other.initial
            && self.records == other.records
    }
}
impl Eq for RepositoryWorkspaceTranscript {}

/// A validated successor with canonical body handles and its original input
/// allocations. Preparing it retires both body indexes before construction.
#[must_use]
#[doc(hidden)]
pub struct PreparedRepositoryWorkspaceCompletion<'a> {
    previous: &'a RepositoryWorkspaceTranscript,
    request: RepositoryWorkspaceRequest,
    result: RepositoryWorkspaceResult,
    mode: RepositoryWorkspaceMode,
    entries: Vec<RepositoryWorkspaceEntry>,
    retention: RepositoryWorkspaceRetention,
}

impl PreparedRepositoryWorkspaceCompletion<'_> {
    /// The exact bound request will not compare source views during finish.
    #[doc(hidden)]
    pub fn finish_without_source_comparison(&self) -> bool {
        self.request.predecessor().source_bindings().is_empty()
            && self
                .request
                .operation()
                .direct_source_candidates()
                .next()
                .is_none()
    }

    /// Construct the immutable successor after its retained storage is admitted.
    pub fn finish(self) -> Result<RepositoryWorkspaceTranscript, RepositoryWorkspaceError> {
        let Self {
            previous,
            request,
            result,
            mode,
            entries,
            retention,
        } = self;
        let sources = state_sources::BindingSelection::for_request(&request, &entries)?.into_vec();
        let next = Arc::new(RepositoryWorkspaceState::from_admitted_with_sources(
            previous.reservation.clone(),
            mode,
            entries,
            sources,
        ));
        let mut records = Vec::with_capacity(previous.records.len() + 1);
        records.extend(previous.records.iter().cloned());
        records.push(Arc::new(RepositoryWorkspaceRecord {
            request,
            result,
            next,
        }));
        Ok(RepositoryWorkspaceTranscript {
            reservation: previous.reservation.clone(),
            initial: previous.initial.clone(),
            records: records.into(),
            retention,
        })
    }
}

impl RepositoryWorkspaceTranscript {
    /// Exact comparison whose every state edge uses the caller's bounded
    /// comparator. No digest substitutes for structural equality.
    #[doc(hidden)]
    pub fn try_eq_with_states<E>(
        &self,
        other: &Self,
        compare: &mut impl FnMut(
            crate::RepositoryWorkspaceReadViewStateRef<'_>,
            crate::RepositoryWorkspaceReadViewStateRef<'_>,
        ) -> Result<bool, E>,
    ) -> Result<bool, E> {
        let Self {
            reservation,
            initial,
            records,
            retention,
            ..
        } = self;
        let Self {
            reservation: other_reservation,
            initial: other_initial,
            records: other_records,
            retention: other_retention,
            ..
        } = other;
        if reservation != other_reservation
            || retention != other_retention
            || records.len() != other_records.len()
        {
            return Ok(false);
        }
        if !compare(
            RepositoryWorkspaceReadViewStateRef::Workspace(initial),
            RepositoryWorkspaceReadViewStateRef::Workspace(other_initial),
        )? {
            return Ok(false);
        }
        for (record, other) in records.iter().zip(other_records.iter()) {
            if !record.try_eq_with_states(other, compare)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn new(
        reservation: Arc<RepositoryWorkspaceReservation>,
        root_mode: u16,
    ) -> Result<Self, RepositoryWorkspaceError> {
        let budget = reservation.limits;
        Self::new_with_budget(reservation, root_mode, budget)
    }
    fn initial_retention(
        reservation: &RepositoryWorkspaceReservation,
        root_mode: u16,
        budget: RepositoryWorkspaceRetentionLimits,
    ) -> Result<(RepositoryWorkspaceEntry, RepositoryWorkspaceRetention), RepositoryWorkspaceError>
    {
        let root = RepositoryWorkspaceEntry::new(
            "".into(),
            root_mode,
            RepositoryWorkspaceNode::Directory,
        )?;
        let entries = [root];
        let metadata = RepositoryWorkspaceState::validate(
            reservation,
            RepositoryWorkspaceMode::Archive,
            &entries,
        )?;
        let retention = RepositoryWorkspaceRetention {
            state_versions: 1,
            executes: 0,
            metadata_bytes: add(
                metadata,
                add(
                    array_bytes::<RepositoryWorkspaceEntry>(1)?,
                    add(std::mem::size_of::<Self>(), reservation.metadata()?)?,
                )?,
            )?,
            body_bytes: 0,
            body_allocations: 0,
        };
        retention.check(budget, false)?;
        Ok((entries.into_iter().next().unwrap(), retention))
    }

    /// Natural producer bound before creating an empty transcript. Includes
    /// initial Vec/Arc transfer overlap and the complete reservation guard.
    #[doc(hidden)]
    pub fn initial_storage_bytes(
        reservation: &RepositoryWorkspaceReservation,
        root_mode: u16,
    ) -> Result<usize, RepositoryWorkspaceError> {
        Ok(
            Self::initial_retention(reservation, root_mode, reservation.limits)?
                .1
                .metadata_bytes,
        )
    }

    fn new_with_budget(
        reservation: Arc<RepositoryWorkspaceReservation>,
        root_mode: u16,
        budget: RepositoryWorkspaceRetentionLimits,
    ) -> Result<Self, RepositoryWorkspaceError> {
        let (root, retention) = Self::initial_retention(&reservation, root_mode, budget)?;
        let entries = [root];
        let initial = Arc::new(RepositoryWorkspaceState::from_admitted(
            reservation.clone(),
            RepositoryWorkspaceMode::Archive,
            entries.into(),
        ));
        Ok(Self {
            reservation,
            initial,
            records: Arc::from([]),
            retention,
        })
    }
    pub fn reservation(&self) -> &Arc<RepositoryWorkspaceReservation> {
        &self.reservation
    }
    pub fn records(&self) -> &[Arc<RepositoryWorkspaceRecord>] {
        &self.records
    }
    pub fn initial(&self) -> &Arc<RepositoryWorkspaceState> {
        &self.initial
    }
    pub fn current(&self) -> &Arc<RepositoryWorkspaceState> {
        self.records
            .last()
            .map_or(&self.initial, |record| &record.next)
    }
    pub fn retention(&self) -> RepositoryWorkspaceRetention {
        self.retention
    }
    pub fn request(
        &self,
        operation: RepositoryWorkspaceOperation,
    ) -> Result<RepositoryWorkspaceRequest, RepositoryWorkspaceError> {
        self.request_at(self.records.len(), operation)
    }
    /// Loading reconstructs requests from the exact state at each original
    /// operation index. New equal argv at a NEW index has no replay record.
    pub fn request_at(
        &self,
        index: usize,
        operation: RepositoryWorkspaceOperation,
    ) -> Result<RepositoryWorkspaceRequest, RepositoryWorkspaceError> {
        let predecessor = self.validate_request_at(index, &operation)?;
        Ok(RepositoryWorkspaceRequest {
            reservation: self.reservation.clone(),
            index,
            predecessor: predecessor.clone(),
            operation,
        })
    }
    fn validate_request_at(
        &self,
        index: usize,
        operation: &RepositoryWorkspaceOperation,
    ) -> Result<&Arc<RepositoryWorkspaceState>, RepositoryWorkspaceError> {
        operation.validate()?;
        let predecessor = if index == 0 {
            &self.initial
        } else {
            &self
                .records
                .get(index - 1)
                .ok_or(RepositoryWorkspaceError::WrongIndex)?
                .next
        };
        if index > self.records.len() {
            return Err(RepositoryWorkspaceError::WrongIndex);
        }
        let path = match operation {
            RepositoryWorkspaceOperation::File { path, .. }
            | RepositoryWorkspaceOperation::Template { path, .. }
            | RepositoryWorkspaceOperation::Symlink { path, .. }
            | RepositoryWorkspaceOperation::Read(path)
            | RepositoryWorkspaceOperation::Exists(path)
            | RepositoryWorkspaceOperation::Delete(path) => Some(path.as_str()),
            _ => None,
        };
        if let Some(path) = path {
            let root_len = self
                .reservation
                .display_root
                .as_path()
                .to_str()
                .ok_or(RepositoryWorkspaceError::InvalidPath)?
                .len();
            let suffix = if path.is_empty() {
                0
            } else {
                add(path.len(), 1)?
            };
            if add(root_len, suffix)? > 4096
                || (predecessor.mode() == RepositoryWorkspaceMode::Process
                    && !path.is_empty()
                    && path.split('/').count() > 64)
            {
                return Err(RepositoryWorkspaceError::StateLimit);
            }
        }
        if let RepositoryWorkspaceOperation::Execute(execute) = operation {
            execute.read_views().validate_for(&self.reservation)?;
            let cwd = execute.working_directory();
            if cwd.namespace()
                != slug_workspace_v2::PathObservationNamespace::Materialization(
                    self.reservation.instance,
                )
                || !cwd
                    .path()
                    .as_path()
                    .starts_with(self.reservation.display_root.as_path())
            {
                return Err(RepositoryWorkspaceError::InvalidOperation);
            }
            let relative = cwd
                .path()
                .as_path()
                .strip_prefix(self.reservation.display_root.as_path())
                .map_err(|_| RepositoryWorkspaceError::InvalidOperation)?;
            if cwd.path_str().len() > 4096 || relative.components().count() > 64 {
                return Err(RepositoryWorkspaceError::StateLimit);
            }
            // First capability admits writable repository cwd/root descendants
            // only. Foreign/Host cwd needs a separately tracked read-only binding
            // contract; Host Path/Label argv remains ordinary request data.
            if self.retention.executes >= REPOSITORY_WORKSPACE_EXECUTES
                && self.records[..index]
                    .iter()
                    .filter(|record| {
                        matches!(
                            &record.request.operation,
                            RepositoryWorkspaceOperation::Execute(_)
                        )
                    })
                    .count()
                    >= REPOSITORY_WORKSPACE_EXECUTES
            {
                return Err(RepositoryWorkspaceError::StateLimit);
            }
            // A completed Execute at this index also proves Process admission
            // for its exact Archive predecessor. Replay still compares the
            // entire request. New transitions must check the stricter limits.
            if predecessor.mode() == RepositoryWorkspaceMode::Archive
                && !self.records.get(index).is_some_and(|record| {
                    Arc::ptr_eq(&record.request.predecessor, predecessor)
                        && matches!(
                            &record.request.operation,
                            RepositoryWorkspaceOperation::Execute(_)
                        )
                })
            {
                RepositoryWorkspaceState::validate_base(
                    &self.reservation,
                    RepositoryWorkspaceMode::Process,
                    predecessor.entries(),
                )?;
                state_sources::BindingSelection::for_state(predecessor)?;
            }
            // Check ALL retained history, not just the latest body lengths.
            self.retention.check(self.reservation.limits, true)?;
        }
        RepositoryWorkspaceRequest::validate_symlink(&self.reservation, operation)?;
        Ok(predecessor)
    }
    /// A fresh request on this exact reservation and immutable predecessor.
    /// Any replay or independently allocated owner needs full comparison.
    #[doc(hidden)]
    pub fn is_exact_next_request(&self, request: &RepositoryWorkspaceRequest) -> bool {
        request.index == self.records.len()
            && Arc::ptr_eq(&request.reservation, &self.reservation)
            && Arc::ptr_eq(&request.predecessor, self.current())
    }

    pub fn replay(
        &self,
        request: &RepositoryWorkspaceRequest,
    ) -> Result<Option<&RepositoryWorkspaceRecord>, RepositoryWorkspaceError> {
        if request.reservation != self.reservation {
            return Err(RepositoryWorkspaceError::ForeignReservation);
        }
        let predecessor = if request.index == 0 {
            &self.initial
        } else {
            &self
                .records
                .get(request.index - 1)
                .ok_or(RepositoryWorkspaceError::WrongIndex)?
                .next
        };
        if &request.predecessor != predecessor {
            return Err(RepositoryWorkspaceError::ForeignPredecessor);
        }
        match self.records.get(request.index) {
            Some(record) if &record.request == request => Ok(Some(record.as_ref())),
            Some(_) => Err(RepositoryWorkspaceError::ReplayConflict),
            None if request.index == self.records.len() => Ok(None),
            None => Err(RepositoryWorkspaceError::WrongIndex),
        }
    }

    /// Bind an exact next request to this transcript's retained owners.
    /// An exact replay returns `None` without rebinding its history.
    #[doc(hidden)]
    pub fn bind_next_request(
        &self,
        mut request: RepositoryWorkspaceRequest,
    ) -> Result<Option<RepositoryWorkspaceRequest>, RepositoryWorkspaceError> {
        if self.replay(&request)?.is_some() {
            return Ok(None);
        }
        // Release the equal aliases while retaining the transcript's already
        // charged reservation, predecessor bodies and descriptor guards.
        request.reservation = self.reservation.clone();
        request.predecessor = self.current().clone();
        Ok(Some(request))
    }

    fn visit_bodies(&self, visit: &mut impl FnMut(&RepositoryWorkspaceBody)) {
        let mut state_bodies = |state: &RepositoryWorkspaceState| {
            for entry in state.entries() {
                if let RepositoryWorkspaceNode::File(body) = entry.node() {
                    visit(body);
                }
            }
        };
        state_bodies(&self.initial);
        for record in self.records.iter() {
            state_bodies(&record.next);
        }
        for record in self.records.iter() {
            record.request.operation.bodies(visit);
            record.result.bodies(visit);
        }
    }
    fn completion_metadata(
        &self,
        request: &RepositoryWorkspaceRequest,
        result: &RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        entries: &[RepositoryWorkspaceEntry],
        budget: RepositoryWorkspaceRetentionLimits,
        process_body_limit: u64,
    ) -> Result<(RepositoryWorkspaceRetention, Option<CompletionBodyIndexes>), RepositoryWorkspaceError> {
        if self.replay(request)?.is_some() {
            return Err(RepositoryWorkspaceError::WrongIndex);
        }
        let execute = matches!(&request.operation, RepositoryWorkspaceOperation::Execute(_));
        if mode
            != if execute {
                RepositoryWorkspaceMode::Process
            } else {
                self.current().mode()
            }
        {
            return Err(RepositoryWorkspaceError::InvalidMode);
        }
        let state_metadata = add(
            RepositoryWorkspaceState::validate_base(&self.reservation, mode, entries)?,
            state_sources::BindingSelection::for_request(request, entries)?.owned_bytes()?,
        )?;
        let current = self.records.last().map(|record| record.next.as_ref());
        let reuse_body_pool = validate_result(request, result, entries, current)?;
        let body_indexes = if reuse_body_pool {
            None
        } else {
            // Earlier states may reference the same canonical allocation
            // many times without needing more lookup table entries.
            let mut capacity = self.retention.body_allocations;
            request.operation.bodies(&mut |_| capacity = capacity.saturating_add(1));
            result.bodies(&mut |_| capacity = capacity.saturating_add(1));
            capacity = add(
                capacity,
                entries.iter()
                    .filter(|entry| matches!(entry.node(), RepositoryWorkspaceNode::File(_)))
                    .count(),
            )?;
            Some(CompletionBodyIndexes {
                capacity,
                scratch: body_index_scratch::<RepositoryWorkspaceBody>(capacity)?,
            })
        };
        let mut retention = self.retention;
        retention.state_versions = add(retention.state_versions, 1)?;
        if matches!(&request.operation, RepositoryWorkspaceOperation::Execute(_)) {
            retention.executes = add(retention.executes, 1)?;
        }
        // New Vec and Arc slice coexist during transfer. Old records are Arc
        // handles: no deep CompactString/SmallMap clone occurs on append.
        let table = array_bytes::<Arc<RepositoryWorkspaceRecord>>(add(self.records.len(), 1)?)?;
        let record_metadata = add(
            add(table, table)?,
            add(
                array_bytes::<RepositoryWorkspaceRecord>(1)?,
                add(request.operation.metadata()?, result.metadata()?)?,
            )?,
        )?;
        retention.metadata_bytes = add(
            retention.metadata_bytes,
            add(state_metadata, record_metadata)?,
        )?;
        retention.check_completion(
            budget,
            mode == RepositoryWorkspaceMode::Process,
            body_indexes.as_ref().map_or(0, |indexes| indexes.scratch),
        )?;
        if mode == RepositoryWorkspaceMode::Process && retention.body_bytes > process_body_limit {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        Ok((retention, body_indexes))
    }

    /// Conservative complete native lifetime guard. Projected source allocations are reported
    /// separately; the borrowed walk reads lengths and never copies bodies.
    #[doc(hidden)]
    pub fn storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let owned = add(
            self.retention.metadata_bytes,
            usize::try_from(self.retention.body_bytes)
                .map_err(|_| RepositoryWorkspaceError::RetentionLimit)?,
        )?;
        RepositoryWorkspaceStoragePartition::new(
            owned,
            read_views::source_storage_bytes(|visit| {
                self.visit_read_views(&mut |view| visit(view))
            })?,
        )
    }
    pub fn retained_storage_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        self.storage_partition()?.total_bytes()
    }
    pub fn visit_read_views(&self, visit: &mut impl FnMut(&RepositoryWorkspaceReadView)) {
        self.initial.visit_read_views(visit);
        for record in self.records.iter() {
            record.request.visit_read_views(visit);
            record.next.visit_read_views(visit);
        }
    }

    /// Bound a complete successor and its construction scratch before native
    /// admission. The old transcript and incoming buffers need their own live
    /// guards throughout completion. New body occurrences pay full Arc layout;
    /// actual canonicalization may reuse storage and retain less. This forecast
    /// does not substitute for completion's semantic or unique-body admission.
    #[doc(hidden)]
    pub fn completion_storage_partition(
        &self,
        request: &RepositoryWorkspaceRequest,
        result: &RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        entries: &[RepositoryWorkspaceEntry],
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let (storage, scratch) = self.completion_storage_parts(request, result, mode, entries)?;
        storage.add_owned(scratch)
    }

    /// Split the successor forecast from its operation-local body lookup tables.
    /// Native callers may admit them across the two phases of completion.
    #[doc(hidden)]
    pub fn completion_storage_parts(
        &self,
        request: &RepositoryWorkspaceRequest,
        result: &RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        entries: &[RepositoryWorkspaceEntry],
    ) -> Result<(RepositoryWorkspaceStoragePartition, usize), RepositoryWorkspaceError> {
        let (retention, body_indexes) = self.completion_metadata(
            request,
            result,
            mode,
            entries,
            self.reservation.limits,
            REPOSITORY_WORKSPACE_PROCESS_BODY_BYTES,
        )?;
        let mut bytes = add(
            retention.metadata_bytes,
            usize::try_from(retention.body_bytes)
                .map_err(|_| RepositoryWorkspaceError::RetentionLimit)?,
        )?;
        let mut charge = |body: &RepositoryWorkspaceBody| {
            bytes = add(bytes, body.retained_storage_bytes())?;
            Ok(())
        };
        // bodies() is intentionally allocation-free; retain the first checked
        // arithmetic error rather than allocating an auxiliary body set.
        let mut failure = None;
        let mut visit = |body: &RepositoryWorkspaceBody| {
            if failure.is_none() {
                failure = charge(body).err();
            }
        };
        request.operation.bodies(&mut visit);
        result.bodies(&mut visit);
        for entry in entries {
            if let RepositoryWorkspaceNode::File(body) = entry.node() {
                visit(body);
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        let next_sources = state_sources::BindingSelection::for_request(request, entries)?;
        let sources = read_views::source_storage_bytes(|visit| {
            self.visit_read_views(&mut |view| visit(view));
            request.visit_read_views(&mut |view| visit(view));
            next_sources.visit(&mut |view| visit(view));
        })?;
        Ok((
            RepositoryWorkspaceStoragePartition::new(bytes, sources)?,
            body_indexes.map_or(0, |indexes| indexes.scratch),
        ))
    }
    pub fn completion_storage_bytes(
        &self,
        request: &RepositoryWorkspaceRequest,
        result: &RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        entries: &[RepositoryWorkspaceEntry],
    ) -> Result<usize, RepositoryWorkspaceError> {
        self.completion_storage_partition(request, result, mode, entries)?
            .total_bytes()
    }

    /// Incoming snapshot/argv/source buffers MUST already be credited by their
    /// producer. This method forecasts its own retained arrays and scratch before
    /// allocation; failed admission never publishes a partial record. Body reuse
    /// follows complete byte comparison and releases equal foreign allocations.
    pub fn complete(
        &self,
        request: RepositoryWorkspaceRequest,
        result: RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        entries: Vec<RepositoryWorkspaceEntry>,
    ) -> Result<Self, RepositoryWorkspaceError> {
        self.complete_with_budget(
            request,
            result,
            mode,
            entries,
            self.reservation.limits,
            REPOSITORY_WORKSPACE_PROCESS_BODY_BYTES,
        )
    }
    fn complete_with_budget(
        &self,
        request: RepositoryWorkspaceRequest,
        result: RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        entries: Vec<RepositoryWorkspaceEntry>,
        budget: RepositoryWorkspaceRetentionLimits,
        process_body_limit: u64,
    ) -> Result<Self, RepositoryWorkspaceError> {
        self.prepare_completion_with_budget(request, result, mode, entries, budget, process_body_limit)?
            .finish()
    }

    /// Validate and canonicalize already credited inputs using the admitted
    /// comparison workspaces. The successor arrays are created only by `finish`.
    #[doc(hidden)]
    pub fn prepare_completion(
        &self,
        request: RepositoryWorkspaceRequest,
        result: RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        entries: Vec<RepositoryWorkspaceEntry>,
    ) -> Result<PreparedRepositoryWorkspaceCompletion<'_>, RepositoryWorkspaceError> {
        self.prepare_completion_with_budget(
            request,
            result,
            mode,
            entries,
            self.reservation.limits,
            REPOSITORY_WORKSPACE_PROCESS_BODY_BYTES,
        )
    }

    fn prepare_completion_with_budget(
        &self,
        request: RepositoryWorkspaceRequest,
        mut result: RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        mut entries: Vec<RepositoryWorkspaceEntry>,
        budget: RepositoryWorkspaceRetentionLimits,
        process_body_limit: u64,
    ) -> Result<PreparedRepositoryWorkspaceCompletion<'_>, RepositoryWorkspaceError> {
        let mut request = self
            .bind_next_request(request)?
            .ok_or(RepositoryWorkspaceError::WrongIndex)?;
        let (mut retention, body_indexes) = self.completion_metadata(
            &request,
            &result,
            mode,
            &entries,
            budget,
            process_body_limit,
        )?;
        let prepared = |request, result, entries, retention| PreparedRepositoryWorkspaceCompletion {
            previous: self,
            request,
            result,
            mode,
            entries,
            retention,
        };
        let Some(CompletionBodyIndexes { capacity, scratch }) = body_indexes else {
            return Ok(prepared(request, result, entries, retention));
        };
        let (mut pool, mut seen) =
            allocate_body_indexes::<RepositoryWorkspaceBody>(capacity, scratch)?;
        let mut foreign_count = false;
        self.visit_bodies(&mut |body| {
            let allocation = body.allocation_identity();
            if seen.len() == self.retention.body_allocations {
                // A retained allocation must be covered before it can grow a
                // table, even if the incoming records could pay for it.
                foreign_count |= !seen.contains(&allocation);
            } else if seen.insert(allocation) {
                #[cfg(test)]
                body_pool_work::record(body_pool_work::Kind::Seed, 0);
                pool.insert_hashed(Hashed::new_unchecked(body.routing_hash(), body.clone()), ());
            }
        });
        if foreign_count || seen.len() != self.retention.body_allocations {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        // Initial seen entries may name equal foreign allocations whose keys
        // pool.insert did not retain. Only pool-owned canonical keys witness
        // reuse; their strong Arcs prevent address reuse throughout completion.
        // Clearing retains the fresh capacity and resets the index's slots.
        // Every incoming reference can add at most one key to each table.
        seen.clear();
        for body in pool.keys() {
            seen.insert(body.allocation_identity());
        }
        let mut canonicalize =
            |body: &mut RepositoryWorkspaceBody| -> Result<(), RepositoryWorkspaceError> {
                if seen.contains(&body.allocation_identity()) {
                    return Ok(());
                }
                #[cfg(test)]
                body_pool_work::record(body_pool_work::Kind::Canonical, 0);
                if let Some((_, shared, _)) =
                    pool.get_full_hashed(Hashed::new_unchecked(body.routing_hash(), &*body))
                {
                    *body = shared.clone();
                } else {
                    retention.body_allocations = add(retention.body_allocations, 1)?;
                    retention.body_bytes = retention
                        .body_bytes
                        .checked_add(body.len() as u64)
                        .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
                    let owner = body.control_storage_bytes();
                    retention.metadata_bytes = add(retention.metadata_bytes, owner)?;
                    retention.check_completion(
                        budget,
                        mode == RepositoryWorkspaceMode::Process,
                        scratch,
                    )?;
                    if mode == RepositoryWorkspaceMode::Process
                        && retention.body_bytes > process_body_limit
                    {
                        return Err(RepositoryWorkspaceError::RetentionLimit);
                    }
                    #[cfg(test)]
                    body_pool_work::record(body_pool_work::Kind::Canonical, 0);
                    pool.insert_hashed(
                        Hashed::new_unchecked(body.routing_hash(), body.clone()),
                        (),
                    );
                }
                seen.insert(body.allocation_identity());
                Ok(())
            };
        request.operation.bodies_mut(&mut canonicalize)?;
        if let Some(body) = result.body_mut() {
            canonicalize(body)?;
        }
        for entry in &mut entries {
            if let Some(body) = entry.body_mut() {
                canonicalize(body)?;
            }
        }
        Ok(prepared(request, result, entries, retention))
    }
    /// Complete retained realization plus fixed digest construction scratch.
    /// Native producers reserve this before realization clones or digest output.
    pub fn realization_storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        self.storage_partition()?
            .add_owned(std::mem::size_of::<RepositoryWorkspaceRealization>() + 256)
    }
    pub fn realization_storage_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        self.realization_storage_partition()?.total_bytes()
    }
    pub fn realize(
        &self,
        consumed: usize,
    ) -> Result<RepositoryWorkspaceRealization, RepositoryWorkspaceError> {
        let realization = self.realize_for_seal(consumed)?;
        realization.source_identity();
        Ok(realization)
    }

    /// Native sealing can feed the digest from its verified file reads.
    #[doc(hidden)]
    pub fn realize_for_seal(
        &self,
        consumed: usize,
    ) -> Result<RepositoryWorkspaceRealization, RepositoryWorkspaceError> {
        if consumed != self.records.len() {
            return Err(RepositoryWorkspaceError::UnusedRecords);
        }
        Ok(RepositoryWorkspaceRealization {
            transcript: self.clone(),
            created_boundary: None,
            source_identity: Default::default(),
        })
    }

    /// Complete a successful original repository rule, leaving its authored
    /// operation history intact and including Bazel's default root boundary.
    #[doc(hidden)]
    pub fn realize_successful_repository_for_seal(
        &self,
        consumed: usize,
    ) -> Result<RepositoryWorkspaceRealization, RepositoryWorkspaceError> {
        let mut realization = self.realize_for_seal(consumed)?;
        let state = self.current();
        if state.needs_default_repo_boundary()? {
            let (retained_bytes, scratch_bytes) = state.repo_boundary_storage()?;
            let peak = add(retained_bytes, scratch_bytes)?;
            if add(self.retention.metadata_bytes, peak)? > self.reservation.limits.metadata_bytes()
            {
                return Err(RepositoryWorkspaceError::RetentionLimit);
            }
            let entry = RepositoryWorkspaceEntry::new(
                state::REPO_BOUNDARY.into(),
                0o644,
                RepositoryWorkspaceNode::File(RepositoryWorkspaceBody::from_arc(Arc::from(
                    &b""[..],
                ))),
            )?;
            realization.created_boundary = Some(CreatedRepoBoundary {
                final_state: Arc::new(state.with_default_repo_boundary(entry)?),
                retained_bytes,
                scratch_bytes,
            });
        }
        Ok(realization)
    }

    fn is_pinned_archive(&self) -> bool {
        if self.current().mode() != RepositoryWorkspaceMode::Archive
            || !self.current().source_bindings().is_empty()
        {
            return false;
        }
        let mut archives =
            self.records
                .iter()
                .filter_map(|record| match record.request.operation() {
                    RepositoryWorkspaceOperation::Archive(archive) => Some(archive),
                    _ => None,
                });
        archives
            .next()
            .is_some_and(|first| first.expected_sha256().is_some())
            && archives.all(|archive| archive.expected_sha256().is_some())
    }

    /// Preserve the exact content checksum across fresh admissions only when the
    /// complete current hash input can be proved equal without decoding bodies.
    #[doc(hidden)]
    pub fn reuse_pinned_archive_identity<E>(
        &mut self,
        prior: &PinnedArchiveContentIdentity,
        mut check: impl FnMut() -> Result<(), E>,
    ) -> Result<(), E> {
        check()?;
        if self.is_pinned_archive()
            && crate::source_preparation::workspace_identity::same_unbound_workspace_content(
                self.current(),
                &prior.state,
                &mut check,
            )?
        {
            check()?;
            self.current().remember_source_digest(prior.digest);
        }
        Ok(())
    }
}

fn validate_result(
    request: &RepositoryWorkspaceRequest,
    result: &RepositoryWorkspaceResult,
    next: &[RepositoryWorkspaceEntry],
    current: Option<&RepositoryWorkspaceState>,
) -> Result<bool, RepositoryWorkspaceError> {
    let previous = request.predecessor.entries();
    let lookup = |path: &str| {
        next.binary_search_by(|entry| entry.path().cmp(path))
            .ok()
            .map(|i| &next[i])
    };
    match (&request.operation, result) {
        (RepositoryWorkspaceOperation::Execute(_), RepositoryWorkspaceResult::Execute(_)) => {
            result.metadata()?;
        }
        (
            RepositoryWorkspaceOperation::Archive(archive),
            RepositoryWorkspaceResult::Archive(digest),
        ) if archive
            .expected_sha256()
            .is_none_or(|expected| expected == *digest) => {}
        (RepositoryWorkspaceOperation::Read(path), RepositoryWorkspaceResult::Read(body)) => {
            if next != previous
                || request
                    .predecessor
                    .read_expectation(path)?
                    .validate_body(body)
                    .is_err()
            {
                return Err(RepositoryWorkspaceError::InvalidResult);
            }
        }
        (RepositoryWorkspaceOperation::Exists(path), RepositoryWorkspaceResult::Exists(exists)) => {
            if next != previous || *exists != request.predecessor.exists(path)? {
                return Err(RepositoryWorkspaceError::InvalidResult);
            }
        }
        (
            RepositoryWorkspaceOperation::Delete(path),
            RepositoryWorkspaceResult::Delete(removed),
        ) => {
            if *removed != request.predecessor.entry(path).is_some() {
                return Err(RepositoryWorkspaceError::InvalidResult);
            }
            // Replay proved the supplied predecessor's contents. In both
            // forecast and preparation, compare allocations against the
            // actual completed transcript before claiming its body pool.
            let mut reuse_body_pool = current.is_some();
            let previous = current.map_or(previous, RepositoryWorkspaceState::entries);
            let mut kept = previous.iter().filter(|entry| {
                !(entry.path() == path
                    || entry
                        .path()
                        .strip_prefix(path.as_str())
                        .is_some_and(|tail| tail.starts_with('/')))
            });
            for entry in next {
                let old = kept.next().filter(|old| *old == entry)
                    .ok_or(RepositoryWorkspaceError::InvalidResult)?;
                if let (RepositoryWorkspaceNode::File(old), RepositoryWorkspaceNode::File(new)) =
                    (old.node(), entry.node())
                {
                    reuse_body_pool &= old.ptr_eq(new);
                }
            }
            if kept.next().is_some() {
                return Err(RepositoryWorkspaceError::InvalidResult);
            }
            // Delete has no request or result bodies. Its surviving same-path
            // allocations were canonicalized by the previous completion, and
            // all earlier states and operation bodies remain in history.
            return Ok(reuse_body_pool);
        }
        (
            RepositoryWorkspaceOperation::Symlink { path, target, .. },
            RepositoryWorkspaceResult::Unit,
        ) => {
            if !matches!(lookup(path), Some(entry) if entry.mode()==0o777 && matches!(entry.node(),RepositoryWorkspaceNode::Link(actual) if Some(actual.as_str())==target.as_path().to_str()))
            {
                return Err(RepositoryWorkspaceError::InvalidResult);
            }
            for entry in previous {
                if entry.path() != path && lookup(entry.path()) != Some(entry) {
                    return Err(RepositoryWorkspaceError::InvalidResult);
                }
            }
            for entry in next {
                if entry.path() != path
                    && request.predecessor.entry(entry.path()).is_none()
                    && !(matches!(entry.node(), RepositoryWorkspaceNode::Directory)
                        && path
                            .strip_prefix(entry.path())
                            .is_some_and(|tail| tail.starts_with('/')))
                {
                    return Err(RepositoryWorkspaceError::InvalidResult);
                }
            }
        }
        (
            RepositoryWorkspaceOperation::File { path, body, mode }
            | RepositoryWorkspaceOperation::Template {
                path, body, mode, ..
            },
            RepositoryWorkspaceResult::Unit,
        ) => {
            if !matches!(lookup(path), Some(entry) if entry.mode() == *mode && matches!(entry.node(), RepositoryWorkspaceNode::File(actual) if actual == body))
            {
                return Err(RepositoryWorkspaceError::InvalidResult);
            }
            for entry in previous {
                if entry.path() != path && lookup(entry.path()) != Some(entry) {
                    return Err(RepositoryWorkspaceError::InvalidResult);
                }
            }
            for entry in next {
                if entry.path() != path
                    && request.predecessor.entry(entry.path()).is_none()
                    && !(matches!(entry.node(), RepositoryWorkspaceNode::Directory)
                        && path
                            .strip_prefix(entry.path())
                            .is_some_and(|tail| tail.starts_with('/')))
                {
                    return Err(RepositoryWorkspaceError::InvalidResult);
                }
            }
        }
        _ => return Err(RepositoryWorkspaceError::InvalidResult),
    }
    Ok(false)
}

/// Pure content proof tied to its immutable state. Native callers establish
/// sealing, acceptance and current capture independently.
#[doc(hidden)]
#[derive(Debug)]
pub struct PinnedArchiveContentIdentity {
    state: Arc<RepositoryWorkspaceState>,
    digest: [u8; 32],
}

#[derive(Debug, Clone, Allocative)]
pub struct RepositoryWorkspaceRealization {
    transcript: RepositoryWorkspaceTranscript,
    created_boundary: Option<CreatedRepoBoundary>,
    source_identity: std::sync::OnceLock<Arc<str>>,
}

#[derive(Debug, Clone, Allocative)]
struct CreatedRepoBoundary {
    final_state: Arc<RepositoryWorkspaceState>,
    retained_bytes: usize,
    scratch_bytes: usize,
}

impl PartialEq for RepositoryWorkspaceRealization {
    fn eq(&self, other: &Self) -> bool {
        self.created_boundary.is_some() == other.created_boundary.is_some()
            && self.transcript == other.transcript
    }
}
impl Eq for RepositoryWorkspaceRealization {}
impl RepositoryWorkspaceRealization {
    /// Exact comparison whose every state edge uses the caller's bounded
    /// comparator. No digest substitutes for structural equality.
    #[doc(hidden)]
    pub fn try_eq_with_states<E>(
        &self,
        other: &Self,
        compare: &mut impl FnMut(
            crate::RepositoryWorkspaceReadViewStateRef<'_>,
            crate::RepositoryWorkspaceReadViewStateRef<'_>,
        ) -> Result<bool, E>,
    ) -> Result<bool, E> {
        if self.created_boundary.is_some() != other.created_boundary.is_some()
            || self.source_identity() != other.source_identity()
        {
            return Ok(false);
        }
        self.transcript
            .try_eq_with_states(&other.transcript, compare)
    }

    /// Reuses this privately derived content identity only after complete
    /// structural transcript equality, then retains the selected transcript's
    /// actual immutable allocations. No digest or external equality witness can
    /// replace comparison of reservations, initial state, records and retention.
    pub fn canonicalized_for(
        &self,
        transcript: &RepositoryWorkspaceTranscript,
    ) -> Result<Self, RepositoryWorkspaceError> {
        if &self.transcript != transcript {
            return Err(RepositoryWorkspaceError::ForeignPredecessor);
        }
        let mut created_boundary = self.created_boundary.clone();
        if let Some(boundary) = &mut created_boundary
            && !Arc::ptr_eq(self.transcript.current(), transcript.current())
        {
            let marker = self
                .created_repo_boundary()
                .expect("derived boundary entry");
            boundary.final_state = Arc::new(
                transcript
                    .current()
                    .with_default_repo_boundary(marker.clone())?,
            );
        }
        Ok(Self {
            transcript: transcript.clone(),
            created_boundary,
            source_identity: self.source_identity.clone(),
        })
    }

    /// The exact new repository marker to create under the still-owned root.
    #[doc(hidden)]
    pub fn created_repo_boundary(&self) -> Option<&RepositoryWorkspaceEntry> {
        self.created_boundary.as_ref().map(|boundary| {
            boundary
                .final_state
                .entry(state::REPO_BOUNDARY)
                .expect("derived boundary entry")
        })
    }

    /// Peak for rebuilding the derived state on an exactly equal transcript
    /// with different entry allocation owners.
    #[doc(hidden)]
    pub fn terminal_state_copy_storage_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        self.created_boundary.as_ref().map_or(Ok(0), |boundary| {
            add(boundary.retained_bytes, boundary.scratch_bytes)
        })
    }

    pub fn source_identity(&self) -> &Arc<str> {
        self.source_identity.get_or_init(|| {
            crate::source_preparation::workspace_identity::format_workspace_source_digest(
                self.final_state().source_digest(),
            )
        })
    }
    #[doc(hidden)]
    pub fn source_digest_verification(
        &self,
    ) -> Option<crate::source_preparation::WorkspaceSourceDigestVerification<'_>> {
        if self.source_identity.get().is_some() {
            return None;
        }
        self.final_state().source_digest_verification()
    }
    #[doc(hidden)]
    pub fn pinned_archive_content_identity(&self) -> Option<PinnedArchiveContentIdentity> {
        if !self.transcript.is_pinned_archive() {
            return None;
        }
        let mut digest = [0; 32];
        hex::decode_to_slice(self.source_identity().as_bytes(), &mut digest).ok()?;
        Some(PinnedArchiveContentIdentity {
            state: self.final_state().clone(),
            digest,
        })
    }
    pub fn storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let boundary_bytes = self
            .created_boundary
            .as_ref()
            .map_or(0, |boundary| boundary.retained_bytes);
        self.transcript.storage_partition()?.add_owned(add(
            add(std::mem::size_of::<Self>(), array_bytes::<u8>(64)?)?,
            boundary_bytes,
        )?)
    }
    pub fn retained_storage_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        self.storage_partition()?.total_bytes()
    }
    pub fn visit_read_views(&self, visit: &mut impl FnMut(&RepositoryWorkspaceReadView)) {
        self.transcript.visit_read_views(visit)
    }

    pub fn transcript(&self) -> &RepositoryWorkspaceTranscript {
        &self.transcript
    }
    /// The state allocation, its entry slice, paid heap names, and exact
    /// shared reservation. Body and Source storage have separate owners.
    #[doc(hidden)]
    pub fn final_state_shared_storage_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        let state = self.final_state();
        let reservation = self.transcript.reservation();
        if !Arc::ptr_eq(state.reservation(), reservation) {
            return Err(RepositoryWorkspaceError::ForeignReservation);
        }
        // The original transcript pays this once at initial_retention.
        // A derived marker state clones that Arc from the original state.
        let reservation_bytes = reservation.metadata()?;
        let entry_bytes = state.shareable_entry_storage_bytes(self.created_boundary.is_some())?;
        let paid = match &self.created_boundary {
            Some(boundary) => boundary
                .retained_bytes
                .checked_sub(array_bytes::<u8>(0)?),
            None => self
                .transcript
                .retention
                .metadata_bytes
                .checked_sub(reservation_bytes),
        }
        .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
        if entry_bytes > paid {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        add(entry_bytes, reservation_bytes)
    }

    pub fn final_state(&self) -> &Arc<RepositoryWorkspaceState> {
        self.created_boundary.as_ref().map_or_else(
            || self.transcript.current(),
            |boundary| &boundary.final_state,
        )
    }
    pub fn reservation(&self) -> &Arc<RepositoryWorkspaceReservation> {
        self.transcript.reservation()
    }
}

/// Epoch is command-fresh EMPTY at begin, never constructed from a previous
/// transcript. Later completed updates retain exact current reservations only.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, dupe::Dupe)]
pub struct RepositoryWorkspaceEpoch {
    active: Option<ActiveWorkspaceEpoch>,
}
#[derive(Debug, Clone, PartialEq, Eq, Allocative, dupe::Dupe)]
struct ActiveWorkspaceEpoch {
    workspace: NormalizedAbsolutePath,
    lease: u64,
    limits: RepositoryWorkspaceRetentionLimits,
    transcripts: Arc<[RepositoryWorkspaceTranscript]>,
    overhead: usize,
}
impl RepositoryWorkspaceEpoch {
    pub fn revoked() -> Self {
        Self { active: None }
    }
    pub fn fresh(
        workspace: NormalizedAbsolutePath,
        lease: u64,
        limits: RepositoryWorkspaceRetentionLimits,
    ) -> Result<Self, RepositoryWorkspaceError> {
        let overhead = Self::fresh_metadata(&workspace, lease, limits)?;
        Ok(Self {
            active: Some(ActiveWorkspaceEpoch {
                workspace,
                lease,
                limits,
                transcripts: Arc::from([]),
                overhead,
            }),
        })
    }
    fn fresh_metadata(
        workspace: &NormalizedAbsolutePath,
        lease: u64,
        limits: RepositoryWorkspaceRetentionLimits,
    ) -> Result<usize, RepositoryWorkspaceError> {
        if lease == 0 {
            return Err(RepositoryWorkspaceError::InvalidReservation);
        }
        let overhead = add(
            std::mem::size_of::<Self>(),
            workspace
                .retained_storage_bytes()
                .ok_or(RepositoryWorkspaceError::RetentionLimit)?,
        )?;
        if overhead > limits.metadata_bytes {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        Ok(overhead)
    }
    /// Complete conservative native guard; semantic retention counters remain
    /// independently checked by every epoch update. The empty Arc header is
    /// included even before any transcript has been reserved.
    #[doc(hidden)]
    pub fn fresh_storage_partition(
        workspace: &NormalizedAbsolutePath,
        lease: u64,
        limits: RepositoryWorkspaceRetentionLimits,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        RepositoryWorkspaceStoragePartition::new(
            add(
                Self::fresh_metadata(workspace, lease, limits)?,
                array_bytes::<RepositoryWorkspaceTranscript>(0)?,
            )?,
            0,
        )
    }
    pub fn fresh_storage_bytes(
        workspace: &NormalizedAbsolutePath,
        lease: u64,
        limits: RepositoryWorkspaceRetentionLimits,
    ) -> Result<usize, RepositoryWorkspaceError> {
        Self::fresh_storage_partition(workspace, lease, limits)?.total_bytes()
    }
    pub fn storage_partition(
        &self,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let Some(active) = &self.active else {
            return RepositoryWorkspaceStoragePartition::new(std::mem::size_of::<Self>(), 0);
        };
        let mut storage = RepositoryWorkspaceStoragePartition::new(
            add(
                active.overhead,
                array_bytes::<RepositoryWorkspaceTranscript>(0)?,
            )?,
            0,
        )?;
        for transcript in active.transcripts.iter() {
            storage = storage.add_partition(transcript.storage_partition()?)?
        }
        Ok(storage)
    }
    pub fn retained_storage_bytes(&self) -> Result<usize, RepositoryWorkspaceError> {
        self.storage_partition()?.total_bytes()
    }
    pub fn visit_read_views(&self, visit: &mut impl FnMut(&RepositoryWorkspaceReadView)) {
        if let Some(active) = &self.active {
            for transcript in active.transcripts.iter() {
                transcript.visit_read_views(visit)
            }
        }
    }
    fn reservation_budget(
        &self,
        reservation: &RepositoryWorkspaceReservation,
    ) -> Result<RepositoryWorkspaceRetentionLimits, RepositoryWorkspaceError> {
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        if reservation.workspace != active.workspace
            || reservation.lease != active.lease
            || reservation.limits != active.limits
            || active.transcripts.iter().any(|t| {
                t.reservation.same_slot(reservation)
                    || t.reservation.instance == reservation.instance
                    || t.reservation.display_root == reservation.display_root
            })
        {
            return Err(RepositoryWorkspaceError::ForeignReservation);
        }
        if active.transcripts.len() >= active.limits.max_roots {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        Ok(self.remaining_budget(None)?.0)
    }
    #[doc(hidden)]
    pub fn reserve_storage_partition(
        &self,
        reservation: &RepositoryWorkspaceReservation,
        root_mode: u16,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let budget = self.reservation_budget(reservation)?;
        let (_, retention) =
            RepositoryWorkspaceTranscript::initial_retention(reservation, root_mode, budget)?;
        let (_, total) =
            self.projected_retention(None, retention, RepositoryWorkspaceMode::Archive)?;
        RepositoryWorkspaceStoragePartition::new(
            Self::retention_storage(total)?,
            read_views::source_storage_bytes(|visit| {
                self.visit_read_views(&mut |view| visit(view))
            })?,
        )
    }
    pub fn reserve_storage_bytes(
        &self,
        reservation: &RepositoryWorkspaceReservation,
        root_mode: u16,
    ) -> Result<usize, RepositoryWorkspaceError> {
        self.reserve_storage_partition(reservation, root_mode)?
            .total_bytes()
    }
    fn publish_slot(
        &self,
        transcript: &RepositoryWorkspaceTranscript,
    ) -> Result<usize, RepositoryWorkspaceError> {
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        let slot = active
            .transcripts
            .iter()
            .position(|old| old.reservation == transcript.reservation)
            .ok_or(RepositoryWorkspaceError::ForeignReservation)?;
        let old = &active.transcripts[slot];
        if transcript.records.len() != add(old.records.len(), 1)? {
            return Err(RepositoryWorkspaceError::WrongIndex);
        }
        if transcript.initial != old.initial {
            return Err(RepositoryWorkspaceError::ForeignPredecessor);
        }
        if transcript.records[..old.records.len()] != *old.records {
            return Err(RepositoryWorkspaceError::ReplayConflict);
        }
        Ok(slot)
    }
    /// Native completion may publish exactly one already validated append.
    /// Matching only the final state cannot replace retained command history.
    /// This carries immutable facts, never physical or child authority.
    #[doc(hidden)]
    pub fn publish_completed(
        &self,
        transcript: RepositoryWorkspaceTranscript,
    ) -> Result<Self, RepositoryWorkspaceError> {
        self.publish_completed_while(transcript, &|| true)
    }

    /// Native publication must remain revocable while comparing history bytes.
    #[doc(hidden)]
    pub fn publish_completed_while(
        &self,
        transcript: RepositoryWorkspaceTranscript,
        live: &dyn Fn() -> bool,
    ) -> Result<Self, RepositoryWorkspaceError> {
        let slot = self.publish_slot(&transcript)?;
        self.update(Some(slot), transcript, live)
    }
    #[doc(hidden)]
    pub fn publish_storage_partition(
        &self,
        transcript: &RepositoryWorkspaceTranscript,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        self.publish_storage_with_completion_scratch(transcript, 0, &|| true)
    }

    /// Preflight for the command-side scratch owner. This measures the index
    /// only. The caller must also reserve two body comparison workspaces.
    #[doc(hidden)]
    pub fn publish_body_index_scratch_bytes(
        &self,
        transcript: &RepositoryWorkspaceTranscript,
    ) -> Result<usize, RepositoryWorkspaceError> {
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        let slot = active
            .transcripts
            .iter()
            .position(|old| old.reservation == transcript.reservation)
            .ok_or(RepositoryWorkspaceError::ForeignReservation)?;
        let (_, total) = self.projected_retention(
            Some(slot),
            transcript.retention,
            transcript.current().mode(),
        )?;
        archive_body_index_scratch(total, active.limits)
    }

    fn publish_storage_with_completion_scratch(
        &self,
        transcript: &RepositoryWorkspaceTranscript,
        scratch: usize,
        live: &dyn Fn() -> bool,
    ) -> Result<RepositoryWorkspaceStoragePartition, RepositoryWorkspaceError> {
        let slot = self.publish_slot(transcript)?;
        let (_, total) = self.projected_retention(
            Some(slot),
            transcript.retention,
            transcript.current().mode(),
        )?;
        self.admit_archive_history(Some((slot, transcript)), total, scratch, live)?;
        let sources = read_views::source_storage_bytes(|visit| {
            if let Some(active) = &self.active {
                for (index, item) in active.transcripts.iter().enumerate() {
                    if index != slot {
                        item.visit_read_views(&mut |view| visit(view))
                    }
                }
            }
            transcript.visit_read_views(&mut |view| visit(view));
        })?;
        RepositoryWorkspaceStoragePartition::new(Self::retention_storage(total)?, sources)
    }
    pub fn publish_storage_bytes(
        &self,
        transcript: &RepositoryWorkspaceTranscript,
    ) -> Result<usize, RepositoryWorkspaceError> {
        self.publish_storage_partition(transcript)?.total_bytes()
    }
    fn retention_storage(
        total: RepositoryWorkspaceRetention,
    ) -> Result<usize, RepositoryWorkspaceError> {
        add(
            add(
                total.metadata_bytes,
                array_bytes::<RepositoryWorkspaceTranscript>(0)?,
            )?,
            usize::try_from(total.body_bytes)
                .map_err(|_| RepositoryWorkspaceError::RetentionLimit)?,
        )
    }
    pub fn lease(&self) -> Option<u64> {
        self.active.as_ref().map(|a| a.lease)
    }
    pub fn workspace(&self) -> Option<&NormalizedAbsolutePath> {
        self.active.as_ref().map(|active| &active.workspace)
    }
    pub fn limits(&self) -> Option<RepositoryWorkspaceRetentionLimits> {
        self.active.as_ref().map(|active| active.limits)
    }
    pub fn transcripts(&self) -> Option<&[RepositoryWorkspaceTranscript]> {
        self.active.as_ref().map(|a| a.transcripts.as_ref())
    }
    pub fn reserve(
        &self,
        reservation: Arc<RepositoryWorkspaceReservation>,
        root_mode: u16,
    ) -> Result<Self, RepositoryWorkspaceError> {
        let budget = self.reservation_budget(&reservation)?;
        let transcript =
            RepositoryWorkspaceTranscript::new_with_budget(reservation, root_mode, budget)?;
        self.update(None, transcript, &|| true)
    }
    /// Use this command-level entrypoint before native execution. It additionally
    /// checks process-history admission across OTHER current process roots.
    pub fn request_at(
        &self,
        reservation: &RepositoryWorkspaceReservation,
        index: usize,
        operation: RepositoryWorkspaceOperation,
    ) -> Result<RepositoryWorkspaceRequest, RepositoryWorkspaceError> {
        let (slot, transcript) = self.request_transcript(reservation)?;
        self.validate_request_admission(slot, transcript, index, &operation)?;
        transcript.request_at(index, operation)
    }

    /// Validate a fresh frontier request borrowing this epoch's exact state.
    /// A replay or equal foreign predecessor still needs ordinary comparison.
    #[doc(hidden)]
    pub fn validate_borrowed_next_request(
        &self,
        request: &RepositoryWorkspaceRequest,
    ) -> Result<bool, RepositoryWorkspaceError> {
        let Ok((slot, transcript)) = self.request_transcript(request.reservation()) else {
            return Ok(false);
        };
        if request.index() != transcript.records().len()
            || !Arc::ptr_eq(request.predecessor(), transcript.current())
        {
            return Ok(false);
        }
        self.validate_request_admission(slot, transcript, request.index(), request.operation())?;
        transcript.validate_request_at(request.index(), request.operation())?;
        Ok(true)
    }

    fn request_transcript(
        &self,
        reservation: &RepositoryWorkspaceReservation,
    ) -> Result<(usize, &RepositoryWorkspaceTranscript), RepositoryWorkspaceError> {
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        let slot = active
            .transcripts
            .iter()
            .position(|t| t.reservation.as_ref() == reservation)
            .ok_or(RepositoryWorkspaceError::ForeignReservation)?;
        Ok((slot, &active.transcripts[slot]))
    }

    fn validate_request_admission(
        &self,
        slot: usize,
        transcript: &RepositoryWorkspaceTranscript,
        index: usize,
        operation: &RepositoryWorkspaceOperation,
    ) -> Result<(), RepositoryWorkspaceError> {
        if index == transcript.records.len()
            && matches!(operation, RepositoryWorkspaceOperation::Execute(_))
        {
            self.check_new_execute()?;
            let (_, process_limit) = self.remaining_budget(Some(slot))?;
            if transcript.retention.body_bytes > process_limit {
                return Err(RepositoryWorkspaceError::RetentionLimit);
            }
        }
        Ok(())
    }
    pub fn complete(
        &self,
        request: RepositoryWorkspaceRequest,
        result: RepositoryWorkspaceResult,
        mode: RepositoryWorkspaceMode,
        entries: Vec<RepositoryWorkspaceEntry>,
    ) -> Result<Self, RepositoryWorkspaceError> {
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        let index = active
            .transcripts
            .iter()
            .position(|t| t.reservation == request.reservation)
            .ok_or(RepositoryWorkspaceError::ForeignReservation)?;
        if request.index == active.transcripts[index].records.len()
            && matches!(&request.operation, RepositoryWorkspaceOperation::Execute(_))
        {
            self.check_new_execute()?;
        }
        let (budget, process_limit) = self.remaining_budget(Some(index))?;
        self.update(
            Some(index),
            active.transcripts[index].complete_with_budget(
                request,
                result,
                mode,
                entries,
                budget,
                process_limit,
            )?,
            &|| true,
        )
    }
    fn check_new_execute(&self) -> Result<(), RepositoryWorkspaceError> {
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        let mut executes = 0usize;
        for transcript in active.transcripts.iter() {
            executes = add(executes, transcript.retention.executes)?;
        }
        if executes >= REPOSITORY_WORKSPACE_EXECUTES {
            return Err(RepositoryWorkspaceError::StateLimit);
        }
        Ok(())
    }
    fn remaining_budget(
        &self,
        index: Option<usize>,
    ) -> Result<(RepositoryWorkspaceRetentionLimits, u64), RepositoryWorkspaceError> {
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        let count = add(active.transcripts.len(), usize::from(index.is_none()))?;
        if count > active.limits.max_roots {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        let table = array_bytes::<RepositoryWorkspaceTranscript>(count)?;
        let overhead = add(
            active.overhead,
            add(add(table, table)?, std::mem::size_of::<Self>())?,
        )?;
        let mut budget = active.limits;
        budget.metadata_bytes = budget
            .metadata_bytes
            .checked_sub(overhead)
            .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
        let mut process_limit = REPOSITORY_WORKSPACE_PROCESS_BODY_BYTES;
        for (i, item) in active.transcripts.iter().enumerate() {
            if Some(i) == index {
                continue;
            }
            budget.metadata_bytes = budget
                .metadata_bytes
                .checked_sub(item.retention.metadata_bytes)
                .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
            // A transcript keeps its own body ceiling. Command Archive
            // history is admitted after the full successor is available.
            if item.current().mode() == RepositoryWorkspaceMode::Process {
                process_limit = process_limit
                    .checked_sub(item.retention.body_bytes)
                    .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
            }
        }
        Ok((budget, process_limit))
    }
    fn projected_retention(
        &self,
        index: Option<usize>,
        replacement: RepositoryWorkspaceRetention,
        mode: RepositoryWorkspaceMode,
    ) -> Result<(usize, RepositoryWorkspaceRetention), RepositoryWorkspaceError> {
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        let count = add(active.transcripts.len(), usize::from(index.is_none()))?;
        if count > active.limits.max_roots {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        let table = array_bytes::<RepositoryWorkspaceTranscript>(count)?;
        let overhead = add(
            active.overhead,
            add(add(table, table)?, std::mem::size_of::<Self>())?,
        )?;
        let mut total = RepositoryWorkspaceRetention {
            metadata_bytes: overhead,
            ..Default::default()
        };
        let mut process_body = 0u64;
        for (item, mode) in active
            .transcripts
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != index)
            .map(|(_, t)| (t.retention, t.current().mode()))
            .chain(std::iter::once((replacement, mode)))
        {
            total.state_versions = add(total.state_versions, item.state_versions)?;
            total.executes = add(total.executes, item.executes)?;
            total.metadata_bytes = add(total.metadata_bytes, item.metadata_bytes)?;
            total.body_allocations = add(total.body_allocations, item.body_allocations)?;
            total.body_bytes = total
                .body_bytes
                .checked_add(item.body_bytes)
                .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
            if mode == RepositoryWorkspaceMode::Process {
                process_body = process_body
                    .checked_add(item.body_bytes)
                    .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
            }
        }
        RepositoryWorkspaceRetention {
            body_bytes: 0,
            ..total
        }
        .check(active.limits, false)?;
        if process_body > REPOSITORY_WORKSPACE_PROCESS_BODY_BYTES {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        Ok((overhead, total))
    }

    fn admit_archive_history<'a>(
        &'a self,
        replacement: Option<(usize, &'a RepositoryWorkspaceTranscript)>,
        total: RepositoryWorkspaceRetention,
        completion_scratch: usize,
        live: &dyn Fn() -> bool,
    ) -> Result<(), RepositoryWorkspaceError> {
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        // Appending an empty genesis leaves the previous archive union intact.
        let index_scratch = if replacement.is_some() {
            archive_body_index_scratch(total, active.limits)?
        } else {
            0
        };
        if add(
            add(total.metadata_bytes, completion_scratch)?,
            index_scratch,
        )? > active.limits.metadata_bytes
        {
            return Err(RepositoryWorkspaceError::RetentionLimit);
        }
        let Some((slot, transcript)) = replacement.filter(|_| index_scratch > 0) else {
            return Ok(());
        };
        if !live() {
            return Err(RepositoryWorkspaceError::Revoked);
        }
        let capacity = total.body_allocations;
        let (mut contents, mut seen) =
            allocate_body_indexes::<&'a RepositoryWorkspaceBody>(capacity, index_scratch)?;
        let mut remaining = active.limits.archive_body_bytes;
        let mut visit = |body: &'a RepositoryWorkspaceBody| {
            let allocation = body.allocation_identity();
            if seen.contains(&allocation) {
                return Ok(());
            }
            if !live() {
                return Err(RepositoryWorkspaceError::Revoked);
            }
            if seen.len() == capacity {
                return Err(RepositoryWorkspaceError::RetentionLimit);
            }
            seen.insert(allocation);
            let hash = body.routing_hash();
            let lookup = ArchiveBodyLookup {
                body,
                live,
                interrupted: Cell::new(false),
            };
            // Route to candidates, then compare complete bytes. An interrupted
            // comparison is never interpreted as a distinct body.
            let present = contents
                .get_hashed(Hashed::new_unchecked(hash, &lookup))
                .is_some();
            if lookup.interrupted.get() {
                return Err(RepositoryWorkspaceError::Revoked);
            }
            if !present {
                remaining = remaining
                    .checked_sub(body.len() as u64)
                    .ok_or(RepositoryWorkspaceError::RetentionLimit)?;
                contents.insert_hashed_unique_unchecked(Hashed::new_unchecked(hash, body), ());
            }
            Ok(())
        };
        for (index, old) in active.transcripts.iter().enumerate() {
            if !live() {
                return Err(RepositoryWorkspaceError::Revoked);
            }
            if index != slot {
                old.try_visit_body_allocations(&mut visit)?;
            }
        }
        transcript.try_visit_body_allocations(&mut visit)?;
        if !live() {
            return Err(RepositoryWorkspaceError::Revoked);
        }
        Ok(())
    }

    fn update(
        &self,
        index: Option<usize>,
        transcript: RepositoryWorkspaceTranscript,
        live: &dyn Fn() -> bool,
    ) -> Result<Self, RepositoryWorkspaceError> {
        let (overhead, total) =
            self.projected_retention(index, transcript.retention, transcript.current().mode())?;
        self.admit_archive_history(index.map(|slot| (slot, &transcript)), total, 0, live)?;
        let active = self
            .active
            .as_ref()
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        let count = add(active.transcripts.len(), usize::from(index.is_none()))?;
        let mut transcripts = Vec::with_capacity(count);
        transcripts.extend(active.transcripts.iter().cloned());
        if let Some(index) = index {
            transcripts[index] = transcript;
        } else {
            transcripts.push(transcript);
        }
        Ok(Self {
            active: Some(ActiveWorkspaceEpoch {
                workspace: active.workspace.clone(),
                lease: active.lease,
                limits: active.limits,
                transcripts: transcripts.into(),
                overhead,
            }),
        })
    }
}

struct ArchiveBodyLookup<'a> {
    body: &'a RepositoryWorkspaceBody,
    live: &'a dyn Fn() -> bool,
    interrupted: Cell<bool>,
}

impl Equivalent<&RepositoryWorkspaceBody> for ArchiveBodyLookup<'_> {
    fn equivalent(&self, other: &&RepositoryWorkspaceBody) -> bool {
        self.body.eq_while(other, || {
            let live = (self.live)();
            if !live {
                self.interrupted.set(true);
            }
            live
        })
    }
}

fn archive_body_index_scratch(
    total: RepositoryWorkspaceRetention,
    limits: RepositoryWorkspaceRetentionLimits,
) -> Result<usize, RepositoryWorkspaceError> {
    if total.body_bytes <= limits.archive_body_bytes {
        return Ok(0);
    }
    body_index_scratch::<&RepositoryWorkspaceBody>(total.body_allocations)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RepositoryWorkspaceEpochKey {
    workspace: NormalizedAbsolutePath,
}
impl RepositoryWorkspaceEpochKey {
    pub fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self { workspace }
    }
}
impl fmt::Display for RepositoryWorkspaceEpochKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "repository-workspace-epoch:{}", self.workspace)
    }
}
impl InjectedKey for RepositoryWorkspaceEpochKey {
    type Value = RepositoryWorkspaceEpoch;
    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RepositoryWorkspaceObservationKey {
    workspace: NormalizedAbsolutePath,
}
impl RepositoryWorkspaceObservationKey {
    pub fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self { workspace }
    }
}
impl fmt::Display for RepositoryWorkspaceObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-repository-workspace:{}", self.workspace)
    }
}
#[async_trait]
impl Key for RepositoryWorkspaceObservationKey {
    type Value = RepositoryWorkspaceEpoch;
    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        ctx.compute(&RepositoryWorkspaceEpochKey::new(self.workspace.clone()))
            .await
            .expect("Core must inject a fresh empty workspace epoch before every reuse path")
    }
    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }
    fn validity(value: &Self::Value) -> bool {
        value.active.is_some()
    }
}

#[cfg(test)]
mod retention_floor_tests {
    use super::*;

    #[test]
    fn intrinsic_state_floor_checks_exact_plus_one_and_overflow() {
        let minimum = RepositoryWorkspaceState::minimum_metadata_bytes().unwrap();
        let limits = RepositoryWorkspaceRetentionLimits::new(1, minimum, 1).unwrap();
        let exact = RepositoryWorkspaceRetention {
            state_versions: 1,
            metadata_bytes: minimum,
            ..Default::default()
        };
        assert_eq!(exact.check(limits, false), Ok(()));
        assert_eq!(
            RepositoryWorkspaceRetention {
                metadata_bytes: minimum + 1,
                ..exact
            }
            .check(limits, false),
            Err(RepositoryWorkspaceError::RetentionLimit)
        );
        assert_eq!(
            RepositoryWorkspaceRetention {
                metadata_bytes: minimum - 1,
                ..exact
            }
            .check(limits, false),
            Err(RepositoryWorkspaceError::RetentionLimit)
        );
        assert_eq!(
            RepositoryWorkspaceRetention {
                state_versions: 2,
                ..exact
            }
            .check(limits, false),
            Err(RepositoryWorkspaceError::RetentionLimit)
        );
        assert_eq!(
            RepositoryWorkspaceRetention {
                state_versions: usize::MAX,
                metadata_bytes: usize::MAX,
                ..exact
            }
            .check(limits, false),
            Err(RepositoryWorkspaceError::RetentionLimit)
        );
        assert!(RepositoryWorkspaceRetentionLimits::new(1, minimum - 1, 1).is_err());
    }
}
