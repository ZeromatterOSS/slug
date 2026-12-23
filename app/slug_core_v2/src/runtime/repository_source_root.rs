//! Closed selected-source images. Source manifests retain digests, never file
//! bodies or General repository histories. Setup owners stay outside data leases.
use std::path::Path;

use compact_str::CompactString;
use slug_bzlmod_v2::RepositorySourceSnapshotEntry as Entry;
use slug_bzlmod_v2::RepositorySourceSnapshotNode as Node;
use slug_bzlmod_v2::RepositorySourceSnapshotRequest as Request;
use slug_bzlmod_v2::RepositorySourceSnapshotReservation as Reservation;
use slug_bzlmod_v2::RepositorySourceSnapshotState as State;
use slug_workspace_v2::FileContentDigest;

use super::*;
use crate::runtime::repository_io::source_snapshots::StagedSourceRead;
use crate::runtime::repository_root_io::RootedFrame;
#[path = "repository_source_root/input.rs"]
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
mod input;
#[path = "repository_source_root/reader.rs"]
mod reader;
#[path = "repository_source_root/tree.rs"]
mod tree;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) use input::SourceRootInput;
pub(in crate::runtime) use reader::RepositorySourceReader;
pub(in crate::runtime::repository_physical_root) use tree::CapturedSourceState;

pub(in crate::runtime) struct RepositorySourceRoot {
    pub(super) file: File,
    state: State,
    pub(super) identity: RootIdentity,
    pub(super) frozen_archive_quota: Option<FrozenArchiveQuota>,
    pub(super) resources: Arc<RepositoryRootResources>,
    pub(super) backing: Arc<RepositoryRootBacking>,
    pub(super) origin_scope: Arc<SourceServiceScope>,
    anchor: MaterializationPathAnchor,
    verification_frames: Option<tree::RegularFileFrames>,
    #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
    preview: Option<Box<tree::preview::Preview>>,
    _state_credit: ResourceCredit,
    _credit: ResourceCredit,
}
impl std::fmt::Debug for RepositorySourceRoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepositorySourceRoot")
            .field("identity", &self.identity)
            .field("entries", &self.state.entries().len())
            .finish_non_exhaustive()
    }
}

/// Borrows the exact committed backing, manifest, rooted IO and selected
/// certificate together. Only the Source owner can construct this carrier.
pub(in crate::runtime) struct SealedSourceObservation<'a> {
    root: &'a RepositorySourceRoot,
    io: RootIo<'a>,
    scope: &'a Arc<SourceServiceScope>,
    active: &'a dyn Fn() -> bool,
    certificate: &'a PathObservationEpoch,
}

impl<'a> SealedSourceObservation<'a> {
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
    pub(in crate::runtime) fn certificate(&self) -> &PathObservationEpoch {
        self.certificate
    }
    pub(in crate::runtime) fn file(
        &self,
        path: &Path,
    ) -> Option<(FileContentDigest, &RootedFrame)> {
        let frames = self.root.verification_frames.as_ref()?;
        let path = path.to_str()?;
        let entries = self.root.state.entries();
        let index = entries
            .binary_search_by(|entry| entry.path().cmp(path))
            .ok()?;
        let Node::File(digest) = entries[index].node() else {
            return None;
        };
        Some((*digest, frames.get(index)?))
    }
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime::repository_physical_root) struct SourceRootBuilder {
    pub(super) file: File,
    pub(super) reservation: Arc<Reservation>,
    pub(super) identity: RootIdentity,
    pub(super) frozen_archive_quota: Option<FrozenArchiveQuota>,
    pub(super) resources: Arc<RepositoryRootResources>,
    pub(super) backing: Arc<RepositoryRootBacking>,
    pub(super) scope: Arc<SourceServiceScope>,
    pub(super) domain: Arc<mount_lease::domain::NativeMountDomain>,
    pub(super) seed: Option<mount_lease::source::SourceMountSeed>,
    pub(super) opening: SourceArchiveOpening,
    pub(super) credit: ResourceCredit,
    // Last: queued source setup/results cannot signal retirement prematurely.
    pub(super) retirement: progress::command::RepositoryWorkspaceRetirementGuard,
}
pub(in crate::runtime) struct SealedSourceSnapshot {
    data: Arc<NativeReadViewData>,
    host_observations: PathObservationEpoch,
    _credit: ResourceCredit,
}
impl SealedSourceSnapshot {
    pub(in crate::runtime) fn root(&self) -> &Arc<RepositorySourceRoot> {
        self.data.source_root().expect("sealed Source data")
    }
    pub(in crate::runtime) fn data(&self) -> &Arc<NativeReadViewData> {
        &self.data
    }
    pub(in crate::runtime) fn state(&self) -> &State {
        self.root().state()
    }
    pub(in crate::runtime) fn reservation(&self) -> &Arc<Reservation> {
        self.root().reservation()
    }
    pub(in crate::runtime) fn host_observations(&self) -> &PathObservationEpoch {
        &self.host_observations
    }
}
pub(super) fn limits(reservation: &Reservation) -> Result<RootIoLimits, PhysicalRootError> {
    let prefix = reservation.display_root().as_path().as_os_str().len();
    if prefix > 4096 {
        return Err(PhysicalRootError::Reservation);
    }
    Ok(RootIoLimits {
        max_path_bytes: 256.min(4096 - prefix - usize::from(prefix < 4096)),
        max_name_bytes: 255,
        max_depth: 32,
        max_entries: 8192,
        max_directory_name_bytes: 1024 * 1024,
        max_file_bytes: 64 * 1024 * 1024,
        max_link_bytes: 256,
    })
}
impl RepositorySourceRoot {
    pub(in crate::runtime) fn source_claim(
        &self,
    ) -> Option<Arc<crate::runtime::repository_io::source_snapshots::SourceSnapshotClaim>> {
        self.backing.source_snapshot_claim()
    }
    pub(in crate::runtime) fn state(&self) -> &State {
        &self.state
    }
    pub(in crate::runtime) fn reservation(&self) -> &Arc<Reservation> {
        self.state.reservation()
    }
    pub(in crate::runtime) fn anchor(&self) -> &MaterializationPathAnchor {
        &self.anchor
    }
    pub(in crate::runtime) fn check_origin(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        super::check_origin(&self.origin_scope, scope, active)
    }
    #[cfg(test)]
    pub(in crate::runtime::repository_physical_root) fn frozen_archive_quota(
        &self,
    ) -> Option<FrozenArchiveQuota> {
        self.frozen_archive_quota
    }
    pub(super) fn validate_backing(&self) -> Result<(), PhysicalRootError> {
        self.backing.matches_data(
            &self.resources,
            RepositoryWorkspaceMode::Archive,
            self.frozen_archive_quota,
        )?;
        if backing_identity_for_quota(&self.file, self.native_quota())? != self.identity {
            return Err(PhysicalRootError::RootIdentity);
        }
        Ok(())
    }
    pub(in crate::runtime) fn check_staged_source_data(&self) -> Result<(), PhysicalRootError> {
        self.validate_backing()?;
        mount_lease::readonly::check_readonly(&self.file).map_err(PhysicalRootError::mount)?;
        Ok(())
    }
    /// A guarded workspace binding uses sealed Source data from its own request.
    pub(super) fn check_workspace_data(
        &self,
        request_lease: u64,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        if self.reservation().request().lease() != request_lease
            || self.reservation().workspace() != scope.workspace()
        {
            return Err(PhysicalRootError::Reservation);
        }
        if Arc::ptr_eq(&self.origin_scope, scope) {
            return self.check_origin(scope, active);
        }
        check_bank(scope, &self.resources)?;
        check(scope, active)?;
        self.check_staged_source_data()
    }
    pub(in crate::runtime) fn check_observation_scope(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        stage: Option<StagedSourceRead<'_>>,
    ) -> Result<(), PhysicalRootError> {
        let Some(stage) = stage else {
            return self.check_origin(scope, active);
        };
        if !stage.authorizes(self, scope) || scope.workspace() != self.reservation().workspace() {
            return Err(PhysicalRootError::SourceService(
                SourceServiceError::ForeignScope,
            ));
        }
        check_bank(scope, &self.resources)?;
        check(scope, active)?;
        self.check_staged_source_data()
    }

    fn native_quota(&self) -> (u64, u64) {
        self.frozen_archive_quota.map_or_else(
            || quota(RepositoryWorkspaceMode::Archive),
            |class| class.quota(),
        )
    }
    pub(in crate::runtime) fn observe_with_certificate(
        &self,
        demands: &[PathObservationDemand],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        certificate: Option<&PathObservationEpoch>,
        stage: Option<StagedSourceRead<'_>>,
    ) -> Result<PathObservationEpoch, PhysicalObservationError> {
        use PhysicalObservationPhase as Phase;

        use crate::runtime::path_observation::rooted;

        self.check_observation_scope(scope, active, stage)
            .map_err(PhysicalObservationError::at(Phase::Authority))?;
        let credit = observation::RootedObservationCredit::new(
            &self.resources,
            scope,
            std::mem::size_of::<SealedSourceObservation<'_>>(),
        )
        .map_err(PhysicalObservationError::at(Phase::Custody))?;
        let (preflight, io, certified) = (|| -> Result<_, PhysicalRootError> {
            let preflight = credit.fd_metadata()?;
            self.validate_backing()?;
            let io = RootIo::new(&self.file, limits(self.reservation())?)?;
            // A caller-supplied certificate always wins, even on a mismatch.
            // The private preview cannot cross command or stage boundaries.
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            let certificate = certificate.or_else(|| {
                let preview = self.preview.as_ref()?;
                (stage.is_none() && Arc::ptr_eq(scope, &self.origin_scope))
                    .then_some(&preview.epoch)
            });
            let certified = certificate.filter(|_| {
                self.verification_frames.is_some()
                    && self.frozen_archive_quota.is_some()
                    && mount_lease::readonly::check_readonly(&self.file).is_ok()
            });
            Ok((preflight, io, certified))
        })()
        .map_err(PhysicalObservationError::at(Phase::Preflight))?;
        drop(preflight);
        let result = if let Some(certificate) = certified {
            rooted::observe_sealed_source(
                &SealedSourceObservation {
                    root: self,
                    io,
                    scope,
                    active,
                    certificate,
                },
                demands,
            )
        } else {
            rooted::observe_rooted_at(&io, &self.anchor, demands, scope, active, "captured-source")
        }
        .map_err(PhysicalRootError::Observation)
        .map_err(PhysicalObservationError::at(Phase::Read))?;
        (|| -> Result<_, PhysicalRootError> {
            let _validation = credit.fd_metadata()?;
            self.validate_backing()?;
            if certified.is_some() {
                mount_lease::readonly::check_readonly(&self.file)
                    .map_err(PhysicalRootError::mount)?;
            }
            self.check_observation_scope(scope, active, stage)
        })()
        .map_err(PhysicalObservationError::at(Phase::Recheck))?;
        Ok(result)
    }
    pub(in crate::runtime) fn open_member(
        self: &Arc<Self>,
        relative: &str,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<RepositorySourceReader, PhysicalRootError> {
        reader::open(self, relative, scope, active, None)
    }
    pub(in crate::runtime) fn open_selected_member(
        self: &Arc<Self>,
        relative: &str,
        scope: &Arc<SourceServiceScope>,
        stage: Option<StagedSourceRead<'_>>,
    ) -> Result<RepositorySourceReader, PhysicalRootError> {
        if stage.is_some() {
            self.check_observation_scope(scope, &|| true, stage)?;
            self.open_workspace_member(
                relative,
                self.reservation().request().lease(),
                scope,
                &|| true,
            )
        } else {
            self.open_member(relative, scope, &|| true)
        }
    }
    pub(super) fn open_workspace_member(
        self: &Arc<Self>,
        relative: &str,
        request_lease: u64,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<RepositorySourceReader, PhysicalRootError> {
        reader::open(self, relative, scope, active, Some(request_lease))
    }
}
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl SourceRootBuilder {
    pub(super) fn from_bootstrap(
        file: File,
        reservation: Arc<Reservation>,
        resources: Arc<RepositoryRootResources>,
        backing: Arc<RepositoryRootBacking>,
        scope: Arc<SourceServiceScope>,
        domain: Arc<mount_lease::domain::NativeMountDomain>,
        seed: mount_lease::source::SourceMountSeed,
        opening: SourceArchiveOpening,
        observer: &progress::command::RepositoryWorkspaceRetirementObserver,
    ) -> Result<Self, PhysicalRootError> {
        struct Incoming {
            file: File,
            seed: mount_lease::source::SourceMountSeed,
            domain: Arc<mount_lease::domain::NativeMountDomain>,
            backing: Arc<RepositoryRootBacking>,
        }
        // Arm actual FD/token custody before any fallible retained admission.
        // In particular, a refused credit cannot refund backing before close.
        let incoming = Incoming {
            file,
            seed,
            domain,
            backing,
        };
        let credit = resources.reserve(
            add(
                add(
                    std::mem::size_of::<Self>(),
                    arc_bytes::<RepositorySourceRoot>()?,
                )?,
                reservation
                    .retained_storage_bytes()
                    .map_err(PhysicalRootError::Protocol)?,
            )?,
            1,
            0,
        )?;
        let mut owner = Self {
            file: incoming.file,
            reservation,
            identity: RootIdentity {
                device: 0,
                inode: 0,
                mount: 0,
            },
            frozen_archive_quota: None,
            resources,
            backing: incoming.backing,
            scope,
            domain: incoming.domain,
            seed: Some(incoming.seed),
            opening,
            credit,
            retirement: observer.worker_guard(),
        };
        check(&owner.scope, &|| true)?;
        check_bank(&owner.scope, &owner.resources)?;
        owner
            .backing
            .matches(&owner.resources, RepositoryWorkspaceMode::Archive)?;
        owner.identity = backing_identity_for_quota(&owner.file, owner.opening.quota())?;
        owner
            .backing
            .bind_source(owner.identity, &owner.reservation)?;
        let io = RootIo::new(&owner.file, limits(&owner.reservation)?)?;
        if io.root_stat()?.st_mode & 0o7777 != 0o755 {
            return Err(PhysicalRootError::Snapshot);
        }
        let mut empty = true;
        io.read_directory(Path::new(""), &|| true, |_, _| {
            empty = false;
            Ok(())
        })?;
        if !empty {
            return Err(PhysicalRootError::Snapshot);
        }
        Ok(owner)
    }
    pub(super) fn check(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        super::check_origin(&self.scope, scope, active)?;
        let native_quota = self
            .frozen_archive_quota
            .map_or_else(|| self.opening.quota(), FrozenArchiveQuota::quota);
        if backing_identity_for_quota(&self.file, native_quota)? != self.identity {
            return Err(PhysicalRootError::RootIdentity);
        }
        Ok(())
    }
    pub(super) fn capture(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<tree::CapturedTree, PhysicalRootError> {
        #[cfg(all(test, feature = "native-probe-observer"))]
        let probe = crate::runtime::probe_observer::capture();
        #[cfg(all(test, feature = "native-probe-observer"))]
        let capture_span = probe
            .as_ref()
            .filter(|_| self.frozen_archive_quota.is_none())
            .and_then(|probe| {
                use crate::runtime::probe_observer::workspace_progress::Stage;
                probe.workspace_progress_span(Stage::SourceInitialManifest)
            });
        self.check(scope, active)?;
        let io = RootIo::new(&self.file, limits(&self.reservation)?)?;
        let captured = tree::capture_native(
            &io,
            &self.reservation,
            &self.resources,
            scope,
            active,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            self.frozen_archive_quota.is_some(),
        )?;
        #[cfg(all(test, feature = "native-probe-observer"))]
        if let Some(span) = capture_span {
            span.finish();
        }
        Ok(captured)
    }
    pub(super) fn seal(
        self,
        paid_state: CapturedSourceState,
        host_observations: PathObservationEpoch,
        scope: &Arc<SourceServiceScope>,
        active: &(dyn Fn() -> bool + Sync),
    ) -> Result<SealedSourceSnapshot, PhysicalRootError> {
        self.check(scope, active)?;
        if !paid_state.matches(&self.reservation, &self.resources) || self.seed.is_some() {
            return Err(PhysicalRootError::Reservation);
        }
        let actual = self.capture(scope, active)?;
        if actual.entries() != paid_state.entries() {
            return Err(PhysicalRootError::Snapshot);
        }
        // The verified immutable State moves into the root intact with its
        // existing credit. The new root allocation and FD have their own debit.
        let credit = self
            .resources
            .reserve(arc_bytes::<RepositorySourceRoot>()?, 1, 0)?;
        let receipt = self.resources.reserve(
            add(
                std::mem::size_of::<SealedSourceSnapshot>(),
                tree::observation_storage(&host_observations)?,
            )?,
            0,
            0,
        )?;
        let anchor = MaterializationPathAnchor::new(
            PathObservationNamespace::Materialization(self.reservation.instance()),
            self.reservation.display_root().clone(),
        )
        .map_err(|_| PhysicalRootError::Reservation)?;
        // Stage only the actual post-reap frames. The root cannot use them
        // until the matching Source backing has committed compaction.
        let verification_frames = self.frozen_archive_quota.and_then(|_| {
            mount_lease::readonly::check_readonly(&self.file).ok()?;
            actual.retain_regular_frames(&self.resources)
        });
        let (state, state_credit) = paid_state.into_parts();
        let root = Arc::new(RepositorySourceRoot {
            file: self.file,
            state,
            identity: self.identity,
            frozen_archive_quota: self.frozen_archive_quota,
            resources: self.resources,
            backing: self.backing,
            origin_scope: self.scope,
            anchor,
            #[cfg(all(test, feature = "installed-cquery-diagnostic"))]
            preview: verification_frames.as_ref().and(actual.preview),
            verification_frames,
            _state_credit: state_credit,
            _credit: credit,
        });
        Ok(SealedSourceSnapshot {
            data: NativeReadViewData::from_source(root)?,
            host_observations,
            _credit: receipt,
        })
    }
}

#[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_source_root/tests.rs"]
mod tests;
