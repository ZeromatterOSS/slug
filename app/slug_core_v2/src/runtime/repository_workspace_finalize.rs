//! Consuming trusted finalization. The command and its entire immutable history
//! remain owned until setup is reaped and the existing full seal succeeds.
use std::path::Path;

use slug_bzlmod_v2::RepositoryMaterializationRequest;

use super::super::super::mount_lease::AttachedMountClone;
use super::super::super::mount_lease::launch::FinalizeLaunch;
use super::super::super::mount_lease::readonly::FinalizedRepositoryView;
use super::super::super::mount_lease::readonly::ReadOnlyMountClone;
use super::super::super::mount_lease::readonly_quota::PendingReadOnlyCompaction;
use super::super::super::mount_lease::selected_runtime_volume::archive_overlay::seal_bound_archive;
use super::super::super::process_owner;
use super::super::super::process_owner::ReapedCapture;
use super::*;
use crate::runtime::repository_process_wire::RunMode;
use crate::runtime::repository_root_io::WriteMode;

pub(in crate::runtime::repository_physical_root) struct NativeViewFinalization {
    seal_admission: MaterializationSealAdmission,
}

/// Proof carried by the consuming builder after its original Process backing
/// has become read-only and the bound finalizer has reaped.
#[derive(Debug)]
pub(in crate::runtime::repository_physical_root) struct FrozenProcessBacking(());

/// A helper may change the selected mount while native progress continues
/// to pay for the exact immutable histories borrowed by the epoch.
#[must_use = "restore the epoch debit before resuming a successful command"]
struct ArchiveEpochPhase<'a> {
    credit: &'a mut ResourceCredit,
    roots: &'a mut [NativeRootSlot],
    shared: usize,
}

impl<'a> ArchiveEpochPhase<'a> {
    fn begin(
        epoch: &'a mut CreditedEpoch,
        roots: &'a mut [NativeRootSlot],
        resources: &RepositoryRootResources,
    ) -> Result<Self, PhysicalRootError> {
        if !epoch.credit.uses_retained_bank(resources) {
            return Err(PhysicalRootError::Reservation);
        }
        let histories = epoch
            .epoch
            .transcripts()
            .ok_or(PhysicalRootError::Reservation)?;
        let mut shared = 0;
        for history in histories {
            let native = roots
                .iter()
                .find(|root| Arc::ptr_eq(&root.reservation, history.reservation()))
                .and_then(|root| root.progress.as_ref());
            let Some(bytes) = native
                .and_then(|native| native.shared_epoch_metadata_bytes(history, resources))
            else {
                continue;
            };
            // The epoch table owns its own inline transcript.
            let bytes = bytes
                .checked_sub(std::mem::size_of::<slug_bzlmod_v2::RepositoryWorkspaceTranscript>())
                .ok_or(PhysicalRootError::Resource)?;
            shared = add(shared, bytes)?;
        }
        if shared != 0 {
            let retained = epoch
                .credit
                .bytes
                .charged_bytes()
                .checked_sub(shared)
                .ok_or(PhysicalRootError::Resource)?;
            epoch.credit.shrink_retained_to(retained)?;
        }
        Ok(Self {
            credit: &mut epoch.credit,
            roots,
            shared,
        })
    }

    fn builder(
        &mut self,
        slot: usize,
    ) -> Result<&mut RepositoryPhysicalRootBuilder, PhysicalRootError> {
        self.roots
            .get_mut(slot)
            .and_then(|root| root.progress.as_mut())
            .map(|progress| &mut progress.builder)
            .ok_or(PhysicalRootError::Reservation)
    }

    fn finish(self) -> Result<(), PhysicalRootError> {
        if self.shared != 0 {
            self.credit.grow_bytes(self.shared)?;
        }
        Ok(())
    }
}

impl RepositoryWorkspaceCommand {
    #[cfg(test)]
    pub(in crate::runtime::repository_physical_root) fn admit_view_finalization_for_test(
        self,
        request: Arc<RepositoryMaterializationRequest>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<NativeViewFinalization, PhysicalRootError> {
        self.admit_view_finalization(request, scope, active)
    }
    /// Exercise retained-byte admission under an actual archive history loan.
    /// The fixture runs normal helper finalization after the pressure control.
    #[cfg(test)]
    pub(in crate::runtime::repository_physical_root) fn check_archive_epoch_pressure_for_test(
        &mut self,
        retained_limit: usize,
        expected_shared: usize,
    ) {
        const OBSERVED_QUOTE: usize = 440_320;
        let resources = &self.resources;
        assert!(resources.archive_replay().is_none());
        assert!((1..OBSERVED_QUOTE).contains(&expected_shared));
        let foreign = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(1024, 1, 1).unwrap(),
        ).unwrap();
        let epoch_bytes = self.epoch.credit.bytes.charged_bytes();
        assert!(matches!(
            ArchiveEpochPhase::begin(&mut self.epoch, &mut self.roots, &foreign),
            Err(PhysicalRootError::Reservation)
        ));
        assert_eq!(self.epoch.credit.bytes.charged_bytes(), epoch_bytes);
        let baseline = resources.snapshot();
        let physical = self.comparison_workspace.physical_phase(resources).unwrap();
        let before_loan = resources.snapshot().retained_bytes;
        for shortage in [1, 0] {
            let room = OBSERVED_QUOTE - expected_shared - shortage;
            let pressure = resources
                .reserve_optional(retained_limit - before_loan - room, 0, 0)
                .unwrap();
            let epoch =
                ArchiveEpochPhase::begin(&mut self.epoch, &mut self.roots, resources).unwrap();
            assert_eq!(epoch.shared, expected_shared);
            let result =
                resources.reserve_process_temporary(OBSERVED_QUOTE, 0, RunMode::SealArchiveOverlay);
            if shortage == 0 {
                let control = result.unwrap();
                assert_eq!(resources.snapshot().retained_bytes, retained_limit);
                drop(control);
            } else {
                let Err(PhysicalRootError::ResourceLimit {
                    bank: NativeResourceBank::RetainedBytes,
                    used,
                    requested,
                    limit,
                }) = result
                else {
                    panic!("one-short archive seal must refuse its retained quote");
                };
                assert_eq!((used + requested, limit), (limit + 1, retained_limit as u64));
            }
            epoch.finish().unwrap();
            drop(pressure);
            assert_eq!(resources.snapshot().retained_bytes, before_loan);
        }
        physical.finish().unwrap();
        let after = resources.snapshot();
        assert_eq!(
            (after.retained_bytes, after.native_fds, after.backing_bytes),
            (baseline.retained_bytes, baseline.native_fds, baseline.backing_bytes),
        );
    }

    fn admit_view_finalization(
        self,
        request: Arc<RepositoryMaterializationRequest>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<NativeViewFinalization, PhysicalRootError> {
        let admission = NativeViewFinalization {
            seal_admission: self.admit_materialization_seal(
                request,
                scope,
                active,
                std::mem::size_of::<NativeViewFinalization>(),
            )?,
        };
        let builder = admission.builder();
        admission
            .domain()
            .check_root(&builder.reservation, &builder.resources, scope, active)
            .map_err(PhysicalRootError::mount)?;
        Ok(admission)
    }

    /// Inactive physical capability: no Execute record/index is fabricated.
    /// A usable view is returned only alongside the existing actual full seal.
    pub(in crate::runtime::repository_physical_root) async fn finalize_read_view(
        self,
        request: Arc<RepositoryMaterializationRequest>,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<
        (
            Self,
            super::super::super::SealedWorkspaceMaterialization,
            FinalizedRepositoryView,
        ),
        PhysicalRootError,
    > {
        let launcher = self.launcher().clone();
        let mut admission = self
            .admit_view_finalization(request, scope, active)
            .map_err(|error| {
                error
                    .at_workspace_allocation(scope, WorkspaceAllocationPhase::FinalizationAdmission)
            })?;
        admission
            .complete_repository_boundary(&launcher, scope, active)
            .await?;
        if matches!(
            admission.builder().mount,
            RepositoryMount::ArchiveOverlay(_)
        ) {
            let domain = admission.domain().clone();
            let retirement = admission.retirement_observer();
            let rolling = if admission.builder().mode == RepositoryWorkspaceMode::Process {
                Some(admission.take_clone(active)?)
            } else {
                None
            };
            let slot = admission.seal_admission.slot;
            let command = &mut admission.seal_admission.command;
            let physical = command.comparison_workspace.physical_phase(&command.resources)?;
            let mut epoch = ArchiveEpochPhase::begin(
                &mut command.epoch,
                &mut command.roots,
                &command.resources,
            )?;
            let (pending, upper) = seal_bound_archive(
                epoch.builder(slot)?,
                &domain,
                retirement,
                rolling,
                &launcher,
                scope,
                active,
            )
            .await
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::FinalizationBacking)
            })?;
            // The helper's temporary debit has retired. On refusal or
            // cancellation the command instead drops the epoch before progress.
            epoch.finish().map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::FinalizationEpochRestore,
                )
            })?;
            physical.finish().map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::FinalizationDecoderRestore,
                )
            })?;
            if admission.builder().mode == RepositoryWorkspaceMode::Process {
                admission.authorize_frozen_process()?;
            }
            return admission.complete_seal(pending, active, |sealed, pending| {
                upper.commit(sealed.root(), pending, scope, active)
            });
        }
        let launch = FinalizeLaunch::new(admission, active)?;
        let finalized = process_owner::run(launch, launcher.platform()?, active)
            .await
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::FinalizationBacking)
            })?;
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(class) = finalized.1.root().frozen_archive_quota()
            && let Some(probe) = crate::runtime::probe_observer::capture()
        {
            probe.record_closed_archive_quota(class.quota(), false);
        }
        Ok(finalized)
    }
}
impl NativeViewFinalization {
    fn authorize_frozen_process(&mut self) -> Result<(), PhysicalRootError> {
        let builder = &mut self.seal_admission.command.roots[self.seal_admission.slot]
            .progress
            .as_mut()
            .ok_or(PhysicalRootError::Reservation)?
            .builder;
        let (identity, flags) = builder.sealable_backing()?;
        if builder.mode != RepositoryWorkspaceMode::Process || identity != builder.identity {
            return Err(PhysicalRootError::Backing);
        }
        mount_lease::readonly::validate_flags(flags).map_err(PhysicalRootError::mount)?;
        builder.frozen_process = Some(FrozenProcessBacking(()));
        Ok(())
    }

    async fn complete_repository_boundary(
        &mut self,
        launcher: &RepositoryWorkspaceLauncher,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), PhysicalRootError> {
        let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(expected) =
            &self.seal_admission.request.kind
        else {
            return Err(PhysicalRootError::Reservation);
        };
        let Some(entry) = expected.created_repo_boundary() else {
            return Ok(());
        };
        let RepositoryWorkspaceNode::File(body) = entry.node() else {
            return Err(PhysicalRootError::Reservation);
        };
        if entry.path() != "REPO.bazel" || !body.is_empty() || entry.mode() != 0o644 {
            return Err(PhysicalRootError::Reservation);
        }
        let operation = RepositoryWorkspaceOperation::File {
            path: "REPO.bazel".into(),
            body: body.clone(),
            mode: 0o644,
        };
        if let Some(growth) = self.builder().archive_growth_for(&operation)? {
            let domain = self.domain().clone();
            let retirement = self.retirement_observer();
            let slot = self.seal_admission.slot;
            let command = &mut self.seal_admission.command;
            let physical = command.comparison_workspace.physical_phase(&command.resources)?;
            grow_bound_archive(
                &mut command.roots[slot]
                    .progress
                    .as_mut()
                    .ok_or(PhysicalRootError::Reservation)?
                    .builder,
                growth,
                &domain,
                retirement,
                launcher,
                scope,
                active,
            )
            .await
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::FinalizationBacking)
            })?;
            physical.finish().map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::FinalizationDecoderRestore,
                )
            })?;
        }
        let builder = self.builder();
        builder.check_origin(scope, active)?;
        builder.check_writable_backing()?;
        builder.check_archive_write_capacity(&operation)?;
        let _scratch = builder
            .resources
            .reserve(IO_METADATA_SCRATCH, 3, 0)
            .map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::FinalizationBoundaryIo,
                )
            })?;
        let root = RootIo::new(&builder.file, io_limits(builder.mode, &builder.reservation))?;
        root.write_file(
            Path::new("REPO.bazel"),
            b"",
            0o644,
            WriteMode::CreateNew,
            &|| active() && scope.check().is_ok(),
        )?;
        check(scope, active)
    }

    #[cfg(test)]
    pub(in crate::runtime::repository_physical_root) fn process_probe(
        &self,
    ) -> Option<super::RepositoryWorkspaceProcessProbe> {
        self.seal_admission.command.process_probe()
    }
    pub(in crate::runtime::repository_physical_root) fn retirement_observer(
        &self,
    ) -> super::RepositoryWorkspaceRetirementObserver {
        self.seal_admission.command.retirement_observer()
    }
    pub(in crate::runtime::repository_physical_root) fn builder(
        &self,
    ) -> &RepositoryPhysicalRootBuilder {
        &self.seal_admission.command.roots[self.seal_admission.slot]
            .progress
            .as_ref()
            .expect("owned finalization root")
            .builder
    }
    pub(in crate::runtime::repository_physical_root) fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.seal_admission.command.scope
    }
    pub(in crate::runtime::repository_physical_root) fn domain(&self) -> &Arc<NativeMountDomain> {
        self.seal_admission
            .command
            .mount_domain
            .as_ref()
            .expect("admitted finalization domain")
    }
    pub(in crate::runtime::repository_physical_root) fn take_clone(
        &mut self,
        active: &dyn Fn() -> bool,
    ) -> Result<AttachedMountClone, PhysicalRootError> {
        let command = &mut self.seal_admission.command;
        let slot = &mut command.roots[self.seal_admission.slot];
        let progress = slot
            .progress
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        let domain = command
            .mount_domain
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        let result = match (slot.initial.take(), slot.lease.take()) {
            (Some(initial), None) => {
                initial.into_clone_for_finalize(progress, domain, &command.scope, active)
            }
            (None, Some(lease)) => {
                lease.into_clone_for_finalize(progress, domain, &command.scope, active)
            }
            _ => return Err(PhysicalRootError::Mode),
        };
        result.map_err(PhysicalRootError::mount)
    }
    pub(in crate::runtime::repository_physical_root) fn finish_reaped(
        mut self,
        capture: ReapedCapture,
        pending: ReadOnlyMountClone,
        compaction: Option<PendingReadOnlyCompaction>,
    ) -> Result<
        (
            RepositoryWorkspaceCommand,
            super::super::super::SealedWorkspaceMaterialization,
            FinalizedRepositoryView,
        ),
        PhysicalRootError,
    > {
        let mode = match self.builder().mode {
            RepositoryWorkspaceMode::Archive => RunMode::FinalizeArchive,
            RepositoryWorkspaceMode::Process => RunMode::FinalizeProcess,
        };
        capture
            .binding()
            .verify_finalize(self.builder().identity, mode)?;
        if capture.return_code() != 0
            || !capture.stdout().is_empty()
            || !capture.stderr().is_empty()
        {
            return Err(PhysicalRootError::Snapshot);
        }
        match (self.builder().mode, compaction.as_ref()) {
            (RepositoryWorkspaceMode::Archive, Some(proof)) => proof.stage_after_reap(
                &mut self.seal_admission.command.roots[self.seal_admission.slot]
                    .progress
                    .as_mut()
                    .ok_or(PhysicalRootError::Reservation)?
                    .builder,
                &capture,
            )?,
            (RepositoryWorkspaceMode::Process, None) => {
                super::super::super::mount_lease::readonly::check_readonly(&self.builder().file)
                    .map_err(PhysicalRootError::mount)?;
                self.authorize_frozen_process()?;
            }
            _ => return Err(PhysicalRootError::Mode),
        }
        // No debit is reduced until actual bound reap, complete native seal
        // and exact readonly successor/parent-FD re-attestation all succeeded.
        self.complete_seal(pending, &|| true, |sealed, pending| {
            if let Some(proof) = compaction {
                proof.commit(sealed.root(), pending, &capture)?;
            }
            Ok(())
        })
    }

    fn complete_seal(
        self,
        pending: ReadOnlyMountClone,
        active: &dyn Fn() -> bool,
        commit_backing: impl FnOnce(
            &SealedWorkspaceMaterialization,
            &ReadOnlyMountClone,
        ) -> Result<(), PhysicalRootError>,
    ) -> Result<
        (
            RepositoryWorkspaceCommand,
            SealedWorkspaceMaterialization,
            FinalizedRepositoryView,
        ),
        PhysicalRootError,
    > {
        let scope = self.scope().clone();
        let domain = self.domain().clone();
        let retirement = self.retirement_observer();
        let (command, sealed) = self.seal_admission.seal(&scope, active).map_err(|error| {
            error.at_workspace_allocation(&scope, WorkspaceAllocationPhase::FinalizationHistory)
        })?;
        commit_backing(&sealed, &pending)?;
        let (sealed, view) = FinalizedRepositoryView::bind(sealed, pending, domain, &scope, active)
            .map_err(|error| {
                PhysicalRootError::mount(error)
                    .at_workspace_allocation(&scope, WorkspaceAllocationPhase::FinalizedViewBinding)
            })?;
        Ok((command, sealed, view.with_retirement_observer(retirement)))
    }
}
