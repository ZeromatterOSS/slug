//! Exclusive controller checkout. All selected facts validate before any token
//! leaves the command; ordinary semantic records use the same actual runner.
use slug_bzlmod_v2::RepositoryWorkspaceReadViewManifest;

use super::super::super::mount_lease::batch::NativeViewBatch;
use super::super::super::mount_lease::batch::RestoredProcessViews;
use super::super::super::mount_lease::launch::ExecuteLaunch;
use super::super::super::mount_lease::launch::SelectedExecuteDecision;
use super::super::super::mount_lease::launch::SelectedExecuteLaunch;
use super::super::super::mount_lease::readonly::FinalizedRepositoryView;
use super::super::super::mount_lease::selected_runtime_volume;
use super::*;
use crate::runtime::repository_io::process_views::SelectedProcessSources;

pub(super) struct RetainedProcessView {
    pub(super) view: FinalizedRepositoryView,
    pub(super) data: Arc<NativeReadViewData>,
}
#[derive(Clone, Copy)]
enum ProcessViewSlot {
    Workspace(usize),
    Source(usize),
}
impl RepositoryWorkspaceCommand {
    #[allow(dead_code)] // Selected module-extension activation remains private.
    pub(in crate::runtime) async fn attach_native_tool_trees(
        mut self,
        prepared: crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<(Self, Option<selected_runtime_volume::SelectedWorkspace>), PhysicalRootError> {
        let Some(inputs) = self.take_selected_tool_views(&prepared, active)? else {
            return Ok((self, None));
        };
        let mut attached = selected_runtime_volume::attach_native_tool_trees(
            prepared,
            inputs,
            &self.scope,
            &self.resources,
            self.retirement_observer(),
            self.launcher(),
            active,
        )
        .await?;
        let views = attached
            .take_restored_views()
            .ok_or(PhysicalRootError::Mode)?;
        let scope = self.scope.clone();
        let command = self.restore_process_views(views, &scope, active)?;
        Ok((command, Some(attached)))
    }

    #[allow(dead_code)] // Selected module-extension activation remains private.
    pub(in crate::runtime) async fn execute_native_selected_view(
        mut self,
        prepared: crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease,
        replay: Option<&mut super::super::super::SelectedProcessReplay>,
        keep_base: bool,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<(Self, selected_runtime_volume::SelectedProcessObservation), PhysicalRootError>
    {
        let inputs = self.take_selected_tool_views(&prepared, active)?;
        let (observation, views) = selected_runtime_volume::execute_view(
            prepared,
            replay,
            keep_base,
            inputs,
            &self.scope,
            &self.resources,
            self.retirement_observer(),
            self.launcher(),
            active,
        )
        .await?;
        if let Some(views) = views {
            let scope = self.scope.clone();
            self = self.restore_process_views(views, &scope, active)?;
        }
        Ok((self, observation))
    }

    fn take_selected_tool_views(
        &mut self,
        prepared: &crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<selected_runtime_volume::SelectedViewInputs>, PhysicalRootError> {
        self.check_scope(&self.scope, active)?;
        let Some(domain) = self.mount_domain().cloned() else {
            return Ok(None);
        };
        let count = prepared.facts().profile().tool_sources().sources().len();
        let pair_bytes = std::mem::size_of::<(FinalizedRepositoryView, Arc<NativeReadViewData>)>();
        let credit = self.resources.reserve(
            add(
                count
                    .checked_mul(pair_bytes + std::mem::size_of::<usize>())
                    .ok_or(PhysicalRootError::Resource)?,
                slug_bzlmod_v2::RepositoryWorkspaceBody::decode_scratch_bytes(),
            )?,
            0,
            0,
        )?;
        let mut selected = Vec::new();
        selected
            .try_reserve_exact(count)
            .map_err(|_| PhysicalRootError::Resource)?;
        if selected.capacity() > count {
            return Err(PhysicalRootError::Resource);
        }
        for (index, slot) in self.finalized.iter().enumerate() {
            let Some(retained) = &slot.process_view else {
                continue;
            };
            let root = retained.data.root().ok_or(PhysicalRootError::Reservation)?;
            if prepared.certifies_native_tool_tree(root, &self.scope, active)? {
                if selected.len() == count {
                    return Err(PhysicalRootError::Reservation);
                }
                selected.push(index);
            }
        }
        if selected.is_empty() {
            return Ok(None);
        }
        let mut pairs = Vec::new();
        pairs
            .try_reserve_exact(selected.len())
            .map_err(|_| PhysicalRootError::Resource)?;
        if pairs.capacity() > selected.len() {
            return Err(PhysicalRootError::Resource);
        }
        for index in selected {
            let retained = self
                .take_process_view(ProcessViewSlot::Workspace(index))
                .ok_or(PhysicalRootError::Reservation)?;
            pairs.push((retained.view, retained.data));
        }
        Ok(Some(selected_runtime_volume::SelectedViewInputs {
            pairs,
            domain,
            _credit: credit,
        }))
    }

    pub(in crate::runtime) fn source_links_for_declared(
        &self,
        snapshot: &SelectedProcessSources,
        declared: &[slug_bzlmod_v2::RepositorySourceSnapshotState],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Arc<SourceLinkSet>, PhysicalRootError> {
        self.check_scope(scope, active)?;
        if declared.len() > 128 {
            return Err(PhysicalRootError::Resource);
        }
        // The borrowed scan allocates nothing. A comparison memo may retain
        // foreign states only after their complete allocation guard is admitted.
        let mut foreign = 0usize;
        for state in declared {
            let slot = self
                .source_slots
                .iter()
                .find(|slot| slot.reservation.instance() == state.reservation().instance())
                .ok_or(PhysicalRootError::Reservation)?;
            let retained = slot
                .process_view
                .as_ref()
                .ok_or(PhysicalRootError::Reservation)?;
            let canonical = retained
                .data
                .projection()
                .source_state()
                .ok_or(PhysicalRootError::Reservation)?;
            if !canonical.same_allocation(state) {
                foreign = add(
                    foreign,
                    state
                        .retained_storage_bytes()
                        .map_err(PhysicalRootError::Protocol)?,
                )?;
            }
        }
        let _foreign = self.resources.reserve(foreign, 0, 0)?;
        let _selection = self.resources.reserve(
            add(
                4096,
                declared
                    .len()
                    .checked_mul(2 * std::mem::size_of::<Arc<NativeReadViewData>>())
                    .ok_or(PhysicalRootError::Resource)?,
            )?,
            0,
            0,
        )?;
        let mut comparison = ViewComparison::new(&self.resources, scope, active)?;
        let mut owners = Vec::with_capacity(declared.len());
        for state in declared {
            self.check_scope(scope, active)?;
            let slot = self
                .source_slots
                .iter()
                .find(|slot| slot.reservation.instance() == state.reservation().instance())
                .ok_or(PhysicalRootError::Reservation)?;
            let retained = slot
                .process_view
                .as_ref()
                .ok_or(PhysicalRootError::Reservation)?;
            let canonical = retained
                .data
                .projection()
                .source_state()
                .ok_or(PhysicalRootError::Reservation)?;
            if !snapshot.matches_data(&retained.data)
                || !comparison.source_state_equal(state, canonical)?
                || !Arc::ptr_eq(
                    retained.view.domain(),
                    self.mount_domain
                        .as_ref()
                        .ok_or(PhysicalRootError::Reservation)?,
                )
            {
                return Err(PhysicalRootError::Reservation);
            }
            let source = retained
                .data
                .source_root()
                .ok_or(PhysicalRootError::Reservation)?;
            source.check_origin(scope, active)?;
            if !Arc::ptr_eq(&source.resources, &self.resources) {
                return Err(PhysicalRootError::Reservation);
            }
            owners.push(retained.data.clone());
        }
        SourceLinkSet::new(&owners, &self.resources, scope, active)
    }
    fn process_view_slot(
        &self,
        projection: &slug_bzlmod_v2::RepositoryWorkspaceReadView,
    ) -> Result<ProcessViewSlot, PhysicalRootError> {
        if let Some(state) = projection.source_state() {
            return self
                .source_slots
                .iter()
                .position(|slot| &slot.reservation == state.reservation())
                .map(ProcessViewSlot::Source)
                .ok_or(PhysicalRootError::Reservation);
        }
        let state = projection
            .workspace_state()
            .ok_or(PhysicalRootError::Reservation)?;
        self.finalized
            .iter()
            .position(|slot| &slot.reservation == state.reservation())
            .map(ProcessViewSlot::Workspace)
            .ok_or(PhysicalRootError::Reservation)
    }
    fn process_view_at(&self, slot: ProcessViewSlot) -> Option<&RetainedProcessView> {
        match slot {
            ProcessViewSlot::Workspace(i) => self.finalized[i].process_view.as_ref(),
            ProcessViewSlot::Source(i) => self.source_slots[i].process_view.as_ref(),
        }
    }
    fn take_process_view(&mut self, slot: ProcessViewSlot) -> Option<RetainedProcessView> {
        match slot {
            ProcessViewSlot::Workspace(i) => self.finalized[i].process_view.take(),
            ProcessViewSlot::Source(i) => self.source_slots[i].process_view.take(),
        }
    }
    fn set_process_view(&mut self, slot: ProcessViewSlot, view: RetainedProcessView) {
        match slot {
            ProcessViewSlot::Workspace(i) => self.finalized[i].process_view = Some(view),
            ProcessViewSlot::Source(i) => self.source_slots[i].process_view = Some(view),
        }
    }
    pub(in crate::runtime::repository_physical_root) fn install_process_view(
        mut self,
        sealed: &super::super::super::SealedWorkspaceMaterialization,
        view: FinalizedRepositoryView,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        self.check_scope(scope, active)?;
        let reservation = sealed.root().reservation();
        let slot = self.reservation_slot(reservation)?;
        if self.roots[slot].progress.is_some()
            || self.roots[slot].initial.is_some()
            || self.roots[slot].lease.is_some()
            || self.roots[slot].pending_claim.is_some()
            || view.instance() != reservation.instance()
            || view.root_identity() != sealed.root().identity
            || !Arc::ptr_eq(
                view.domain(),
                self.mount_domain
                    .as_ref()
                    .ok_or(PhysicalRootError::Reservation)?,
            )
        {
            return Err(PhysicalRootError::Reservation);
        }
        let data = NativeReadViewData::from_sealed(sealed)?;
        let next = self
            .source_dependencies
            .merge(std::slice::from_ref(&data), &self.resources)?;
        Self::grow_slot_table(&mut self.finalized, &mut self._control, self.max_roots)?;
        let root = self.roots.swap_remove(slot);
        self.finalized.push(FinalizedWorkspaceSlot {
            reservation: root.reservation,
            process_view: Some(RetainedProcessView { view, data }),
            body_ledger: root.body_ledger,
        });
        self.source_dependencies = next;
        Ok(self)
    }
    pub(in crate::runtime) async fn finalize_workspace(
        self,
        request: Arc<slug_bzlmod_v2::RepositoryMaterializationRequest>,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<(Self, super::super::super::SealedWorkspaceMaterialization), PhysicalRootError>
    {
        let (command, sealed, view) = self.finalize_read_view(request, scope, active).await?;
        let command = command.install_process_view(&sealed, view, scope, active)?;
        Ok((command, sealed))
    }
    pub(in crate::runtime::repository_physical_root) fn admit_selected_execute(
        mut self,
        request: RepositoryWorkspaceRequest,
        sources: &SelectedProcessSources,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<SelectedExecuteDecision, PhysicalRootError> {
        self.check_scope(scope, active)?;
        let slot = self.root_slot(request.reservation())?;
        self.compare_transcript(slot)?;
        if !matches!(
            request.operation(),
            RepositoryWorkspaceOperation::Execute(_)
        ) {
            return Err(PhysicalRootError::Mode);
        }
        // The raw incoming request remains guarded until its foreign projection
        // owners are dropped after canonicalization. No source bytes are copied.
        let bodies = self.request_body_candidates(&request, scope, active)?;
        let partition = request
            .body_covered_storage_partition()
            .map_err(PhysicalRootError::Protocol)?;
        let mut canonical_pointers = true;
        request.visit_read_views(&mut |view| {
            canonical_pointers &= self
                .source_dependencies
                .owners()
                .iter()
                .any(|owner| owner.same_state_allocation(view))
        });
        let bytes = if canonical_pointers {
            partition.owned_bytes()
        } else {
            partition
                .total_bytes()
                .map_err(PhysicalRootError::Protocol)?
        };
        struct Incoming {
            request: RepositoryWorkspaceRequest,
            bodies: NativeBodyCandidates,
            _credit: ResourceCredit,
        }
        let incoming = Incoming {
            request,
            bodies,
            _credit: self.resources.reserve(bytes, 0, 0)?,
        };
        let RepositoryWorkspaceOperation::Execute(execute) = incoming.request.operation() else {
            unreachable!()
        };
        sources.validate_manifest(
            execute.read_views(),
            incoming.request.reservation(),
            &self.resources,
            scope,
            active,
        )?;
        let count = execute.read_views().views().len();
        let _selection = self.resources.reserve(
            add(
                4096,
                count.checked_mul(512).ok_or(PhysicalRootError::Resource)?,
            )?,
            0,
            0,
        )?;
        let mut indices = Vec::with_capacity(count);
        let mut canonical_bytes = incoming
            .request
            .body_covered_storage_partition()
            .map_err(PhysicalRootError::Protocol)?
            .owned_bytes();
        for projection in execute.read_views().views() {
            let index = self.process_view_slot(projection)?;
            let controller = self
                .process_view_at(index)
                .ok_or(PhysicalRootError::Reservation)?;
            if controller.data.projection().repo_spec() != projection.repo_spec()
                || !sources.matches_data(&controller.data)
                || !Arc::ptr_eq(
                    controller.view.domain(),
                    self.mount_domain
                        .as_ref()
                        .ok_or(PhysicalRootError::Reservation)?,
                )
            {
                return Err(PhysicalRootError::Reservation);
            }
            indices.push(index);
            canonical_bytes = add(
                canonical_bytes,
                controller
                    .data
                    .projection()
                    .storage_partition()
                    .map_err(PhysicalRootError::Protocol)?
                    .owned_bytes(),
            )?;
        }
        let _construction = self.resources.reserve(
            add(
                canonical_bytes,
                add(
                    4096,
                    count.checked_mul(512).ok_or(PhysicalRootError::Resource)?,
                )?,
            )?,
            0,
            0,
        )?;
        let canonical = indices
            .iter()
            .map(|index| {
                self.process_view_at(*index)
                    .expect("validated controller")
                    .data
                    .projection()
                    .clone()
            })
            .collect();
        let manifest =
            RepositoryWorkspaceReadViewManifest::new(incoming.request.reservation(), canonical)
                .map_err(PhysicalRootError::Protocol)?;
        let request = incoming
            .request
            .clone()
            .with_read_views(manifest)
            .map_err(PhysicalRootError::Protocol)?;
        let covered = CoveredWorkspaceRequest::from_canonical_with_bodies(
            request,
            self.source_dependencies.clone(),
            &self.resources,
            incoming.bodies,
            scope,
            active,
        )?;
        if let RepositoryWorkspaceOperation::Execute(execute) = covered.operation() {
            let sources = SourceLinkSet::from_views(
                covered.dependencies(),
                execute.read_views().views(),
                &self.resources,
                scope,
                active,
            )?;
            if !sources.dependencies().covers_state(covered.predecessor()) {
                return Err(PhysicalRootError::Reservation);
            }
            for view in execute.read_views().views() {
                if view
                    .workspace_state()
                    .is_some_and(|state| !sources.dependencies().covers_state(state))
                {
                    // Data dependencies keep sealed bytes alive; they never
                    // implicitly declare another child-visible mount view.
                    return Err(PhysicalRootError::UnsupportedOperation);
                }
            }
        }
        let progress = self.roots[slot]
            .progress
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        if progress
            .transcript()
            .replay(covered.request())
            .map_err(PhysicalRootError::Protocol)?
            .is_some()
        {
            return Ok(SelectedExecuteDecision::Replay(self));
        }
        // Full admission and construction credits precede the infallible local
        // checkout. The command is exclusive, so there is no token mutex/race.
        let executor = progress.builder.identity;
        let domain = self
            .mount_domain
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?
            .clone();
        let resources = self.resources.clone();
        let scope = scope.clone();
        let mut pairs = Vec::with_capacity(count);
        for index in indices {
            let retained = self
                .take_process_view(index)
                .expect("validated exclusive controller");
            pairs.push((retained.view, retained.data));
        }
        let batch = NativeViewBatch::new(
            pairs,
            covered.clone(),
            executor,
            domain,
            scope.clone(),
            resources,
        )?;
        let mode = self.roots[slot].progress.as_ref().unwrap().builder.mode;
        let launcher = self.launcher().clone();
        let admission = self.admit_native_covered(covered, mode, &scope, active)?;
        let root = ExecuteLaunch::new(admission, active)?;
        Ok(SelectedExecuteDecision::Launch(
            SelectedExecuteLaunch::new(root, batch)?,
            launcher,
        ))
    }
    pub(in crate::runtime) async fn execute_selected_sources(
        self,
        request: RepositoryWorkspaceRequest,
        sources: &SelectedProcessSources,
        actor: &crate::runtime::repository_io::RepositoryMaterializer,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<Self, PhysicalRootError> {
        let decision = self.admit_selected_execute(request, sources, scope, active)?;
        sources.recheck(actor)?;
        super::super::super::run_selected_process(decision, active).await
    }
    pub(in crate::runtime::repository_physical_root) fn restore_process_views(
        mut self,
        mut restored: RestoredProcessViews,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        self.check_scope(scope, active)?;
        for (view, data) in restored.pairs() {
            let slot = self.process_view_slot(data.projection())?;
            if self.process_view_at(slot).is_some()
                || view.instance() != data.projection().instance()
                || view.root_identity() != data.identity()
                || !Arc::ptr_eq(
                    view.domain(),
                    self.mount_domain
                        .as_ref()
                        .ok_or(PhysicalRootError::Reservation)?,
                )
            {
                return Err(PhysicalRootError::Reservation);
            }
        }
        for (view, data) in restored.take_pairs() {
            let slot = self.process_view_slot(data.projection())?;
            self.set_process_view(slot, RetainedProcessView { view, data });
        }
        Ok(self)
    }
}
