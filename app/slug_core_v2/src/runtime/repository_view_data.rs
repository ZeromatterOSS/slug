//! Data-only coverage for immutable process-view projections. These owners may
//! follow native requests/history, but never contain mount/domain authority.
use slug_bzlmod_v2::RepositoryWorkspaceReadView;
use slug_bzlmod_v2::RepositoryWorkspaceRequest;

use super::*;

#[derive(Debug)]
pub(in crate::runtime) struct NativeReadViewData {
    projection: RepositoryWorkspaceReadView,
    root: ReadViewRoot,
    _credit: ResourceCredit,
}
#[derive(Debug)]
enum ReadViewRoot {
    Workspace(Arc<RepositoryPhysicalRoot>),
    Source(Arc<source::RepositorySourceRoot>),
}
impl NativeReadViewData {
    pub(super) fn from_sealed(
        sealed: &SealedWorkspaceMaterialization,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        let spec = &sealed.request().repo_spec;
        let bytes = add(
            arc_bytes::<Self>()?,
            spec.workspace_retained_storage_bytes()
                .map_err(PhysicalRootError::Protocol)?,
        )?;
        let credit = sealed.root().resources.reserve(bytes, 0, 0)?;
        let projection =
            RepositoryWorkspaceReadView::new(spec.clone(), sealed.root().state().clone())
                .map_err(PhysicalRootError::Protocol)?;
        Ok(Arc::new(Self {
            projection,
            root: ReadViewRoot::Workspace(sealed.root().clone()),
            _credit: credit,
        }))
    }
    pub(in crate::runtime) fn projection(&self) -> &RepositoryWorkspaceReadView {
        &self.projection
    }
    pub(in crate::runtime) fn from_source(
        root: Arc<source::RepositorySourceRoot>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        let projection = RepositoryWorkspaceReadView::from_source(root.state().clone())
            .map_err(PhysicalRootError::Protocol)?;
        let bytes = add(
            arc_bytes::<Self>()?,
            projection
                .storage_partition()
                .map_err(PhysicalRootError::Protocol)?
                .owned_bytes(),
        )?;
        let credit = root.resources.reserve(bytes, 0, 0)?;
        Ok(Arc::new(Self {
            projection,
            root: ReadViewRoot::Source(root),
            _credit: credit,
        }))
    }
    pub(in crate::runtime) fn root(&self) -> Option<&Arc<RepositoryPhysicalRoot>> {
        match &self.root {
            ReadViewRoot::Workspace(root) => Some(root),
            _ => None,
        }
    }
    pub(in crate::runtime) fn source_root(&self) -> Option<&Arc<source::RepositorySourceRoot>> {
        match &self.root {
            ReadViewRoot::Source(root) => Some(root),
            _ => None,
        }
    }
    pub(super) fn identity(&self) -> RootIdentity {
        match &self.root {
            ReadViewRoot::Workspace(root) => root.identity,
            ReadViewRoot::Source(root) => root.identity,
        }
    }
    pub(super) fn same_state_allocation(&self, view: &RepositoryWorkspaceReadView) -> bool {
        match (
            self.projection.workspace_state(),
            view.workspace_state(),
            self.projection.source_state(),
            view.source_state(),
        ) {
            (Some(a), Some(b), None, None) => Arc::ptr_eq(a, b),
            (None, None, Some(a), Some(b)) => a.same_allocation(b),
            _ => false,
        }
    }
    pub(super) fn covers(&self, view: &RepositoryWorkspaceReadView) -> bool {
        self.same_state_allocation(view) && self.projection.repo_spec() == view.repo_spec()
    }
}

#[derive(Debug)]
pub(in crate::runtime) struct NativeReadViewDependencies {
    owners: Vec<Arc<NativeReadViewData>>,
    max_owners: usize,
    _credit: ResourceCredit,
}
impl NativeReadViewDependencies {
    fn owner_array_bytes(capacity: usize) -> Result<usize, PhysicalRootError> {
        capacity
            .checked_mul(std::mem::size_of::<Arc<NativeReadViewData>>())
            .ok_or(PhysicalRootError::Resource)
    }

    fn owner_bytes(capacity: usize) -> Result<usize, PhysicalRootError> {
        add(arc_bytes::<Self>()?, Self::owner_array_bytes(capacity)?)
    }

    fn allocate_owners(
        capacity: usize,
        max_owners: usize,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Self, PhysicalRootError> {
        let mut pending = Self {
            owners: Vec::new(),
            max_owners,
            _credit: resources.reserve(Self::owner_bytes(capacity)?, 0, 0)?,
        };
        pending
            .owners
            .try_reserve_exact(capacity)
            .map_err(|_| PhysicalRootError::Resource)?;
        if pending.owners.capacity() > capacity {
            return Err(PhysicalRootError::Resource);
        }
        pending
            ._credit
            .shrink_retained_to(Self::owner_bytes(pending.owners.capacity())?)?;
        Ok(pending)
    }

    fn grow_owner_references(
        &mut self,
        limit: usize,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<(), PhysicalRootError> {
        let previous = self.owners.capacity();
        let capacity = previous.saturating_mul(2).max(1).min(limit);
        if capacity <= previous {
            return Err(PhysicalRootError::Resource);
        }
        // Only reallocation can overlap two arrays. The old array and final
        // Arc layout are already paid by the prospective retained owner.
        let growth = resources.reserve(Self::owner_array_bytes(capacity)?, 0, 0)?;
        self.owners
            .try_reserve_exact(capacity - self.owners.len())
            .map_err(|_| PhysicalRootError::Resource)?;
        self._credit
            .bytes
            .try_absorb(growth.bytes)
            .map_err(|_| PhysicalRootError::Resource)?;
        if self.owners.capacity() > capacity {
            return Err(PhysicalRootError::Resource);
        }
        self._credit
            .shrink_retained_to(Self::owner_bytes(self.owners.capacity())?)
    }

    pub(super) fn empty(
        resources: &Arc<RepositoryRootResources>,
        max_owners: usize,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        Self::from_owners(Vec::new(), max_owners, resources)
    }
    pub(super) fn from_owners(
        owners: Vec<Arc<NativeReadViewData>>,
        max_owners: usize,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        if owners.len() > max_owners || owners.capacity() > max_owners {
            return Err(PhysicalRootError::Resource);
        }
        let credit = resources.reserve(Self::owner_bytes(owners.capacity())?, 0, 0)?;
        Ok(Arc::new(Self {
            owners,
            max_owners,
            _credit: credit,
        }))
    }
    pub(super) fn merge(
        &self,
        additions: &[Arc<NativeReadViewData>],
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        let capacity = self
            .owners
            .len()
            .checked_add(additions.len())
            .ok_or(PhysicalRootError::Resource)?
            .min(self.max_owners);
        // The predecessor keeps its own credit. This Vec is moved intact
        // into the successor Arc, so pay its allocation and Arc layout once.
        let mut pending = Self::allocate_owners(capacity, self.max_owners, resources)?;
        let owners = &mut pending.owners;
        for owner in self.owners.iter().chain(additions) {
            if owners.iter().any(|old| Arc::ptr_eq(old, owner)) {
                continue;
            }
            if owners.len() == capacity {
                return Err(PhysicalRootError::Resource);
            }
            if owners.iter().any(|old: &Arc<NativeReadViewData>| {
                old.projection.instance() == owner.projection.instance()
            }) {
                return Err(PhysicalRootError::Reservation);
            }
            owners.push(owner.clone());
        }
        Ok(Arc::new(pending))
    }
    pub(in crate::runtime) fn owners(&self) -> &[Arc<NativeReadViewData>] {
        &self.owners
    }
    pub(super) fn covers_request(&self, request: &RepositoryWorkspaceRequest) -> bool {
        let mut covered = true;
        request.visit_read_views(&mut |view| {
            covered &= self.owners.iter().any(|owner| owner.covers(view))
        });
        covered
    }
    pub(super) fn covers_state(&self, state: &RepositoryWorkspaceState) -> bool {
        state.source_bindings().iter().all(|view| {
            self.owners
                .iter()
                .any(|owner| owner.source_root().is_some() && owner.covers(view))
        })
    }
    pub(super) fn for_state(
        &self,
        state: &RepositoryWorkspaceState,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        self.retain_references(
            |visit| {
                for view in state.source_bindings() {
                    visit(view);
                }
            },
            resources,
        )
    }
    pub(super) fn covers_transcript(
        &self,
        transcript: &slug_bzlmod_v2::RepositoryWorkspaceTranscript,
    ) -> bool {
        let mut covered = true;
        transcript.visit_read_views(&mut |view| {
            covered &= self.owners.iter().any(|owner| owner.covers(view))
        });
        covered
    }
    /// Storage coverage only, never semantic authentication. Every incoming
    /// Spec/manifest allocation still needs its complete owned-partition credit.
    pub(super) fn covers_transcript_state_allocations(
        &self,
        transcript: &slug_bzlmod_v2::RepositoryWorkspaceTranscript,
    ) -> bool {
        let mut covered = true;
        transcript.visit_read_views(&mut |view| {
            covered &= self
                .owners
                .iter()
                .any(|owner| owner.same_state_allocation(view))
        });
        covered
    }
    pub(super) fn covers_epoch(&self, epoch: &slug_bzlmod_v2::RepositoryWorkspaceEpoch) -> bool {
        let mut covered = true;
        epoch.visit_read_views(&mut |view| {
            covered &= self.owners.iter().any(|owner| owner.covers(view))
        });
        covered
    }
    fn retain_references(
        &self,
        visit: impl FnOnce(&mut dyn FnMut(&RepositoryWorkspaceReadView)),
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        let mut pending = Self::allocate_owners(0, self.max_owners, resources)?;
        let mut refusal = None;
        visit(&mut |view| {
            if refusal.is_some() {
                return;
            }
            let Some(owner) = self.owners.iter().find(|owner| owner.covers(view)) else {
                refusal = Some(PhysicalRootError::Reservation);
                return;
            };
            if pending.owners.iter().any(|old| Arc::ptr_eq(old, owner)) {
                return;
            }
            if pending.owners.len() == pending.owners.capacity()
                && let Err(error) = pending.grow_owner_references(self.owners.len(), resources)
            {
                refusal = Some(error);
                return;
            }
            pending.owners.push(owner.clone());
        });
        if let Some(error) = refusal {
            return Err(error);
        }
        Ok(Arc::new(pending))
    }
    pub(super) fn for_request(
        &self,
        request: &RepositoryWorkspaceRequest,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        self.retain_references(
            |visit| request.visit_read_views(&mut |view| visit(view)),
            resources,
        )
    }
    pub(super) fn for_transcript(
        &self,
        transcript: &slug_bzlmod_v2::RepositoryWorkspaceTranscript,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        self.retain_references(
            |visit| transcript.visit_read_views(&mut |view| visit(view)),
            resources,
        )
    }
}

#[cfg(test)]
#[test]
fn empty_read_view_dependency_projections_fit_one_exact_credit() {
    const LIMIT: usize = 8 * 1024 * 1024;
    let bank = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(LIMIT, 4, 4096).unwrap(),
    )
    .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let original = NativeReadViewDependencies::empty(&bank, 240).unwrap();
    let retained = bank.snapshot().retained_bytes;
    let exact = arc_bytes::<NativeReadViewDependencies>().unwrap();
    let filler = bank.reserve(LIMIT - retained - exact, 0, 0).unwrap();
    for merge in [false, true] {
        let project = || {
            if merge {
                original.merge(&[], &bank)
            } else {
                original.retain_references(|_| {}, &bank)
            }
        };
        let short = bank.reserve(1, 0, 0).unwrap();
        assert!(matches!(
            project(),
            Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                used,
                requested,
                limit,
            }) if requested == exact as u64 && used + requested == limit + 1
        ));
        drop(short);
        let successor = project().unwrap();
        assert_eq!(bank.snapshot().retained_bytes, LIMIT);
        assert_eq!(successor.max_owners, original.max_owners);
        assert_eq!(successor.owners.capacity(), 0);
        drop(successor);
        assert_eq!(bank.snapshot().retained_bytes, LIMIT - exact);
    }
    drop((filler, original));
    let retired = bank.snapshot();
    assert_eq!(retired.retained_bytes, baseline);
    assert_eq!((retired.native_fds, retired.backing_bytes), (0, 0));
}

/// A raw request can use the owned-only storage partition only after its exact
/// canonical source projections have independent data-root lifetime coverage.
#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct CoveredWorkspaceRequest {
    request: Arc<RepositoryWorkspaceRequest>,
    dependencies: Arc<NativeReadViewDependencies>,
    owned_bytes: usize,
    body_candidates: Option<NativeBodyCandidates>,
    _credit: ResourceCredit,
}
impl std::ops::Deref for CoveredWorkspaceRequest {
    type Target = RepositoryWorkspaceRequest;
    fn deref(&self) -> &Self::Target {
        &self.request
    }
}
impl CoveredWorkspaceRequest {
    pub(super) fn from_canonical(
        request: RepositoryWorkspaceRequest,
        dependencies: Arc<NativeReadViewDependencies>,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        Self::from_canonical_inner(request, dependencies, resources, None, None, &|| true)
    }
    pub(super) fn from_canonical_with_bodies(
        request: RepositoryWorkspaceRequest,
        dependencies: Arc<NativeReadViewDependencies>,
        resources: &Arc<RepositoryRootResources>,
        bodies: NativeBodyCandidates,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        Self::from_canonical_inner(
            request,
            dependencies,
            resources,
            Some(bodies),
            Some(scope),
            active,
        )
    }
    fn from_canonical_inner(
        request: RepositoryWorkspaceRequest,
        dependencies: Arc<NativeReadViewDependencies>,
        resources: &Arc<RepositoryRootResources>,
        bodies: Option<NativeBodyCandidates>,
        scope: Option<&Arc<SourceServiceScope>>,
        active: &dyn Fn() -> bool,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        struct Incoming {
            request: RepositoryWorkspaceRequest,
            dependencies: Arc<NativeReadViewDependencies>,
            bodies: Option<NativeBodyCandidates>,
        }
        let mut incoming = Incoming {
            request,
            dependencies,
            bodies,
        };
        if !incoming.dependencies.covers_request(&incoming.request) {
            return Err(PhysicalRootError::Reservation);
        }
        let dependencies = incoming
            .dependencies
            .for_request(&incoming.request, resources)?;
        let storage = if let Some(bodies) = &mut incoming.bodies {
            bodies.ledger().check_request_origin(
                resources,
                scope.ok_or(PhysicalRootError::Reservation)?,
                incoming.request.reservation(),
                active,
            )?;
            incoming.request.try_visit_body_allocations(&mut |body| {
                bodies.retain(body, active)?;
                Ok::<_, PhysicalRootError>(())
            })?;
            incoming.request.body_covered_storage_partition()
        } else {
            incoming.request.storage_partition()
        };
        let owned_bytes = storage.map_err(PhysicalRootError::Protocol)?.owned_bytes();
        let credit = resources.reserve(
            add(
                add(
                    arc_bytes::<Self>()?,
                    arc_bytes::<RepositoryWorkspaceRequest>()?,
                )?,
                owned_bytes,
            )?,
            0,
            0,
        )?;
        Ok(Arc::new(Self {
            request: Arc::new(incoming.request),
            dependencies,
            owned_bytes,
            body_candidates: incoming.bodies,
            _credit: credit,
        }))
    }
    pub(super) fn empty(
        request: RepositoryWorkspaceRequest,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<Arc<Self>, PhysicalRootError> {
        let mut any = false;
        request.visit_read_views(&mut |_| any = true);
        if any {
            return Err(PhysicalRootError::Reservation);
        }
        Self::from_canonical(
            request,
            NativeReadViewDependencies::empty(resources, 0)?,
            resources,
        )
    }
    pub(super) fn request(&self) -> &RepositoryWorkspaceRequest {
        &self.request
    }
    pub(super) fn request_owner(&self) -> Arc<RepositoryWorkspaceRequest> {
        self.request.clone()
    }
    pub(super) fn owned_bytes(&self) -> usize {
        self.owned_bytes
    }
    pub(super) fn dependencies(&self) -> &Arc<NativeReadViewDependencies> {
        &self.dependencies
    }
    pub(super) fn body_candidates(&self) -> Option<&NativeBodyCandidates> {
        self.body_candidates.as_ref()
    }
}

/// Full native terminal request owners share this guard. Its data dependencies
/// have no edge to request histories or setup controllers.
#[derive(Debug)]
pub(in crate::runtime) struct NativeWorkspaceHistoryGuard {
    // Retire the state Arc while its dependency and body coverage is live.
    _final_state_storage: Option<seal::FinalizedStateStorage>,
    dependencies: Arc<NativeReadViewDependencies>,
    _bodies: Option<Arc<NativeBodyLedger>>,
    #[cfg_attr(not(all(target_arch = "x86_64", target_pointer_width = "64")), allow(dead_code))]
    covered_body_controls: usize,
    _credit: ResourceCredit,
}
impl NativeWorkspaceHistoryGuard {
    pub(in crate::runtime) fn read_view_data(&self) -> &[Arc<NativeReadViewData>] {
        self.dependencies.owners()
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(super) fn covers_epoch_history(
        &self,
        resources: &RepositoryRootResources,
        body_ledger: &Arc<NativeBodyLedger>,
        bytes: usize,
    ) -> bool {
        self._bodies
            .as_ref()
            .is_some_and(|ledger| Arc::ptr_eq(ledger, body_ledger))
            && self._credit.uses_retained_bank(resources)
            && self
                ._credit
                .bytes
                .charged_bytes()
                .checked_add(
                    self._final_state_storage
                        .as_ref()
                        .map_or(0, seal::FinalizedStateStorage::shared_bytes),
                )
                .and_then(|charged| charged.checked_add(self.covered_body_controls))
                .is_some_and(|charged| charged >= bytes)
    }

    pub(super) fn new(
        dependencies: Arc<NativeReadViewDependencies>,
        credit: ResourceCredit,
    ) -> Arc<Self> {
        Arc::new(Self {
            _final_state_storage: None,
            dependencies,
            _bodies: None,
            covered_body_controls: 0,
            _credit: credit,
        })
    }
    pub(super) fn new_with_bodies(
        dependencies: Arc<NativeReadViewDependencies>,
        bodies: Arc<NativeBodyLedger>,
        final_state_storage: Option<seal::FinalizedStateStorage>,
        covered_body_controls: usize,
        credit: ResourceCredit,
    ) -> Arc<Self> {
        Arc::new(Self {
            _final_state_storage: final_state_storage,
            dependencies,
            _bodies: Some(bodies),
            covered_body_controls,
            _credit: credit,
        })
    }
}
