//! Borrowed observation custody, minted only from the actual sealed owner.
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceNode;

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
