//! Exact selected-source association snapshots for the general process runner.
//! The actor mutex is never held during semantic comparison or native work.
use slug_bzlmod_v2::RepositoryWorkspaceReadViewManifest;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;
use slug_bzlmod_v2::RepositoryWorkspaceReservation;

use super::*;
use crate::runtime::repository_physical_root::AcceptedFinalBodySource;
use crate::runtime::repository_physical_root::NativeReadViewData;
use crate::runtime::repository_physical_root::PhysicalRootError;
use crate::runtime::repository_physical_root::RepositoryPhysicalRoot;
use crate::runtime::repository_physical_root::RepositoryRootResources;
use crate::runtime::repository_physical_root::RepositoryWorkspaceCommand;
use crate::runtime::repository_physical_root::ResourceCredit;
use crate::runtime::repository_physical_root::ViewComparison;
use crate::runtime::repository_physical_root::WorkspaceAllocationPhase;

/// Credited copies presented to the actor for exact association validation.
pub(in crate::runtime) struct OperationSelection {
    pub(in crate::runtime) requests: Vec<Arc<RepositoryMaterializationRequest>>,
    pub(in crate::runtime) epoch: RepositoryMaterializationResultEpoch,
    _credit: ResourceCredit,
}

impl OperationSelection {
    pub(in crate::runtime) fn new(
        requests: Vec<Arc<RepositoryMaterializationRequest>>,
        epoch: RepositoryMaterializationResultEpoch,
        credit: ResourceCredit,
    ) -> Self {
        Self {
            requests,
            epoch,
            _credit: credit,
        }
    }

    fn into_workspace_snapshot(
        self,
        actor: &RepositoryMaterializer,
        token: RepositorySessionToken,
        declared_sources: &[slug_bzlmod_v2::RepositorySourceSnapshotState],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        command: &mut RepositoryWorkspaceCommand,
    ) -> Result<SelectedProcessSources, PhysicalRootError> {
        let mut snapshot = actor.selected_process_sources(
            token,
            &self.requests,
            &self.epoch,
            declared_sources,
            scope,
            active,
            Some(command),
        )?;
        // The actor snapshot owns and charges its selected roots and rows.
        // Retire the no-longer-read input copies before the next phase.
        drop(self);
        if snapshot.entries.capacity() == 0
            && snapshot.rows.capacity() == 0
            && snapshot.source_rows.capacity() == 0
            && snapshot.current_sources.is_none()
        {
            // The epoch and comparison scratch have retired. Only the inline
            // snapshot and shared guards remain, with any later Source snapshot
            // carrying its own native reader credit.
            snapshot
                ._credit
                .shrink_retained_to(std::mem::size_of::<SelectedProcessSources>())?;
        }
        Ok(snapshot)
    }
}

enum ExecuteSelection<'a> {
    Borrowed(
        &'a [Arc<RepositoryMaterializationRequest>],
        &'a RepositoryMaterializationResultEpoch,
    ),
    Owned(OperationSelection),
}

pub(in crate::runtime) struct SelectedProcessSources {
    entries: Vec<RepositoryMaterializationEpochEntry>,
    rows: Vec<RetainedRepositoryRoot>,
    source_rows: Vec<super::source_snapshots::SourceSnapshotRow>,
    token: RepositorySessionToken,
    lease: u64,
    request_lease: u64,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    current_sources: Option<super::source_snapshots::SelectedSourceSnapshots>,
    _credit: crate::runtime::repository_physical_root::ResourceCredit,
}
impl SelectedProcessSources {
    fn with_comparison<T>(
        &self,
        active: &dyn Fn() -> bool,
        command: Option<&mut RepositoryWorkspaceCommand>,
        compare: impl FnOnce(&mut ViewComparison<'_>) -> Result<T, PhysicalRootError>,
    ) -> Result<T, PhysicalRootError> {
        if let Some(command) = command {
            command.with_view_comparison(self.lease, &self.resources, &self.scope, active, compare)
        } else {
            compare(&mut ViewComparison::new(&self.resources, &self.scope, active)?)
        }
    }

    pub(in crate::runtime) fn validate_manifest(
        &self,
        manifest: &RepositoryWorkspaceReadViewManifest,
        executor: &RepositoryWorkspaceReservation,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        command: &mut RepositoryWorkspaceCommand,
    ) -> Result<(), PhysicalRootError> {
        if self.lease != executor.lease()
            || self.request_lease != executor.request_lease()
            || !Arc::ptr_eq(resources, &self.resources)
            || !Arc::ptr_eq(scope, &self.scope)
            || manifest.views().len() != self.rows.len() + self.source_rows.len()
        {
            return Err(PhysicalRootError::Reservation);
        }
        manifest
            .validate_for(executor)
            .map_err(PhysicalRootError::Protocol)?;
        self.with_comparison(active, Some(command), |comparison| {
            for view in manifest.views() {
                if let Some(state) = view.source_state() {
                    let row = self
                        .source_rows
                        .iter()
                        .find(|row| row.root.reservation().instance() == view.instance())
                        .ok_or(PhysicalRootError::Reservation)?;
                    if !comparison.source_state_equal(row.root.state(), state)? {
                        return Err(PhysicalRootError::Reservation);
                    }
                } else {
                    let row = self
                        .rows
                        .iter()
                        .find(|row| row.observation_instance == view.instance())
                        .ok_or(PhysicalRootError::Reservation)?;
                    let RetainedRootOwner::Physical(root) = &row.root else {
                        return Err(PhysicalRootError::UnsupportedOperation);
                    };
                    let state = view
                        .workspace_state()
                        .ok_or(PhysicalRootError::Reservation)?;
                    if Some(&row.request.repo_spec) != view.repo_spec()
                        || !comparison.state_equal(root.state(), state)?
                        || root.reservation() != state.reservation()
                    {
                        return Err(PhysicalRootError::Reservation);
                    }
                }
            }
            Ok(())
        })
    }
    pub(in crate::runtime) fn matches_data(&self, data: &Arc<NativeReadViewData>) -> bool {
        if data.source_root().is_some() {
            return self
                .source_rows
                .iter()
                .any(|row| Arc::ptr_eq(&row.data, data));
        }
        self.rows.iter().any(|row| {
            match (&row.root, data.root(), data.projection().workspace_state()) {
                (RetainedRootOwner::Physical(root), Some(data_root), Some(state)) => {
                    Arc::ptr_eq(root, data_root)
                        && Some(&row.request.repo_spec) == data.projection().repo_spec()
                        && Arc::ptr_eq(root.state(), state)
                }
                _ => false,
            }
        })
    }
    pub(in crate::runtime) fn recheck(
        &self,
        actor: &RepositoryMaterializer,
    ) -> Result<(), PhysicalRootError> {
        self.recheck_with_sources(actor, self.current_sources.as_ref())
    }
    fn recheck_with_sources(
        &self,
        actor: &RepositoryMaterializer,
        sources: Option<&super::source_snapshots::SelectedSourceSnapshots>,
    ) -> Result<(), PhysicalRootError> {
        self.scope.check()?;
        actor
            .check_command_scope(self.token, &self.scope)
            .map_err(|_| PhysicalRootError::Reservation)?;
        let state = actor
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_validated_active(&state, self.token)
            .map_err(|_| PhysicalRootError::Reservation)?;
        if let Some(sources) = sources {
            sources
                .recheck_locked(active)
                .map_err(|_| PhysicalRootError::Reservation)?;
        }
        let general = active
            .general
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        if general.lease() != self.lease
            || general.request_lease() != self.request_lease
            || !Arc::ptr_eq(general.resources(), &self.resources)
            || !Arc::ptr_eq(general.scope(), &self.scope)
        {
            return Err(PhysicalRootError::Reservation);
        }
        for entry in &self.entries {
            if !active
                .entries
                .iter()
                .any(|now| Arc::ptr_eq(&entry.request, &now.request) && now.result == entry.result)
            {
                return Err(PhysicalRootError::Reservation);
            }
        }
        for row in &self.rows {
            if !physical_roots::association_current(&state, active, row) {
                return Err(PhysicalRootError::Reservation);
            }
        }
        for row in &self.source_rows {
            if row.root.reservation().request().lease() != self.request_lease
                || !active
                    .source_snapshots
                    .iter()
                    .any(|now| Arc::ptr_eq(&now.data, &row.data))
            {
                return Err(PhysicalRootError::Reservation);
            }
        }
        Ok(())
    }
}
impl RepositoryMaterializer {
    pub(in crate::runtime) fn selected_process_sources(
        &self,
        token: RepositorySessionToken,
        selected: &[Arc<RepositoryMaterializationRequest>],
        results: &RepositoryMaterializationResultEpoch,
        declared_sources: &[slug_bzlmod_v2::RepositorySourceSnapshotState],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        command: Option<&mut RepositoryWorkspaceCommand>,
    ) -> Result<SelectedProcessSources, PhysicalRootError> {
        if !active() {
            return Err(PhysicalRootError::Inactive);
        }
        scope.check()?;
        self.check_command_acquisition(token, scope)
            .map_err(|_| PhysicalRootError::Reservation)?;
        if selected
            .len()
            .checked_add(declared_sources.len())
            .is_none_or(|count| count > 128)
        {
            return Err(PhysicalRootError::Resource);
        }
        let snapshot = {
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            let active = matching_validated_active(&state, token)
                .map_err(|_| PhysicalRootError::Reservation)?;
            let general = active
                .general
                .as_ref()
                .ok_or(PhysicalRootError::Reservation)?;
            if !Arc::ptr_eq(general.scope(), scope) {
                return Err(PhysicalRootError::Reservation);
            }
            let dynamic = cloned_epoch_dynamic_storage(
                active
                    .entries
                    .iter()
                    .filter(|entry| selected.iter().any(|r| r.id == entry.request.id)),
            )
            .map_err(|_| PhysicalRootError::Resource)?;
            let bytes = selected
                .len()
                .checked_add(declared_sources.len())
                .ok_or(PhysicalRootError::Resource)?
                .checked_mul(
                    4 * std::mem::size_of::<RepositoryMaterializationEpochEntry>()
                        + 4 * std::mem::size_of::<RetainedRepositoryRoot>()
                        + 4096,
                )
                .and_then(|n| n.checked_add(dynamic))
                .and_then(|n| n.checked_add(std::mem::size_of::<SelectedProcessSources>() + 4096))
                .ok_or(PhysicalRootError::Resource)?;
            let credit = general.resources().reserve(bytes, 0, 0)?;
            let mut rows = Vec::with_capacity(selected.len());
            let mut entries = Vec::with_capacity(selected.len());
            for request in selected {
                if entries
                    .iter()
                    .any(|old: &RepositoryMaterializationEpochEntry| old.request.id == request.id)
                {
                    return Err(PhysicalRootError::Reservation);
                }
                let entry = active
                    .entries
                    .iter()
                    .find(|entry| entry.request.id == request.id)
                    .ok_or(PhysicalRootError::Reservation)?;
                let RepositoryMaterializationResult::Success(
                    RepositoryMaterializationSuccess::Immutable {
                        observation_instance,
                        source_identity,
                        generation_root,
                        path_policy,
                    },
                ) = &entry.result
                else {
                    return Err(PhysicalRootError::UnsupportedOperation);
                };
                let mut found = state
                    .accepted_roots
                    .iter()
                    .chain(&active.provisional_roots)
                    .filter(|row| row.observation_instance == *observation_instance);
                let row = found.next().ok_or(PhysicalRootError::Reservation)?;
                let RetainedRootOwner::Physical(root) = &row.root else {
                    return Err(PhysicalRootError::UnsupportedOperation);
                };
                root.check_origin(scope, &|| true)?;
                if found.next().is_some()
                    || !Arc::ptr_eq(&entry.request, &row.request)
                    || row.guard.is_none()
                    || &row.source_identity != source_identity
                    || &row.path_policy != path_policy
                    || row.path_policy != RepositoryMaterializationPathPolicy::GenerationRoot
                    || row.root.path() != generation_root
                    || root.reservation().lease() != general.lease()
                {
                    return Err(PhysicalRootError::Reservation);
                }
                entries.push(entry.clone());
                rows.push(row.clone());
            }
            let mut source_rows = Vec::with_capacity(declared_sources.len());
            for source in declared_sources {
                let row = active
                    .source_snapshots
                    .iter()
                    .find(|row| {
                        row.root.reservation().instance() == source.reservation().instance()
                    })
                    .ok_or(PhysicalRootError::Reservation)?;
                if row.root.reservation().request().lease() != general.request_lease() {
                    return Err(PhysicalRootError::Reservation);
                }
                source_rows.push(row.clone());
            }
            SelectedProcessSources {
                entries,
                rows,
                source_rows,
                token,
                lease: general.lease(),
                request_lease: general.request_lease(),
                scope: scope.clone(),
                resources: general.resources().clone(),
                current_sources: None,
                _credit: credit,
            }
        };
        // Supplied requests are borrowed semantic values. Only the current,
        // fully guarded actor allocations leave the mutex in the snapshot.
        snapshot.with_comparison(active, command, |comparison| {
            for (entry, requested) in snapshot.entries.iter().zip(selected) {
                if !comparison.request_equal(&entry.request, requested)? {
                    return Err(PhysicalRootError::Reservation);
                }
            }
            for (row, declared) in snapshot.source_rows.iter().zip(declared_sources) {
                self.source_row_current(token, row, scope)
                    .map_err(|_| PhysicalRootError::Reservation)?;
                if !comparison.source_state_equal(row.root.state(), declared)? {
                    return Err(PhysicalRootError::Reservation);
                }
            }
            let expected = complete_epoch(&self.workspace, &snapshot.entries)
                .map_err(|_| PhysicalRootError::Reservation)?;
            if !comparison.epoch_equal(&expected, results)? {
                return Err(PhysicalRootError::Reservation);
            }
            Ok(())
        })?;
        snapshot.recheck(self)?;
        Ok(snapshot)
    }
    pub(in crate::runtime) async fn execute_workspace(
        &self,
        token: RepositorySessionToken,
        command: RepositoryWorkspaceCommand,
        request: RepositoryWorkspaceRequest,
        selected: &[Arc<RepositoryMaterializationRequest>],
        results: &RepositoryMaterializationResultEpoch,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<RepositoryWorkspaceCommand, PhysicalRootError> {
        self.execute_workspace_impl(
            token,
            command,
            request,
            ExecuteSelection::Borrowed(selected, results),
            &[],
            None,
            scope,
            active,
            || {},
            |_| {},
        )
        .await
    }
    #[cfg(test)]
    pub(in crate::runtime) async fn execute_workspace_with_recheck_hook_for_test(
        &self,
        token: RepositorySessionToken,
        command: RepositoryWorkspaceCommand,
        request: RepositoryWorkspaceRequest,
        selected: &[Arc<RepositoryMaterializationRequest>],
        results: &RepositoryMaterializationResultEpoch,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
        after_reap: impl FnOnce(&RepositoryWorkspaceCommand),
    ) -> Result<RepositoryWorkspaceCommand, PhysicalRootError> {
        self.execute_workspace_impl(
            token,
            command,
            request,
            ExecuteSelection::Borrowed(selected, results),
            &[],
            None,
            scope,
            active,
            || {},
            after_reap,
        )
        .await
    }
    pub(in crate::runtime) async fn execute_workspace_with_sources(
        &self,
        token: RepositorySessionToken,
        command: RepositoryWorkspaceCommand,
        request: RepositoryWorkspaceRequest,
        selected: &[Arc<RepositoryMaterializationRequest>],
        results: &RepositoryMaterializationResultEpoch,
        declared_sources: &[slug_bzlmod_v2::RepositorySourceSnapshotState],
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<RepositoryWorkspaceCommand, PhysicalRootError> {
        self.execute_workspace_impl(
            token,
            command,
            request,
            ExecuteSelection::Borrowed(selected, results),
            declared_sources,
            None,
            scope,
            active,
            || {},
            |_| {},
        )
        .await
    }
    /// Ordinary driver entry: the complete current Source epoch authenticates
    /// provenance, while only the independent declaration prefix grants access.
    pub(in crate::runtime) async fn execute_workspace_with_current_sources(
        &self,
        token: RepositorySessionToken,
        command: RepositoryWorkspaceCommand,
        request: RepositoryWorkspaceRequest,
        selection: OperationSelection,
        declared_sources: &[slug_bzlmod_v2::RepositorySourceSnapshotState],
        source_epoch: &slug_bzlmod_v2::RepositorySourceSnapshotEpoch,
        readers: &Arc<crate::runtime::native_source_access::NativeReaderResources>,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<RepositoryWorkspaceCommand, PhysicalRootError> {
        self.execute_workspace_impl(
            token,
            command,
            request,
            ExecuteSelection::Owned(selection),
            declared_sources,
            Some((source_epoch, readers)),
            scope,
            active,
            || {},
            |_| {},
        )
        .await
    }
    #[cfg(test)]
    pub(in crate::runtime) async fn execute_workspace_with_current_sources_before_launch_for_test(
        &self,
        token: RepositorySessionToken,
        command: RepositoryWorkspaceCommand,
        request: RepositoryWorkspaceRequest,
        selected: &[Arc<RepositoryMaterializationRequest>],
        results: &RepositoryMaterializationResultEpoch,
        declared_sources: &[slug_bzlmod_v2::RepositorySourceSnapshotState],
        source_epoch: &slug_bzlmod_v2::RepositorySourceSnapshotEpoch,
        readers: &Arc<crate::runtime::native_source_access::NativeReaderResources>,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
        before_launch: impl FnOnce(),
    ) -> Result<RepositoryWorkspaceCommand, PhysicalRootError> {
        self.execute_workspace_impl(
            token,
            command,
            request,
            ExecuteSelection::Borrowed(selected, results),
            declared_sources,
            Some((source_epoch, readers)),
            scope,
            active,
            before_launch,
            |_| {},
        )
        .await
    }
    pub(in crate::runtime) fn apply_workspace_with_sources(
        &self,
        token: RepositorySessionToken,
        mut command: RepositoryWorkspaceCommand,
        request: RepositoryWorkspaceRequest,
        selection: OperationSelection,
        declared_sources: &[slug_bzlmod_v2::RepositorySourceSnapshotState],
        source_epoch: &slug_bzlmod_v2::RepositorySourceSnapshotEpoch,
        readers: &Arc<crate::runtime::native_source_access::NativeReaderResources>,
        runtime: &tokio::runtime::Runtime,
        distdirs: &crate::runtime::ArchiveDistdirPolicy,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<RepositoryWorkspaceCommand, PhysicalRootError> {
        let current = super::source_snapshots::SelectedSourceSnapshots::new(
            self,
            token,
            source_epoch,
            readers,
        )
        .map_err(|_| PhysicalRootError::Reservation)?;
        // Filesystem links use exact, guarded Source data from this request.
        // Execute still selects its separate current-writer mount handles.
        let mut snapshot = selection
            .into_workspace_snapshot(self, token, &[], scope, active, &mut command)
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SelectedSources)
            })?;
        let sources = current
            .links_for_workspace(
                request.reservation(),
                declared_sources,
                &snapshot.resources,
                scope,
                active,
            )
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SourceLinks)
            })?;
        snapshot.current_sources = Some(current);
        snapshot.recheck(self)?;
        let active = || active() && self.session_is_active(token);
        let accepted_source = |request: &RepositoryWorkspaceRequest| {
            self.workspace_body_source(token, request, &snapshot.resources, scope)
        };
        let command = if command.can_project_pending_archive(&request)? {
            command.apply_projected_first_archive(
                request,
                sources,
                runtime,
                distdirs,
                scope,
                &active,
                accepted_source,
            )?
        } else {
            command.apply_with_sources(
                request,
                sources,
                runtime,
                distdirs,
                scope,
                &active,
                accepted_source,
            )?
        };
        snapshot.recheck(self)?;
        Ok(command)
    }

    fn workspace_body_source(
        &self,
        token: RepositorySessionToken,
        request: &RepositoryWorkspaceRequest,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
    ) -> Result<Option<AcceptedFinalBodySource>, PhysicalRootError> {
        let reservation = request.reservation();
        if let Some(prior) = self
            .previous_final_root(token, reservation)?
            .and_then(|root| root.accepted_final_body_source(reservation, resources))
        {
            return Ok(Some(prior));
        }
        let slug_bzlmod_v2::RepositoryWorkspaceOperation::Archive(archive) = request.operation()
        else {
            return Ok(None);
        };
        if archive.expected_sha256().is_none() {
            return Ok(None);
        }
        let state = self
            .state
            .lock()
            .map_err(|_| PhysicalRootError::Reservation)?;
        let active =
            matching_validated_active(&state, token).map_err(|_| PhysicalRootError::Reservation)?;
        let general = active
            .general
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        if !Arc::ptr_eq(scope, general.scope())
            || !Arc::ptr_eq(resources, general.resources())
            || general.lease() != reservation.lease()
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(active.provisional_roots.iter().find_map(|row| {
            let (
                RetainedRootOwner::Physical(root),
                RepositoryMaterializationKind::GeneralWorkspace(publication),
                Some(_),
            ) = (&row.root, &row.request.kind, &row.guard)
            else {
                return None;
            };
            root.published_archive_body_source(publication, reservation, resources, archive)
        }))
    }

    pub(super) fn previous_final_root(
        &self,
        token: RepositorySessionToken,
        reservation: &RepositoryWorkspaceReservation,
    ) -> Result<Option<Arc<RepositoryPhysicalRoot>>, PhysicalRootError> {
        let state = self
            .state
            .lock()
            .map_err(|_| PhysicalRootError::Reservation)?;
        let active =
            matching_validated_active(&state, token).map_err(|_| PhysicalRootError::Reservation)?;
        if active.workspace_lease != reservation.lease() {
            return Err(PhysicalRootError::Reservation);
        }
        let mut prior = None;
        for row in &state.accepted_roots {
            if &row.request.id.canonical_repo != reservation.repository() {
                continue;
            }
            let (
                RetainedRootOwner::Physical(root),
                RepositoryMaterializationKind::GeneralWorkspace(realization),
            ) = (&row.root, &row.request.kind)
            else {
                continue;
            };
            if row.observation_instance != root.reservation().instance()
                || realization.reservation() != root.reservation()
                || prior.is_some()
            {
                return Err(PhysicalRootError::Reservation);
            }
            prior = Some(root);
        }
        Ok(prior.cloned())
    }
    async fn execute_workspace_impl(
        &self,
        token: RepositorySessionToken,
        mut command: RepositoryWorkspaceCommand,
        request: RepositoryWorkspaceRequest,
        selection: ExecuteSelection<'_>,
        declared_sources: &[slug_bzlmod_v2::RepositorySourceSnapshotState],
        current_sources: Option<(
            &slug_bzlmod_v2::RepositorySourceSnapshotEpoch,
            &Arc<crate::runtime::native_source_access::NativeReaderResources>,
        )>,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
        before_launch: impl FnOnce(),
        after_reap: impl FnOnce(&RepositoryWorkspaceCommand),
    ) -> Result<RepositoryWorkspaceCommand, PhysicalRootError> {
        if !active() {
            return Err(PhysicalRootError::Inactive);
        }
        let slug_bzlmod_v2::RepositoryWorkspaceOperation::Execute(execute) = request.operation()
        else {
            return Err(PhysicalRootError::Mode);
        };
        let current = current_sources
            .map(|(epoch, readers)| {
                super::source_snapshots::SelectedSourceSnapshots::new(self, token, epoch, readers)
                    .map_err(|_| PhysicalRootError::Reservation)
            })
            .transpose()?;
        let mut snapshot = match selection {
            ExecuteSelection::Borrowed(selected, results) => {
                self.selected_process_sources(
                    token,
                    selected,
                    results,
                    declared_sources,
                    scope,
                    active,
                    Some(&mut command),
                )?
            }
            ExecuteSelection::Owned(selection) => selection.into_workspace_snapshot(
                self,
                token,
                declared_sources,
                scope,
                active,
                &mut command,
            )?,
        };
        snapshot.validate_manifest(
            execute.read_views(),
            request.reservation(),
            &snapshot.resources,
            scope,
            active,
            &mut command,
        )?;
        snapshot.current_sources = current;
        before_launch();
        snapshot.recheck(self)?;
        let command = command
            .execute_selected_sources(request, &snapshot, self, scope, &|| {
                active() && self.session_is_active(token)
            })
            .await?;
        after_reap(&command);
        if !active() {
            return Err(PhysicalRootError::Inactive);
        }
        scope.check()?;
        // The worker's updated epoch/controllers remain private until this full
        // same-token association check. Refusal consumes them after actual reap.
        snapshot.recheck(self)?;
        Ok(command)
    }
}

#[cfg(test)]
#[path = "process_view_tests.rs"]
mod tests;
