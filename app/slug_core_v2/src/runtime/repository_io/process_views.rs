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

pub(in crate::runtime) struct SelectedProcessSources {
    entries: Vec<RepositoryMaterializationEpochEntry>,
    rows: Vec<RetainedRepositoryRoot>,
    source_rows: Vec<super::source_snapshots::SourceSnapshotRow>,
    token: RepositorySessionToken,
    lease: u64,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    current_sources: Option<super::source_snapshots::SelectedSourceSnapshots>,
    _credit: crate::runtime::repository_physical_root::ResourceCredit,
}
impl SelectedProcessSources {
    pub(in crate::runtime) fn validate_manifest(
        &self,
        manifest: &RepositoryWorkspaceReadViewManifest,
        executor: &RepositoryWorkspaceReservation,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        if self.lease != executor.lease()
            || !Arc::ptr_eq(resources, &self.resources)
            || !Arc::ptr_eq(scope, &self.scope)
            || manifest.views().len() != self.rows.len() + self.source_rows.len()
        {
            return Err(PhysicalRootError::Reservation);
        }
        manifest
            .validate_for(executor)
            .map_err(PhysicalRootError::Protocol)?;
        let mut comparison = crate::runtime::repository_physical_root::ViewComparison::new(
            resources, scope, active,
        )?;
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
    }
    pub(in crate::runtime) fn matches_data(&self, data: &Arc<NativeReadViewData>) -> bool {
        if let Some(source) = data.source_root() {
            return self.source_rows.iter().any(|row| {
                Arc::ptr_eq(&row.root, source)
                    && data
                        .projection()
                        .source_state()
                        .is_some_and(|state| row.root.state().same_allocation(state))
            });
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
            if row.root.reservation().lease() != self.lease
                || !active
                    .source_snapshots
                    .iter()
                    .any(|now| Arc::ptr_eq(&now.root, &row.root))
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
    ) -> Result<SelectedProcessSources, PhysicalRootError> {
        if !active() {
            return Err(PhysicalRootError::Inactive);
        }
        scope.check()?;
        self.check_command_scope(token, scope)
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
                row.root.check_origin(scope, &|| true)?;
                if row.root.reservation().lease() != general.lease() {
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
                scope: scope.clone(),
                resources: general.resources().clone(),
                current_sources: None,
                _credit: credit,
            }
        };
        // Supplied requests are borrowed semantic values. Only the current,
        // fully guarded actor allocations leave the mutex in the snapshot.
        let mut comparison = crate::runtime::repository_physical_root::ViewComparison::new(
            &snapshot.resources,
            scope,
            active,
        )?;
        for (entry, requested) in snapshot.entries.iter().zip(selected) {
            if !comparison.request_equal(&entry.request, requested)? {
                return Err(PhysicalRootError::Reservation);
            }
        }
        for (row, declared) in snapshot.source_rows.iter().zip(declared_sources) {
            if !comparison.source_state_equal(row.root.state(), declared)? {
                return Err(PhysicalRootError::Reservation);
            }
        }
        let expected = complete_epoch(&self.workspace, &snapshot.entries)
            .map_err(|_| PhysicalRootError::Reservation)?;
        if !comparison.epoch_equal(&expected, results)? {
            return Err(PhysicalRootError::Reservation);
        }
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
            selected,
            results,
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
            selected,
            results,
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
            selected,
            results,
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
        selected: &[Arc<RepositoryMaterializationRequest>],
        results: &RepositoryMaterializationResultEpoch,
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
            selected,
            results,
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
            selected,
            results,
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
        command: RepositoryWorkspaceCommand,
        request: RepositoryWorkspaceRequest,
        selected: &[Arc<RepositoryMaterializationRequest>],
        results: &RepositoryMaterializationResultEpoch,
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
        // The full epoch authenticates every Source read. Only declarations
        // from this writer may be used by the native link/mount controller.
        let writer = request.reservation().lease();
        let has_retired_source = declared_sources
            .iter()
            .any(|source| source.reservation().lease() != writer);
        let _declaration_credit = if has_retired_source {
            if matches!(
                request.operation(),
                slug_bzlmod_v2::RepositoryWorkspaceOperation::Execute(_)
                    | slug_bzlmod_v2::RepositoryWorkspaceOperation::Symlink {
                        source: Some(_),
                        ..
                    }
            ) || declared_sources.len() > slug_bzlmod_v2::REPOSITORY_WORKSPACE_MAX_READ_VIEWS
            {
                return Err(PhysicalRootError::Reservation);
            }
            let credit = readers
                .reserve(
                    declared_sources.len()
                        * std::mem::size_of::<slug_bzlmod_v2::RepositorySourceSnapshotState>(),
                    0,
                    0,
                )
                .map_err(|_| PhysicalRootError::Resource)?;
            Some(credit)
        } else {
            None
        };
        let mut current_declarations = Vec::new();
        let declared_sources = if has_retired_source {
            current_declarations
                .try_reserve_exact(declared_sources.len())
                .map_err(|_| PhysicalRootError::Resource)?;
            if current_declarations.capacity() > declared_sources.len() {
                return Err(PhysicalRootError::Resource);
            }
            for declared in declared_sources {
                if declared.reservation().lease() == writer {
                    current_declarations.push(declared.clone());
                } else if source_epoch
                    .find(declared.reservation().request())
                    .map_err(PhysicalRootError::Protocol)?
                    != Some(declared)
                {
                    return Err(PhysicalRootError::Reservation);
                }
            }
            current_declarations.as_slice()
        } else {
            declared_sources
        };
        let mut snapshot = self.selected_process_sources(
            token,
            selected,
            results,
            declared_sources,
            scope,
            active,
        )?;
        let sources =
            command.source_links_for_declared(&snapshot, declared_sources, scope, active)?;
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
        command: RepositoryWorkspaceCommand,
        request: RepositoryWorkspaceRequest,
        selected: &[Arc<RepositoryMaterializationRequest>],
        results: &RepositoryMaterializationResultEpoch,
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
        let mut snapshot = self.selected_process_sources(
            token,
            selected,
            results,
            declared_sources,
            scope,
            active,
        )?;
        snapshot.validate_manifest(
            execute.read_views(),
            request.reservation(),
            &snapshot.resources,
            scope,
            active,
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
