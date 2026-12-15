//! Borrowed observation custody, minted only from the actual sealed owner.
use std::cell::Cell;
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_workspace_v2::ImageDescriptorReservation;

use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::runtime) enum PhysicalObservationPhase {
    Authority,
    Custody,
    Preflight,
    Read,
    Recheck,
    Selection,
}

#[derive(Debug)]
pub(in crate::runtime) struct PhysicalObservationError {
    pub(in crate::runtime) phase: PhysicalObservationPhase,
    pub(in crate::runtime) error: PhysicalRootError,
}

impl PhysicalObservationError {
    pub(in crate::runtime) fn at(
        phase: PhysicalObservationPhase,
    ) -> impl FnOnce(PhysicalRootError) -> Self {
        move |error| Self { phase, error }
    }
}

/// Idle byte-only reduction coverage. The caller retains this owner through
/// reduction and only lends it after the input vector has actually retired.
#[derive(Debug)]
pub(in crate::runtime) struct ObservationReductionCredit {
    extra: Option<ResourceCredit>,
    retired_input: Option<ImageDescriptorReservation>,
}

impl ObservationReductionCredit {
    pub(in crate::runtime) fn new(
        extra: Option<ResourceCredit>,
        retired_input: Option<ImageDescriptorReservation>,
    ) -> Self {
        Self {
            extra,
            retired_input,
        }
    }

    pub(super) fn same_bank_bytes(&self, resources: &RepositoryRootResources) -> usize {
        let extra = self.extra.as_ref().map_or(0, |credit| {
            if credit.covers_retained_only(resources, 0) {
                credit.bytes.charged_bytes()
            } else {
                0
            }
        });
        let retired = self.retired_input.as_ref().map_or(0, |credit| {
            if credit.same_budget(resources.retained_descriptor_budget()) {
                credit.charged_bytes()
            } else {
                0
            }
        });
        extra.saturating_add(retired)
    }

    fn borrow_phase(
        &mut self,
        resources: &Arc<RepositoryRootResources>,
        bytes: usize,
    ) -> Result<ObservationPhaseBytes<'_>, PhysicalRootError> {
        let missing = bytes.saturating_sub(self.same_bank_bytes(resources));
        let shortfall = if missing == 0 {
            None
        } else {
            Some(resources.reserve(missing, 0, 0)?)
        };
        Ok(ObservationPhaseBytes {
            _shortfall: shortfall,
            _lender: Some(self),
        })
    }
}

/// Retires supplemental coverage before making the idle debit available to
/// another phase. The exclusive borrow cannot cross into reduction.
#[derive(Debug)]
pub(super) struct ObservationPhaseBytes<'a> {
    _shortfall: Option<ResourceCredit>,
    _lender: Option<&'a mut ObservationReductionCredit>,
}

impl Drop for ObservationPhaseBytes<'_> {
    fn drop(&mut self) {
        drop(self._shortfall.take());
    }
}

/// The whole reduction credit is borrowed until General Read retires. Its two
/// transient reservations may overlap, but every byte can cover only one.
pub(in crate::runtime) struct RootedObservationReadPhase<'a> {
    scope: &'a Arc<SourceServiceScope>,
    unused: Cell<usize>,
    _lender: &'a mut ObservationReductionCredit,
}

impl<'a> RootedObservationReadPhase<'a> {
    fn new(
        scope: &'a Arc<SourceServiceScope>,
        bank: &RepositoryRootResources,
        lender: &'a mut ObservationReductionCredit,
    ) -> Option<Self> {
        let bytes = lender.same_bank_bytes(bank);
        (bytes != 0).then(|| Self {
            scope,
            unused: Cell::new(bytes),
            _lender: lender,
        })
    }

    pub(in crate::runtime) fn matches(&self, scope: &Arc<SourceServiceScope>) -> bool {
        Arc::ptr_eq(self.scope, scope)
    }

    pub(in crate::runtime) fn lend(
        &self,
        scope: &Arc<SourceServiceScope>,
        maximum: usize,
    ) -> Option<RootedObservationReadLoan<'_>> {
        if !self.matches(scope) {
            return None;
        }
        let unused = self.unused.get();
        let bytes = unused.min(maximum);
        if bytes == 0 {
            return None;
        }
        self.unused.set(unused - bytes);
        Some(RootedObservationReadLoan {
            unused: &self.unused,
            bytes,
        })
    }
}

pub(in crate::runtime) struct RootedObservationReadLoan<'a> {
    unused: &'a Cell<usize>,
    bytes: usize,
}

impl RootedObservationReadLoan<'_> {
    pub(in crate::runtime) fn bytes(&self) -> usize {
        self.bytes
    }
}

impl Drop for RootedObservationReadLoan<'_> {
    fn drop(&mut self) {
        self.unused.set(self.unused.get() + self.bytes);
    }
}

impl Drop for RootedObservationReadPhase<'_> {
    fn drop(&mut self) {
        // Keep the reduction exclusively borrowed through this scope.
    }
}

pub(super) struct RootedObservationCredit<'a> {
    shared_bank: Option<&'a Arc<RepositoryRootResources>>,
    _credit: ResourceCredit,
}

impl<'a> RootedObservationCredit<'a> {
    pub(super) fn new(
        resources: &'a Arc<RepositoryRootResources>,
        scope: &SourceServiceScope,
        retained_control: usize,
    ) -> Result<Self, PhysicalRootError> {
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let shared_bank = scope
            .command_resources()
            .is_some_and(|bank| Arc::ptr_eq(bank, resources))
            .then_some(resources);
        #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
        let shared_bank = {
            let _ = scope;
            None
        };
        // The Source scope already pays the native buffer during rooted IO
        // on a shared bank. Keep the descriptor slots and inline custody.
        let bytes = if shared_bank.is_some() {
            add(retained_control, std::mem::size_of::<Self>())?
        } else {
            IO_SCRATCH
        };
        let credit = resources.reserve(bytes, 3, 0)?;
        Ok(Self {
            shared_bank,
            _credit: credit,
        })
    }

    // Only the borrowed descriptor, mount flags and backing quota are checked.
    // A grouped Archive opens a separately credited FD through a three-byte
    // stack slot name. RootIo's carried metadata is already covered above.
    // Relative path workspaces and read buffers belong to the rooted batch.
    pub(super) fn fd_metadata(&self) -> Result<Option<ResourceCredit>, PhysicalRootError> {
        self.shared_bank
            .map(|bank| bank.reserve(IO_FD_METADATA_SCRATCH, 0, 0))
            .transpose()
    }

    pub(super) fn fd_metadata_using<'loan>(
        &self,
        reduction: Option<&'loan mut ObservationReductionCredit>,
    ) -> Result<ObservationPhaseBytes<'loan>, PhysicalRootError> {
        if let (Some(bank), Some(reduction)) = (self.shared_bank, reduction) {
            return reduction.borrow_phase(bank, IO_FD_METADATA_SCRATCH);
        }
        Ok(ObservationPhaseBytes {
            _shortfall: self.fd_metadata()?,
            _lender: None,
        })
    }

    pub(super) fn read_phase<'loan>(
        &self,
        owner: &SealedGeneralObservation<'loan>,
        reduction: Option<&'loan mut ObservationReductionCredit>,
    ) -> Option<RootedObservationReadPhase<'loan>> {
        let bank = self.shared_bank?;
        if !Arc::ptr_eq(bank, &owner.root.resources) {
            return None;
        }
        RootedObservationReadPhase::new(owner.scope, bank, reduction?)
    }
}

/// Contains its own RootIo borrow, so an expected body cannot be paired with
/// another root's descriptor. No File, callback or constructor escapes here.
pub(in crate::runtime) struct SealedGeneralObservation<'a> {
    root: &'a RepositoryPhysicalRoot,
    io: RootIo<'a>,
    scope: &'a Arc<SourceServiceScope>,
    active: &'a dyn Fn() -> bool,
}
impl<'a> SealedGeneralObservation<'a> {
    pub(super) fn new(
        read: &'a WorkspaceRead<'_>,
        scope: &'a Arc<SourceServiceScope>,
        active: &'a dyn Fn() -> bool,
        stage: Option<crate::runtime::repository_io::physical_roots::StagedWorkspaceRead<'_>>,
    ) -> Result<Self, PhysicalRootError> {
        read.root
            .check_observation_authority(scope, active, stage)?;
        Ok(Self {
            io: read.io()?,
            root: read.root,
            scope,
            active,
        })
    }
    pub(in crate::runtime) fn io(&self) -> &RootIo<'a> {
        &self.io
    }
    pub(in crate::runtime) fn anchor(&self) -> &MaterializationPathAnchor {
        &self.root.anchor
    }
    pub(in crate::runtime) fn scope(&self) -> &Arc<SourceServiceScope> {
        self.scope
    }
    pub(in crate::runtime) fn active(&self) -> &dyn Fn() -> bool {
        self.active
    }
    pub(in crate::runtime) fn workspace_mode(&self) -> RepositoryWorkspaceMode {
        self.root.mode
    }

    pub(in crate::runtime) fn owns_digest_receipts(
        &self,
        pending: &PendingArchiveDigestReceipts<'_>,
    ) -> bool {
        pending.belongs_to(self.root)
    }
    /// Only direct canonical regular members qualify. Links, missing paths and
    /// digest-only Source snapshots never become owned-body verification.
    pub(in crate::runtime) fn file(
        &self,
        relative: &Path,
    ) -> Option<(usize, &RepositoryWorkspaceBody, u16)> {
        self.root.canonical_file(relative.to_str()?)
    }
}

impl RepositoryPhysicalRoot {
    pub(super) fn canonical_file(
        &self,
        path: &str,
    ) -> Option<(usize, &RepositoryWorkspaceBody, u16)> {
        let entries = self.state.entries();
        let index = entries
            .binary_search_by(|entry| entry.path().cmp(path))
            .ok()?;
        let entry = &entries[index];
        let RepositoryWorkspaceNode::File(body) = entry.node() else {
            return None;
        };
        Some((index, body, entry.mode()))
    }
}

#[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
mod tests {
    use std::time::Duration;
    use std::time::Instant;

    use slug_workspace_v2::NormalizedAbsolutePath;

    use super::*;
    use crate::runtime::dice::source_service::SourceBufferReservation;

    fn scope_in(bank: &Arc<RepositoryRootResources>) -> Arc<SourceServiceScope> {
        let deadline = Instant::now() + Duration::from_secs(5);
        SourceServiceScope::new_command(
            NormalizedAbsolutePath::new("/rooted-credit").unwrap(),
            deadline,
            deadline + Duration::from_secs(1),
            Default::default(),
            bank.clone(),
        )
        .unwrap()
    }

    #[test]
    fn same_bank_rooted_observation_pays_source_buffer_between_metadata_phases() {
        const LIMIT: usize = 2 << 20;
        let control = std::mem::size_of::<SealedGeneralObservation<'_>>();
        let carried = control + std::mem::size_of::<RootedObservationCredit<'_>>();
        let middle = IO_SCRATCH + std::mem::size_of::<SourceBufferReservation>();
        assert!(IO_FD_METADATA_SCRATCH < middle);
        for shortage in [0, 1] {
            let bank = RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(LIMIT, 3, 1).unwrap(),
            )
            .unwrap();
            let scope = scope_in(&bank);
            let baseline = bank.snapshot().retained_bytes;
            let pressure = bank
                .reserve(LIMIT - baseline - carried - middle + shortage, 0, 0)
                .unwrap();
            let credit = RootedObservationCredit::new(&bank, &scope, control).unwrap();
            let assert_held = |bytes| {
                let usage = bank.snapshot();
                assert_eq!(usage.retained_bytes, LIMIT - middle + shortage + bytes);
                assert_eq!(usage.native_fds, 3);
            };
            let preflight = credit.fd_metadata().unwrap();
            assert_held(IO_FD_METADATA_SCRATCH);
            drop(preflight);
            assert_held(0);
            let observation = scope.reserve_buffer(IO_SCRATCH);
            if shortage == 0 {
                let observation = observation.unwrap();
                assert_held(middle);
                drop(observation);
                let validation = credit.fd_metadata().unwrap();
                assert_held(IO_FD_METADATA_SCRATCH);
                drop(validation);
            } else {
                assert!(matches!(
                    observation,
                    Err(SourceServiceError::RetainedBytes { used, requested, limit })
                        if used + requested == limit + 1 && requested == middle as u64
                ));
            }
            assert_held(0);
            drop((credit, pressure));
            assert_eq!(bank.snapshot().retained_bytes, baseline);
            assert_eq!(bank.snapshot().native_fds, 0);
        }
    }

    #[test]
    fn same_bank_rooted_metadata_fits_installed_headroom_and_refuses_one_short() {
        const LIMIT: usize = 512 << 20;
        const INSTALLED_HEADROOM: usize = 16_903;
        assert!(IO_FD_METADATA_SCRATCH <= INSTALLED_HEADROOM);
        assert!(INSTALLED_HEADROOM < IO_METADATA_SCRATCH);
        for control in [
            std::mem::size_of::<(WorkspaceRead<'_>, SealedGeneralObservation<'_>)>(),
            std::mem::size_of::<source::SealedSourceObservation<'_>>(),
        ] {
            let carried = control + std::mem::size_of::<RootedObservationCredit<'_>>();
            let exact = carried + IO_FD_METADATA_SCRATCH;
            for available in [carried + INSTALLED_HEADROOM, exact, exact - 1] {
                let bank = RepositoryRootResources::new(
                    RepositoryRootResourceLimits::new(LIMIT, 3, 1).unwrap(),
                )
                .unwrap();
                let scope = scope_in(&bank);
                let baseline = bank.snapshot().retained_bytes;
                let pressure = bank.reserve(LIMIT - baseline - available, 0, 0).unwrap();
                let credit = RootedObservationCredit::new(&bank, &scope, control).unwrap();
                assert_eq!(bank.snapshot().native_fds, 3);
                let used = LIMIT - available + carried;
                match credit.fd_metadata() {
                    Ok(Some(metadata)) if available >= exact => {
                        assert_eq!(bank.snapshot().retained_bytes, used + IO_FD_METADATA_SCRATCH);
                        drop(metadata);
                    }
                    Err(PhysicalRootError::ResourceLimit {
                        bank: NativeResourceBank::RetainedBytes,
                        used,
                        requested,
                        limit,
                    }) if available == exact - 1 => {
                        assert_eq!(requested, IO_FD_METADATA_SCRATCH as u64);
                        assert_eq!(used + requested, limit + 1);
                    }
                    other => panic!("unexpected rooted metadata admission: {:?}", other.err()),
                }
                assert_eq!(bank.snapshot().retained_bytes, used);
                drop((credit, pressure));
                assert_eq!(bank.snapshot().retained_bytes, baseline);
                assert_eq!(bank.snapshot().native_fds, 0);
            }
        }
    }

    #[test]
    fn rooted_fd_metadata_borrows_reduction_before_and_after_read() {
        const LIMIT: usize = 512 << 20;
        const HEADROOM: usize = 681;
        const RETIRED: usize = 251;
        let extra = IO_FD_METADATA_SCRATCH - HEADROOM - RETIRED;
        for (available, foreign) in [(HEADROOM, false), (HEADROOM - 1, false), (HEADROOM, true)] {
            let bank = RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(LIMIT, 3, 1).unwrap(),
            )
            .unwrap();
            let foreign_bank = RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(LIMIT, 3, 1).unwrap(),
            )
            .unwrap();
            let scope = scope_in(&bank);
            let baseline = bank.snapshot().retained_bytes;
            let foreign_baseline = foreign_bank.snapshot().retained_bytes;
            let credit = RootedObservationCredit::new(&bank, &scope, 0).unwrap();
            let paying = if foreign { &foreign_bank } else { &bank };
            let retired = paying.reserve_body_bytes(RETIRED).unwrap();
            let extra = paying.reserve(extra, 0, 0).unwrap();
            let mut reduction = ObservationReductionCredit::new(Some(extra), Some(retired));
            let pressure = bank
                .reserve(LIMIT - bank.snapshot().retained_bytes - available, 0, 0)
                .unwrap();

            // Preflight and Recheck each have to reacquire the loan.
            for _ in 0..2 {
                match credit.fd_metadata_using(Some(&mut reduction)) {
                    Ok(phase) if available == HEADROOM && !foreign => {
                        assert_eq!(bank.snapshot().retained_bytes, LIMIT);
                        assert_eq!(bank.snapshot().native_fds, 3);
                        drop(phase);
                    }
                    Err(PhysicalRootError::ResourceLimit {
                        bank: NativeResourceBank::RetainedBytes,
                        used,
                        requested,
                        limit,
                    }) if available < HEADROOM || foreign => {
                        let expected = if foreign { IO_FD_METADATA_SCRATCH } else { HEADROOM };
                        assert_eq!(used, (LIMIT - available) as u64);
                        assert_eq!(requested, expected as u64);
                        assert_eq!(limit, LIMIT as u64);
                    }
                    other => panic!("unexpected phase debit: {other:?}"),
                }
                assert_eq!(bank.snapshot().retained_bytes, LIMIT - available);
                assert_eq!(bank.snapshot().native_fds, 3);
            }
            drop((credit, pressure, reduction));
            assert_eq!(bank.snapshot().retained_bytes, baseline);
            assert_eq!(bank.snapshot().native_fds, 0);
            assert_eq!(foreign_bank.snapshot().retained_bytes, foreign_baseline);
        }
    }

    #[test]
    fn rooted_read_reduction_loans_are_disjoint_and_keep_source_live_bytes() {
        const LIMIT: usize = 512 << 20;
        const PAID: usize = 3 * 1024;
        const BATCH_SCRATCH: usize = 1024;
        const ROOT_IO: usize = super::super::super::repository_root_io::PATH_CONTROL_BYTES;
        const FILE_READ: usize = super::super::super::repository_root_io::MIN_FILE_READ_BUFFER_BYTES;
        let shortfall = ROOT_IO - (PAID - BATCH_SCRATCH)
            + std::mem::size_of::<SourceBufferReservation>();

        for shortage in [0, 1] {
            let bank = RepositoryRootResources::new(
                RepositoryRootResourceLimits::new(LIMIT, 3, 1).unwrap(),
            )
            .unwrap();
            let scope = scope_in(&bank);
            let same_bank_foreign_scope = scope_in(&bank);
            let baseline = bank.snapshot().retained_bytes;
            let inline = crate::runtime::path_observation::rooted::RootedReadBatchScratch::COMMAND_CONTROL_BYTES;
            let custody = RootedObservationCredit::new(&bank, &scope, inline).unwrap();
            assert_eq!(
                bank.snapshot().retained_bytes - baseline,
                inline + std::mem::size_of::<RootedObservationCredit<'_>>()
            );
            let mut reduction =
                ObservationReductionCredit::new(Some(bank.reserve(PAID, 0, 0).unwrap()), None);
            let phase = RootedObservationReadPhase::new(&scope, &bank, &mut reduction).unwrap();
            assert!(phase.lend(&same_bank_foreign_scope, PAID).is_none());

            let pressure = bank
                .reserve(LIMIT - bank.snapshot().retained_bytes - shortfall + shortage, 0, 0)
                .unwrap();
            let batch = phase.lend(&scope, BATCH_SCRATCH).unwrap();
            assert_eq!(batch.bytes(), BATCH_SCRATCH);
            let io = scope.reserve_rooted_observation_io(ROOT_IO, Some(&phase));
            if shortage == 0 {
                let io = io.unwrap();
                assert_eq!(scope.snapshot().live_buffer_bytes, ROOT_IO);
                assert_eq!(bank.snapshot().retained_bytes, LIMIT);
                assert!(phase.lend(&scope, 1).is_none());
                // A genuine additional read slab still requires new credit.
                assert!(matches!(
                    scope.reserve_buffer(FILE_READ),
                    Err(SourceServiceError::RetainedBytes { requested, .. })
                        if requested == (FILE_READ + std::mem::size_of::<SourceBufferReservation>()) as u64
                ));
                drop(io);
            } else {
                assert!(matches!(
                    io.err().unwrap(),
                    SourceServiceError::RetainedBytes { used, requested, limit }
                        if used + requested == limit + 1 && requested == shortfall as u64
                ));
            }
            assert_eq!(scope.snapshot().live_buffer_bytes, 0);
            drop(batch);
            let all = phase.lend(&scope, PAID).unwrap();
            assert_eq!(all.bytes(), PAID);
            drop((all, pressure));
            drop(phase);
            drop((custody, reduction));
            assert_eq!(bank.snapshot().retained_bytes, baseline);
            assert_eq!(bank.snapshot().native_fds, 0);
        }
    }

    #[test]
    fn other_rooted_observation_scopes_keep_their_full_native_credit() {
        use super::super::tests::resources;
        use super::super::tests::scope;

        let bank = resources();
        let foreign = scope_in(&resources());
        let baseline = bank.snapshot().retained_bytes;
        for scope in [scope(), foreign] {
            let credit = RootedObservationCredit::new(&bank, &scope, 0).unwrap();
            assert_eq!(bank.snapshot().retained_bytes, baseline + IO_SCRATCH);
            assert_eq!(bank.snapshot().native_fds, 3);
            assert!(credit.fd_metadata().unwrap().is_none());
            drop(credit);
            assert_eq!(bank.snapshot().retained_bytes, baseline);
            assert_eq!(bank.snapshot().native_fds, 0);
        }
    }
}
