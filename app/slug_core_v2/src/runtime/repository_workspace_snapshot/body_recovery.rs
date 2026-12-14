//! Refused fresh payloads may reuse only a fully observed same-origin lease.
//! Candidate discovery supplies coverage, never filesystem or semantic authority.
use super::super::body_coverage::NativeBodyRefusal;
use super::*;

pub(super) fn capture_existing(
    io: &RootIo<'_>,
    path: &Path,
    framed: &RootedFrame,
    candidates: &mut NativeBodyCandidates,
    refusal: NativeBodyRefusal,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<RepositoryWorkspaceBody, PhysicalRootError> {
    // This is reached only after the exact fresh-payload bank limit refuses.
    // New deadline/cancellation/IO/frame errors outrank that original Resource.
    check(scope, active)?;
    let original = refusal.error();
    if let Some(mut search) = candidates.recovery(refusal, active)? {
        // next() prepays control and debits the full length against finite work
        // windows before returning a lease. No ledger lock survives this call.
        while let Some(lease) = search.next(active)? {
            if observed_equal_in_capture(
                io,
                path,
                framed,
                lease.body(),
                scope,
                active,
                candidates.ledger().resources(),
                false,
            )? {
                // Keep cursor control credit live through the exact claim and
                // retirement of both temporary lease handles.
                let known = candidates.retain_claimed(lease.body(), &lease, active)?;
                return Ok(known.body().clone());
            }
        }
    }
    Err(original)
}

#[cfg(test)]
pub(super) fn observed_equal(
    io: &RootIo<'_>,
    path: &Path,
    framed: &RootedFrame,
    old: &RepositoryWorkspaceBody,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<bool, PhysicalRootError> {
    observed_equal_with_resources(io, path, framed, old, scope, active, None)
}

/// Admit decoder storage only for the actual packed comparison. Its complete
/// read and any prefetched lookahead join before encoding a replacement body.
pub(in crate::runtime::repository_physical_root) fn observed_equal_in_capture(
    io: &RootIo<'_>,
    path: &Path,
    framed: &RootedFrame,
    old: &RepositoryWorkspaceBody,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    resources: &Arc<RepositoryRootResources>,
    lookahead: bool,
) -> Result<bool, PhysicalRootError> {
    let _decoder = if !old.is_empty() && old.raw_arc().is_none() {
        match resources.reserve(RepositoryWorkspaceBody::decode_scratch_bytes(), 0, 0) {
            Ok(credit) => Some(credit),
            Err(error) => {
                check(scope, active)?;
                return Err(error.at_workspace_allocation(
                    scope,
                    WorkspaceAllocationPhase::SnapshotCompareDecode,
                ));
            }
        }
    } else {
        None
    };
    observed_equal_with_resources(
        io,
        path,
        framed,
        old,
        scope,
        active,
        lookahead.then_some(resources.as_ref()),
    )
}

/// The caller owns any packed decoder credit. Focused RootIo tests can prepay
/// it directly. Lookahead separately admits its worker stack from this bank.
pub(super) fn observed_equal_with_resources(
    io: &RootIo<'_>,
    path: &Path,
    framed: &RootedFrame,
    old: &RepositoryWorkspaceBody,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    resources: Option<&RepositoryRootResources>,
) -> Result<bool, PhysicalRootError> {
    let mut same = true;
    compare_with_resources(old, resources, |compare| {
        read_framed_contents(
            io,
            path,
            framed,
            old.len(),
            scope,
            active,
            |offset, chunk| {
                #[cfg(all(test, feature = "native-probe-observer"))]
                if !offset.is_multiple_of(slug_bzlmod_v2::REPOSITORY_WORKSPACE_BODY_CHUNK_BYTES) {
                    crate::runtime::probe_observer::snapshot_work::record_unaligned_comparison_chunk();
                }
                // Complete the framed contents stream even after mismatch, preserving
                // every comparison, exact EOF and opened/named-frame validation.
                same &= compare_chunk(compare, offset, chunk);
            },
        )
    })?;
    Ok(same)
}

fn compare_with_resources<R>(
    body: &RepositoryWorkspaceBody,
    resources: Option<&RepositoryRootResources>,
    compare: impl FnOnce(&mut dyn FnMut(usize, &[u8]) -> bool) -> R,
) -> R {
    body.with_prefetched_range_comparison(
        |stack_bytes| resources?.reserve_body_bytes(stack_bytes).ok(),
        compare,
    )
}

pub(in crate::runtime::repository_physical_root) fn verify_framed_contents(
    io: &RootIo<'_>,
    path: &Path,
    framed: &RootedFrame,
    length: usize,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(), PhysicalRootError> {
    if usize::try_from(framed.size) == Ok(length) {
        let running = || active() && scope.check().is_ok();
        match io.try_drain_framed_file(path, framed, &running) {
            Ok(None) => {}
            result => {
                check(scope, active)?;
                return result.map(|_| ()).map_err(Into::into);
            }
        }
    }
    read_framed_contents(io, path, framed, length, scope, active, |_, _| {})
}

fn read_framed_contents(
    io: &RootIo<'_>,
    path: &Path,
    framed: &RootedFrame,
    length: usize,
    scope: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
    mut consume: impl FnMut(usize, &[u8]),
) -> Result<(), PhysicalRootError> {
    let mut offset = 0usize;
    let running = || active() && scope.check().is_ok();
    let captured = io.read_framed_file_contents(path, framed, &running, |chunk| {
        let end = offset
            .checked_add(chunk.len())
            .ok_or_else(|| io::Error::other("workspace compare overflow"))?;
        if end > length {
            return Err(io::Error::other("workspace comparison grew"));
        }
        consume(offset, chunk);
        offset = end;
        Ok(())
    });
    check(scope, active)?;
    if !captured? || offset != length {
        return Err(PhysicalRootError::Snapshot);
    }
    Ok(())
}

#[inline]
fn compare_chunk(
    compare: &mut dyn FnMut(usize, &[u8]) -> bool,
    offset: usize,
    chunk: &[u8],
) -> bool {
    #[cfg(test)]
    crate::runtime::repository_workspace_comparison_work_for_test::record_call(chunk.len());
    compare(offset, chunk)
}
