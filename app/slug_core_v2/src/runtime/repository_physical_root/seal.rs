//! Consuming verification against an already admitted immutable final state.
//! No second tree or file-body copy is built; trusted quiescence is prerequisite.
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_workspace_v2::FileContentDigest;

use super::archive_digests::ArchiveFileEvidence;
use super::*;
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
    pub(in crate::runtime) fn matches(&self, actual: &libc::stat) -> bool {
        self.frame.matches(actual)
    }

    pub(super) fn digest(&self) -> FileContentDigest {
        self.digest
    }
}

pub(super) fn seal(
    mut builder: RepositoryPhysicalRootBuilder,
    realization: &RepositoryWorkspaceRealization,
    dependencies: Arc<NativeReadViewDependencies>,
    bodies: Option<NativeBodySet>,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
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
    let source_dependencies = dependencies.for_state(state, &builder.resources)?;
    let sources = SourceLinkSet::for_workspace(
        source_dependencies.owners(),
        &builder.reservation,
        &builder.resources,
        scope,
        active,
    )?;
    if state.mode() != builder.mode {
        return Err(PhysicalRootError::Mode);
    }
    // Exact live allocation witnesses cover payloads only. Bare factories keep
    // the original complete bound; neither route authenticates state by pointer.
    let retained = if let Some(bodies) = &bodies {
        bodies.check_origin(&builder.resources, scope, &builder.reservation, active)?;
        state.try_visit_body_allocations(&mut |body| {
            bodies
                .lookup(body, active)?
                .ok_or(PhysicalRootError::Reservation)?;
            Ok::<(), PhysicalRootError>(())
        })?;
        state.body_covered_storage_partition()
    } else {
        state.storage_partition()
    }
    .map_err(PhysicalRootError::Protocol)?;
    let anchor_bound = state
        .resolution_anchor_storage_bytes()
        .map_err(PhysicalRootError::Protocol)?;
    builder
        .credit
        .bytes
        .try_grow(add(retained.owned_bytes(), anchor_bound)?)
        .map_err(|_| PhysicalRootError::Resource)?;
    let _scratch = builder.resources.reserve(
        add(IO_SCRATCH, RepositoryWorkspaceBody::decode_scratch_bytes())?,
        3,
        0,
    )?;
    let (identity, flags) = builder.sealable_backing()?;
    if identity != builder.identity {
        return Err(PhysicalRootError::RootIdentity);
    }
    let io = RootIo::new(&builder.file, io_limits(builder.mode, &builder.reservation))?;
    let frozen_archive =
        builder.mode == RepositoryWorkspaceMode::Archive && builder.frozen_archive_quota.is_some();
    let mut archive_digests = ArchiveDigestReceipts::default();
    let frames = if frozen_archive {
        mount_lease::readonly::validate_flags(flags).map_err(PhysicalRootError::mount)?;
        Some((&mut archive_digests, &builder.resources))
    } else {
        None
    };
    #[cfg(test)]
    let verify_start = std::time::Instant::now();
    let verification = verify_impl(&io, state, scope, active, frames);
    #[cfg(test)]
    if builder.reservation.repository().as_str().starts_with("rules_rust++rust")
        && builder.reservation.repository().as_str().ends_with("_tools")
    {
        let file_bytes: u64 = state.entries().iter().filter_map(|entry| {
            if let RepositoryWorkspaceNode::File(body) = entry.node() { Some(body.len() as u64) } else { None }
        }).sum();
        eprintln!("PINNED_SEAL phase=full_rooted_check owner={} model_bytes={file_bytes} entries={} elapsed_us={} success={}",
            builder.reservation.repository().as_str(), state.entries().len(),
            verify_start.elapsed().as_micros(), verification.is_ok());
    }
    verification?;
    for entry in state.entries() {
        if let RepositoryWorkspaceNode::Link(target) = entry.node() {
            sources.classify(&builder.reservation, entry.path(), target)?;
        }
    }
    let (identity, flags) = builder.sealable_backing()?;
    if identity != builder.identity {
        return Err(PhysicalRootError::RootIdentity);
    }
    if frozen_archive {
        mount_lease::readonly::validate_flags(flags).map_err(PhysicalRootError::mount)?;
    }
    check(scope, active)?;
    let anchor = state
        .resolution_anchor()
        .map_err(PhysicalRootError::Protocol)?;
    let pinned_archive_content_identity = if frozen_archive && bodies.is_some() {
        realization.pinned_archive_content_identity()
    } else {
        None
    };
    let archive_emission_origins = if frozen_archive && bodies.is_some() {
        archive_emission::ArchiveEmissionOrigins::from_sealed(realization, &builder.resources)
    } else {
        None
    };
    Ok(Arc::new(RepositoryPhysicalRoot {
        file: builder.file,
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        archive_overlay: match builder.mount {
            RepositoryMount::Tmpfs => None,
            RepositoryMount::SealedArchiveOverlay(backing) => Some(backing),
            RepositoryMount::ArchiveOverlay(_)
            | RepositoryMount::TransitioningArchiveOverlay { .. } => {
                return Err(PhysicalRootError::Mode);
            }
        },
        state: state.clone(),
        reservation: builder.reservation,
        identity: builder.identity,
        mode: builder.mode,
        anchor,
        resources: builder.resources,
        backing: builder.backing,
        origin_scope: builder.origin_scope,
        frozen_archive_quota: builder.frozen_archive_quota,
        source_dependencies,
        pinned_archive_content_identity,
        archive_emission_origins,
        _body_coverage: bodies,
        archive_digests: Mutex::new(archive_digests),
        credit: builder.credit,
    }))
}

pub(super) fn verify(
    io: &RootIo<'_>,
    state: &RepositoryWorkspaceState,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(), PhysicalRootError> {
    verify_impl(io, state, scope, active, None)
}

fn verify_impl(
    io: &RootIo<'_>,
    state: &RepositoryWorkspaceState,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    mut frames: Option<(&mut ArchiveDigestReceipts, &Arc<RepositoryRootResources>)>,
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
                let mut sha = (frames.is_some() && body.raw_arc().is_none()).then(Sha256::new);
                let resources = frames.as_ref().map(|(_, resources)| resources.as_ref());
                let captured =
                    snapshot::body_recovery::compare_with_resources(body, resources, |compare| {
                        io.read_file_contents(path, &running, |chunk| {
                            let end = offset.checked_add(chunk.len());
                            if end.is_none_or(|end| end > body.len() || !compare(offset, chunk)) {
                                mismatch = true;
                                return Err(io::Error::other(
                                    "physical root file differs from final state",
                                ));
                            }
                            if let Some(sha) = &mut sha {
                                sha.update(chunk);
                            }
                            offset = end.unwrap();
                            Ok(())
                        })
                    });
                check(scope, active)?;
                if mismatch {
                    return Err(PhysicalRootError::Snapshot);
                }
                let captured = captured?;
                if offset != body.len() || !unchanged(&before, &captured) {
                    return Err(PhysicalRootError::Snapshot);
                }
                if let Some(sha) = sha
                    && let Some((receipts, resources)) = frames.as_mut()
                {
                    let digest =
                        FileContentDigest::new(sha.finalize().into(), captured.st_size as u64)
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
