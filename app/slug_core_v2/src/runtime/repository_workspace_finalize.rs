//! Consuming trusted finalization. The command and its entire immutable history
//! remain owned until setup is reaped and the existing full seal succeeds.
use slug_bzlmod_v2::RepositoryMaterializationKind;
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

#[cfg(test)]
struct SealPhase {
    label: &'static str,
    started: std::time::Instant,
}
#[cfg(test)]
impl SealPhase {
    fn start(name: &str, label: &'static str) -> Option<Self> {
        (name.starts_with("rules_rust++rust") && name.ends_with("_tools")).then(|| Self {
            label,
            started: std::time::Instant::now(),
        })
    }
}
#[cfg(test)]
impl Drop for SealPhase {
    fn drop(&mut self) {
        eprintln!("PINNED_SEAL phase={} elapsed_us={}", self.label, self.started.elapsed().as_micros());
    }
}

pub(in crate::runtime::repository_physical_root) struct NativeViewFinalization {
    request: Arc<RepositoryMaterializationRequest>,
    command: RepositoryWorkspaceCommand,
    _bodies: NativeBodyCandidates,
    slot: usize,
    // Covers the independent incoming request until full seal has its own
    // retained request guard. It retires after both semantic owners above.
    _credit: resources::ResourceCredit,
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
    fn admit_view_finalization(
        self,
        request: Arc<RepositoryMaterializationRequest>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<NativeViewFinalization, PhysicalRootError> {
        self.check_scope(scope, active)?;
        let RepositoryMaterializationKind::GeneralWorkspace(expected) = &request.kind else {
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
        let bodies = self.materialization_body_candidates(&request, scope, active)?;
        let storage = request
            .general_workspace_body_covered_storage_partition()
            .map_err(PhysicalRootError::Protocol)?;
        let bytes = if self
            .source_dependencies
            .covers_transcript_state_allocations(expected.transcript())
        {
            storage.owned_bytes()
        } else {
            storage.total_bytes().map_err(PhysicalRootError::Protocol)?
        };
        let credit = self.resources.reserve(
            add(bytes, std::mem::size_of::<NativeViewFinalization>())?,
            0,
            0,
        )?;
        let admission = NativeViewFinalization {
            request,
            command: self,
            _bodies: bodies,
            slot,
            _credit: credit,
        };
        let slug_bzlmod_v2::RepositoryMaterializationKind::GeneralWorkspace(expected) =
            &admission.request.kind
        else {
            unreachable!()
        };
        let progress = admission.command.roots[slot]
            .progress
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        if !ViewComparison::new(&admission.command.resources, scope, active)?
            .transcript_equal(expected.transcript(), progress.transcript())?
        {
            return Err(PhysicalRootError::Protocol(
                slug_bzlmod_v2::RepositoryWorkspaceError::ForeignPredecessor,
            ));
        }
        admission
            .domain()
            .check_root(
                expected.reservation(),
                &admission.command.resources,
                scope,
                active,
            )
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
        #[cfg(test)]
        let admission_phase = SealPhase::start(request.id.canonical_repo.as_str(), "incoming_final_admission");
        let mut admission = self.admit_view_finalization(request, scope, active)?;
        #[cfg(test)]
        drop(admission_phase);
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
            #[cfg(test)]
            let close_phase = SealPhase::start(admission.builder().reservation.repository().as_str(), "overlay_close");
            let (pending, upper) = seal_bound_archive(
                &mut admission.command.roots[admission.slot]
                    .progress
                    .as_mut()
                    .ok_or(PhysicalRootError::Reservation)?
                    .builder,
                &domain,
                retirement,
                rolling,
                &launcher,
                scope,
                active,
            )
            .await?;
            #[cfg(test)]
            drop(close_phase);
            return admission.complete_seal(pending, active, |sealed, pending| {
                upper.commit(sealed.root(), pending, scope, active)
            });
        }
        let launch = FinalizeLaunch::new(admission, active)?;
        let finalized = process_owner::run(launch, launcher.platform()?, active).await?;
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
    #[cfg(test)]
    pub(in crate::runtime::repository_physical_root) fn process_probe(
        &self,
    ) -> Option<super::RepositoryWorkspaceProcessProbe> {
        self.command.process_probe()
    }
    pub(in crate::runtime::repository_physical_root) fn retirement_observer(
        &self,
    ) -> super::RepositoryWorkspaceRetirementObserver {
        self.command.retirement_observer()
    }
    pub(in crate::runtime::repository_physical_root) fn builder(
        &self,
    ) -> &RepositoryPhysicalRootBuilder {
        &self.command.roots[self.slot]
            .progress
            .as_ref()
            .expect("owned finalization root")
            .builder
    }
    pub(in crate::runtime::repository_physical_root) fn scope(&self) -> &Arc<SourceServiceScope> {
        &self.command.scope
    }
    pub(in crate::runtime::repository_physical_root) fn domain(&self) -> &Arc<NativeMountDomain> {
        self.command
            .mount_domain
            .as_ref()
            .expect("admitted finalization domain")
    }
    pub(in crate::runtime::repository_physical_root) fn take_clone(
        &mut self,
        active: &dyn Fn() -> bool,
    ) -> Result<AttachedMountClone, PhysicalRootError> {
        let slot = &mut self.command.roots[self.slot];
        let progress = slot
            .progress
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        let domain = self
            .command
            .mount_domain
            .as_ref()
            .ok_or(PhysicalRootError::Reservation)?;
        let result = match (slot.initial.take(), slot.lease.take()) {
            (Some(initial), None) => {
                initial.into_clone_for_finalize(progress, domain, &self.command.scope, active)
            }
            (None, Some(lease)) => {
                lease.into_clone_for_finalize(progress, domain, &self.command.scope, active)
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
                &mut self.command.roots[self.slot]
                    .progress
                    .as_mut()
                    .ok_or(PhysicalRootError::Reservation)?
                    .builder,
                &capture,
            )?,
            (RepositoryWorkspaceMode::Process, None) => {
                super::super::super::mount_lease::readonly::check_readonly(&self.builder().file)
                    .map_err(PhysicalRootError::mount)?;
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
        #[cfg(test)]
        let sealed_phase = SealPhase::start(self.request.id.canonical_repo.as_str(), "post_close_seal");
        let (command, sealed) =
            self.command
                .seal_for_materialization(self.request, &scope, active)?;
        #[cfg(test)]
        drop(sealed_phase);
        commit_backing(&sealed, &pending)?;
        let view = FinalizedRepositoryView::bind(&sealed, pending, domain, &scope, active)
            .map_err(PhysicalRootError::mount)?
            .with_retirement_observer(retirement);
        Ok((command, sealed, view))
    }
}
