//! Command-scoped immutable source rows in the materializer's sole registry.
//! Claims retain collision control through data lifetime, without mount authority.
use std::sync::Weak;

use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::RepositorySourceSnapshotRequest;
use slug_bzlmod_v2::RepositorySourceSnapshotReservation;

use super::reservations::NativeSelectionDomain;
use super::*;
use crate::runtime::repository_physical_root::PhysicalObservationError;
use crate::runtime::repository_physical_root::PhysicalObservationPhase;
use crate::runtime::repository_physical_root::RepositoryRootResources;
use crate::runtime::repository_physical_root::ResourceCredit;

#[path = "source_snapshots/selection.rs"]
mod selection;
pub(super) use selection::SelectedSourceSnapshots;

fn refusal() -> RepositorySessionError {
    RepositorySessionError::NativeWorkspace("selected source snapshot association refused".into())
}

#[derive(Debug)]
pub(in crate::runtime) struct SourceSnapshotClaim {
    request: Arc<RepositorySourceSnapshotRequest>,
    display: NormalizedAbsolutePath,
    instance: PathObservationInstanceId,
    domain: Arc<NativeSelectionDomain>,
    _credit: ResourceCredit,
}
impl SourceSnapshotClaim {
    pub(in crate::runtime) fn display(&self) -> &NormalizedAbsolutePath {
        &self.display
    }
    pub(in crate::runtime) fn instance(&self) -> PathObservationInstanceId {
        self.instance
    }
    pub(in crate::runtime) fn belongs_to(&self, bank: &Arc<RepositoryRootResources>) -> bool {
        Arc::ptr_eq(self.domain.resources(), bank)
    }
    pub(in crate::runtime) fn matches_reservation(
        &self,
        reservation: &RepositorySourceSnapshotReservation,
    ) -> bool {
        self.request == *reservation.request()
            && self.display == *reservation.display_root()
            && self.instance == reservation.instance()
    }
}
#[derive(Debug)]
struct ClaimRow {
    candidate: [u8; 32],
    claim: Weak<SourceSnapshotClaim>,
    _credit: ResourceCredit,
}
#[derive(Debug, Default)]
pub(super) struct SourceClaims {
    rows: Vec<ClaimRow>,
    capacity_credit: Option<ResourceCredit>,
}
impl SourceClaims {
    pub(super) fn prune_retired(&mut self) {
        self.rows.retain(|row| row.claim.strong_count() != 0);
    }
    #[cfg(test)]
    pub(super) fn inventory_for_test(&self) -> reservations::ClaimTableInventory {
        reservations::ClaimTableInventory::from_credits(
            self.rows.capacity(),
            self.capacity_credit.as_ref(),
            self.rows
                .iter()
                .map(|row| (row.claim.strong_count() != 0, &row._credit)),
        )
    }
}
impl NativeSelectionDomain {
    fn reserve_source(
        self: &Arc<Self>,
        request: Arc<RepositorySourceSnapshotRequest>,
        instance: PathObservationInstanceId,
    ) -> Result<Arc<SourceSnapshotClaim>, RepositorySessionError> {
        // Spelling identifies a slot; full structural request equality remains
        // the semantic binding. Framing prevents concatenation ambiguity.
        let mut hash = Sha256::new();
        hash.update(b"slug-v2:selected-source-slot:v1\0");
        for value in [
            request.workspace().as_path().as_os_str().as_encoded_bytes(),
            request.repository().as_str().as_bytes(),
        ] {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value);
        }
        let candidate: [u8; 32] = hash.finalize().into();
        let mut claims = self.source_claims.lock().map_err(|_| refusal())?;
        claims.prune_retired();
        for row in &claims.rows {
            if row.candidate == candidate {
                if let Some(live) = row.claim.upgrade() {
                    if live.request.workspace() != request.workspace()
                        || live.request.repository() != request.repository()
                    {
                        return Err(refusal());
                    }
                }
            }
        }
        if claims.rows.len() >= self.max_source_claims {
            return Err(refusal());
        }
        let nested = request.retained_storage_bytes().map_err(|_| refusal())?;
        let mut credit = self
            .resources()
            .reserve(
                nested
                    .checked_add(std::mem::size_of::<SourceSnapshotClaim>() + 8192)
                    .ok_or_else(refusal)?,
                0,
                0,
            )
            .map_err(|_| refusal())?;
        let row_credit = self
            .resources()
            .reserve(
                std::mem::size_of::<ClaimRow>() + std::mem::size_of::<SourceSnapshotClaim>() + 128,
                0,
                0,
            )
            .map_err(|_| refusal())?;
        let SourceClaims {
            rows,
            capacity_credit,
        } = &mut *claims;
        reservations::reserve_capacity(
            rows,
            capacity_credit,
            self.resources(),
            self.max_source_claims,
            RepositoryStorageStage::SourceClaimTable,
        )?;
        // This prefix and General's /v1/ are structurally disjoint. Both use
        // this same selection domain and independently collision-check slots.
        let display = NormalizedAbsolutePath::new(format!(
            "/__slug_repositories__/s1/{}",
            hex::encode(candidate)
        ))
        .map_err(|_| refusal())?;
        // Formatting and normalization have retired their temporary buffers.
        let retained = reservations::claim_retained_bytes::<SourceSnapshotClaim>(nested, &display)
            .ok_or_else(refusal)?;
        credit.shrink_retained_to(retained).map_err(|_| refusal())?;
        let claim = Arc::new(SourceSnapshotClaim {
            request,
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

pub(in crate::runtime) struct ReservedSourceSnapshot {
    token: RepositorySessionToken,
    reservation: Arc<RepositorySourceSnapshotReservation>,
    claim: Arc<SourceSnapshotClaim>,
    _credit: ResourceCredit,
}

#[derive(Clone)]
pub(super) struct SourceSnapshotRow {
    pub(super) root: Arc<crate::runtime::repository_physical_root::source::RepositorySourceRoot>,
    pub(super) data: Arc<crate::runtime::repository_physical_root::NativeReadViewData>,
    _credit: Arc<ResourceCredit>,
}
impl SourceSnapshotRow {
    fn request(&self) -> &Arc<RepositorySourceSnapshotRequest> {
        self.root.reservation().request()
    }
}
impl ReservedSourceSnapshot {
    pub(in crate::runtime) fn reservation(&self) -> &Arc<RepositorySourceSnapshotReservation> {
        &self.reservation
    }
    pub(in crate::runtime) fn claim(&self) -> &Arc<SourceSnapshotClaim> {
        &self.claim
    }
}

impl RepositoryMaterializer {
    pub(in crate::runtime) fn reserve_source_snapshot(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositorySourceSnapshotRequest>,
        scope: &Arc<SourceServiceScope>,
    ) -> Result<ReservedSourceSnapshot, RepositorySessionError> {
        self.check_command_acquisition(token, scope)?;
        if request.workspace() != &self.workspace {
            return Err(RepositorySessionError::WrongWorkspace);
        }
        let state = self.state.lock().map_err(|_| refusal())?;
        let active = matching_validated_active(&state, token)?;
        let general = active.general.as_ref().ok_or_else(refusal)?;
        if request.lease() != general.request_lease() || !Arc::ptr_eq(scope, general.scope()) {
            return Err(refusal());
        }
        let domain = state.claim_domain.as_ref().ok_or_else(refusal)?;
        let instance = crate::runtime::native_identity::next_repository_instance()
            .map_err(|_| RepositorySessionError::InstanceExhausted)?;
        let claim = domain.reserve_source(request.clone(), instance)?;
        let bytes = request
            .retained_storage_bytes()
            .map_err(|_| refusal())?
            .checked_add(
                std::mem::size_of::<ReservedSourceSnapshot>()
                    + std::mem::size_of::<RepositorySourceSnapshotReservation>()
                    + 8192,
            )
            .ok_or_else(refusal)?;
        let credit = general
            .resources()
            .reserve(bytes, 0, 0)
            .map_err(|_| refusal())?;
        let reservation = Arc::new(
            RepositorySourceSnapshotReservation::for_writer(
                request,
                claim.display.clone(),
                instance,
                general.lease(),
            )
            .map_err(|_| refusal())?,
        );
        Ok(ReservedSourceSnapshot {
            token,
            reservation,
            claim,
            _credit: credit,
        })
    }

    pub(in crate::runtime) fn adopt_source_snapshot(
        &self,
        token: RepositorySessionToken,
        ticket: &ReservedSourceSnapshot,
        sealed: crate::runtime::repository_physical_root::source::SealedSourceSnapshot,
        scope: &Arc<SourceServiceScope>,
    ) -> Result<slug_bzlmod_v2::RepositorySourceSnapshotState, RepositorySessionError> {
        self.check_command_acquisition(token, scope)?;
        if ticket.token != token
            || sealed.reservation() != ticket.reservation()
            || !ticket.claim.matches_reservation(sealed.reservation())
            || !sealed
                .root()
                .source_claim()
                .is_some_and(|claim| Arc::ptr_eq(&claim, &ticket.claim))
        {
            return Err(refusal());
        }
        sealed
            .root()
            .check_origin(scope, &|| self.session_is_active(token))
            .map_err(|_| refusal())?;
        let retained = sealed
            .reservation()
            .request()
            .retained_storage_bytes()
            .map_err(|_| refusal())?;
        let mut state = self.state.lock().map_err(|_| refusal())?;
        let active = matching_validated_active_mut(&mut state, token)?;
        let general = active.general.as_ref().ok_or_else(refusal)?;
        if !Arc::ptr_eq(scope, general.scope())
            || sealed.reservation().lease() != general.lease()
            || sealed.reservation().request().lease() != general.request_lease()
            || !ticket.claim.belongs_to(general.resources())
            || active
                .source_snapshots
                .iter()
                .any(|row| row.request().repository() == ticket.reservation.repository())
        {
            return Err(refusal());
        }
        scope
            .check()
            .map_err(RepositorySessionError::SourceService)?;
        let credit = general
            .resources()
            .reserve(
                retained
                    .checked_add(std::mem::size_of::<SourceSnapshotRow>() + 128)
                    .ok_or_else(refusal)?,
                0,
                0,
            )
            .map_err(|_| refusal())?;
        reservations::reserve_capacity(
            &mut active.source_snapshots,
            &mut active.source_snapshot_credit,
            general.resources(),
            slug_bzlmod_v2::REPOSITORY_WORKSPACE_MAX_READ_VIEWS,
            RepositoryStorageStage::SourceSnapshotTable,
        )?;
        let snapshot = sealed.state().clone();
        active.source_snapshots.push(SourceSnapshotRow {
            root: sealed.root().clone(),
            data: sealed.data().clone(),
            _credit: Arc::new(credit),
        });
        Ok(snapshot)
    }

    pub(super) fn source_row_current<'a>(
        &self,
        token: RepositorySessionToken,
        row: &'a SourceSnapshotRow,
        scope: &'a Arc<SourceServiceScope>,
    ) -> Result<Option<StagedSourceRead<'a>>, RepositorySessionError> {
        self.check_command_scope(token, scope)?;
        let stage = {
            let state = self.state.lock().map_err(|_| refusal())?;
            let active = matching_validated_active(&state, token)?;
            let general = active.general.as_ref().ok_or_else(refusal)?;
            if !Arc::ptr_eq(general.scope(), scope)
                || row.request().lease() != general.request_lease()
                || !active
                    .source_snapshots
                    .iter()
                    .any(|now| Arc::ptr_eq(&now.root, &row.root))
            {
                return Err(refusal());
            }
            (active.workspace_lease != row.root.reservation().lease()).then_some(StagedSourceRead {
                root: &row.root,
                scope,
            })
        };
        row.root
            .check_observation_scope(scope, &|| self.session_is_active(token), stage)
            .map_err(PhysicalObservationError::at(
                PhysicalObservationPhase::Authority,
            ))
            .map_err(|error| {
                native_root_observation_error(NativeRootObservationOwner::Source, error)
            })?;
        Ok(stage)
    }

    /// Admission only: every Source, General and legacy batch validates before IO.
    pub(super) fn split_source_demands(
        &self,
        token: RepositorySessionToken,
        mut demands: Vec<PathObservationDemand>,
    ) -> Result<SourceObservationBatch, RepositorySessionError> {
        const MAX_ROOTS: usize = slug_bzlmod_v2::REPOSITORY_WORKSPACE_MAX_READ_VIEWS;
        const MAX_PATH_BYTES: usize = 4 * 1024 * 1024;

        let passthrough = |legacy, scope| {
            Ok(SourceObservationBatch {
                legacy,
                rows: Vec::new(),
                scope,
                _credit: None,
            })
        };
        let scope = self.command_source_scope(token)?;
        let (credit, mut rows) = {
            let state = self.state.lock().map_err(|_| refusal())?;
            let active = matching_active(&state, token)?;
            if active.source_snapshots.is_empty() {
                return passthrough(demands, scope);
            }
            let mut per_root = [0usize; MAX_ROOTS];
            let mut matching = 0usize;
            let mut paths = 0usize;
            for demand in &demands {
                let namespace = demand.namespace();
                if namespace == PathObservationNamespace::Host {
                    continue;
                }
                let Some(index) = active
                    .source_snapshots
                    .iter()
                    .position(|row| row.root.anchor().namespace() == namespace)
                else {
                    continue;
                };
                matching += 1;
                let count = per_root.get_mut(index).ok_or_else(|| {
                    RepositorySessionError::NativeWorkspace("Source observation root limit".into())
                })?;
                *count += 1;
                paths = demand
                    .path()
                    .retained_storage_bytes()
                    .and_then(|bytes| paths.checked_add(bytes))
                    .ok_or_else(|| {
                        RepositorySessionError::NativeWorkspace(
                            format!(
                                "Source observation path forecast overflow after {matching} demands"
                            )
                            .into(),
                        )
                    })?;
            }
            if matching == 0 {
                return passthrough(demands, scope);
            }
            let roots = per_root.iter().filter(|count| **count != 0).count();
            if paths > MAX_PATH_BYTES {
                return Err(RepositorySessionError::NativeWorkspace(
                    format!("Source observation path limit: {paths}/{MAX_PATH_BYTES} bytes, {matching} demands, {roots} roots").into(),
                ));
            }
            let general = active.general.as_ref().ok_or_else(refusal)?;
            let forecast_refusal = || {
                RepositorySessionError::NativeWorkspace(
                    format!("Source observation metadata forecast overflow: {matching} demands, {roots} roots").into(),
                )
            };
            let bytes = matching
                .checked_mul(
                    8 * std::mem::size_of::<PathObservationDemand>()
                        + 8 * std::mem::size_of::<Arc<PathObservationResult>>()
                        + 512,
                )
                .and_then(|n| n.checked_add(paths.checked_mul(8)?))
                .and_then(|n| {
                    n.checked_add(
                        roots * (4 * std::mem::size_of::<SourceSnapshotRow>() + 256) + 4096,
                    )
                })
                .ok_or_else(forecast_refusal)?;
            let credit = reserve_native_storage(
                general.resources(),
                bytes,
                RepositoryStorageStage::SourceObservation,
                |error| {
                    RepositorySessionError::NativeWorkspace(
                        format!("Source observation metadata reservation refused ({matching} demands, {roots} roots): {error:?}").into(),
                    )
                },
            )?;
            let mut rows = Vec::with_capacity(roots);
            for (row, count) in active.source_snapshots.iter().zip(per_root) {
                if count != 0 {
                    rows.push((row.clone(), Vec::with_capacity(count)));
                }
            }
            (credit, rows)
        };
        let current_scope = scope.as_ref().ok_or_else(refusal)?;
        let mut namespaces = [PathObservationNamespace::Host; MAX_ROOTS];
        for (namespace, (row, _)) in namespaces.iter_mut().zip(&rows) {
            *namespace = row.root.anchor().namespace();
        }
        let namespaces = &namespaces[..rows.len()];
        let route = |namespace| {
            if namespace == PathObservationNamespace::Host {
                return None;
            }
            namespaces
                .iter()
                .position(|candidate| *candidate == namespace)
        };
        for demand in demands.extract_if(.., |demand| route(demand.namespace()).is_some()) {
            let index = route(demand.namespace()).ok_or_else(refusal)?;
            rows[index].1.push(demand);
        }
        for (row, batch) in &rows {
            let _ = self.source_row_current(token, row, current_scope)?;
            crate::runtime::path_observation::rooted::validate_rooted_demands(
                row.root.anchor(),
                batch,
            )
            .map_err(|_| {
                RepositorySessionError::NativeWorkspace(
                    format!(
                        "Source observation rooted admission refused: {} demands",
                        batch.len()
                    )
                    .into(),
                )
            })?;
        }
        Ok(SourceObservationBatch {
            legacy: demands,
            rows,
            scope,
            _credit: Some(credit),
        })
    }
}

/// An exact actor-owned Source row may lend its sealed data to the current
/// stage. This borrow never grants the original mount or stream authority.
#[derive(Clone, Copy)]
pub(in crate::runtime) struct StagedSourceRead<'a> {
    root: &'a crate::runtime::repository_physical_root::source::RepositorySourceRoot,
    scope: &'a Arc<SourceServiceScope>,
}

impl<'a> StagedSourceRead<'a> {
    pub(super) fn new(
        root: &'a crate::runtime::repository_physical_root::source::RepositorySourceRoot,
        scope: &'a Arc<SourceServiceScope>,
    ) -> Self {
        Self { root, scope }
    }

    pub(in crate::runtime) fn authorizes(
        self,
        root: &crate::runtime::repository_physical_root::source::RepositorySourceRoot,
        scope: &Arc<SourceServiceScope>,
    ) -> bool {
        std::ptr::eq(self.root, root) && Arc::ptr_eq(self.scope, scope)
    }
}

pub(super) struct SourceObservationBatch {
    pub(super) legacy: Vec<PathObservationDemand>,
    rows: Vec<(SourceSnapshotRow, Vec<PathObservationDemand>)>,
    scope: Option<Arc<SourceServiceScope>>,
    // Caller retains the batch through use of the producer epochs.
    _credit: Option<ResourceCredit>,
}
impl SourceObservationBatch {
    pub(super) fn batch_count(&self) -> usize {
        self.rows.len()
    }

    pub(super) fn observe(
        &self,
        actor: &RepositoryMaterializer,
        token: RepositorySessionToken,
        certificate: Option<&PathObservationEpoch>,
    ) -> Result<Vec<PathObservationEpoch>, RepositorySessionError> {
        if self.rows.is_empty() {
            return Ok(Vec::new());
        }
        let scope = self.scope.as_ref().ok_or_else(refusal)?;
        let mut epochs = Vec::with_capacity(self.rows.len());
        for (row, batch) in &self.rows {
            let stage = actor.source_row_current(token, row, scope)?;
            epochs.push(
                row.root
                    .observe_with_certificate(
                        batch,
                        scope,
                        &|| actor.session_is_active(token),
                        certificate,
                        stage,
                    )
                    .map_err(|error| {
                        native_root_observation_error(NativeRootObservationOwner::Source, error)
                    })?,
            );
        }
        Ok(epochs)
    }

    pub(super) fn recheck(
        &self,
        actor: &RepositoryMaterializer,
        token: RepositorySessionToken,
    ) -> Result<(), RepositorySessionError> {
        if !self.rows.is_empty() {
            let scope = self.scope.as_ref().ok_or_else(refusal)?;
            for (row, _) in &self.rows {
                let _ = actor.source_row_current(token, row, scope)?;
            }
        }
        Ok(())
    }
}
