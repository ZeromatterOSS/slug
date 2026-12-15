//! Exclusive native command owner. Immutable epochs project to DICE; neither a
//! projected old epoch nor an individual root can mint process admission. Taking
//! the whole command prevents concurrent roots spending the same history budget.
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use std::io;

use dupe::Dupe;
use slug_bzlmod_v2::RepositoryWorkspaceEpoch;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
use slug_workspace_v2::NormalizedAbsolutePath;

use super::super::mount_lease::InitialRepositoryMount;
use super::super::mount_lease::RepositoryMountLease;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use super::super::mount_lease::archive_read_group::ArchiveGroupMember;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use super::super::mount_lease::archive_read_group::PackArchiveReadGroup;
use super::super::mount_lease::domain::NativeMountDomain;
use super::super::mount_lease::quota::VerifiedProcessQuota;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use super::super::mount_lease::selected_runtime_volume::SelectedRuntimeBaseSlot;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use super::super::mount_lease::selected_runtime_volume::archive_overlay::SealedArchiveLower;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use super::super::mount_lease::selected_runtime_volume::archive_overlay::grow_bound_archive;
use super::view_comparison::CommandComparisonWorkspace;
use super::view_comparison::WorkspaceDecoders;
use super::*;
use crate::runtime::repository_io::reservations::SourceRootClaim;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use crate::runtime::repository_io::reservations::WorkspaceStageSuccessor;

struct RetirementState {
    counts: std::sync::Mutex<RetirementCounts>,
    changed: std::sync::Condvar,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    process_jobs_idle: tokio::sync::Notify,
    _credit: resources::ResourceCredit,
}
struct RetirementCounts {
    owners: usize,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    process_jobs: usize,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    process_jobs_closed: bool,
}
impl RetirementState {
    fn counts(&self) -> std::sync::MutexGuard<'_, RetirementCounts> {
        self.counts
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn retire_owner(&self, counts: &mut RetirementCounts) {
        counts.owners = counts
            .owners
            .checked_sub(1)
            .expect("native retirement owner underflow");
        if counts.owners == 0 {
            self.changed.notify_all();
        }
    }
}
#[derive(Clone)]
pub(in crate::runtime) struct RepositoryWorkspaceRetirementObserver {
    state: Arc<RetirementState>,
}
pub(in crate::runtime::repository_physical_root) struct RepositoryWorkspaceRetirementGuard {
    state: Arc<RetirementState>,
}
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime::repository_physical_root) struct RepositoryProcessJob {
    state: Arc<RetirementState>,
}
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) struct RepositoryProcessJobDrain<'a> {
    observer: &'a RepositoryWorkspaceRetirementObserver,
    resume_on_drop: bool,
}
#[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Clone)]
pub(in crate::runtime::repository_physical_root) struct RepositoryWorkspaceProcessProbe {
    pub(in crate::runtime::repository_physical_root) stage: Arc<std::sync::atomic::AtomicUsize>,
    pub(in crate::runtime::repository_physical_root) hold_before_hello: bool,
    pub(in crate::runtime::repository_physical_root) result_delivery:
        Option<RepositoryWorkspaceResultDeliveryProbe>,
}
#[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Clone)]
pub(in crate::runtime::repository_physical_root) struct RepositoryWorkspaceResultDeliveryProbe {
    pub(in crate::runtime::repository_physical_root) delivered: Arc<std::sync::atomic::AtomicBool>,
    pub(in crate::runtime::repository_physical_root) release_on_drop: std::sync::Weak<()>,
}
impl std::fmt::Debug for RepositoryWorkspaceRetirementGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepositoryWorkspaceRetirementGuard")
            .finish_non_exhaustive()
    }
}
impl RepositoryWorkspaceRetirementObserver {
    #[cfg(test)]
    pub(in crate::runtime::repository_physical_root) fn owner_count_for_test(&self) -> usize {
        self.state.counts().owners
    }
    pub(in crate::runtime::repository_physical_root) fn worker_guard(
        &self,
    ) -> RepositoryWorkspaceRetirementGuard {
        let mut counts = self.state.counts();
        counts.owners = counts
            .owners
            .checked_add(1)
            .expect("bounded native retirement ownership");
        RepositoryWorkspaceRetirementGuard {
            state: self.state.clone(),
        }
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn begin_process_job(
        &self,
    ) -> io::Result<RepositoryProcessJob> {
        let mut counts = self.state.counts();
        if counts.process_jobs_closed {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "native repository process admission is closed",
            ));
        }
        Ok(self.start_process_job(&mut counts))
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn start_process_job(&self, counts: &mut RetirementCounts) -> RepositoryProcessJob {
        counts.owners = counts
            .owners
            .checked_add(1)
            .expect("bounded native retirement ownership");
        // Process jobs are a subset of total owners.
        counts.process_jobs += 1;
        RepositoryProcessJob {
            state: self.state.clone(),
        }
    }
    /// Stop dispatch and wait for all admitted native process jobs. The caller
    /// supplies the existing Source work scope around this cancel-safe future.
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) async fn close_process_jobs(
        &self,
    ) -> io::Result<RepositoryProcessJobDrain<'_>> {
        let drain = {
            let mut counts = self.state.counts();
            if counts.process_jobs_closed {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "native repository process drain is already held",
                ));
            }
            counts.process_jobs_closed = true;
            RepositoryProcessJobDrain {
                observer: self,
                resume_on_drop: true,
            }
        };
        drain.wait_idle().await;
        Ok(drain)
    }

    /// Zero means all command fields and worker/result owners have retired.
    /// A quarantine timeout leaves the enclosing native session Busy.
    pub(in crate::runtime) fn wait_until(&self, deadline: std::time::Instant) -> bool {
        let mut counts = self.state.counts();
        while counts.owners != 0 {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (next, _) = self
                .state
                .changed
                .wait_timeout(counts, remaining)
                .unwrap_or_else(|poison| poison.into_inner());
            counts = next;
        }
        true
    }
}
impl Drop for RepositoryWorkspaceRetirementGuard {
    fn drop(&mut self) {
        self.state.retire_owner(&mut self.state.counts());
    }
}
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl Drop for RepositoryProcessJob {
    fn drop(&mut self) {
        let last = {
            let mut counts = self.state.counts();
            counts.process_jobs = counts
                .process_jobs
                .checked_sub(1)
                .expect("native repository process job underflow");
            self.state.retire_owner(&mut counts);
            counts.process_jobs == 0
        };
        if last {
            self.state.process_jobs_idle.notify_waiters();
        }
    }
}
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl RepositoryProcessJobDrain<'_> {
    async fn wait_idle(&self) {
        loop {
            let idle = self.observer.state.process_jobs_idle.notified();
            tokio::pin!(idle);
            // Register before inspecting the count so a concurrent last drop
            // wakes this waiter even between the check and the await.
            idle.as_mut().enable();
            if self.observer.state.counts().process_jobs == 0 {
                return;
            }
            idle.await;
        }
    }

    pub(in crate::runtime::repository_physical_root) fn begin_archive_pack_job(
        &self,
        observer: &RepositoryWorkspaceRetirementObserver,
    ) -> Result<RepositoryProcessJob, PhysicalRootError> {
        let mut counts = self.observer.state.counts();
        if !Arc::ptr_eq(&self.observer.state, &observer.state)
            || !counts.process_jobs_closed
            || counts.process_jobs != 0
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(observer.start_process_job(&mut counts))
    }

    fn seal(mut self) {
        self.resume_on_drop = false;
    }
}
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl Drop for RepositoryProcessJobDrain<'_> {
    fn drop(&mut self) {
        if self.resume_on_drop {
            self.observer.state.counts().process_jobs_closed = false;
        }
    }
}

struct CreditedEpoch {
    epoch: RepositoryWorkspaceEpoch,
    credit: resources::ResourceCredit,
    finalized_history_bytes: usize,
}
impl CreditedEpoch {
    fn new(epoch: RepositoryWorkspaceEpoch, credit: resources::ResourceCredit) -> Self {
        Self {
            epoch,
            credit,
            finalized_history_bytes: 0,
        }
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn share_finalized_history(&mut self, bytes: usize) -> Result<(), PhysicalRootError> {
        let shared = add(self.finalized_history_bytes, bytes)?;
        let retained = self
            .credit
            .bytes
            .charged_bytes()
            .checked_sub(bytes)
            .ok_or(PhysicalRootError::Resource)?;
        self.credit.shrink_retained_to(retained)?;
        self.finalized_history_bytes = shared;
        Ok(())
    }

    fn replace(
        &mut self,
        resources: &Arc<RepositoryRootResources>,
        (successor, overlap): (usize, usize),
        build: impl FnOnce(
            &RepositoryWorkspaceEpoch,
        )
            -> Result<RepositoryWorkspaceEpoch, slug_bzlmod_v2::RepositoryWorkspaceError>,
    ) -> Result<(), PhysicalRootError> {
        // Finalized histories keep their slot guards across reservation and
        // publication. The old epoch's own table still overlaps.
        let successor = add(successor, std::mem::size_of::<Self>())?
            .checked_sub(self.finalized_history_bytes)
            .ok_or(PhysicalRootError::Resource)?;
        // Retention is additive during the command. Reserve the growth and
        // only the independently live old allocations before constructing.
        let growth = successor
            .checked_sub(self.credit.bytes.charged_bytes())
            .ok_or(PhysicalRootError::Resource)?;
        let _previous = resources.reserve(overlap, 0, 0)?;
        let additional = resources.reserve(growth, 0, 0)?;
        let epoch = build(&self.epoch).map_err(PhysicalRootError::Protocol)?;
        if let Err((_, bytes)) = self.credit.bytes.try_absorb(additional.bytes) {
            drop(epoch);
            drop(bytes);
            return Err(PhysicalRootError::Resource);
        }
        self.epoch = epoch;
        Ok(())
    }
}
/// Comparison-only request metadata. Candidate bodies and the canonical
/// successor request have independent custody.
struct CreditedIncomingWorkspaceRequest {
    request: RepositoryWorkspaceRequest,
    _credit: resources::ResourceCredit,
}

impl CreditedIncomingWorkspaceRequest {
    fn compare_and_retire(
        self,
        expected: &RepositoryWorkspaceRequest,
        resources: &Arc<RepositoryRootResources>,
        scope: &SourceServiceScope,
        active: &dyn Fn() -> bool,
        workspace: &mut CommandComparisonWorkspace,
    ) -> Result<(), PhysicalRootError> {
        // Memo aliases retire before the incoming request and its credit,
        // including a failed comparison or cancellation.
        let mut comparison = ViewComparison::with_command_workspace(resources, scope, active, workspace)
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::RequestComparison)
            })?;
        if !self
            .request
            .try_eq_with_states(expected, &mut |a, b| comparison.state_ref_equal(a, b))
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::RequestComparison)
            })?
        {
            return Err(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
            ));
        }
        Ok(())
    }
}

struct NativeRootSlot {
    reservation: Arc<RepositoryWorkspaceReservation>,
    // A logical reservation has no file or mount lease until its first use.
    pending_claim: Option<Arc<SourceRootClaim>>,
    progress: Option<RepositoryWorkspaceProgress>,
    initial: Option<InitialRepositoryMount>,
    lease: Option<RepositoryMountLease>,
    body_ledger: Arc<NativeBodyLedger>,
    // A consuming seal may share epoch storage before a process view exists.
    // The command drops the epoch before its root slots and their guards.
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pending_epoch_history: Option<Arc<NativeWorkspaceHistoryGuard>>,
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
struct FinalizedWorkspaceSlot {
    reservation: Arc<RepositoryWorkspaceReservation>,
    process_view: Option<selected::RetainedProcessView>,
    // Bodies referenced by the replay epoch remain credited while a view is checked out.
    body_ledger: Arc<NativeBodyLedger>,
    // The command retires epoch aliases before this shared history owner.
    _epoch_history: Option<Arc<NativeWorkspaceHistoryGuard>>,
}

/// The checked predecessor of one operation on an exclusively owned Archive root.
/// Only the consuming command can issue this before any payload uses the seed.
pub(in crate::runtime::repository_physical_root) struct ArchiveWriteOrigin {
    root: RootIdentity,
    backing: Arc<RepositoryRootBacking>,
    predecessor: Arc<RepositoryWorkspaceState>,
    index: usize,
}

impl ArchiveWriteOrigin {
    pub(in crate::runtime::repository_physical_root) fn entry_count(&self) -> usize {
        self.predecessor.entries().len()
    }

    pub(in crate::runtime::repository_physical_root) fn prior_index(
        &self,
        path: &str,
    ) -> Option<usize> {
        self.predecessor
            .entries()
            .binary_search_by(|entry| entry.path().cmp(path))
            .ok()
    }

    pub(in crate::runtime::repository_physical_root) fn matches(
        &self,
        builder: &RepositoryPhysicalRootBuilder,
        predecessor: &RepositoryWorkspaceState,
        scope: &Arc<SourceServiceScope>,
    ) -> bool {
        builder.mode == RepositoryWorkspaceMode::Archive
            && builder.identity == self.root
            && Arc::ptr_eq(&builder.backing, &self.backing)
            && Arc::ptr_eq(&builder.origin_scope, scope)
            && std::ptr::eq(predecessor, self.predecessor.as_ref())
    }

    pub(in crate::runtime::repository_physical_root) fn is_for_request(
        &self,
        request: &RepositoryWorkspaceRequest,
    ) -> bool {
        self.index == request.index() && Arc::ptr_eq(&self.predecessor, request.predecessor())
    }
}

struct NativeSourceSlot {
    reservation: Arc<slug_bzlmod_v2::RepositorySourceSnapshotReservation>,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    process_view: Option<selected::RetainedProcessView>,
}

#[derive(Default)]
pub(in crate::runtime) struct StagedSourceViews {
    slots: Vec<NativeSourceSlot>,
    control: Option<ResourceCredit>,
}

/// Created fresh once by the native command lifecycle, never from an imported
/// epoch. This is unfinished command state, not a second materialization registry.
/// No Clone, root FD, generic mutation callback or child result injection exists.
pub(in crate::runtime) struct RepositoryWorkspaceCommand {
    // Drop semantic epoch aliases before root-local allocation leases.
    epoch: CreditedEpoch,
    roots: Vec<NativeRootSlot>,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    finalized: Vec<FinalizedWorkspaceSlot>,
    source_views: StagedSourceViews,
    mount_domain: Option<Arc<NativeMountDomain>>,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    archive_lower: Option<(SealedArchiveLower, Arc<RepositoryWorkspaceReservation>)>,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    selected_runtime_base: SelectedRuntimeBaseSlot,
    // Semantic epoch payloads retire before the source-data lifetime union.
    source_dependencies: Arc<NativeReadViewDependencies>,
    scope: Arc<SourceServiceScope>,
    resources: Arc<RepositoryRootResources>,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    launcher: RepositoryWorkspaceLauncher,
    max_roots: usize,
    accepted_body_comparison_bytes: usize,
    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    process_probe: Option<RepositoryWorkspaceProcessProbe>,
    comparison_workspace: CommandComparisonWorkspace,
    _control: resources::ResourceCredit,
    // LAST: a drain cannot report completion before authority/credits above.
    _retirement: RepositoryWorkspaceRetirementGuard,
}

/// Proof that a completed archive writer and all its native jobs retired.
/// The retained root list binds the exact accepted native owners, not just
/// their names or materialization instance numbers.
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) struct RetiredWorkspaceStage {
    scope: Arc<SourceServiceScope>,
    lease: u64,
    roots: Vec<Arc<RepositoryPhysicalRoot>>,
    sources: StagedSourceViews,
    comparison_parked: bool,
    _control: ResourceCredit,
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl RetiredWorkspaceStage {
    pub(in crate::runtime) fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.scope
    }

    pub(in crate::runtime) fn lease(&self) -> u64 {
        self.lease
    }

    pub(in crate::runtime) fn roots(&self) -> &[Arc<RepositoryPhysicalRoot>] {
        &self.roots
    }
    pub(in crate::runtime) fn sources(
        &self,
    ) -> impl ExactSizeIterator<Item = &Arc<NativeReadViewData>> {
        self.sources.slots.iter().map(|slot| {
            &slot
                .process_view
                .as_ref()
                .expect("checked staged Source")
                .data
        })
    }
    pub(in crate::runtime) fn into_successor_parts(self) -> (StagedSourceViews, bool) {
        (self.sources, self.comparison_parked)
    }
}

impl RepositoryWorkspaceCommand {
    #[cfg(test)]
    pub(in crate::runtime) fn new(
        workspace: NormalizedAbsolutePath,
        lease: u64,
        limits: RepositoryWorkspaceRetentionLimits,
        resources: Arc<RepositoryRootResources>,
        scope: Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        Self::new_with_launcher(
            workspace,
            lease,
            limits,
            resources,
            scope,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            RepositoryWorkspaceLauncher::TestFixture,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            None,
            active,
        )
    }

    #[cfg(any(test, all(target_arch = "x86_64", target_pointer_width = "64")))]
    pub(in crate::runtime) fn new_with_launcher(
        workspace: NormalizedAbsolutePath,
        lease: u64,
        limits: RepositoryWorkspaceRetentionLimits,
        resources: Arc<RepositoryRootResources>,
        scope: Arc<SourceServiceScope>,
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        launcher: RepositoryWorkspaceLauncher,
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))] successor: Option<
            WorkspaceStageSuccessor,
        >,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        check(&scope, active)?;
        check_bank(&scope, &resources)?;
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        match &launcher {
            RepositoryWorkspaceLauncher::Installed(images) => {
                images.verify_resources(&resources)?
            }
            #[cfg(any(test, feature = "repository-workspace-test-support"))]
            RepositoryWorkspaceLauncher::TestFixture => {}
        }
        if &workspace != scope.workspace() {
            return Err(PhysicalRootError::SourceService(
                SourceServiceError::ForeignScope,
            ));
        }
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let (staged_sources, comparison_parked) = match successor {
            Some(successor) => {
                let (sources, parked) = successor.bind_writer(&scope, lease, &resources)?;
                (Some(sources), parked)
            }
            None => (None, false),
        };
        let control = resources.reserve(std::mem::size_of::<Self>(), 0, 0)?;
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let comparison_workspace = if comparison_parked {
            CommandComparisonWorkspace::new_parked(&resources)?
        } else {
            CommandComparisonWorkspace::new(&resources)?
        };
        #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
        let comparison_workspace = CommandComparisonWorkspace::new(&resources)?;
        let retirement_credit = resources.reserve(arc_bytes::<RetirementState>()?, 0, 0)?;
        let retirement = RepositoryWorkspaceRetirementGuard {
            state: Arc::new(RetirementState {
                counts: std::sync::Mutex::new(RetirementCounts {
                    owners: 1,
                    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
                    process_jobs: 0,
                    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
                    process_jobs_closed: false,
                }),
                changed: std::sync::Condvar::new(),
                #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
                process_jobs_idle: tokio::sync::Notify::new(),
                _credit: retirement_credit,
            }),
        };
        let bytes = RepositoryWorkspaceEpoch::fresh_storage_bytes(&workspace, lease, limits)
            .map_err(PhysicalRootError::Protocol)?;
        let credit = resources.reserve(add(bytes, std::mem::size_of::<CreditedEpoch>())?, 0, 0)?;
        let epoch = RepositoryWorkspaceEpoch::fresh(workspace, lease, limits)
            .map_err(PhysicalRootError::Protocol)?;
        let dependencies = NativeReadViewDependencies::empty(&resources, limits.max_roots())?;
        let empty_sources = StagedSourceViews {
            slots: Vec::new(),
            control: Some(resources.reserve(0, 0, 0)?),
        };
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let source_views = staged_sources.unwrap_or(empty_sources);
        #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
        let source_views = empty_sources;
        Ok(Self {
            roots: Vec::new(),
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            finalized: Vec::new(),
            source_views,
            mount_domain: None,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            archive_lower: None,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            selected_runtime_base: SelectedRuntimeBaseSlot::default(),
            epoch: CreditedEpoch::new(epoch, credit),
            source_dependencies: dependencies,
            scope,
            resources,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            launcher,
            max_roots: limits.max_roots(),
            accepted_body_comparison_bytes: 0,
            #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
            process_probe: None,
            comparison_workspace,
            _control: control,
            _retirement: retirement,
        })
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn workspace_stage_ready(&self, target: usize) -> bool {
        self.finalized.len() >= target
            && self.roots.is_empty()
            && self.finalized.iter().all(|slot| {
                slot.process_view
                    .as_ref()
                    .and_then(|view| view.data.root())
                    .is_some_and(|root| root.can_stage_sealed_workspace())
            })
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn bound_roots_waiting(
        &self,
        needs: &slug_bzlmod_v2::SourcePreparationNeeds,
    ) -> bool {
        self.roots.iter().any(|slot| slot.progress.is_some())
            && !needs.workspace_operations().values().any(|demand| {
                self.roots.iter().any(|slot| {
                    slot.progress.is_some() && &slot.reservation == demand.request().reservation()
                })
            })
    }

    #[cfg(all(test, feature = "native-probe-observer"))]
    pub(in crate::runtime) fn writer_roots_for_probe(
        &self,
        target: usize,
    ) -> crate::runtime::probe_observer::workspace_progress::WriterRoots {
        let pending = self
            .roots
            .iter()
            .filter(|root| root.pending_claim.is_some())
            .count();
        crate::runtime::probe_observer::workspace_progress::WriterRoots {
            pending,
            bound: self.roots.len() - pending,
            finalized: self.finalized.len(),
            ready: self.workspace_stage_ready(target),
        }
    }

    #[cfg(all(test, feature = "native-probe-observer"))]
    pub(in crate::runtime) fn first_bound_for_probe(
        &self,
    ) -> Option<(&RepositoryWorkspaceReservation, usize)> {
        let root = self.roots.iter().find(|slot| slot.progress.is_some())?;
        let transcript = self
            .epoch()
            .transcripts()?
            .iter()
            .find(|transcript| transcript.reservation() == &root.reservation)?;
        Some((&root.reservation, transcript.records().len()))
    }

    /// Close the native writer before allowing the materializer to advance its
    /// acquisition stage. Completed data and sealed Source mount tokens cross
    /// this boundary. Their setup controllers retire with the writer.
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn retire_workspace_stage(
        mut self,
        runtime: &tokio::runtime::Runtime,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<RetiredWorkspaceStage, PhysicalRootError> {
        self.check_scope(&self.scope, active)?;
        if !self.workspace_stage_ready(1) {
            return Err(PhysicalRootError::Reservation);
        }
        let lease = self.epoch().lease().ok_or(PhysicalRootError::Reservation)?;
        let comparison_parked = !self.comparison_workspace.ready(&self.resources)?;
        let control = self.resources.reserve(
            add(
                self.finalized.len() * std::mem::size_of::<Arc<RepositoryPhysicalRoot>>(),
                std::mem::size_of::<RetiredWorkspaceStage>(),
            )?,
            0,
            0,
        )?;
        let _packing_scratch = self.resources.reserve(
            self.finalized.len() * std::mem::size_of::<(usize, ArchiveGroupMember)>(),
            0,
            0,
        )?;
        let mut roots = Vec::with_capacity(self.finalized.len());
        let mut archive_members = Vec::with_capacity(self.finalized.len());
        for slot in &self.finalized {
            let view = slot
                .process_view
                .as_ref()
                .ok_or(PhysicalRootError::Reservation)?;
            let root = view.data.root().ok_or(PhysicalRootError::Reservation)?;
            root.check_staged_workspace()?;
            if let Some(domain) = &self.mount_domain
                && let Some(member) = view.view.archive_group_member(root, domain)
            {
                archive_members.push((roots.len(), member));
            }
            roots.push(root.clone());
        }
        for slot in &mut self.source_views.slots {
            let view = slot
                .process_view
                .as_mut()
                .ok_or(PhysicalRootError::Reservation)?;
            let root = view
                .data
                .source_root()
                .ok_or(PhysicalRootError::Reservation)?;
            if root.reservation() != &slot.reservation {
                return Err(PhysicalRootError::Reservation);
            }
            root.check_staged_source_data()?;
            view.view
                .stage_source(&view.data, &self.scope, active)
                .map_err(PhysicalRootError::mount)?;
        }
        let sources = std::mem::take(&mut self.source_views);
        let scope = self.scope.clone();
        let retirement = self.retirement_observer();
        let resources = self.resources.clone();
        let domain = self.mount_domain.take();
        let launcher = self.launcher.clone();
        self.selected_runtime_base.clear();
        let deadline = tokio::time::Instant::from_std(scope.work_deadline());
        let drain = runtime
            .block_on(async {
                tokio::time::timeout_at(deadline, retirement.close_process_jobs()).await
            })
            .map_err(|_| SourceServiceError::WorkDeadline)??;
        drop(self);
        // The retired writer's setup and Execute controllers have closed.
        // Only the drain can now admit the bounded packing helper.
        let packing = runtime.block_on(async {
            let mut members = archive_members.into_iter();
            while members.len() >= 2 {
                const LIMIT: usize =
                    crate::runtime::repository_process_wire::MAX_ARCHIVE_READ_GROUP_MEMBERS;
                let count = members.len().min(LIMIT);
                let mut indices = [0; LIMIT];
                let batch =
                    members
                        .by_ref()
                        .take(count)
                        .enumerate()
                        .map(|(slot, (index, member))| {
                            indices[slot] = index;
                            member
                        });
                let launch = PackArchiveReadGroup::new(
                    batch,
                    domain.clone().ok_or(PhysicalRootError::Reservation)?,
                    scope.clone(),
                    resources.clone(),
                    retirement.clone(),
                    active,
                )?;
                tokio::time::timeout_at(deadline, drain.wait_idle())
                    .await
                    .map_err(|_| SourceServiceError::WorkDeadline)?;
                let launch = launch.admit_during_retirement(&drain)?;
                let group = process_owner::run(launch, launcher.platform()?, active).await?;
                // Nothing fallible follows the first slot swap in this group.
                check(&scope, active)?;
                for (slot, index) in indices[..count].iter().copied().enumerate() {
                    roots[index].read_file.publish_group(group.clone(), slot);
                }
            }
            Ok::<(), PhysicalRootError>(())
        });
        drain.seal();
        if !retirement.wait_until(scope.cleanup_deadline()) {
            return Err(PhysicalRootError::SourceService(
                SourceServiceError::CleanupDeadline,
            ));
        }
        packing?;
        check(&scope, active)?;
        Ok(RetiredWorkspaceStage {
            scope,
            lease,
            roots,
            sources,
            comparison_parked,
            _control: control,
        })
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn launcher(
        &self,
    ) -> &RepositoryWorkspaceLauncher {
        &self.launcher
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn physical_phase(
        &mut self,
    ) -> Result<super::view_comparison::WorkspacePhysicalPhase<'_>, PhysicalRootError> {
        self.comparison_workspace.physical_phase(&self.resources)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn park_selected_replay_comparison(
        &mut self,
        scope: &Arc<SourceServiceScope>,
    ) -> Result<(), PhysicalRootError> {
        crate::runtime::repository_io::source_service::check_identity(
            Some(&self.scope),
            Some(scope),
        )?;
        self.comparison_workspace.park_after_replay(&self.resources)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn replay_comparison_state(
        &self,
        scope: &Arc<SourceServiceScope>,
    ) -> Option<(u64, &'static str, usize, usize)> {
        let bank = scope.command_resources()?;
        if !Arc::ptr_eq(&self.scope, scope) || !Arc::ptr_eq(&self.resources, bank) {
            return None;
        }
        let (phase, credit) = self.comparison_workspace.replay_credit(bank)?;
        Some((
            self.epoch().lease()?,
            phase,
            credit,
            bank.retained_descriptor_budget().used_bytes(),
        ))
    }

    pub(in crate::runtime) fn retirement_observer(&self) -> RepositoryWorkspaceRetirementObserver {
        RepositoryWorkspaceRetirementObserver {
            state: self._retirement.state.clone(),
        }
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    #[allow(dead_code)]// Stage 5: private until the certified process profile can consume it.
    pub(in crate::runtime) async fn initialize_selected_scratch(
        &self,
        prefix: slug_loading_v2::ObservedSelectedExtensionScratchPrefix,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<super::mount_lease::selected_scratch_volume::SelectedScratchVolume, PhysicalRootError>
    {
        self.initialize_selected_scratch_for_replay(prefix, None, active)
            .await
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) async fn initialize_selected_scratch_for_replay(
        &self,
        prefix: slug_loading_v2::ObservedSelectedExtensionScratchPrefix,
        replay: Option<&super::SelectedProcessReplay>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<super::mount_lease::selected_scratch_volume::SelectedScratchVolume, PhysicalRootError>
    {
        match replay {
            Some(replay) => replay.verify_next(&self.scope, &prefix, active)?,
            None if prefix.prefix().process_index() != 0 => {
                return Err(PhysicalRootError::Reservation);
            }
            None => {}
        }
        super::mount_lease::selected_scratch_volume::initialize(
            prefix,
            None,
            &self.scope,
            &self.resources,
            self.retirement_observer(),
            self.launcher(),
            active,
        )
        .await
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    #[allow(dead_code)]
    pub(in crate::runtime) async fn install_selected_runtime(
        &self,
        scratch: &super::mount_lease::selected_scratch_volume::SelectedScratchVolume,
        view: crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<super::mount_lease::selected_runtime_volume::SelectedRuntimeVolume, PhysicalRootError>
    {
        super::mount_lease::selected_runtime_volume::install(
            scratch,
            view,
            &self.scope,
            &self.resources,
            self.retirement_observer(),
            self.launcher(),
            active,
        )
        .await
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    #[allow(dead_code)]// Stage 5: inactive until execution and capture qualify.
    pub(in crate::runtime) async fn attach_selected_workspace(
        &self,
        scratch: super::mount_lease::selected_scratch_volume::SelectedScratchVolume,
        runtime: super::mount_lease::selected_runtime_volume::SelectedRuntimeVolume,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<super::mount_lease::selected_runtime_volume::SelectedWorkspace, PhysicalRootError>
    {
        super::mount_lease::selected_runtime_volume::attach(
            crate::runtime::repository_process_wire::RunMode::AttachSelectedWorkspace,
            scratch,
            runtime,
            None,
            &self.scope,
            &self.resources,
            self.retirement_observer(),
            self.launcher(),
            active,
        )
        .await
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    #[allow(dead_code)]// Stage 5: sequential Loading injection is inactive.
    pub(in crate::runtime) async fn execute_selected_workspace(
        &self,
        scratch: super::mount_lease::selected_scratch_volume::SelectedScratchVolume,
        runtime: super::mount_lease::selected_runtime_volume::SelectedRuntimeVolume,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<
        super::mount_lease::selected_runtime_volume::SelectedProcessObservation,
        PhysicalRootError,
    > {
        super::mount_lease::selected_runtime_volume::attach(
            crate::runtime::repository_process_wire::RunMode::ExecuteSelectedWorkspace,
            scratch,
            runtime,
            None,
            &self.scope,
            &self.resources,
            self.retirement_observer(),
            self.launcher(),
            active,
        )
        .await?
        .into_process_observation(&self.scope, active, None)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    #[allow(dead_code)]// Selected module-extension activation remains private.
    pub(in crate::runtime) fn authorize_selected_process_replay(
        &self,
        observation: &mut super::mount_lease::selected_runtime_volume::SelectedProcessObservation,
        previous: Option<&super::SelectedProcessReplay>,
        resources: &slug_bzlmod_v2::SelectedScratchResources,
        active: &dyn Fn() -> bool,
    ) -> Result<super::SelectedProcessReplay, PhysicalRootError> {
        observation.authorize_replay(&self.scope, previous, resources, active)
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    #[allow(dead_code)]// Selected module-extension activation remains private.
    pub(in crate::runtime) async fn execute_selected_view(
        &self,
        view: crate::runtime::dice::guest_namespace::PreparedGuestNamespaceViewLease,
        replay: Option<&mut super::SelectedProcessReplay>,
        keep_base: bool,
    ) -> Result<
        super::mount_lease::selected_runtime_volume::SelectedProcessObservation,
        PhysicalRootError,
    > {
        let (result, restored) = super::mount_lease::selected_runtime_volume::execute_view(
            view,
            replay.as_deref(),
            &self.selected_runtime_base,
            keep_base,
            None,
            &self.scope,
            &self.resources,
            self.retirement_observer(),
            self.launcher(),
            &|| true,
        )
        .await?;
        debug_assert!(restored.is_none());
        Ok(result)
    }

    /// Pure complete-frontier preadmission. Future snapshots remain actual
    /// per-operation work; this validates every currently knowable replay fact.
    pub(in crate::runtime) fn validate_frontier_request<'a>(
        &self,
        request: &RepositoryWorkspaceRequest,
        scope: &'a Arc<SourceServiceScope>,
        active: &'a dyn Fn() -> bool,
        comparison: &mut Option<ViewComparison<'a>>,
    ) -> Result<(), PhysicalRootError> {
        self.check_scope(scope, active)?;
        let slot = self.reservation_slot(request.reservation())?;
        if self.roots[slot].progress.is_none() && self.roots[slot].pending_claim.is_none() {
            return Err(PhysicalRootError::Reservation);
        }
        let comparison = if self
            .epoch()
            .validate_borrowed_next_request(request)
            .map_err(PhysicalRootError::Protocol)?
        {
            None
        } else {
            let comparison = match comparison {
                Some(comparison) => comparison,
                vacant => vacant.insert(ViewComparison::new(&self.resources, scope, active)?),
            };
            comparison.prepare_workspace_coverage()?;
            Some(comparison)
        };
        let mut bodies = self.request_body_candidates_at(slot, request, scope, active)?;
        let storage = request
            .body_covered_storage_partition()
            .map_err(PhysicalRootError::Protocol)?;
        let bytes =
            body_admission::partition_bytes(storage, self.source_dependencies.covers_request(request))?;
        let Some(comparison) = comparison else {
            // The frontier still checks independent operation bodies and the
            // exact storage partition. No memo retains the borrowed request.
            return self.check_scope(scope, active);
        };
        struct ExpectedRequest {
            request: RepositoryWorkspaceRequest,
        }
        let mut credit =
            self.resources
                .reserve(add(bytes, std::mem::size_of::<ExpectedRequest>())?, 0, 0)?;
        let expected = ExpectedRequest {
            request: self
                .epoch()
                .request_at(
                    request.reservation(),
                    request.index(),
                    request.operation().clone(),
                )
                .map_err(PhysicalRootError::Protocol)?,
        };
        expected
            .request
            .try_visit_body_allocations(&mut |body| bodies.retain(body, active).map(|_| ()))?;
        let expected_storage = expected
            .request
            .body_covered_storage_partition()
            .map_err(PhysicalRootError::Protocol)?;
        let expected_bytes = body_admission::partition_bytes(
            expected_storage,
            self.source_dependencies.covers_request(&expected.request),
        )?;
        credit.grow_bytes(expected_bytes)?;
        // The caller's memo can outlive this borrowed request validation.
        comparison.hold_workspace_coverage(bodies, self.source_dependencies.clone(), credit);
        if !request.try_eq_with_states(&expected.request, &mut |left, right| {
            comparison.state_ref_equal(left, right)
        })? {
            return Err(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
            ));
        }
        let transcript = self
            .epoch()
            .transcripts()
            .unwrap()
            .iter()
            .find(|transcript| transcript.reservation().as_ref() == request.reservation().as_ref())
            .ok_or(PhysicalRootError::Reservation)?;
        if let Some(record) = transcript.records().get(request.index()) {
            if !request.try_eq_with_states(record.request(), &mut |left, right| {
                comparison.state_ref_equal(left, right)
            })? {
                return Err(PhysicalRootError::Protocol(
                    slug_bzlmod_v2::RepositoryWorkspaceError::ReplayConflict,
                ));
            }
        }
        Ok(())
    }
    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn with_process_probe_for_test(
        mut self,
        stage: Arc<std::sync::atomic::AtomicUsize>,
        hold_before_hello: bool,
    ) -> Self {
        self.process_probe = Some(RepositoryWorkspaceProcessProbe {
            stage,
            hold_before_hello,
            result_delivery: None,
        });
        self
    }
    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn hold_finalization_delivery_for_test(
        mut self,
        delivered: Arc<std::sync::atomic::AtomicBool>,
        release_on_drop: &Arc<()>,
    ) -> Self {
        self.process_probe = Some(RepositoryWorkspaceProcessProbe {
            stage: Arc::default(),
            hold_before_hello: false,
            result_delivery: Some(RepositoryWorkspaceResultDeliveryProbe {
                delivered,
                release_on_drop: Arc::downgrade(release_on_drop),
            }),
        });
        self
    }
    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn process_probe(
        &self,
    ) -> Option<RepositoryWorkspaceProcessProbe> {
        self.process_probe.clone()
    }
    pub(in crate::runtime) fn epoch(&self) -> &RepositoryWorkspaceEpoch {
        &self.epoch.epoch
    }
    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn epoch_debit_for_test(&self) -> usize {
        self.epoch.credit.bytes.charged_bytes()
    }

    /// Component tests select only data already owned by an actual command.
    /// This mints no Source root, result, controller or current actor authority.
    #[cfg(test)]
    pub(in crate::runtime::repository_physical_root) fn source_link_set_for_test(
        &self,
        views: &[slug_bzlmod_v2::RepositoryWorkspaceReadView],
        scope: &Arc<SourceServiceScope>,
    ) -> Result<Arc<SourceLinkSet>, PhysicalRootError> {
        SourceLinkSet::from_views(
            &self.source_dependencies,
            views,
            self.epoch().lease().ok_or(PhysicalRootError::Reservation)?,
            &self.resources,
            scope,
            &|| true,
        )
    }
    pub(in crate::runtime::repository_physical_root) fn mount_domain(
        &self,
    ) -> Option<&Arc<NativeMountDomain>> {
        self.mount_domain.as_ref()
    }
    fn check_scope(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        crate::runtime::repository_io::source_service::check_identity(
            Some(&self.scope),
            Some(scope),
        )?;
        check(scope, active)
    }
    /// Lend the writer's decoder allowance for one synchronous inline comparison.
    /// Local memo allocations retain their own credit and retire before return.
    pub(in crate::runtime) fn with_view_comparison<T>(
        &mut self,
        lease: u64,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        compare: impl FnOnce(&mut ViewComparison<'_>) -> Result<T, PhysicalRootError>,
    ) -> Result<T, PhysicalRootError> {
        self.check_scope(scope, active)?;
        if !Arc::ptr_eq(resources, &self.resources) || self.epoch().lease() != Some(lease) {
            return Err(PhysicalRootError::Reservation);
        }
        let mut comparison = ViewComparison::with_command_workspace(
            resources,
            scope,
            active,
            &mut self.comparison_workspace,
        )?;
        compare(&mut comparison)
    }

    /// Publish only the logical path and its empty initial state.
    pub(in crate::runtime) fn reserve_claimed_root(
        self,
        reservation: Arc<RepositoryWorkspaceReservation>,
        claim: Arc<SourceRootClaim>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        self.check_scope(scope, active)?;
        if !claim.belongs_to(&self.resources) || !claim.matches_reservation(&reservation) {
            return Err(PhysicalRootError::Reservation);
        }
        // Matches the installed InitializeArchive mount plan. Binding checks
        // the actual initial mode and complete tree against this transcript.
        self.register_root_slot(reservation, 0o755, Some(claim), scope, active)
    }
    fn reservation_slot(
        &self,
        reservation: &RepositoryWorkspaceReservation,
    ) -> Result<usize, PhysicalRootError> {
        self.roots
            .iter()
            .position(|slot| slot.reservation.as_ref() == reservation)
            .ok_or(PhysicalRootError::Reservation)
    }
    fn root_slot(
        &self,
        reservation: &RepositoryWorkspaceReservation,
    ) -> Result<usize, PhysicalRootError> {
        let slot = self.reservation_slot(reservation)?;
        self.roots[slot]
            .progress
            .is_some()
            .then_some(slot)
            .ok_or(PhysicalRootError::Reservation)
    }
    pub(in crate::runtime::repository_physical_root) fn pending_claim(
        &self,
        reservation: &RepositoryWorkspaceReservation,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<&Arc<SourceRootClaim>>, PhysicalRootError> {
        self.check_scope(scope, active)?;
        let slot = &self.roots[self.reservation_slot(reservation)?];
        if slot.progress.is_none() && slot.pending_claim.is_none() {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(slot.pending_claim.as_ref())
    }
    pub(in crate::runtime) fn root_binding_needed(
        &self,
        reservation: &RepositoryWorkspaceReservation,
    ) -> Result<bool, PhysicalRootError> {
        Ok(self.roots[self.reservation_slot(reservation)?]
            .pending_claim
            .is_some())
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn can_project_pending_archive(
        &self,
        request: &RepositoryWorkspaceRequest,
    ) -> Result<bool, PhysicalRootError> {
        Ok(self.mount_domain.is_some()
            && archive::first_pinned_archive(request).is_ok()
            && self.root_binding_needed(request.reservation())?)
    }
    pub(in crate::runtime) fn validate_pending_terminal(
        &self,
        realization: &slug_bzlmod_v2::RepositoryWorkspaceRealization,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        if self
            .pending_claim(realization.reservation(), scope, active)?
            .is_some()
            && !self
                .epoch()
                .transcripts()
                .is_some_and(|transcripts| transcripts.contains(realization.transcript()))
        {
            return Err(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
            ));
        }
        Ok(())
    }
    fn compare_transcript(&self, slot: usize) -> Result<(), PhysicalRootError> {
        let native = self.roots[slot]
            .progress
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        let semantic = self
            .epoch()
            .transcripts()
            .ok_or(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::Revoked,
            ))?
            .iter()
            .find(|t| t.reservation() == &self.roots[slot].reservation)
            .ok_or(PhysicalRootError::Reservation)?;
        if semantic != native.transcript() {
            return Err(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
            ));
        }
        Ok(())
    }
    fn total_root_slots(&self) -> usize {
        let writer = self.epoch().lease();
        let current_sources = self
            .source_views
            .slots
            .iter()
            .filter(|slot| Some(slot.reservation.lease()) == writer)
            .count();
        let live = self.roots.len() + current_sources;
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let live = live + self.finalized.len();
        live
    }

    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn stage_slots_for_test(&self) -> (usize, usize) {
        (self.roots.len(), self.finalized.len())
    }

    fn grow_slot_table<T>(
        table: &mut Vec<T>,
        credit: &mut ResourceCredit,
        max_roots: usize,
    ) -> Result<(), PhysicalRootError> {
        if table.len() == table.capacity() {
            let capacity = table.capacity().saturating_mul(2).max(4).min(max_roots);
            if capacity <= table.len() {
                return Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::WorkspaceRootSlots,
                    used: table.len() as u64,
                    requested: 1,
                    limit: max_roots as u64,
                });
            }
            credit.grow_bytes(add(
                capacity
                    .checked_mul(std::mem::size_of::<T>())
                    .ok_or(PhysicalRootError::Resource)?,
                64,
            )?)?;
            table
                .try_reserve_exact(capacity - table.len())
                .map_err(|_| PhysicalRootError::Resource)?;
            if table.capacity() > capacity {
                return Err(PhysicalRootError::Resource);
            }
        }
        Ok(())
    }
    fn register_root_slot(
        mut self,
        reservation: Arc<RepositoryWorkspaceReservation>,
        root_mode: u16,
        pending_claim: Option<Arc<SourceRootClaim>>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        self.check_scope(scope, active)?;
        let used = self.total_root_slots();
        if used >= self.max_roots {
            return Err(PhysicalRootError::ResourceLimit {
                bank: NativeResourceBank::WorkspaceRootSlots,
                used: used as u64,
                requested: 1,
                limit: self.max_roots as u64,
            });
        }
        self.check_epoch_body_coverage(scope, active)?;
        let forecast = self
            .epoch()
            .reserve_body_covered_epoch_transition(&reservation, root_mode)
            .map_err(PhysicalRootError::Protocol)?;
        let body_ledger = NativeBodyLedger::new(&self.resources, scope, &reservation, active)?;
        Self::grow_slot_table(&mut self.roots, &mut self._control, self.max_roots)?;
        self.epoch.replace(&self.resources, forecast, |epoch| {
            epoch.reserve(reservation.clone(), root_mode)
        })?;
        self.roots.push(NativeRootSlot {
            reservation,
            pending_claim,
            progress: None,
            initial: None,
            lease: None,
            body_ledger,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            pending_epoch_history: None,
        });
        Ok(self)
    }

    #[cfg(test)]
    pub(in crate::runtime::repository_physical_root) fn reserve_root(
        self,
        builder: RepositoryPhysicalRootBuilder,
        initial: InitialRepositoryMount,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        let root_mode = (RootIo::new(&builder.file, io_limits(builder.mode, &builder.reservation))?
            .root_stat()?
            .st_mode
            & 0o7777) as u16;
        self.register_root_slot(builder.reservation.clone(), root_mode, None, scope, active)?
            .attach_initialized_root(builder, initial, scope, active)
    }

    /// Bind the actual empty seed to the already published reservation.
    pub(in crate::runtime::repository_physical_root) fn bind_initialized_root(
        self,
        builder: RepositoryPhysicalRootBuilder,
        initial: InitialRepositoryMount,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        if self
            .pending_claim(&builder.reservation, scope, active)?
            .is_none()
        {
            return Err(PhysicalRootError::Reservation);
        }
        self.attach_initialized_root(builder, initial, scope, active)
    }

    fn attach_initialized_root(
        mut self,
        builder: RepositoryPhysicalRootBuilder,
        initial: InitialRepositoryMount,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        self.check_scope(scope, active)?;
        let slot = self.reservation_slot(&builder.reservation)?;
        if !Arc::ptr_eq(&self.resources, &builder.resources) || self.roots[slot].progress.is_some()
        {
            return Err(PhysicalRootError::Reservation);
        }
        let binding = self
            .resources
            .reserve(IO_METADATA_SCRATCH, 0, 0)
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::InitialRootBinding)
            })?;
        initial
            .check_binding(&builder, scope, active)
            .map_err(PhysicalRootError::mount)?;
        let domain = match &self.mount_domain {
            Some(domain) => {
                domain
                    .check_root(&builder.reservation, &self.resources, scope, active)
                    .map_err(PhysicalRootError::mount)?;
                domain
                    .check_initial(&builder, &initial, scope, active)
                    .map_err(PhysicalRootError::mount)?;
                domain.clone()
            }
            None => NativeMountDomain::from_initial(&builder, &initial, scope, active)
                .map_err(PhysicalRootError::mount)?,
        };
        drop(binding);
        let progress = RepositoryWorkspaceProgress::from_empty_root(
            builder,
            self.roots[slot].body_ledger.clone(),
            scope,
            active,
        )?;
        self.roots[slot].progress = Some(progress);
        self.compare_transcript(slot)?;
        self.roots[slot].pending_claim = None;
        self.roots[slot].initial = Some(initial);
        self.mount_domain = Some(domain);
        Ok(self)
    }
    pub(in crate::runtime) fn request_at(
        &self,
        reservation: &RepositoryWorkspaceReservation,
        index: usize,
        operation: RepositoryWorkspaceOperation,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<RepositoryWorkspaceRequest, PhysicalRootError> {
        self.check_scope(scope, active)?;
        let slot = self.root_slot(reservation)?;
        self.compare_transcript(slot)?;
        self.epoch()
            .request_at(reservation, index, operation)
            .map_err(PhysicalRootError::Protocol)
    }
    pub(in crate::runtime) fn request(
        &self,
        reservation: &RepositoryWorkspaceReservation,
        operation: RepositoryWorkspaceOperation,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<RepositoryWorkspaceRequest, PhysicalRootError> {
        let slot = self.root_slot(reservation)?;
        self.request_at(
            reservation,
            self.roots[slot]
                .progress
                .as_ref()
                .unwrap()
                .transcript()
                .records()
                .len(),
            operation,
            scope,
            active,
        )
    }
    fn publish(
        &mut self,
        slot: usize,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        let progress = self.roots[slot]
            .progress
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        if !self.source_dependencies.covers_epoch(self.epoch())
            || !self
                .source_dependencies
                .covers_transcript(progress.transcript())
        {
            return Err(PhysicalRootError::Reservation);
        }
        self.check_epoch_body_coverage(scope, active)?;
        self.check_transcript_body_coverage(progress.transcript(), scope, active)?;
        let index_bytes = self
            .epoch()
            .publish_body_index_scratch_bytes(progress.transcript())
            .map_err(PhysicalRootError::Protocol)?;
        let _history_index = (index_bytes != 0)
            .then(|| self.resources.reserve(index_bytes, 0, 0))
            .transpose()?;
        self.check_scope(scope, active)?;
        let live = || active() && scope.check().is_ok();
        let result = {
            // Forecast and construction compare one history at a time.
            let _working = self
                .comparison_workspace
                .loan_for(&self.resources, WorkspaceDecoders::InlinePair)?;
            let forecast = self.epoch.epoch.publish_body_covered_epoch_transition(
                progress.transcript(),
                progress.completion_scratch_bytes(),
                &live,
            );
            check(scope, active)?;
            let forecast = forecast.map_err(PhysicalRootError::Protocol)?;
            self.epoch.replace(&self.resources, forecast, |epoch| {
                epoch.publish_completed_while(progress.transcript().dupe(), &live)
            })
        };
        self.check_scope(scope, active)?;
        result
    }
    /// All native errors consume the entire command. Exact replay performs no
    /// IO, acquisition, transcript adoption or counter reset.
    pub(in crate::runtime) fn apply(
        self,
        request: RepositoryWorkspaceRequest,
        runtime: &tokio::runtime::Runtime,
        distdirs: &crate::runtime::ArchiveDistdirPolicy,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<Self, PhysicalRootError> {
        let sources = SourceLinkSet::empty(&self.resources, scope, active)?;
        self.apply_with_sources(request, sources, runtime, distdirs, scope, active, |_| {
            Ok(None)
        })
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn admit_projected_archive_request(
        epoch: &CreditedEpoch,
        resources: &Arc<RepositoryRootResources>,
        request: RepositoryWorkspaceRequest,
    ) -> Result<(resources::ResourceCredit, RepositoryWorkspaceRequest), PhysicalRootError> {
        if !epoch.credit.uses_retained_bank(resources) {
            return Err(PhysicalRootError::Reservation);
        }
        let quote = |request: &RepositoryWorkspaceRequest| {
            let bytes = request
                .body_covered_storage_partition()
                .and_then(|partition| partition.total_bytes())
                .map_err(PhysicalRootError::Protocol)?;
            add(bytes, std::mem::size_of::<RepositoryWorkspaceRequest>())
        };
        let mut credit = resources.reserve(
            quote(&request)?.checked_mul(2).ok_or(PhysicalRootError::Resource)?,
            0,
            0,
        )?;
        // Both request values retire before credit, including comparison errors.
        let request = request;
        let expected = epoch
            .epoch
            .request_at(request.reservation(), 0, request.operation().clone())
            .map_err(PhysicalRootError::Protocol)?;
        if request != expected {
            return Err(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
            ));
        }
        drop(request);
        archive::first_pinned_archive(&expected)?;
        if !epoch
            .epoch
            .transcripts()
            .is_some_and(|rows| rows.iter().any(|row| row.is_exact_next_request(&expected)))
        {
            return Err(PhysicalRootError::Reservation);
        }
        // The live epoch pays for the canonical Arc owners. Keep the request
        // and Archive operation paid while those handles borrow epoch custody.
        let shared = add(
            expected
                .reservation()
                .retained_storage_bytes()
                .map_err(PhysicalRootError::Protocol)?,
            expected
                .predecessor()
                .retained_metadata_bytes()
                .map_err(PhysicalRootError::Protocol)?,
        )?;
        let retained = quote(&expected)?
            .checked_sub(shared)
            .ok_or(PhysicalRootError::Resource)?;
        credit.shrink_retained_to(retained)?;
        #[cfg(test)]
        super::super::snapshot::retained_pressure_test::projected_request_retired(shared);
        Ok((credit, expected))
    }

    /// Install a first Archive and its complete sampled successor together.
    /// The pending slot owns no bootstrap mount before this operation. Terminal
    /// and Process admission for this backing are separate gates.
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime) fn apply_projected_first_archive(
        mut self,
        request: RepositoryWorkspaceRequest,
        sources: Arc<SourceLinkSet>,
        runtime: &tokio::runtime::Runtime,
        distdirs: &crate::runtime::ArchiveDistdirPolicy,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
        accepted_source: impl FnOnce(
            &RepositoryWorkspaceRequest,
        )
            -> Result<Option<AcceptedFinalBodySource>, PhysicalRootError>,
    ) -> Result<Self, PhysicalRootError> {
        #[cfg(all(test, feature = "native-probe-observer"))]
        let probe = crate::runtime::probe_observer::capture();
        #[cfg(all(test, feature = "native-probe-observer"))]
        let projection = probe.as_ref().and_then(|observer| {
            observer.workspace_progress_interval(
                crate::runtime::probe_observer::workspace_progress::Stage::ProjectedFirstArchive,
            )
        });
        self.check_scope(scope, active)?;
        archive::first_pinned_archive(&request)?;
        let slot = self.reservation_slot(request.reservation())?;
        let claim = self
            .pending_claim(request.reservation(), scope, active)?
            .cloned()
            .ok_or(PhysicalRootError::Reservation)?;
        if self.roots[slot].progress.is_some()
            || !claim.belongs_to(&self.resources)
            || !claim.matches_reservation(request.reservation())
            || !sources.dependencies().covers_state(request.predecessor())
        {
            return Err(PhysicalRootError::Reservation);
        }
        let (request_credit, expected) =
            Self::admit_projected_archive_request(&self.epoch, &self.resources, request)?;
        let domain = self
            .mount_domain
            .as_deref()
            .ok_or(PhysicalRootError::Reservation)?;
        domain
            .check_root(expected.reservation(), &self.resources, scope, active)
            .map_err(PhysicalRootError::mount)?;
        self.source_dependencies = self
            .source_dependencies
            .merge(sources.dependencies().owners(), &self.resources)?;
        let retirement = self.retirement_observer();
        let physical = self.comparison_workspace.physical_phase(&self.resources)?;
        let reused = if let Some((lower, producer)) = self.archive_lower.take() {
            let (lower, overlay) =
                lower.reuse(&expected, runtime, distdirs, scope, &self.launcher, active)?;
            overlay.map(|overlay| (lower, overlay, producer))
        } else {
            None
        };
        let (lower, overlay, producer) = match reused {
            Some(pair) => pair,
            None => {
                let (lower, overlay) = SealedArchiveLower::initialize(
                    &expected,
                    domain,
                    scope,
                    &self.resources,
                    retirement,
                    &self.launcher,
                    runtime,
                    distdirs,
                    active,
                )?;
                (lower, overlay, self.roots[slot].reservation.clone())
            }
        };
        let (builder, outcome) = overlay.bind_root(claim, scope, active)?;
        physical.finish()?;
        let published;
        let ledger;
        let mut comparison = if producer == self.roots[slot].reservation {
            let archive = archive::first_pinned_archive(&expected)?;
            published = accepted_source(&expected)?;
            published
                .as_ref()
                .map(|source| {
                    source.compare_projected_with(
                        expected.reservation(),
                        archive,
                        outcome.sha256,
                        &mut self.accepted_body_comparison_bytes,
                    )
                })
                .transpose()?
        } else {
            let state = self
                .epoch
                .epoch
                .transcripts()
                .and_then(|transcripts| {
                    transcripts.iter().find_map(|transcript| {
                        if transcript.reservation() != &producer {
                            return None;
                        }
                        let first = transcript.records().first()?;
                        (first.result()
                            == &slug_bzlmod_v2::RepositoryWorkspaceResult::Archive(outcome.sha256))
                            .then(|| first.next())
                    })
                })
                .ok_or(PhysicalRootError::Reservation)?;
            ledger = self
                .workspace_body_ledger(&producer, scope, active)?
                .clone();
            Some(super::body_coverage::AcceptedBodyComparison::projected(
                state,
                &ledger,
                &mut self.accepted_body_comparison_bytes,
                &self.resources,
                scope,
                active,
            )?)
        };
        let progress = RepositoryWorkspaceProgress::complete_first_projection(
            builder,
            self.roots[slot].body_ledger.clone(),
            expected,
            outcome,
            sources,
            comparison.as_mut(),
            scope,
            active,
            &mut self.comparison_workspace,
        )?;
        // Completion owns the exact request inside its credited transcript.
        drop(request_credit);
        self.roots[slot].progress = Some(progress);
        self.publish(slot, scope, active).map_err(|error| {
            error.at_workspace_allocation(scope, WorkspaceAllocationPhase::WorkspacePublication)
        })?;
        self.roots[slot].pending_claim = None;
        self.archive_lower = Some((lower, producer));
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(projection) = projection {
            projection.finish();
        }
        Ok(self)
    }

    fn admit_trusted_request(
        &mut self,
        incoming: CreditedIncomingWorkspaceRequest,
        expected_owned_bytes: usize,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<CreditedIncomingWorkspaceRequest, PhysicalRootError> {
        let expected_bytes = add(
            expected_owned_bytes,
            std::mem::size_of::<RepositoryWorkspaceRequest>(),
        )?;
        if incoming._credit.bytes.charged_bytes() == expected_bytes
            && self
                .epoch()
                .validate_borrowed_next_request(&incoming.request)
                .map_err(PhysicalRootError::Protocol)?
        {
            // The epoch admitted this operation on its exact current state.
            // The existing request credit moves with the operation into progress.
            self.check_scope(scope, active)?;
            return Ok(incoming);
        }

        // Independent or replayed requests need the canonical predecessor and
        // exact comparison of their payload and read views.
        let expected_credit = self
            .resources
            .reserve(expected_bytes, 0, 0)
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::ExpectedRequest)
            })?;
        let expected = self
            .epoch()
            .request_at(
                incoming.request.reservation(),
                incoming.request.index(),
                incoming.request.operation().clone(),
            )
            .map_err(PhysicalRootError::Protocol)?;
        incoming.compare_and_retire(
            &expected,
            &self.resources,
            scope,
            active,
            &mut self.comparison_workspace,
        )?;
        Ok(CreditedIncomingWorkspaceRequest {
            request: expected,
            _credit: expected_credit,
        })
    }

    pub(in crate::runtime) fn apply_with_sources(
        mut self,
        request: RepositoryWorkspaceRequest,
        sources: Arc<SourceLinkSet>,
        runtime: &tokio::runtime::Runtime,
        distdirs: &crate::runtime::ArchiveDistdirPolicy,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
        accepted_source: impl FnOnce(
            &RepositoryWorkspaceRequest,
        )
            -> Result<Option<AcceptedFinalBodySource>, PhysicalRootError>,
    ) -> Result<Self, PhysicalRootError> {
        self.check_scope(scope, active)?;
        let mut bodies = self
            .request_body_candidates(&request, scope, active)
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::RequestBodies)
            })?;
        let partition = request
            .body_covered_storage_partition()
            .map_err(PhysicalRootError::Protocol)?;
        let bytes = if self.source_dependencies.covers_request(&request) {
            partition.owned_bytes()
        } else {
            partition
                .total_bytes()
                .map_err(PhysicalRootError::Protocol)?
        };
        // Guards precede native canonicalization and the comparison memo's
        // foreign Arc clones. Raw semantic owners retire before these guards.
        let incoming_credit = self
            .resources
            .reserve(
                add(bytes, std::mem::size_of::<RepositoryWorkspaceRequest>())?,
                0,
                0,
            )
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::IncomingRequest)
            })?;
        let incoming = CreditedIncomingWorkspaceRequest {
            request: sources
                .canonicalize_request(request, scope, active)
                .map_err(|error| {
                    error.at_workspace_allocation(scope, WorkspaceAllocationPhase::IncomingRequest)
                })?,
            _credit: incoming_credit,
        };
        incoming
            .request
            .try_visit_body_allocations(&mut |body| bodies.retain(body, active).map(|_| ()))
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::RequestBodies)
            })?;
        let admitted = self.admit_trusted_request(
            incoming,
            partition.owned_bytes(),
            scope,
            active,
        )?;
        let request = admitted.request;
        if !sources.dependencies().covers_state(request.predecessor()) {
            return Err(PhysicalRootError::Reservation);
        }
        let slot = self.root_slot(request.reservation())?;
        self.compare_transcript(slot)?;
        let Some(request) = self.roots[slot]
            .progress
            .as_ref()
            .unwrap()
            .transcript()
            .bind_next_request(request)
            .map_err(PhysicalRootError::Protocol)?
        else {
            return Ok(self);
        };
        self.source_dependencies = self
            .source_dependencies
            .merge(sources.dependencies().owners(), &self.resources)?;
        let mut progress = self.roots[slot].progress.take().unwrap();
        progress.admit_link_sources(sources).map_err(|error| {
            error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SourceLinks)
        })?;
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if writes_filesystem(request.operation())
            && let Some(growth) = progress.builder.archive_growth_for(request.operation())?
        {
            let domain = self
                .mount_domain
                .as_deref()
                .ok_or(PhysicalRootError::Reservation)?;
            let retirement = self.retirement_observer();
            let physical = self.comparison_workspace.physical_phase(&self.resources)?;
            runtime.block_on(grow_bound_archive(
                &mut progress.builder,
                growth,
                domain,
                retirement,
                &self.launcher,
                scope,
                active,
            ))?;
            physical.finish()?;
        }
        let initial = &self.roots[slot];
        let builder = progress.builder();
        let prior = progress.transcript().current();
        let accepted = accepted_source(&request)?.or_else(|| {
            let RepositoryWorkspaceOperation::Archive(archive) = request.operation() else {
                return None;
            };
            self.source_dependencies
                .owners()
                .iter()
                .filter_map(|data| data.root())
                .find_map(|root| {
                    root.pinned_archive_body_source(
                        request.reservation(),
                        &self.resources,
                        scope,
                        archive,
                    )
                })
        });
        let needs_emissions = matches!(request.operation(), RepositoryWorkspaceOperation::Archive(archive) if archive.expected_sha256().is_some())
            && accepted
                .as_ref()
                .is_some_and(|source| source.has_archive_emissions());
        let origin = if initial.lease.is_none()
            && builder.mode == RepositoryWorkspaceMode::Archive
            && request.index() == progress.transcript().records().len()
            && Arc::ptr_eq(request.predecessor(), prior)
            && (needs_emissions
                || prior.entries().iter().any(|entry| {
                    matches!(entry.node(), RepositoryWorkspaceNode::File(body)
                    if !body.is_empty() && body.raw_arc().is_none())
                }))
            && match &builder.mount {
                RepositoryMount::Tmpfs => initial
                    .initial
                    .as_ref()
                    .is_some_and(|mount| mount.check_binding(builder, scope, active).is_ok()),
                #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
                RepositoryMount::ArchiveOverlay(mount) => {
                    initial.initial.is_none()
                        && self.mount_domain.as_deref().is_some_and(|domain| {
                            mount
                                .check_archive_write_binding(builder, domain, scope, active)
                                .is_ok()
                        })
                }
                #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
                RepositoryMount::TransitioningArchiveOverlay { .. }
                | RepositoryMount::SealedArchiveOverlay { .. } => false,
            } {
            Some(ArchiveWriteOrigin {
                root: builder.identity,
                backing: builder.backing.clone(),
                predecessor: prior.clone(),
                index: request.index(),
            })
        } else {
            None
        };
        let mut comparison = accepted
            .as_ref()
            .map(|source| {
                source.compare_with(
                    request.reservation(),
                    &mut self.accepted_body_comparison_bytes,
                )
            })
            .transpose()?;
        let progress = if matches!(
            request.operation(),
            RepositoryWorkspaceOperation::Archive(_)
        ) {
            progress.apply_archive_with_candidates(
                request,
                bodies,
                runtime,
                distdirs,
                scope,
                active,
                origin,
                comparison.as_mut(),
                Some(&mut self.comparison_workspace),
            )?
        } else {
            progress.apply_with_candidates(
                request,
                bodies,
                scope,
                active,
                origin,
                comparison.as_mut(),
                Some(&mut self.comparison_workspace),
            )?
        };
        drop(accepted);
        // Progress owns the completed transcript and its retained credit.
        drop(admitted._credit);
        if let Some(lease) = self.roots[slot].lease.take() {
            self.roots[slot].lease = Some(
                lease
                    .advance_trusted(&progress, scope, active)
                    .map_err(PhysicalRootError::mount)?,
            );
        }
        self.roots[slot].progress = Some(progress);
        self.publish(slot, scope, active).map_err(|error| {
            error.at_workspace_allocation(scope, WorkspaceAllocationPhase::WorkspacePublication)
        })?;
        Ok(self)
    }
    /// No externally supplied epoch can mint this capability. Moving the whole
    /// command prevents another root from spending its Process-domain history
    /// budget while setup or a child is in flight.
    pub(in crate::runtime::repository_physical_root) fn admit_first_execute(
        self,
        request: RepositoryWorkspaceRequest,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<NativeProcessAdmission, PhysicalRootError> {
        let mut any = false;
        request.visit_read_views(&mut |_| any = true);
        if any {
            return Err(PhysicalRootError::Reservation);
        }
        self.admit_native_execute(request, RepositoryWorkspaceMode::Archive, scope, active)
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn admit_execute(
        self,
        request: RepositoryWorkspaceRequest,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<super::super::mount_lease::launch::ExecuteDecision, PhysicalRootError> {
        self.check_scope(scope, active)?;
        if let RepositoryWorkspaceOperation::Execute(execute) = request.operation() {
            if !execute.read_views().views().is_empty() {
                return Err(PhysicalRootError::Reservation);
            }
        }
        let slot = self.root_slot(request.reservation())?;
        self.compare_transcript(slot)?;
        let progress = self.roots[slot].progress.as_ref().unwrap();
        if progress
            .transcript()
            .replay(&request)
            .map_err(PhysicalRootError::Protocol)?
            .is_some()
        {
            return Ok(super::super::mount_lease::launch::ExecuteDecision::Replay(
                self,
            ));
        }
        let mode = progress.builder.mode;
        let admission = self.admit_native_execute(request, mode, scope, active)?;
        Ok(super::super::mount_lease::launch::ExecuteDecision::Launch(
            super::super::mount_lease::launch::ExecuteLaunch::new(admission, active)?,
        ))
    }
    fn admit_native_execute(
        mut self,
        request: RepositoryWorkspaceRequest,
        mode: RepositoryWorkspaceMode,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<NativeProcessAdmission, PhysicalRootError> {
        self.check_scope(scope, active)?;
        let bodies = self.request_body_candidates(&request, scope, active)?;
        let covered = CoveredWorkspaceRequest::from_canonical_with_bodies(
            request,
            self.source_dependencies.clone(),
            &self.resources,
            bodies,
            scope,
            active,
        )?;
        self.admit_native_covered(covered, mode, scope, active)
    }
    fn admit_native_covered(
        mut self,
        covered: Arc<CoveredWorkspaceRequest>,
        mode: RepositoryWorkspaceMode,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<NativeProcessAdmission, PhysicalRootError> {
        let request = covered.request();
        self.check_scope(scope, active)?;
        let slot = self.root_slot(request.reservation())?;
        self.compare_transcript(slot)?;
        if let Some(bodies) = covered.body_candidates() {
            bodies.ledger().check_request_origin(
                &self.resources,
                scope,
                request.reservation(),
                active,
            )?;
            request.try_visit_body_allocations(&mut |body| {
                bodies
                    .lookup(body, active)?
                    .ok_or(PhysicalRootError::Reservation)?;
                Ok::<(), PhysicalRootError>(())
            })?;
        }
        let root = self.roots[slot].progress.as_ref().unwrap();
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let layered = matches!(root.builder.mount, RepositoryMount::ArchiveOverlay(_));
        #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
        let layered = false;
        if root.builder.mode != mode
            || root.transcript().current().mode() != mode
            || match mode {
                RepositoryWorkspaceMode::Archive => {
                    self.roots[slot].initial.is_some() == layered
                        || self.roots[slot].lease.is_some()
                }
                RepositoryWorkspaceMode::Process => {
                    self.roots[slot].lease.is_none() || self.roots[slot].initial.is_some()
                }
            }
            || request.index() != root.transcript().records().len()
            || !matches!(
                request.operation(),
                RepositoryWorkspaceOperation::Execute(_)
            )
        {
            return Err(PhysicalRootError::Mode);
        }
        if !self.source_dependencies.covers_request(&request) {
            return Err(PhysicalRootError::Reservation);
        }
        let credit = Self::admit_execute_request_comparison(self.epoch(), &self.resources, &covered)?;
        let _scratch = self.resources.reserve(IO_SCRATCH, 3, 0)?;
        root.builder.check_writable_backing()?;
        let io = RootIo::new(
            &root.builder.file,
            io_limits(RepositoryWorkspaceMode::Process, &root.builder.reservation),
        )?;
        seal::verify(&io, root.transcript().current(), scope, active)?;
        root.builder.check_writable_backing()?;
        check(scope, active)?;
        let selected = self.roots[slot].progress.take().unwrap();
        let initial = self.roots[slot].initial.take();
        let lease = self.roots[slot].lease.take();
        Ok(NativeProcessAdmission {
            selected,
            initial,
            lease,
            request: covered,
            slot,
            command: self,
            quota_confirmed: mode == RepositoryWorkspaceMode::Process,
            _credit: credit,
        })
    }
    /// Preserve the original comparison peak, then keep only the admission
    /// control. The original covered request already owns its allocation credit.
    fn admit_execute_request_comparison(
        epoch: &RepositoryWorkspaceEpoch,
        resources: &Arc<RepositoryRootResources>,
        covered: &CoveredWorkspaceRequest,
    ) -> Result<ResourceCredit, PhysicalRootError> {
        let request = covered.request();
        let control = std::mem::size_of::<NativeProcessAdmission>();
        let mut credit = resources.reserve(
            add(arc_bytes::<RepositoryWorkspaceRequest>()?, add(control, covered.owned_bytes())?)?,
            0,
            0,
        )?;
        let expected = epoch
            .request_at(request.reservation(), request.index(), request.operation().clone())
            .map_err(PhysicalRootError::Protocol)?;
        if expected != *request {
            return Err(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
            ));
        }
        drop(expected);
        credit.shrink_retained_to(control)?;
        Ok(credit)
    }

    /// A metadata-only success or matching final tree cannot adopt a root.
    #[cfg(test)]
    pub(in crate::runtime) fn seal_for_materialization(
        self,
        request: Arc<slug_bzlmod_v2::RepositoryMaterializationRequest>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(Self, super::super::SealedWorkspaceMaterialization), PhysicalRootError> {
        self.admit_materialization_seal(request, scope, active, 0)?
            .seal(scope, active)
    }

    /// Match the exact selected history while the command still owns mutation authority.
    #[cfg(any(test, all(target_arch = "x86_64", target_pointer_width = "64")))]
    fn admit_materialization_seal(
        self,
        request: Arc<slug_bzlmod_v2::RepositoryMaterializationRequest>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        envelope_bytes: usize,
    ) -> Result<MaterializationSealAdmission, PhysicalRootError> {
        self.check_scope(scope, active)?;
        let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(expected) =
            &request.kind
        else {
            return Err(PhysicalRootError::Reservation);
        };
        let reservation = expected.reservation();
        if &request.id.workspace != reservation.workspace()
            || &request.id.canonical_repo != reservation.repository()
        {
            return Err(PhysicalRootError::Reservation);
        }
        let slot = self.root_slot(reservation)?;
        self.compare_transcript(slot)?;
        let progress = self.roots[slot]
            .progress
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        let shared_transcript = progress.shared_transcript_owned_bytes(expected.transcript())?;
        let bodies = self.materialization_body_candidates(&request, scope, active)?;
        let storage = request
            .general_workspace_body_covered_storage_partition()
            .map_err(PhysicalRootError::Protocol)?;
        // Allocation coverage accounts for storage only. Compare the exact history below.
        let bytes = if self
            .source_dependencies
            .covers_transcript_state_allocations(expected.transcript())
        {
            storage.owned_bytes()
        } else {
            storage.total_bytes().map_err(PhysicalRootError::Protocol)?
        };
        let bytes = bytes
            .checked_sub(shared_transcript.unwrap_or(0))
            .ok_or(PhysicalRootError::Reservation)?;
        let credit = self.resources.reserve(add(bytes, envelope_bytes)?, 0, 0)?;
        let mut admission = MaterializationSealAdmission {
            request,
            command: self,
            bodies,
            slot,
            shared_transcript,
            credit,
        };
        if shared_transcript.is_none() {
            let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(expected) =
                &admission.request.kind
            else {
                unreachable!()
            };
            let progress = admission.command.roots[slot]
                .progress
                .as_ref()
                .ok_or(PhysicalRootError::Reservation)?;
            if !ViewComparison::with_command_workspace(
                &admission.command.resources,
                scope,
                active,
                &mut admission.command.comparison_workspace,
            )?
            .transcript_equal(expected.transcript(), progress.transcript())?
            {
                return Err(PhysicalRootError::Protocol(
                    slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
                ));
            }
        }
        check(scope, active)?;
        Ok(admission)
    }
    pub(in crate::runtime) fn seal_root(
        mut self,
        reservation: &RepositoryWorkspaceReservation,
        consumed: usize,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(Self, Arc<RepositoryPhysicalRoot>), PhysicalRootError> {
        self.check_scope(scope, active)?;
        let slot = self.root_slot(reservation)?;
        self.compare_transcript(slot)?;
        drop(self.roots[slot].initial.take());
        drop(self.roots[slot].lease.take());
        let root = self.roots[slot]
            .progress
            .take()
            .unwrap()
            .seal(consumed, scope, active)?;
        Ok((self, root))
    }
}

#[cfg(all(
    test,
    feature = "native-probe-observer",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "repository_workspace_backing_inventory.rs"]
mod backing_inventory;
/// Own the request and the command whose exact transcript admitted it. Native
/// finalization may change the backing and mount lease while these rows are held.
#[cfg(any(test, all(target_arch = "x86_64", target_pointer_width = "64")))]
struct MaterializationSealAdmission {
    request: Arc<slug_bzlmod_v2::RepositoryMaterializationRequest>,
    command: RepositoryWorkspaceCommand,
    bodies: NativeBodyCandidates,
    slot: usize,
    shared_transcript: Option<usize>,
    // Retire the incoming allocation guard after the request and its body owners.
    credit: ResourceCredit,
}

#[cfg(any(test, all(target_arch = "x86_64", target_pointer_width = "64")))]
impl MaterializationSealAdmission {
    fn seal(
        mut self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<
        (
            RepositoryWorkspaceCommand,
            super::super::SealedWorkspaceMaterialization,
        ),
        PhysicalRootError,
    > {
        self.command.check_scope(scope, active)?;
        let command = &mut self.command;
        let slot = self.slot;
        let progress = command.roots[slot]
            .progress
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        let resources = progress.builder.resources.clone();
        let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(expected) =
            &self.request.kind
        else {
            unreachable!()
        };
        struct CreditedRequest {
            request: Arc<slug_bzlmod_v2::RepositoryMaterializationRequest>,
            progress: Option<RepositoryWorkspaceProgress>,
            bodies: NativeBodyCandidates,
            credit: ResourceCredit,
        }
        struct GuardedRequest {
            request: Arc<slug_bzlmod_v2::RepositoryMaterializationRequest>,
            progress: RepositoryWorkspaceProgress,
            final_state_storage: Option<seal::FinalizedStateStorage>,
            _bodies: NativeBodyCandidates,
            history: Arc<NativeWorkspaceHistoryGuard>,
            _progress_credit: Option<slug_workspace_v2::ImageDescriptorReservation>,
        }
        if !command
            .source_dependencies
            .covers_transcript(progress.transcript())
        {
            return Err(PhysicalRootError::Reservation);
        }
        command.check_transcript_body_coverage(progress.transcript(), scope, active)?;
        // The existing inclusion proof applies to this exact registered
        // ledger. Prove the other direction by cardinality before admitting
        // the separately charged synthetic boundary body.
        let ledger = self.bodies.ledger();
        let covered_body_controls = if self.shared_transcript.is_some()
            && Arc::ptr_eq(ledger, &command.roots[slot].body_ledger)
        {
            ledger
                .history_body_controls(
                    progress.transcript().retention().body_allocation_count(),
                    active,
                )?
                .unwrap_or(0)
        } else {
            0
        };
        let history_control = add(
            arc_bytes::<NativeWorkspaceHistoryGuard>()?,
            std::mem::size_of::<super::super::SealedWorkspaceMaterialization>(),
        )?;
        let (request, bodies, credit, exact_retained) = if let Some(history_bytes) =
            self.shared_transcript
        {
            if progress.shared_transcript_owned_bytes(expected.transcript())? != Some(history_bytes)
            {
                return Err(PhysicalRootError::Reservation);
            }
            // Retain the existing exact request. The progress owner already
            // covers its history, and the incoming credit covers the remainder.
            self.credit.grow_bytes(history_control)?;
            let retained = add(self.credit.bytes.charged_bytes(), history_bytes)?;
            (self.request, self.bodies, self.credit, Some(retained))
        } else {
            // A foreign but equal request needs separately admitted
            // construction and full replacement credit.
            check(scope, active)?;
            let terminal_copy = if Arc::ptr_eq(
                expected.transcript().current(),
                progress.transcript().current(),
            ) {
                0
            } else {
                expected
                    .terminal_state_copy_storage_bytes()
                    .map_err(PhysicalRootError::Protocol)?
            };
            let canonical_bytes = add(
                progress
                    .transcript()
                    .realization_body_covered_storage_partition()
                    .map_err(PhysicalRootError::Protocol)?
                    .owned_bytes(),
                add(
                    terminal_copy,
                    add(
                        self.request
                            .repo_spec
                            .workspace_retained_storage_bytes()
                            .map_err(PhysicalRootError::Protocol)?,
                        add(
                            arc_bytes::<slug_bzlmod_v2::RepositoryMaterializationRequest>()?,
                            arc_bytes::<NativeWorkspaceHistoryGuard>()?,
                        )?,
                    )?,
                )?,
            )?;
            let _construction = resources.reserve(canonical_bytes, 0, 0)?;
            // Complete structural equality still controls rehoming, including
            // the pure fallback that reads distinct packed allocations.
            let canonical = {
                let _working = command
                    .comparison_workspace
                    .loan_for(&resources, WorkspaceDecoders::InlinePair)?;
                expected
                    .canonicalized_for(progress.transcript())
                    .map_err(PhysicalRootError::Protocol)?
            };
            let request = Arc::new(slug_bzlmod_v2::RepositoryMaterializationRequest {
                id: self.request.id.clone(),
                repo_spec: self.request.repo_spec.clone(),
                kind: slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(canonical),
            });
            let owned = request
                .general_workspace_body_covered_storage_partition()
                .map_err(PhysicalRootError::Protocol)?
                .owned_bytes();
            let credit = resources.reserve(add(owned, history_control)?, 0, 0)?;
            let bodies = command.materialization_body_candidates(&request, scope, active)?;
            drop(self.request);
            drop(self.bodies);
            drop(self.credit);
            (request, bodies, credit, None)
        };
        let mut retained = CreditedRequest {
            request,
            progress: None,
            bodies,
            credit,
        };
        if let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(realization) =
            &retained.request.kind
            && let Some(entry) = realization.created_repo_boundary()
        {
            let RepositoryWorkspaceNode::File(body) = entry.node() else {
                return Err(PhysicalRootError::Reservation);
            };
            let ledger = retained.bodies.ledger().clone();
            ledger.commit_canonical(&mut retained.bodies, |visit| visit(body), active)?;
        }
        let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(expected) =
            &retained.request.kind
        else {
            unreachable!()
        };
        drop(command.roots[slot].initial.take());
        drop(command.roots[slot].lease.take());
        let dependencies = command
            .source_dependencies
            .for_transcript(expected.transcript(), &command.resources)
            .map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::FinalizationDependencies,
                )
            })?;
        if exact_retained.is_some() {
            // Keep the writer's charge behind the borrowed request on all
            // refusal paths until the request has taken over that charge.
            command.roots[slot]
                .progress
                .as_mut()
                .ok_or(PhysicalRootError::Reservation)?
                .transfer_transcript_bytes(&mut retained.credit)?;
        }
        retained.progress = command.roots[slot].progress.take();
        let (final_state_storage, progress_credit) = if let Some(bytes) = exact_retained {
            // Split the shared cells before verification. Keep them charged
            // under the request while the root's independent coverage is armed.
            let storage = seal::FinalizedStateStorage::from_history(expected, &mut retained.credit)?;
            let shared = storage
                .as_ref()
                .map_or(0, seal::FinalizedStateStorage::shared_bytes);
            let history_bytes = bytes
                .checked_sub(shared)
                .ok_or(PhysicalRootError::Reservation)?;
            // The copied progress header remains live through the consuming seal.
            let progress_bytes = retained
                .credit
                .bytes
                .charged_bytes()
                .checked_sub(history_bytes)
                .ok_or(PhysicalRootError::Reservation)?;
            let credit = retained
                .credit
                .bytes
                .try_split_off(progress_bytes)
                .map_err(|_| PhysicalRootError::Resource)?;
            (storage, Some(credit))
        } else {
            (None, None)
        };
        if covered_body_controls != 0 {
            // This credit now owns the transferred canonical history, and the
            // ledger still independently pays each proved allocation in full.
            let live = retained
                .credit
                .bytes
                .charged_bytes()
                .checked_sub(covered_body_controls)
                .ok_or(PhysicalRootError::Reservation)?;
            retained.credit.shrink_retained_to(live)?;
        }
        let progress = retained
            .progress
            .take()
            .ok_or(PhysicalRootError::Reservation)?;
        let ledger = retained.bodies.ledger().clone();
        let history = NativeWorkspaceHistoryGuard::new_with_bodies(
            dependencies,
            ledger,
            final_state_storage.clone(),
            covered_body_controls,
            retained.credit,
        );
        let retained = GuardedRequest {
            request: retained.request,
            progress,
            final_state_storage,
            _bodies: retained.bodies,
            history,
            _progress_credit: progress_credit,
        };
        let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(expected) =
            &retained.request.kind
        else {
            unreachable!()
        };
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if exact_retained.is_some() {
            command.share_pending_epoch_history(slot, expected.transcript(), &retained.history)?;
        }
        let root = if exact_retained.is_some() {
            retained.progress.seal_shared_realization(
                expected,
                retained.final_state_storage,
                scope,
                active,
                &mut command.comparison_workspace,
            )?
        } else {
            retained.progress.seal_realization(
                expected,
                scope,
                active,
                Some(&mut command.comparison_workspace),
            )?
        };
        let sealed = super::super::SealedWorkspaceMaterialization::from_command(
            retained.request,
            root,
            retained.history,
        );
        Ok((self.command, sealed))
    }
}

#[path = "repository_workspace_body_admission.rs"]
mod body_admission;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_workspace_finalize.rs"]
pub(in crate::runtime::repository_physical_root) mod finalize;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_workspace_process_views.rs"]
pub(in crate::runtime::repository_physical_root) mod selected;

pub(in crate::runtime::repository_physical_root) struct NativeProcessAdmission {
    selected: RepositoryWorkspaceProgress,
    initial: Option<InitialRepositoryMount>,
    lease: Option<RepositoryMountLease>,
    request: Arc<CoveredWorkspaceRequest>,
    slot: usize,
    command: RepositoryWorkspaceCommand,
    quota_confirmed: bool,
    _credit: resources::ResourceCredit,
}
impl NativeProcessAdmission {
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn builder_mut(
        &mut self,
    ) -> &mut RepositoryPhysicalRootBuilder {
        &mut self.selected.builder
    }
    #[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn process_probe(
        &self,
    ) -> Option<RepositoryWorkspaceProcessProbe> {
        self.command.process_probe()
    }
    pub(in crate::runtime::repository_physical_root) fn retirement_observer(
        &self,
    ) -> RepositoryWorkspaceRetirementObserver {
        self.command.retirement_observer()
    }
    pub(in crate::runtime::repository_physical_root) fn begin_rolling(
        &mut self,
        active: &dyn Fn() -> bool,
    ) -> Result<super::super::mount_lease::RepositoryMountAttempt, PhysicalRootError> {
        if !self.quota_confirmed || self.initial.is_some() {
            return Err(PhysicalRootError::Mode);
        }
        self.lease
            .take()
            .ok_or(PhysicalRootError::Mode)?
            .begin_covered(
                &self.selected.builder,
                self.request.clone(),
                &self.command.scope,
                active,
            )
            .map_err(PhysicalRootError::mount)
    }
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn finish_reaped(
        mut self,
        pending: super::super::mount_lease::PendingMountLease,
        capture: super::super::process_owner::ReapedCapture,
    ) -> Result<RepositoryWorkspaceCommand, PhysicalRootError> {
        if !self.quota_confirmed || self.initial.is_some() || self.lease.is_some() {
            return Err(PhysicalRootError::Mode);
        }
        let scope = self.command.scope.clone();
        check(&scope, &|| true)?;
        capture
            .binding()
            .verify(&self.request, self.selected.builder.identity)?;
        let (result, reap_binding, output_credit) = capture.into_result()?;
        let progress = self.selected.complete_snapshot_covered(
            self.request.clone(),
            RepositoryWorkspaceResult::Execute(result),
            &scope,
            &|| true,
            &mut self.command.comparison_workspace,
        )?;
        // The accepted record now owns both streams and their retained debit.
        drop(output_credit);
        let lease = pending
            .accept(
                super::super::mount_lease::QuiescedMountCompletion::from_reaped_record(
                    &progress,
                    &reap_binding,
                )?,
                &scope,
                &|| true,
            )
            .map_err(PhysicalRootError::mount)?;
        self.command.roots[self.slot].progress = Some(progress);
        self.command.roots[self.slot].lease = Some(lease);
        self.command.publish(self.slot, &scope, &|| true)?;
        Ok(self.command)
    }
    pub(in crate::runtime::repository_physical_root) fn builder(
        &self,
    ) -> &RepositoryPhysicalRootBuilder {
        &self.selected.builder
    }
    pub(in crate::runtime::repository_physical_root) fn request(
        &self,
    ) -> &RepositoryWorkspaceRequest {
        self.request.request()
    }
    pub(in crate::runtime::repository_physical_root) fn request_owner(
        &self,
    ) -> Arc<RepositoryWorkspaceRequest> {
        self.request.request_owner()
    }
    pub(in crate::runtime::repository_physical_root) fn covered_request_owner(
        &self,
    ) -> Arc<CoveredWorkspaceRequest> {
        self.request.clone()
    }
    pub(in crate::runtime::repository_physical_root) fn request_cover(
        &self,
    ) -> Arc<CoveredWorkspaceRequest> {
        self.request.clone()
    }
    pub(in crate::runtime::repository_physical_root) fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.command.scope
    }
    pub(in crate::runtime::repository_physical_root) fn take_initial_seed(
        &mut self,
    ) -> Result<InitialRepositoryMount, PhysicalRootError> {
        self.initial.take().ok_or(PhysicalRootError::Mode)
    }
    pub(in crate::runtime::repository_physical_root) fn commit_process_in_place(
        &mut self,
        proof: &VerifiedProcessQuota,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        self.command.check_scope(&self.command.scope, active)?;
        if self.quota_confirmed {
            return Err(PhysicalRootError::Mode);
        }
        proof.commit(
            &mut self.selected.builder,
            &self.request,
            &self.command.scope,
            active,
        )?;
        self.quota_confirmed = true;
        Ok(())
    }
    /// Called by the owning lifecycle only after its setup/child boundary is
    /// settled. This is quota readiness, never an execution/quiescence receipt.
    pub(in crate::runtime::repository_physical_root) fn into_pending_first_execute(
        self,
    ) -> Result<PendingFirstExecute, PhysicalRootError> {
        if !self.quota_confirmed {
            return Err(PhysicalRootError::Mode);
        }
        Ok(PendingFirstExecute { admission: self })
    }
}
pub(in crate::runtime::repository_physical_root) struct PendingFirstExecute {
    admission: NativeProcessAdmission,
}
impl PendingFirstExecute {
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn finish_reaped(
        self,
        pending: super::super::mount_lease::PendingMountLease,
        capture: super::super::process_owner::ReapedCapture,
    ) -> Result<RepositoryWorkspaceCommand, PhysicalRootError> {
        self.admission.finish_reaped(pending, capture)
    }
    pub(in crate::runtime::repository_physical_root) fn builder(
        &self,
    ) -> &RepositoryPhysicalRootBuilder {
        self.admission.builder()
    }
    pub(in crate::runtime::repository_physical_root) fn request(
        &self,
    ) -> &RepositoryWorkspaceRequest {
        self.admission.request()
    }
}

#[cfg(test)]
#[path = "repository_workspace_command/tests.rs"]
mod tests;

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_workspace_source.rs"]
mod source;
