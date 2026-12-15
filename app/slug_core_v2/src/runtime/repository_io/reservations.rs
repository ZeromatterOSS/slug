//! Native selection/mount-domain spelling claims. The only registry is the
//! existing materializer actor; weak rows keep their control allocation paid.
use std::num::NonZeroUsize;
use std::sync::Weak;

use slug_bzlmod_v2::RepositoryMaterializationResultEpochError;
use slug_bzlmod_v2::RepositoryWorkspaceReservation;
use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
use slug_bzlmod_v2::source_preparation::RepositoryWorkspaceStableKey;
use slug_workspace_v2::ImageDescriptorReservation;

use super::*;
use crate::runtime::repository_physical_root::RepositoryRootResources;
use crate::runtime::repository_physical_root::ResourceCredit;
use crate::runtime::repository_physical_root::SealedWorkspaceMaterialization;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use crate::runtime::repository_physical_root::StagedSourceViews;

fn refusal() -> RepositorySessionError {
    RepositorySessionError::NativeWorkspace("native workspace reservation refused".into())
}
fn plus(a: usize, b: usize) -> Result<usize, RepositorySessionError> {
    a.checked_add(b).ok_or_else(refusal)
}
fn arc_size<T>() -> usize {
    std::mem::size_of::<T>() + 2 * std::mem::size_of::<usize>() + 64
}

/// The claim retains the full nested key or request and the completed path.
pub(super) fn claim_retained_bytes<T>(
    nested: usize,
    display: &NormalizedAbsolutePath,
) -> Option<usize> {
    let owner = crate::runtime::repository_physical_root::arc_bytes::<T>().ok()?;
    nested
        .checked_add(owner)?
        .checked_add(display.retained_storage_bytes()?)
}
#[derive(Debug)]
pub(in crate::runtime) struct SourceRootClaim {
    key: Arc<RepositoryWorkspaceStableKey>,
    display: NormalizedAbsolutePath,
    instance: PathObservationInstanceId,
    domain: Arc<NativeSelectionDomain>,
    _credit: ResourceCredit,
}
impl SourceRootClaim {
    pub(in crate::runtime) fn key(&self) -> &Arc<RepositoryWorkspaceStableKey> {
        &self.key
    }
    pub(in crate::runtime) fn display(&self) -> &NormalizedAbsolutePath {
        &self.display
    }
    pub(in crate::runtime) fn instance(&self) -> PathObservationInstanceId {
        self.instance
    }
    pub(in crate::runtime) fn belongs_to(&self, resources: &Arc<RepositoryRootResources>) -> bool {
        Arc::ptr_eq(&self.domain.resources, resources)
    }
    pub(in crate::runtime) fn same_domain(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.domain, &other.domain)
    }
    pub(in crate::runtime) fn matches_reservation(
        &self,
        reservation: &RepositoryWorkspaceReservation,
    ) -> bool {
        self.key.workspace() == reservation.workspace()
            && self.key.owner() == reservation.owner()
            && self.key.repository() == reservation.repository()
            && self.key.ordinal() == reservation.ordinal()
            && self.display == *reservation.display_root()
            && self.instance == reservation.instance()
    }
}
#[derive(Debug)]
struct ClaimRow {
    candidate: [u8; 32],
    claim: Weak<SourceRootClaim>,
    _credit: ResourceCredit,
}
#[derive(Debug, Default)]
struct Claims {
    rows: Vec<ClaimRow>,
    capacity_credit: Option<ResourceCredit>,
}
impl Claims {
    fn prune_retired(&mut self) {
        self.rows.retain(|row| row.claim.strong_count() != 0);
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::runtime) struct ClaimTableInventory {
    pub live_rows: usize,
    pub dead_rows: usize,
    pub live_row_bytes: usize,
    pub dead_row_bytes: usize,
    pub capacity: usize,
    pub capacity_bytes: usize,
}
#[cfg(test)]
impl ClaimTableInventory {
    pub(super) fn from_credits<'a>(
        capacity: usize,
        capacity_credit: Option<&ResourceCredit>,
        rows: impl IntoIterator<Item = (bool, &'a ResourceCredit)>,
    ) -> Self {
        let mut inventory = Self {
            capacity,
            capacity_bytes: capacity_credit.map_or(0, ResourceCredit::retained_bytes_for_test),
            ..Self::default()
        };
        for (live, credit) in rows {
            if live {
                inventory.live_rows += 1;
                inventory.live_row_bytes += credit.retained_bytes_for_test();
            } else {
                inventory.dead_rows += 1;
                inventory.dead_row_bytes += credit.retained_bytes_for_test();
            }
        }
        inventory
    }
}
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::runtime) struct NativeClaimInventory {
    pub general: ClaimTableInventory,
    pub source: ClaimTableInventory,
    pub domain_bytes: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) struct WorkspaceAdmissionLimits {
    stage: RepositoryWorkspaceRetentionLimits,
    publications: usize,
    general_claims: usize,
}

impl WorkspaceAdmissionLimits {
    pub(in crate::runtime) fn staged(
        stage: RepositoryWorkspaceRetentionLimits,
        publications: NonZeroUsize,
    ) -> Result<Self, RepositorySessionError> {
        let publications = publications.get();
        Ok(Self {
            stage,
            publications,
            // Keep room for an accepted and a provisional generation. The
            // same resource bank still covers both and any outstanding readers.
            general_claims: publications.checked_mul(2).ok_or_else(refusal)?,
        })
    }
}

impl From<RepositoryWorkspaceRetentionLimits> for WorkspaceAdmissionLimits {
    fn from(stage: RepositoryWorkspaceRetentionLimits) -> Self {
        Self {
            stage,
            publications: stage.max_roots(),
            general_claims: stage.max_roots(),
        }
    }
}

#[derive(Debug)]
pub(in crate::runtime) struct NativeSelectionDomain {
    resources: Arc<RepositoryRootResources>,
    max_general_claims: usize,
    pub(super) max_source_claims: usize,
    claims: Mutex<Claims>,
    pub(super) source_claims: Mutex<super::source_snapshots::SourceClaims>,
    _credit: ResourceCredit,
}
impl NativeSelectionDomain {
    pub(super) fn resources(&self) -> &Arc<RepositoryRootResources> {
        &self.resources
    }
    pub(super) fn reserve_observation(
        &self,
        bytes: usize,
    ) -> Result<ResourceCredit, RepositorySessionError> {
        self.resources.reserve(bytes, 0, 0).map_err(|_| refusal())
    }
    pub(super) fn reserve_acceptance_storage(
        &self,
        bytes: usize,
        stage: RepositoryStorageStage,
    ) -> Result<ResourceCredit, RepositorySessionError> {
        reserve_native_storage(&self.resources, bytes, stage, |_| refusal())
    }
    // Owners have already retired outside the actor mutex. These table locks
    // cover only dead Weak rows and their credits, as in ordinary reservation.
    // A poisoned table stays paid and unavailable to future reservations.
    pub(super) fn prune_retired_claims(&self) {
        if let Ok(mut claims) = self.claims.lock() {
            claims.prune_retired();
        }
        if let Ok(mut claims) = self.source_claims.lock() {
            claims.prune_retired();
        }
    }
    #[cfg(test)]
    pub(super) fn claim_inventory_for_test(&self) -> NativeClaimInventory {
        let general = {
            let claims = self.claims.lock().unwrap();
            ClaimTableInventory::from_credits(
                claims.rows.capacity(),
                claims.capacity_credit.as_ref(),
                claims
                    .rows
                    .iter()
                    .map(|row| (row.claim.strong_count() != 0, &row._credit)),
            )
        };
        let source = self.source_claims.lock().unwrap().inventory_for_test();
        NativeClaimInventory {
            general,
            source,
            domain_bytes: self._credit.retained_bytes_for_test(),
        }
    }
    fn new(
        resources: Arc<RepositoryRootResources>,
        max_general_claims: usize,
        max_source_claims: usize,
    ) -> Result<Arc<Self>, RepositorySessionError> {
        let credit = resources
            .reserve(arc_size::<Self>(), 0, 0)
            .map_err(|_| refusal())?;
        Ok(Arc::new(Self {
            resources,
            max_general_claims,
            max_source_claims,
            claims: Mutex::new(Claims::default()),
            source_claims: Mutex::new(super::source_snapshots::SourceClaims::default()),
            _credit: credit,
        }))
    }
    fn reserve(
        self: &Arc<Self>,
        key: Arc<RepositoryWorkspaceStableKey>,
        instance: PathObservationInstanceId,
    ) -> Result<Arc<SourceRootClaim>, RepositorySessionError> {
        self.reserve_candidate(key.clone(), instance, key.candidate())
    }
    fn reserve_candidate(
        self: &Arc<Self>,
        key: Arc<RepositoryWorkspaceStableKey>,
        instance: PathObservationInstanceId,
        candidate: [u8; 32],
    ) -> Result<Arc<SourceRootClaim>, RepositorySessionError> {
        let mut claims = self.claims.lock().map_err(|_| refusal())?;
        claims.prune_retired();
        for row in &claims.rows {
            if row.candidate == candidate {
                if let Some(live) = row.claim.upgrade() {
                    if live.key != key {
                        return Err(refusal());
                    }
                    // Equal spelling may coexist as separate data generations.
                    // Actual mounted sets must separately refuse overlays.
                }
            }
        }
        if claims.rows.len() >= self.max_general_claims {
            return Err(refusal());
        }
        let nested = key.retained_storage_bytes().map_err(|_| refusal())?;
        let mut credit = self
            .resources
            .reserve(plus(nested, arc_size::<SourceRootClaim>() + 4096)?, 0, 0)
            .map_err(|_| refusal())?;
        let row_credit = self
            .resources
            .reserve(
                arc_size::<SourceRootClaim>() + std::mem::size_of::<ClaimRow>(),
                0,
                0,
            )
            .map_err(|_| refusal())?;
        let Claims {
            rows,
            capacity_credit,
        } = &mut *claims;
        reserve_capacity(
            rows,
            capacity_credit,
            &self.resources,
            self.max_general_claims,
            RepositoryStorageStage::GeneralClaimTable,
        )?;
        let mut name = String::with_capacity(128);
        name.push_str("/__slug_repositories__/v1/");
        for byte in candidate {
            use std::fmt::Write;
            write!(&mut name, "{byte:02x}").map_err(|_| refusal())?;
        }
        let display = NormalizedAbsolutePath::new(name).map_err(|_| refusal())?;
        // The name buffer has become the canonical path. Keep only the
        // live allocations before installing the claim and its weak row.
        let retained = claim_retained_bytes::<SourceRootClaim>(nested, &display)
            .ok_or_else(refusal)?;
        credit.shrink_retained_to(retained).map_err(|_| refusal())?;
        let claim = Arc::new(SourceRootClaim {
            key,
            display,
            instance,
            domain: self.clone(),
            _credit: credit,
        });
        rows.push(ClaimRow {
            candidate,
            claim: Arc::downgrade(&claim),
            _credit: row_credit,
        });
        Ok(claim)
    }
}
pub(super) fn reserve_capacity<T>(
    rows: &mut Vec<T>,
    credit: &mut Option<ResourceCredit>,
    resources: &Arc<RepositoryRootResources>,
    max: usize,
    stage: RepositoryStorageStage,
) -> Result<(), RepositorySessionError> {
    if rows.len() < rows.capacity() {
        return Ok(());
    }
    let capacity = rows
        .capacity()
        .checked_mul(2)
        .ok_or(RepositorySessionError::NativeStorageRefused(stage))?
        .max(4)
        .min(max);
    if capacity <= rows.len() {
        return Err(RepositorySessionError::NativeStorageRefused(stage));
    }
    reserve_capacity_exact(rows, credit, resources, capacity, stage)
}

pub(super) fn reserve_capacity_exact<T>(
    rows: &mut Vec<T>,
    credit: &mut Option<ResourceCredit>,
    resources: &Arc<RepositoryRootResources>,
    capacity: usize,
    stage: RepositoryStorageStage,
) -> Result<(), RepositorySessionError> {
    let refusal = || RepositorySessionError::NativeStorageRefused(stage);
    let bytes = capacity
        .checked_mul(std::mem::size_of::<T>())
        .and_then(|n| n.checked_add(64))
        .ok_or_else(refusal)?;
    let next = reserve_native_storage(resources, bytes, stage, |_| refusal())?;
    let mut replacement = Vec::new();
    replacement
        .try_reserve_exact(capacity)
        .map_err(|_| refusal())?;
    if replacement.capacity() > capacity {
        return Err(refusal());
    }
    replacement.append(rows);
    let previous = std::mem::replace(rows, replacement);
    drop(previous);
    *credit = Some(next);
    Ok(())
}
struct ReservationSlot {
    reservation: Arc<RepositoryWorkspaceReservation>,
    claim: Weak<SourceRootClaim>,
    adopted: bool,
    _credit: ResourceCredit,
}
pub(super) struct GeneralWorkspaceSession {
    lease: u64,
    request_lease: u64,
    limits: WorkspaceAdmissionLimits,
    resources: Arc<RepositoryRootResources>,
    scope: Arc<SourceServiceScope>,
    slots: Vec<ReservationSlot>,
    published: usize,
    capacity_credit: Option<ResourceCredit>,
    entry_credit: Option<ResourceCredit>,
    // General catalog entries remain live across writer rotations. The active
    // session drops entries before this cumulative path-buffer credit.
    entry_path_credit: Option<ImageDescriptorReservation>,
    root_credit: Option<ResourceCredit>,
    _credit: ResourceCredit,
}
impl GeneralWorkspaceSession {
    #[cfg(test)]
    pub(super) fn retained_entry_path_bytes(&self) -> usize {
        self.entry_path_credit
            .as_ref()
            .map_or(0, ImageDescriptorReservation::charged_bytes)
    }

    pub(super) fn lease(&self) -> u64 {
        self.lease
    }
    pub(super) fn request_lease(&self) -> u64 {
        self.request_lease
    }
    pub(super) fn resources(&self) -> &Arc<RepositoryRootResources> {
        &self.resources
    }
    pub(super) fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.scope
    }
}
pub(in crate::runtime) struct ReservedRepositoryWorkspace {
    token: RepositorySessionToken,
    reservation: Arc<RepositoryWorkspaceReservation>,
    claim: Arc<SourceRootClaim>,
    _credit: ResourceCredit,
}
impl ReservedRepositoryWorkspace {
    pub(in crate::runtime) fn reservation(&self) -> &Arc<RepositoryWorkspaceReservation> {
        &self.reservation
    }
    pub(in crate::runtime) fn repo_spec(&self) -> &Arc<RepoSpec> {
        self.reservation.expected_repo_spec()
    }
    pub(in crate::runtime) fn claim(&self) -> &Arc<SourceRootClaim> {
        &self.claim
    }
}
/// Writer inputs bound by the actor to one committed acquisition successor.
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) struct WorkspaceStageSuccessor {
    scope: Arc<SourceServiceScope>,
    lease: u64,
    sources: StagedSourceViews,
    comparison_parked: bool,
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl WorkspaceStageSuccessor {
    pub(in crate::runtime) fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.scope
    }

    pub(in crate::runtime) fn lease(&self) -> u64 {
        self.lease
    }

    pub(in crate::runtime) fn bind_writer(
        self,
        scope: &Arc<SourceServiceScope>,
        lease: u64,
        resources: &Arc<RepositoryRootResources>,
    ) -> Result<
        (StagedSourceViews, bool),
        crate::runtime::repository_physical_root::PhysicalRootError,
    > {
        use crate::runtime::repository_physical_root::PhysicalRootError;

        if !Arc::ptr_eq(self.scope(), scope)
            || !scope
                .command_resources()
                .is_some_and(|bank| Arc::ptr_eq(bank, resources))
        {
            return Err(PhysicalRootError::SourceService(
                SourceServiceError::ForeignScope,
            ));
        }
        if self.lease() != lease {
            return Err(PhysicalRootError::Reservation);
        }
        Ok((self.sources, self.comparison_parked))
    }
}

impl RepositoryMaterializer {
    pub(in crate::runtime) fn begin_general_workspace(
        &self,
        token: RepositorySessionToken,
        resources: Arc<RepositoryRootResources>,
        limits: impl Into<WorkspaceAdmissionLimits>,
        scope: &Arc<SourceServiceScope>,
    ) -> Result<u64, RepositorySessionError> {
        self.check_command_acquisition(token, scope)?;
        let limits = limits.into();
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if self.source_scope.is_none()
            && !scope
                .command_resources()
                .is_some_and(|bank| Arc::ptr_eq(bank, &resources))
        {
            return Err(refusal());
        }
        let mut state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_validated_active(&state, token)?;
        if let Some(general) = &active.general {
            if !Arc::ptr_eq(&general.resources, &resources)
                || !Arc::ptr_eq(&general.scope, scope)
                || general.limits != limits
            {
                return Err(refusal());
            }
            return Ok(general.lease);
        }
        if let Some(domain) = &state.claim_domain {
            if !Arc::ptr_eq(&domain.resources, &resources)
                || domain.max_general_claims != limits.general_claims
                || domain.max_source_claims != limits.stage.max_roots()
            {
                return Err(refusal());
            }
        }
        let credit = resources
            .reserve(std::mem::size_of::<GeneralWorkspaceSession>(), 0, 0)
            .map_err(|_| refusal())?;
        let domain = match &state.claim_domain {
            Some(domain) => domain.clone(),
            None => NativeSelectionDomain::new(
                resources.clone(),
                limits.general_claims,
                limits.stage.max_roots(),
            )?,
        };
        let lease = active.workspace_lease;
        state.claim_domain = Some(domain);
        matching_validated_active_mut(&mut state, token)?.general = Some(GeneralWorkspaceSession {
            lease,
            request_lease: lease,
            limits,
            resources,
            scope: scope.clone(),
            slots: Vec::new(),
            published: 0,
            capacity_credit: None,
            entry_credit: None,
            entry_path_credit: None,
            root_credit: None,
            _credit: credit,
        });
        Ok(lease)
    }
    /// Advance write-side acquisition within the same materializer request.
    /// Nonempty stages spend the existing request-wide publication slots.
    /// Holding the same bank or naming the same workspace grants no handoff.
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn advance_workspace_stage(
        &self,
        token: RepositorySessionToken,
        retired: crate::runtime::repository_physical_root::RetiredWorkspaceStage,
    ) -> Result<WorkspaceStageSuccessor, RepositorySessionError> {
        let previous = retired.scope();
        self.check_command_scope(token, previous)?;
        if self.source_scope.is_some() {
            return Err(refusal());
        }
        let resources = previous.command_resources().ok_or_else(refusal)?;
        let successor = previous
            .prepare_successor_stage()
            .map_err(RepositorySessionError::SourceService)?;
        let lease = crate::runtime::native_identity::next_workspace_lease()
            .map_err(|_| RepositorySessionError::TokenExhausted)?;
        let (slots, credit, next) = {
            let mut state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            let active = matching_validated_active_mut(&mut state, token)?;
            let general = active.general.as_mut().ok_or_else(refusal)?;
            if active.workspace_lease != retired.lease()
                || general.lease != retired.lease()
                || !Arc::ptr_eq(&general.scope, previous)
                || !active
                    .command_scope
                    .as_ref()
                    .is_some_and(|scope| Arc::ptr_eq(scope, previous))
                || !Arc::ptr_eq(resources, &general.resources)
                || general.slots.len() != retired.roots().len()
                || general.slots.iter().any(|slot| !slot.adopted)
            {
                return Err(refusal());
            }
            for root in retired.roots() {
                let row = active.provisional_roots.iter().find(|row| {
                    matches!(&row.root, RetainedRootOwner::Physical(owner) if Arc::ptr_eq(root, owner))
                }).ok_or_else(refusal)?;
                if !general.slots.iter().any(|slot| root.reservation() == &slot.reservation)
                    || !active.entries.iter().any(|entry| Arc::ptr_eq(&entry.request, &row.request))
                    || !row.guard.as_ref().is_some_and(|guard| guard.read_view_data().iter().all(|data| {
                        if let Some(source) = data.source_root() {
                            active.source_snapshots.iter().any(|row| Arc::ptr_eq(source, &row.root))
                        } else {
                            data.root().is_some_and(|dependency| active.provisional_roots.iter().any(|row| {
                                matches!(&row.root, RetainedRootOwner::Physical(owner) if Arc::ptr_eq(dependency, owner))
                            }))
                        }
                    }))
                {
                    return Err(refusal());
                }
            }
            if active.source_snapshots.len() != retired.sources().len()
                || !active
                    .source_snapshots
                    .iter()
                    .all(|row| retired.sources().any(|data| Arc::ptr_eq(data, &row.data)))
            {
                return Err(refusal());
            }
            let next = successor
                .activate()
                .map_err(RepositorySessionError::SourceService)?;
            let slots = std::mem::take(&mut general.slots);
            let credit = general.capacity_credit.take();
            general.scope = next.clone();
            general.lease = lease;
            active.command_scope = Some(next.clone());
            active.workspace_lease = lease;
            (slots, credit, next)
        };
        drop(slots);
        drop(credit);
        let (sources, comparison_parked) = retired.into_successor_parts();
        Ok(WorkspaceStageSuccessor {
            scope: next,
            lease,
            sources,
            comparison_parked,
        })
    }

    pub(in crate::runtime) fn reserve_workspace(
        &self,
        token: RepositorySessionToken,
        key: Arc<RepositoryWorkspaceStableKey>,
        repo_spec: Arc<RepoSpec>,
        scope: &Arc<SourceServiceScope>,
    ) -> Result<ReservedRepositoryWorkspace, RepositorySessionError> {
        self.check_command_acquisition(token, scope)?;
        if key.workspace() != &self.workspace {
            return Err(RepositorySessionError::WrongWorkspace);
        }
        let mut state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let domain = state.claim_domain.clone().ok_or_else(refusal)?;
        let active = matching_validated_active_mut(&mut state, token)?;
        let general = active.general.as_mut().ok_or_else(refusal)?;
        if !Arc::ptr_eq(&general.scope, scope)
            || general.slots.len() >= general.limits.stage.max_roots()
            || general.slots.iter().any(|slot| {
                slot.reservation.owner() == key.owner()
                    && slot.reservation.repository() == key.repository()
                    && slot.reservation.ordinal() == key.ordinal()
            })
        {
            return Err(refusal());
        }
        let pending = general.slots.iter().filter(|slot| !slot.adopted).count();
        if plus(general.published, pending)? >= general.limits.publications {
            return Err(refusal());
        }
        let instance = crate::runtime::native_identity::next_repository_instance()
            .map_err(|_| RepositorySessionError::InstanceExhausted)?;
        let claim = domain.reserve(key.clone(), instance)?;
        let retained = plus(
            plus(
                key.retained_storage_bytes().map_err(|_| refusal())?,
                repo_spec
                    .workspace_retained_storage_bytes()
                    .map_err(|_| refusal())?,
            )?,
            4096 + arc_size::<RepositoryWorkspaceReservation>(),
        )?;
        let credit = general
            .resources
            .reserve(
                plus(retained, std::mem::size_of::<ReservedRepositoryWorkspace>())?,
                0,
                0,
            )
            .map_err(|_| refusal())?;
        let slot_credit = general
            .resources
            .reserve(
                plus(retained, std::mem::size_of::<ReservationSlot>())?,
                0,
                0,
            )
            .map_err(|_| refusal())?;
        reserve_capacity(
            &mut general.slots,
            &mut general.capacity_credit,
            &general.resources,
            general.limits.stage.max_roots(),
            RepositoryStorageStage::GeneralReservationTable,
        )?;
        let reservation = Arc::new(
            RepositoryWorkspaceReservation::for_writer(
                self.workspace.clone(),
                key.owner().clone(),
                key.repository().clone(),
                key.ordinal(),
                repo_spec,
                claim.display.clone(),
                instance,
                general.lease,
                general.request_lease,
                general.limits.stage,
            )
            .map_err(|_| refusal())?,
        );
        general.slots.push(ReservationSlot {
            reservation: reservation.clone(),
            claim: Arc::downgrade(&claim),
            adopted: false,
            _credit: slot_credit,
        });
        Ok(ReservedRepositoryWorkspace {
            token,
            reservation,
            claim,
            _credit: credit,
        })
    }
    pub(in crate::runtime) fn adopt_workspace(
        &self,
        token: RepositorySessionToken,
        ticket: &ReservedRepositoryWorkspace,
        generation: RepositoryMaterializationGeneration,
        sealed: SealedWorkspaceMaterialization,
        scope: &Arc<SourceServiceScope>,
        previous: Option<&RepositoryMaterializationResultEpoch>,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        use RepositorySessionError::AdoptWorkspaceRefused as Refused;
        use WorkspaceAdoptionCheck as Check;

        self.check_command_acquisition(token, scope)?;
        if token != ticket.token {
            return Err(Refused(Check::TicketToken));
        }
        let request = sealed.request();
        let RepositoryMaterializationKind::GeneralWorkspace(realization) = &request.kind else {
            return Err(RepositorySessionError::KindMismatch);
        };
        if &request.repo_spec != ticket.repo_spec().as_ref()
            || request.id.workspace != self.workspace
            || request.id.canonical_repo != *ticket.reservation.repository()
            || realization.reservation() != &ticket.reservation
            || sealed.root().reservation() != &ticket.reservation
        {
            return Err(Refused(Check::RequestBinding));
        }
        if !sealed
            .root()
            .matches_state(realization.final_state())
            .map_err(|error| {
                native_storage_error(
                    RepositoryStorageStage::AdoptWorkspaceStateComparison,
                    error,
                    |_| Refused(Check::FinalState),
                )
            })?
        {
            return Err(Refused(Check::FinalState));
        }
        let mut state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_validated_active_mut(&mut state, token)?;
        if active
            .entries
            .iter()
            .any(|entry| entry.request.id == request.id)
        {
            return Err(RepositorySessionError::ConflictingRequest(
                request.id.canonical_repo.clone(),
            ));
        }
        let general = active
            .general
            .as_mut()
            .ok_or(Refused(Check::GeneralSession))?;
        if !Arc::ptr_eq(&general.scope, scope) {
            return Err(Refused(Check::Scope));
        }
        if general.lease != ticket.reservation.lease() {
            return Err(Refused(Check::Lease));
        }
        if general.published >= general.limits.publications {
            return Err(Refused(Check::PublicationLimit));
        }
        let slot_index = general
            .slots
            .iter()
            .position(|slot| slot.reservation == ticket.reservation)
            .ok_or(Refused(Check::ReservationSlot))?;
        if general.slots[slot_index].adopted {
            return Err(Refused(Check::AlreadyAdopted));
        }
        if !general.slots[slot_index]
            .claim
            .upgrade()
            .is_some_and(|claim| Arc::ptr_eq(&claim, &ticket.claim))
        {
            return Err(Refused(Check::ReservationClaim));
        }
        if !sealed
            .root()
            .source_claim()
            .is_some_and(|claim| Arc::ptr_eq(&claim, &ticket.claim))
        {
            return Err(Refused(Check::SealedClaim));
        }
        // The materializer catalog also carries legacy materializations. Only
        // General publications spend this request's General slots.
        let remaining = general.limits.publications - general.published;
        let root_stage = RepositoryStorageStage::AdoptWorkspaceRootTable;
        let entry_stage = RepositoryStorageStage::AdoptWorkspaceEntryTable;
        let root_capacity = active
            .provisional_roots
            .len()
            .checked_add(remaining)
            .ok_or(RepositorySessionError::NativeStorageRefused(root_stage))?;
        let entry_capacity = active
            .entries
            .len()
            .checked_add(remaining)
            .ok_or(RepositorySessionError::NativeStorageRefused(entry_stage))?;
        reserve_capacity(
            &mut active.provisional_roots,
            &mut general.root_credit,
            &general.resources,
            root_capacity,
            root_stage,
        )?;
        reserve_capacity(
            &mut active.entries,
            &mut general.entry_credit,
            &general.resources,
            entry_capacity,
            entry_stage,
        )?;
        let projection_stage = RepositoryStorageStage::AdoptWorkspaceProjection;
        let projection_refusal = || RepositorySessionError::NativeStorageRefused(projection_stage);
        let admit = |bytes| {
            reserve_native_storage(&general.resources, bytes, projection_stage, |_| {
                projection_refusal()
            })?
            .split_retained_bytes(bytes)
            .map_err(|_| projection_refusal())
        };

        let display_root = ticket.reservation.display_root().as_path();
        let path_bytes = display_root.as_os_str().len();
        let path_credit = admit(path_bytes)?;
        let mut generation_root = PathBuf::new();
        generation_root
            .try_reserve_exact(path_bytes)
            .map_err(|_| projection_refusal())?;
        if generation_root.capacity() > path_bytes {
            return Err(projection_refusal());
        }
        generation_root
            .as_mut_os_string()
            .push(display_root.as_os_str());

        let source_identity =
            slug_bzlmod_v2::source_preparation::general_workspace_source_identity(realization);
        let entry = RepositoryMaterializationEpochEntry {
            request: request.clone(),
            result: RepositoryMaterializationResult::Success(
                RepositoryMaterializationSuccess::Immutable {
                    source_identity,
                    generation_root,
                    observation_instance: ticket.reservation.instance(),
                    path_policy: RepositoryMaterializationPathPolicy::GenerationRoot,
                },
            ),
        };
        let epoch = RepositoryMaterializationResultEpoch::project_entries_admitted(
            self.workspace.clone(),
            active.entries.iter().chain(std::iter::once(&entry)),
            previous,
            general.resources.retained_descriptor_budget(),
            admit,
        )?
        .map_err(|error| match error {
            RepositoryMaterializationResultEpochError::RetainedOutputLimit
            | RepositoryMaterializationResultEpochError::InvalidRetainedOutput => {
                projection_refusal()
            }
            _ => RepositorySessionError::WrongWorkspace,
        })?;
        // The actor lock already proves the exact active token. Recheck the
        // borrowed original scope without recursively locking the actor.
        source_service::check_identity(Some(&general.scope), Some(scope))
            .map_err(RepositorySessionError::SourceService)?;
        if let Some(total) = &mut general.entry_path_credit {
            if let Err((_, path_credit)) = total.try_absorb(path_credit) {
                drop(entry);
                drop(path_credit);
                return Err(projection_refusal());
            }
        } else {
            general.entry_path_credit = Some(path_credit);
        }
        // Only now disarm the receipt. Every earlier refusal drops actual root
        // and immutable payload before its complete guard, outside the mutex.
        let (request, root, credit) = sealed.into_parts();
        active.provisional_roots.push(RetainedRepositoryRoot {
            observation_instance: ticket.reservation.instance(),
            path_policy: RepositoryMaterializationPathPolicy::GenerationRoot,
            request: request.clone(),
            source_identity: match &entry.result {
                RepositoryMaterializationResult::Success(
                    RepositoryMaterializationSuccess::Immutable {
                        source_identity, ..
                    },
                ) => source_identity.clone(),
                _ => unreachable!(),
            },
            generation,
            root: RetainedRootOwner::Physical(root),
            guard: Some(credit),
        });
        active.entries.push(entry);
        general.slots[slot_index].adopted = true;
        general.published += 1;
        Ok(epoch)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use super::*;
    use crate::runtime::dice::source_service::SourceServiceLimits;
    fn resources() -> Arc<RepositoryRootResources> {
        RepositoryRootResources::new(
            crate::runtime::repository_physical_root::RepositoryRootResourceLimits::new(
                16 * 1024 * 1024,
                128,
                4 * 1024 * 1024 * 1024,
            )
            .unwrap(),
        )
        .unwrap()
    }
    fn scope() -> Arc<SourceServiceScope> {
        let deadline = Instant::now() + Duration::from_secs(5);
        SourceServiceScope::new_for_test(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            deadline,
            deadline + Duration::from_secs(1),
            SourceServiceLimits::default(),
        )
        .unwrap()
    }
    fn key(
        owner: Arc<slug_bzlmod_v2::HostSelectedExtensionOwner>,
        repo: &str,
    ) -> Arc<RepositoryWorkspaceStableKey> {
        Arc::new(
            RepositoryWorkspaceStableKey::new(
                NormalizedAbsolutePath::new("/workspace").unwrap(),
                owner,
                CanonicalRepoName::new(repo).unwrap(),
                0,
            )
            .unwrap(),
        )
    }
    fn spec(value: &str) -> Arc<RepoSpec> {
        Arc::new(RepoSpec {
            rule_id: slug_bzlmod_v2::RepoRuleId {
                bzl_file: slug_identity_v2::CanonicalLabel::parse("@@owner//:defs.bzl").unwrap(),
                rule_name: "rule".into(),
            },
            attributes: Arc::new(starlark_map::small_map::SmallMap::from_iter([(
                compact_str::CompactString::new("value"),
                OverrideAttributeValue::String(value.into()),
            )])),
        })
    }
    #[test]
    fn live_full_key_collision_refuses_and_dead_weak_control_stays_paid_until_prune() {
        let resources = resources();
        let baseline = resources.snapshot().retained_bytes;
        let domain = NativeSelectionDomain::new(resources.clone(), 8, 8).unwrap();
        let owner = crate::runtime::dice::physical_root_owner_for_test();
        let a = key(owner.clone(), "a");
        let b = key(owner, "b");
        let first = domain
            .reserve_candidate(
                a.clone(),
                crate::runtime::native_identity::next_repository_instance().unwrap(),
                [7; 32],
            )
            .unwrap();
        assert!(
            domain
                .reserve_candidate(
                    b.clone(),
                    crate::runtime::native_identity::next_repository_instance().unwrap(),
                    [7; 32]
                )
                .is_err()
        );
        let second = domain
            .reserve_candidate(
                a,
                crate::runtime::native_identity::next_repository_instance().unwrap(),
                [7; 32],
            )
            .unwrap();
        assert_eq!(first.display(), second.display());
        assert_ne!(first.instance(), second.instance());
        assert!(first.same_domain(&second));
        drop(first);
        drop(second);
        assert_eq!(domain.claims.lock().unwrap().rows.len(), 2);
        assert!(resources.snapshot().retained_bytes > baseline);
        let replacement = domain
            .reserve_candidate(
                b,
                crate::runtime::native_identity::next_repository_instance().unwrap(),
                [7; 32],
            )
            .unwrap();
        assert_eq!(domain.claims.lock().unwrap().rows.len(), 1);
        drop(replacement);
        drop(domain);
        assert_eq!(
            (
                resources.snapshot().retained_bytes,
                resources.snapshot().native_fds,
                resources.snapshot().backing_bytes
            ),
            (baseline, 0, 0)
        );
    }

    #[test]
    fn discard_prunes_retired_claims_and_keeps_live_claims_and_charged_capacity() {
        let workspace = tempfile::tempdir().unwrap();
        let workspace_path =
            NormalizedAbsolutePath::new(workspace.path().canonicalize().unwrap()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let scope = SourceServiceScope::new_for_test(
            workspace_path.clone(),
            deadline,
            deadline + Duration::from_secs(1),
            SourceServiceLimits::default(),
        )
        .unwrap();
        let resources = resources();
        let baseline = resources.snapshot().retained_bytes;
        let actor =
            RepositoryMaterializer::new_scoped(workspace_path.clone(), scope.clone()).unwrap();
        let limits = RepositoryWorkspaceRetentionLimits::new(8, 1024 * 1024, 1024 * 1024).unwrap();
        let begin = || {
            let token = actor.begin().unwrap();
            actor
                .validate(token, &mut |_, _| panic!("no accepted roots"))
                .unwrap();
            let lease = actor
                .begin_general_workspace(token, resources.clone(), limits, &scope)
                .unwrap();
            (token, lease)
        };
        let owner = crate::runtime::dice::physical_root_owner_for_test();
        let workspace_key = |repo: &str| {
            Arc::new(
                RepositoryWorkspaceStableKey::new(
                    workspace_path.clone(),
                    owner.clone(),
                    CanonicalRepoName::new(repo).unwrap(),
                    0,
                )
                .unwrap(),
            )
        };
        let (initial, lease) = begin();
        let general = actor
            .reserve_workspace(initial, workspace_key("held"), spec("a"), &scope)
            .unwrap();
        let source = actor
            .reserve_source_snapshot(
                initial,
                crate::runtime::dice::workspace_source_request_for_test(
                    workspace_path.as_path(),
                    lease,
                ),
                &scope,
            )
            .unwrap();
        actor.discard(initial).unwrap();
        let initial = actor.claim_inventory_for_test().unwrap();
        assert_eq!(
            (initial.general.live_rows, initial.source.live_rows),
            (1, 1)
        );
        assert_eq!((initial.general.capacity, initial.source.capacity), (4, 4));

        for expected_growth in [true, false] {
            let before = actor.claim_inventory_for_test().unwrap();
            let before_retained = resources.snapshot().retained_bytes;
            let (token, lease) = begin();
            let request = crate::runtime::dice::workspace_source_request_for_test(
                workspace_path.as_path(),
                lease,
            );
            let mut pending = Vec::new();
            for repository in ["first", "second", "third", "fourth"] {
                pending.push((
                    actor
                        .reserve_workspace(token, workspace_key(repository), spec("a"), &scope)
                        .unwrap(),
                    actor
                        .reserve_source_snapshot(token, request.clone(), &scope)
                        .unwrap(),
                ));
            }
            drop(pending);
            let retired = actor.claim_inventory_for_test().unwrap();
            assert_eq!(
                (retired.general.dead_rows, retired.source.dead_rows),
                (4, 4)
            );
            assert_eq!((retired.general.capacity, retired.source.capacity), (8, 8));
            assert!(retired.general.dead_row_bytes > 0 && retired.source.dead_row_bytes > 0);

            actor.discard(token).unwrap();
            let after = actor.claim_inventory_for_test().unwrap();
            assert_eq!(after.domain_bytes, before.domain_bytes);
            for (before, after) in [
                (before.general, after.general),
                (before.source, after.source),
            ] {
                assert_eq!(after.live_rows, before.live_rows);
                assert_eq!(after.live_row_bytes, before.live_row_bytes);
                assert_eq!((after.dead_rows, after.dead_row_bytes), (0, 0));
                assert_eq!(after.capacity, 8);
                assert_eq!(
                    after.capacity_bytes > before.capacity_bytes,
                    expected_growth
                );
            }
            let growth = after.general.capacity_bytes - before.general.capacity_bytes
                + after.source.capacity_bytes
                - before.source.capacity_bytes;
            assert_eq!(
                resources.snapshot().retained_bytes,
                before_retained + growth
            );
        }
        let general_claim = general.claim().clone();
        let source_claim = source.claim().clone();
        let domain = general_claim.domain.clone();
        let general_bytes = claim_retained_bytes::<SourceRootClaim>(
            general_claim.key().retained_storage_bytes().unwrap(),
            general_claim.display(),
        )
        .unwrap();
        let source_bytes = claim_retained_bytes::<super::super::source_snapshots::SourceSnapshotClaim>(
            source.reservation().request().retained_storage_bytes().unwrap(),
            source_claim.display(),
        )
        .unwrap();
        // The external strong claims survive their tickets and actor. Their
        // weak registry rows keep independent charges until pruned.
        drop((general, source, actor));
        let both = resources.snapshot();
        drop(general_claim);
        let one = resources.snapshot();
        assert_eq!(both.retained_bytes - one.retained_bytes, general_bytes);
        drop(source_claim);
        let weak_only = resources.snapshot();
        assert_eq!(one.retained_bytes - weak_only.retained_bytes, source_bytes);
        let inventory = domain.claim_inventory_for_test();
        assert_eq!((inventory.general.dead_rows, inventory.source.dead_rows), (1, 1));
        domain.prune_retired_claims();
        let pruned = resources.snapshot();
        assert_eq!(
            weak_only.retained_bytes - pruned.retained_bytes,
            inventory.general.dead_row_bytes + inventory.source.dead_row_bytes,
        );
        assert_eq!((pruned.native_fds, pruned.backing_bytes), (0, 0));
        drop(domain);
        assert_eq!(resources.snapshot().retained_bytes, baseline);
    }

    #[test]
    fn reservation_binds_fresh_command_spec_scope_and_blocks_generic_success_before_callback() {
        let scope = scope();
        let resources = resources();
        let baseline = resources.snapshot().retained_bytes;
        let actor =
            RepositoryMaterializer::new_scoped(scope.workspace().clone(), scope.clone()).unwrap();
        let token = actor.begin().unwrap();
        let early = actor.workspace_lease(token).unwrap();
        actor
            .validate(token, &mut |_, _| panic!("no prior roots"))
            .unwrap();
        let limits = RepositoryWorkspaceRetentionLimits::new(8, 1024 * 1024, 1024 * 1024).unwrap();
        assert_eq!(
            actor
                .begin_general_workspace(token, resources.clone(), limits, &scope)
                .unwrap(),
            early
        );
        let owner = crate::runtime::dice::physical_root_owner_for_test();
        let key = key(owner, "repo");
        let expected = spec("a");
        let first = actor
            .reserve_workspace(token, key.clone(), expected.clone(), &scope)
            .unwrap();
        assert_eq!(first.reservation().lease(), early);
        assert!(Arc::ptr_eq(first.repo_spec(), &expected));
        assert!(first.claim().matches_reservation(first.reservation()));
        assert!(
            actor
                .reserve_workspace(token, key.clone(), spec("b"), &scope)
                .is_err()
        );
        let realization =
            slug_bzlmod_v2::RepositoryWorkspaceTranscript::new(first.reservation().clone(), 0o755)
                .unwrap()
                .realize(0)
                .unwrap();
        let request = Arc::new(RepositoryMaterializationRequest {
            id: slug_bzlmod_v2::RepositoryMaterializationRequestId {
                workspace: scope.workspace().clone(),
                canonical_repo: first.reservation().repository().clone(),
            },
            repo_spec: (*expected).clone(),
            kind: RepositoryMaterializationKind::GeneralWorkspace(realization),
        });
        let mut called = false;
        assert_eq!(
            actor
                .materialize_with_scope(
                    token,
                    request,
                    RepositoryMaterializationGeneration(1),
                    Some(&scope),
                    || {
                        called = true;
                        RepositoryMaterializationAttempt::Local
                    }
                )
                .unwrap_err(),
            RepositorySessionError::KindMismatch
        );
        assert!(!called);
        let other = super::tests::scope();
        assert!(
            actor
                .reserve_workspace(token, key.clone(), spec("a"), &other)
                .is_err()
        );
        actor.discard(token).unwrap();
        let next = actor.begin().unwrap();
        actor
            .validate(next, &mut |_, _| panic!("no accepted roots"))
            .unwrap();
        assert_ne!(actor.workspace_lease(next).unwrap(), early);
        actor
            .begin_general_workspace(next, resources.clone(), limits, &scope)
            .unwrap();
        let second = actor
            .reserve_workspace(next, key, spec("changed"), &scope)
            .unwrap();
        assert_eq!(
            first.reservation().display_root(),
            second.reservation().display_root()
        );
        assert_ne!(
            first.reservation().instance(),
            second.reservation().instance()
        );
        actor.discard(next).unwrap();
        drop(actor);
        assert!(resources.snapshot().retained_bytes > baseline);
        drop(first);
        drop(second);
        assert_eq!(
            (
                resources.snapshot().retained_bytes,
                resources.snapshot().native_fds,
                resources.snapshot().backing_bytes
            ),
            (baseline, 0, 0)
        );
    }
}
