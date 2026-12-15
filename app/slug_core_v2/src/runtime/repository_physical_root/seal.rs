//! Consuming verification against an already admitted immutable final state.
//! No second tree or file-body copy is built; trusted quiescence is prerequisite.
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::source_preparation::WorkspaceSourceDigestVerification;
use slug_workspace_v2::FileContentDigest;
use slug_workspace_v2::ImageDescriptorBudgetRefusal;

use super::archive_digests::ArchiveFileEvidence;
use super::view_comparison::CommandComparisonWorkspace;
use super::view_comparison::WorkspaceDecoderCredit;
use super::view_comparison::WorkspaceDecoders;
use super::*;
use crate::runtime::repository_root_io::DIRECTORY_READ_BUFFER_BYTES;
use crate::runtime::repository_root_io::FILE_READ_BUFFER_BYTES;
use crate::runtime::repository_root_io::MIN_FILE_READ_BUFFER_BYTES;
use crate::runtime::repository_root_io::RootedFrame;
pub(super) use crate::runtime::repository_root_io::unchanged;

/// Frame from a complete canonical byte comparison on the read-only original
/// backing after reap. The owning receipt table binds it to its exact member.
#[derive(Clone, Copy)]
pub(in crate::runtime) struct ArchiveFileFrame {
    frame: RootedFrame,
    digest: FileContentDigest,
}

impl ArchiveFileFrame {
    pub(super) fn rooted_frame(self) -> RootedFrame {
        self.frame
    }

    pub(in crate::runtime) fn matches(&self, actual: &libc::stat) -> bool {
        self.frame.matches(actual)
    }

    pub(in crate::runtime) fn digest(&self) -> FileContentDigest {
        self.digest
    }
}

/// Covers the final state, its entry allocations and its exact reservation.
/// Body allocations, Source bindings, and the anchor keep their own coverage.
/// The block owns no native authority.
#[derive(Clone, Debug)]
pub(super) struct FinalizedStateStorage {
    storage: slug_workspace_v2::BudgetedImageBlock<Arc<RepositoryWorkspaceState>>,
    bytes: usize,
}

impl FinalizedStateStorage {
    /// The command has already admitted the exact terminal history, including
    /// either the final recorded state or the separately paid default marker
    /// state. Split those existing bytes before any root can reuse them.
    pub(super) fn from_history(
        realization: &RepositoryWorkspaceRealization,
        history: &mut ResourceCredit,
    ) -> Result<Option<Self>, PhysicalRootError> {
        let state = realization.final_state();
        let bytes = realization
            .final_state_shared_storage_bytes()
            .map_err(PhysicalRootError::Protocol)?;
        let portion = history
            .bytes
            .try_split_off(bytes)
            .map_err(|_| PhysicalRootError::Resource)?;
        match portion.freeze_preserving(state.clone()) {
            Ok(storage) => Ok(Some(Self { storage, bytes })),
            Err((_, state, portion)) => {
                drop(state);
                history
                    .bytes
                    .try_absorb(portion)
                    .map_err(|_| PhysicalRootError::Resource)?;
                Ok(None)
            }
        }
    }

    pub(super) fn shared_bytes(&self) -> usize {
        self.bytes
    }

    fn covered_bytes(
        &self,
        state: &Arc<RepositoryWorkspaceState>,
        resources: &RepositoryRootResources,
    ) -> Result<usize, PhysicalRootError> {
        if !Arc::ptr_eq(state, self.storage.get()) || !resources.owns_body_block(&self.storage) {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(self.bytes)
    }
}

// Directory enumeration and file comparison use separate synchronous
// match arms. Keep the directory allowance for the compact file read and
// reserve only the difference for a full read.
const _: () = assert!(
    MIN_FILE_READ_BUFFER_BYTES <= DIRECTORY_READ_BUFFER_BYTES
        && DIRECTORY_READ_BUFFER_BYTES <= FILE_READ_BUFFER_BYTES
);
const VERIFICATION_FULL_READ_EXTRA: usize = FILE_READ_BUFFER_BYTES - DIRECTORY_READ_BUFFER_BYTES;

#[derive(Clone, Copy)]
struct VerificationRead {
    full_buffer: bool,
    lookahead_extra: usize,
}

struct SealVerificationWorking<'a> {
    read: VerificationRead,
    _io: ResourceCredit,
    _decoder: WorkspaceDecoderCredit<'a>,
}

fn admit_verification_working<'a>(
    resources: &Arc<RepositoryRootResources>,
    scope: &SourceServiceScope,
    workspace: Option<&'a mut CommandComparisonWorkspace>,
    needs_decoder: bool,
) -> Result<SealVerificationWorking<'a>, PhysicalRootError> {
    let at_verification = |error: PhysicalRootError| {
        error.at_workspace_allocation(
            scope,
            WorkspaceAllocationPhase::FinalizationVerificationWorking,
        )
    };
    let inline = RepositoryWorkspaceBody::inline_range_comparison_scratch_bytes();
    let decoder = WorkspaceDecoderCredit::admit(
        workspace,
        resources,
        if needs_decoder {
            WorkspaceDecoders::InlineSingle
        } else {
            WorkspaceDecoders::None
        },
    )
    .map_err(at_verification)?;
    // A ready command already covers the stripe. A parked or standalone
    // verifier admits its extra decoder space together with the worker stack.
    let lookahead_extra = RepositoryWorkspaceBody::decode_scratch_bytes()
        .saturating_sub(inline.max(decoder.borrowed_retained_bytes()));
    let bytes = add(
        IO_DIRECTORY_SCRATCH,
        std::mem::size_of::<WorkspaceSourceDigestVerification<'_>>(),
    )?;
    let mut io = resources.reserve(bytes, 3, 0).map_err(at_verification)?;
    let full_buffer = match io.bytes.try_grow_reported(VERIFICATION_FULL_READ_EXTRA) {
        Ok(()) => true,
        // The original reservation already covers the compact read. This
        // optional grow has no Source refusal side effects or reclaim path.
        Err(ImageDescriptorBudgetRefusal::Limit { .. }) => false,
        Err(error) => {
            return Err(at_verification(PhysicalRootError::retained_budget_error(
                error,
            )));
        }
    };
    Ok(SealVerificationWorking {
        read: VerificationRead {
            full_buffer,
            lookahead_extra,
        },
        _io: io,
        _decoder: decoder,
    })
}

pub(super) fn root_state_storage_bytes(
    state: &RepositoryWorkspaceState,
    bodies: Option<&NativeBodySet>,
    resources: &Arc<RepositoryRootResources>,
    scope: &Arc<SourceServiceScope>,
    reservation: &Arc<RepositoryWorkspaceReservation>,
    active: &dyn Fn() -> bool,
) -> Result<usize, PhysicalRootError> {
    let Some(bodies) = bodies else {
        return state
            .storage_partition()
            .map(|partition| partition.owned_bytes())
            .map_err(PhysicalRootError::Protocol);
    };
    bodies.check_origin(resources, scope, reservation, active)?;
    let mut controls = 0;
    state.try_visit_body_allocations(&mut |body| {
        bodies
            .lookup(body, active)?
            .ok_or(PhysicalRootError::Reservation)?;
        // The exact lease pays for the body allocation, including its
        // controls. The state quote charges controls per File occurrence.
        controls = add(controls, body.control_storage_bytes())?;
        Ok::<(), PhysicalRootError>(())
    })?;
    state
        .body_covered_storage_partition()
        .map_err(PhysicalRootError::Protocol)?
        .owned_bytes()
        .checked_sub(controls)
        .ok_or(PhysicalRootError::Reservation)
}

fn exact_reservation_storage(
    left: &Arc<RepositoryWorkspaceReservation>,
    right: &Arc<RepositoryWorkspaceReservation>,
) -> Result<usize, PhysicalRootError> {
    if Arc::ptr_eq(left, right) {
        left.retained_storage_bytes()
            .map_err(PhysicalRootError::Protocol)
    } else {
        Ok(0)
    }
}

pub(super) fn seal(
    mut builder: RepositoryPhysicalRootBuilder,
    realization: &RepositoryWorkspaceRealization,
    dependencies: Arc<NativeReadViewDependencies>,
    bodies: Option<NativeBodySet>,
    final_state_storage: Option<FinalizedStateStorage>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    workspace: Option<&mut CommandComparisonWorkspace>,
) -> Result<Arc<RepositoryPhysicalRoot>, PhysicalRootError> {
    builder.check_origin(scope, active)?;
    if realization.reservation().as_ref() != builder.reservation.as_ref()
        || realization.final_state().reservation().as_ref() != builder.reservation.as_ref()
    {
        return Err(PhysicalRootError::Reservation);
    }
    let state = realization.final_state();
    if !dependencies.covers_state(state) {
        return Err(PhysicalRootError::Reservation);
    }
    let source_dependencies =
        dependencies
            .for_state(state, &builder.resources)
            .map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::FinalizationDependencies,
                )
            })?;
    let sources = SourceLinkSet::for_workspace(
        source_dependencies.owners(),
        &builder.reservation,
        &builder.resources,
        scope,
        active,
    )
    .map_err(|error| error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SourceLinks))?;
    if state.mode() != builder.mode {
        return Err(PhysicalRootError::Mode);
    }
    let retained = root_state_storage_bytes(
        state,
        bodies.as_ref(),
        &builder.resources,
        scope,
        &builder.reservation,
        active,
    )?;
    let anchor_bound = state
        .resolution_anchor_storage_bytes()
        .map_err(PhysicalRootError::Protocol)?;
    let builder_reservation_bytes =
        exact_reservation_storage(state.reservation(), &builder.reservation)?;
    let covered_bytes = match &final_state_storage {
        Some(storage) if bodies.is_some() => storage.covered_bytes(state, &builder.resources)?,
        Some(_) => return Err(PhysicalRootError::Reservation),
        // from_writable_mount already paid for the builder's reservation.
        None => builder_reservation_bytes,
    };
    let retained_state = retained
        .checked_sub(covered_bytes)
        .ok_or(PhysicalRootError::Reservation)?;
    builder
        .credit
        .grow_bytes(add(retained_state, anchor_bound)?)
        .map_err(|error| {
            error.at_workspace_allocation(scope, WorkspaceAllocationPhase::FinalizationRootStorage)
        })?;
    let mut needs_decoder = false;
    for entry in state.entries() {
        check(scope, active)?;
        if let RepositoryWorkspaceNode::File(body) = entry.node()
            && body.contiguous_logical_bytes().is_none()
        {
            needs_decoder = true;
            break;
        }
    }
    let working = admit_verification_working(&builder.resources, scope, workspace, needs_decoder)?;
    let (identity, flags) = builder.sealable_backing()?;
    if identity != builder.identity {
        return Err(PhysicalRootError::RootIdentity);
    }
    let io = RootIo::new(&builder.file, io_limits(builder.mode, &builder.reservation))?;
    let frozen_archive =
        builder.mode == RepositoryWorkspaceMode::Archive && builder.frozen_archive_quota.is_some();
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    let frozen_backing = frozen_archive || builder.frozen_process.is_some();
    #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
    let frozen_backing = frozen_archive;
    if frozen_backing {
        mount_lease::readonly::validate_flags(flags).map_err(PhysicalRootError::mount)?;
    }
    let mut archive_digests = ArchiveDigestReceipts::default();
    let frames = frozen_archive.then_some((&mut archive_digests, &builder.resources));
    let mut source_digest = realization.source_digest_verification();
    verify_impl(
        &io,
        state,
        scope,
        active,
        frames,
        source_digest.as_mut(),
        working.read,
    )?;
    for entry in state.entries() {
        if let RepositoryWorkspaceNode::Link(target) = entry.node() {
            sources
                .classify(&builder.reservation, entry.path(), target)
                .map_err(|error| {
                    error.at_workspace_allocation(scope, WorkspaceAllocationPhase::SourceLinks)
                })?;
        }
    }
    let (identity, flags) = builder.sealable_backing()?;
    if identity != builder.identity {
        return Err(PhysicalRootError::RootIdentity);
    }
    if frozen_backing {
        mount_lease::readonly::validate_flags(flags).map_err(PhysicalRootError::mount)?;
    }
    check(scope, active)?;
    let anchor = state
        .resolution_anchor()
        .map_err(PhysicalRootError::Protocol)?;
    if let Some(source_digest) = source_digest
        && !source_digest.finish(|| check(scope, active))?
    {
        return Err(PhysicalRootError::Snapshot);
    }
    let pinned_archive_content_identity = if frozen_archive && bodies.is_some() {
        realization.pinned_archive_content_identity()
    } else {
        None
    };
    // Complete the rooted verification and digest work before releasing
    // scratch. The emission index and read-view wrapper use their own credit.
    drop(working);
    let archive_emission_origins = if frozen_archive && bodies.is_some() {
        archive_emission::ArchiveEmissionOrigins::from_sealed(realization, &builder.resources)
    } else {
        None
    };
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    let (read_file, archive_overlay) = match builder.mount {
        RepositoryMount::Tmpfs => (ReadRootFile::Tmpfs(builder.file), None),
        RepositoryMount::SealedArchiveOverlay { backing, credit } => {
            builder
                .credit
                .grow_bytes(std::mem::size_of::<SealedArchiveBacking>())
                .map_err(|error| {
                    error.at_workspace_allocation(
                        scope,
                        WorkspaceAllocationPhase::FinalizationRootStorage,
                    )
                })?;
            let read = ReadRootFile::archive(builder.file, credit).map_err(|error| {
                error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::FinalizationRootStorage,
                )
            })?;
            (read, Some(backing))
        }
        RepositoryMount::ArchiveOverlay(_)
        | RepositoryMount::TransitioningArchiveOverlay { .. } => {
            return Err(PhysicalRootError::Mode);
        }
    };
    #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
    let read_file = ReadRootFile::Tmpfs(builder.file);
    let mut root = RepositoryPhysicalRoot {
        read_file,
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        archive_overlay,
        state: state.clone(),
        reservation: builder.reservation,
        identity: builder.identity,
        mode: builder.mode,
        anchor,
        resources: builder.resources,
        backing: builder.backing,
        origin_scope: builder.origin_scope,
        frozen_archive_quota: builder.frozen_archive_quota,
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        frozen_process: builder.frozen_process,
        pinned_archive_content_identity,
        _final_state_storage: final_state_storage,
        source_dependencies,
        archive_emission_origins,
        _body_coverage: bodies,
        archive_digests: Mutex::new(archive_digests),
        credit: builder.credit,
    };
    if root._final_state_storage.is_some() && builder_reservation_bytes != 0 {
        // The root now owns the shared charge. Its state and reservation drop
        // before that charge, including on rollback. Other backing pins have
        // their own credit and may outlive this data root.
        let retained = root
            .credit
            .bytes
            .charged_bytes()
            .checked_sub(builder_reservation_bytes)
            .ok_or(PhysicalRootError::Reservation)?;
        root.credit.shrink_retained_to(retained)?;
    }
    Ok(Arc::new(root))
}

pub(super) fn verify(
    io: &RootIo<'_>,
    state: &RepositoryWorkspaceState,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(), PhysicalRootError> {
    verify_impl(
        io,
        state,
        scope,
        active,
        None,
        None,
        VerificationRead {
            full_buffer: true,
            lookahead_extra: 0,
        },
    )
}

#[inline(never)] // Keep file scratch out of the directory enumeration frame.
fn read_compact_file_contents(
    io: &RootIo<'_>,
    path: &Path,
    active: &dyn Fn() -> bool,
    capture: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<libc::stat> {
    io.read_file_contents_with_buffer(path, active, &mut [0; MIN_FILE_READ_BUFFER_BYTES], capture)
}

fn verify_impl(
    io: &RootIo<'_>,
    state: &RepositoryWorkspaceState,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    mut frames: Option<(&mut ArchiveDigestReceipts, &Arc<RepositoryRootResources>)>,
    mut source_digest: Option<&mut WorkspaceSourceDigestVerification<'_>>,
    read_work: VerificationRead,
) -> Result<(), PhysicalRootError> {
    let running = || active() && scope.check().is_ok();
    let mut joined = [0u8; 4096];
    let mut link = [0u8; 4097];
    let mut observed_entries = 1usize;
    for (index, entry) in state.entries().iter().enumerate() {
        check(scope, active)?;
        let path = Path::new(entry.path());
        let before = io.lstat(path)?;
        check(scope, active)?;
        if (before.st_mode & 0o7777) as u16 != entry.mode() {
            return Err(PhysicalRootError::Snapshot);
        }
        match entry.node() {
            RepositoryWorkspaceNode::Directory => {
                if before.st_mode & libc::S_IFMT != libc::S_IFDIR {
                    return Err(PhysicalRootError::Snapshot);
                }
                let mut visitor_error = None;
                let listed = io.read_directory(path, &running, |name, stat| {
                    let result = (|| {
                        check(scope, active)?;
                        let prefix = entry.path().as_bytes();
                        let slash = usize::from(!prefix.is_empty());
                        let length = add(add(prefix.len(), slash)?, name.as_bytes().len())?;
                        if length > joined.len() {
                            return Err(PhysicalRootError::Snapshot);
                        }
                        joined[..prefix.len()].copy_from_slice(prefix);
                        if slash != 0 {
                            joined[prefix.len()] = b'/';
                        }
                        joined[prefix.len() + slash..length].copy_from_slice(name.as_bytes());
                        let text = std::str::from_utf8(&joined[..length])
                            .map_err(|_| PhysicalRootError::Snapshot)?;
                        let expected = state.entry(text).ok_or(PhysicalRootError::Snapshot)?;
                        if (stat.st_mode & 0o7777) as u16 != expected.mode()
                            || !same_kind(expected.node(), stat)
                        {
                            return Err(PhysicalRootError::Snapshot);
                        }
                        observed_entries = observed_entries
                            .checked_add(1)
                            .filter(|n| *n <= state.entries().len())
                            .ok_or(PhysicalRootError::Snapshot)?;
                        Ok(())
                    })();
                    match result {
                        Ok(()) => Ok(()),
                        Err(error) => {
                            visitor_error = Some(error);
                            Err(io::Error::other(
                                "physical root directory differs from final state",
                            ))
                        }
                    }
                });
                if let Some(error) = visitor_error {
                    return Err(error);
                }
                check(scope, active)?;
                listed?;
                if !unchanged(&before, &io.lstat(path)?) {
                    return Err(PhysicalRootError::Snapshot);
                }
            }
            RepositoryWorkspaceNode::File(body) => {
                if !same_kind(entry.node(), &before)
                    || before.st_size < 0
                    || before.st_size as u64 != body.len() as u64
                {
                    return Err(PhysicalRootError::Snapshot);
                }
                let mut offset = 0usize;
                let mut mismatch = false;
                let read = |compare: &mut dyn FnMut(usize, &[u8]) -> bool| {
                    let capture = |chunk: &[u8]| {
                        let end = offset.checked_add(chunk.len());
                        if end.is_none_or(|end| end > body.len() || !compare(offset, chunk)) {
                            mismatch = true;
                            return Err(io::Error::other(
                                "physical root file differs from final state",
                            ));
                        }
                        offset = end.unwrap();
                        Ok(())
                    };
                    if read_work.full_buffer {
                        io.read_file_contents(path, &running, capture)
                    } else {
                        read_compact_file_contents(io, path, &running, capture)
                    }
                };
                let admit_worker = |stack_bytes: usize| {
                    if body.contiguous_logical_bytes().is_some() {
                        return None;
                    }
                    frames
                        .as_ref()?
                        .1
                        .reserve_body_bytes(stack_bytes.checked_add(read_work.lookahead_extra)?)
                        .ok()
                };
                let (captured, digest) = if let Some(source_digest) = source_digest.as_deref_mut() {
                    source_digest
                        .compare_file(index, frames.is_some(), admit_worker, read)
                        .map_err(PhysicalRootError::Protocol)?
                } else if frames.is_some() {
                    body.with_prefetched_verification_digest(admit_worker, read)
                } else {
                    (body.with_range_comparison(read), None)
                };
                check(scope, active)?;
                if mismatch {
                    return Err(PhysicalRootError::Snapshot);
                }
                let captured = captured?;
                if offset != body.len() || !unchanged(&before, &captured) {
                    return Err(PhysicalRootError::Snapshot);
                }
                if let Some(digest) = digest
                    && let Some((receipts, resources)) = frames.as_mut()
                {
                    let digest = FileContentDigest::new(digest, captured.st_size as u64)
                        .ok_or(PhysicalRootError::Snapshot)?;
                    receipts.insert(
                        index,
                        ArchiveFileEvidence::Sealed(ArchiveFileFrame {
                            frame: (&captured).into(),
                            digest,
                        }),
                        resources,
                    );
                }
            }
            RepositoryWorkspaceNode::Link(target) => {
                if !same_kind(entry.node(), &before) {
                    return Err(PhysicalRootError::Snapshot);
                }
                let actual = io.read_link(path, &mut link)?;
                if actual != target.as_bytes() || !unchanged(&before, &io.lstat(path)?) {
                    return Err(PhysicalRootError::Snapshot);
                }
            }
        }
    }
    check(scope, active)?;
    if observed_entries != state.entries().len() {
        return Err(PhysicalRootError::Snapshot);
    }
    Ok(())
}

fn same_kind(expected: &RepositoryWorkspaceNode, actual: &libc::stat) -> bool {
    match expected {
        RepositoryWorkspaceNode::Directory => actual.st_mode & libc::S_IFMT == libc::S_IFDIR,
        RepositoryWorkspaceNode::File(_) => {
            actual.st_mode & libc::S_IFMT == libc::S_IFREG && actual.st_nlink == 1
        }
        RepositoryWorkspaceNode::Link(_) => actual.st_mode & libc::S_IFMT == libc::S_IFLNK,
    }
}

#[cfg(test)]
#[path = "verification_tests.rs"]
mod verification_tests;

#[test]
fn seal_verification_uses_paid_command_decoder_without_a_second_debit() {
    const LIMIT: usize = 512 * 1024 * 1024;
    const SHORTAGE: usize = 773;
    let bank =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 3, 1).unwrap())
            .unwrap();
    let scope = super::tests::scope();
    let baseline = bank.snapshot().retained_bytes;
    let mut workspace = CommandComparisonWorkspace::new(&bank).unwrap();
    let compact_bytes =
        IO_DIRECTORY_SCRATCH + std::mem::size_of::<WorkspaceSourceDigestVerification<'_>>();
    let io_bytes = compact_bytes + VERIFICATION_FULL_READ_EXTRA;
    let inline = RepositoryWorkspaceBody::inline_range_comparison_scratch_bytes();
    let full_bytes = io_bytes + inline;
    let bare_floor = compact_bytes + inline;

    {
        let bare = admit_verification_working(&bank, &scope, None, true).unwrap();
        assert_eq!(
            bare.read.lookahead_extra,
            RepositoryWorkspaceBody::decode_scratch_bytes() - inline
        );
        assert_eq!(
            bank.snapshot().retained_bytes,
            baseline + 2 * RepositoryWorkspaceBody::decode_scratch_bytes() + full_bytes
        );
        assert_eq!(bank.snapshot().native_fds, 3);
    }
    let pressure = bank
        .reserve(
            LIMIT - bare_floor + SHORTAGE - bank.snapshot().retained_bytes,
            0,
            0,
        )
        .unwrap();
    let used = bank.snapshot().retained_bytes;
    assert!(matches!(
        admit_verification_working(&bank, &scope, None, true),
        Err(PhysicalRootError::ResourceLimit {
            bank: NativeResourceBank::RetainedBytes,
            used,
            requested,
            limit,
        }) if requested == compact_bytes as u64 && used + requested == limit + SHORTAGE as u64
    ));
    let foreign = super::tests::resources();
    assert!(matches!(
        admit_verification_working(&foreign, &scope, Some(&mut workspace), true),
        Err(PhysicalRootError::Reservation)
    ));
    {
        let borrowed =
            admit_verification_working(&bank, &scope, Some(&mut workspace), true).unwrap();
        assert!(borrowed.read.full_buffer);
        assert_eq!(borrowed.read.lookahead_extra, 0);
        assert_eq!(bank.snapshot().retained_bytes, used + io_bytes);
        assert_eq!(bank.snapshot().native_fds, 3);
    }
    assert_eq!(bank.snapshot().retained_bytes, used);
    assert_eq!(bank.snapshot().native_fds, 0);
    workspace.loan(&bank).unwrap();
    drop((pressure, workspace));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
#[test]
fn parked_seal_verification_admits_inline_decoder_and_rooted_io() {
    use crate::runtime::dice::source_service::InstalledCommandClock;

    const LIMIT: usize = 512 * 1024 * 1024;
    let bank =
        RepositoryRootResources::new(RepositoryRootResourceLimits::new(LIMIT, 3, 1).unwrap())
            .unwrap();
    let baseline = bank.snapshot().retained_bytes;
    let reservation = super::native_tests::reservation(Path::new("/seal-working"), 981);
    let scope = SourceServiceScope::new_installed_command(
        reservation.workspace().clone(),
        Default::default(),
        crate::runtime::dice::source_service::SourceServiceLimits::default().into(),
        bank.clone(),
        InstalledCommandClock::BootstrapBuild,
    )
    .unwrap();
    let mut workspace = CommandComparisonWorkspace::new_parked(&bank).unwrap();
    let decoder = RepositoryWorkspaceBody::inline_range_comparison_scratch_bytes();
    let rooted =
        IO_DIRECTORY_SCRATCH + std::mem::size_of::<WorkspaceSourceDigestVerification<'_>>();
    let floor = decoder + rooted;

    for (needs_decoder, room, refusal) in [
        (true, decoder - 1, Some(decoder)),
        (true, floor - 1, Some(rooted)),
        (true, floor, None),
        (false, rooted - 1, Some(rooted)),
        (false, rooted, None),
    ] {
        let pressure = bank
            .reserve(LIMIT - bank.snapshot().retained_bytes - room, 0, 0)
            .unwrap();
        let working =
            admit_verification_working(&bank, &scope, Some(&mut workspace), needs_decoder);
        match (working, refusal) {
            (working, Some(refusal)) => assert!(matches!(
                working,
                Err(PhysicalRootError::ResourceLimitAt {
                    phase: WorkspaceAllocationPhase::FinalizationVerificationWorking,
                    bank: NativeResourceBank::RetainedBytes, used, requested, limit, ..
                }) if requested == refusal as u64 && used + requested == limit + 1
            )),
            (working, None) => {
                let working = working.unwrap();
                assert!(!working.read.full_buffer);
                assert_eq!(bank.snapshot().retained_bytes, LIMIT);
                assert_eq!(bank.snapshot().native_fds, 3);
            }
        }
        assert_eq!(bank.snapshot().retained_bytes, LIMIT - room);
        assert_eq!(bank.snapshot().native_fds, 0);
        assert!(!workspace.ready(&bank).unwrap());
        drop(pressure);
    }
    drop((workspace, scope));
    assert_eq!(bank.snapshot().retained_bytes, baseline);
}

#[test]
fn final_state_rows_follow_both_owners_and_refuse_equal_foreign_state() {
    let workspace = crate::runtime::repository_physical_root::native_tests::reservation(
        Path::new("/final-state-storage"),
        989,
    );
    use compact_str::CompactString;
    use slug_bzlmod_v2::RepositoryWorkspaceEntry;
    use slug_bzlmod_v2::RepositoryWorkspaceResult;
    use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
    use slug_workspace_v2::NormalizedAbsolutePath;

    const LINK: &str = "a-longer-than-inline-repository-symlink-name";
    const TARGET: &str = "/final-state-storage/a-longer-than-inline-symlink-target";
    let logical_names = LINK.len() + TARGET.len();
    let build = |workspace| {
        let mut name = CompactString::new(LINK);
        name.reserve(128);
        let mut target = CompactString::new(TARGET);
        target.reserve(128);
        assert!(name.capacity() > LINK.len() && target.capacity() > TARGET.len());
        let empty = RepositoryWorkspaceTranscript::new(workspace, 0o755).unwrap();
        let request = empty
            .request(RepositoryWorkspaceOperation::Symlink {
                path: LINK.into(),
                target: NormalizedAbsolutePath::new(TARGET).unwrap(),
                source: None,
            })
            .unwrap();
        let root = empty.current().entries()[0].clone();
        let link = RepositoryWorkspaceEntry::new(
            name, 0o777, RepositoryWorkspaceNode::Link(target),
        ).unwrap();
        empty.complete(
            request, RepositoryWorkspaceResult::Unit, RepositoryWorkspaceMode::Archive,
            vec![root, link],
        ).unwrap()
    };
    let foreign_reservation = Arc::new(workspace.as_ref().clone());
    let reservation_bytes = workspace.retained_storage_bytes().unwrap();
    assert_ne!(reservation_bytes, 0);
    let transcript = build(workspace.clone());
    let foreign = build(foreign_reservation.clone());
    let bank = super::tests::resources();
    let other_bank = super::tests::resources();
    let baseline = bank.snapshot().retained_bytes;

    for marker in [false, true] {
        let realize = |transcript: &slug_bzlmod_v2::RepositoryWorkspaceTranscript| {
            if marker {
                transcript.realize_successful_repository_for_seal(1)
            } else {
                transcript.realize_for_seal(1)
            }
            .unwrap()
        };
        let exact = realize(&transcript);
        let equal_foreign = realize(&foreign);
        let state = exact.final_state();
        assert_eq!(state, equal_foreign.final_state());
        assert_eq!(state.entry("REPO.bazel").is_some(), marker);
        assert_eq!(state.reservation(), &foreign_reservation);
        assert_eq!(
            exact_reservation_storage(state.reservation(), &workspace).unwrap(),
            reservation_bytes,
        );
        assert_eq!(
            exact_reservation_storage(state.reservation(), &foreign_reservation).unwrap(),
            0,
        );
        let admitted = exact
            .body_covered_storage_partition()
            .unwrap()
            .owned_bytes();
        let mut history = bank.reserve(admitted, 0, 0).unwrap();
        let storage = FinalizedStateStorage::from_history(&exact, &mut history)
            .unwrap()
            .unwrap();
        let rows = storage.covered_bytes(state, &bank).unwrap();
        let cells = std::mem::size_of::<RepositoryWorkspaceState>()
            + state.entries().len() * std::mem::size_of::<RepositoryWorkspaceEntry>();
        let headers = 4 * std::mem::size_of::<usize>();
        let names = rows - cells - headers - reservation_bytes;
        if marker {
            assert_eq!(names, logical_names);
        } else {
            assert!(names > logical_names);
        }
        assert!(matches!(
            storage.covered_bytes(state, &other_bank),
            Err(PhysicalRootError::Reservation)
        ));
        assert_eq!(history.bytes.charged_bytes(), admitted - rows);
        assert!(matches!(
            storage.covered_bytes(equal_foreign.final_state(), &bank),
            Err(PhysicalRootError::Reservation)
        ));
        let root = storage.clone();
        let charged = storage.storage.charged_bytes();
        drop(exact);
        drop((storage, history));
        assert_eq!(bank.snapshot().retained_bytes, baseline + charged);
        assert_eq!(bank.snapshot().native_fds, 0);
        assert_eq!(bank.snapshot().backing_bytes, 0);
        drop(root);
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }
}
