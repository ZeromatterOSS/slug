//! Same-command witnesses for the first pattern in the pinned rustc_lib
//! filegroup. Loading resolves bin as a package candidate before listing it.
use std::ffi::OsStr;

use slug_bzlmod_v2::HostExternalPackageBoundaryKind;
use slug_bzlmod_v2::HostExternalPackageBoundaryObservationKey;
use slug_bzlmod_v2::HostRepositorySourceInputDispositionView;
use slug_bzlmod_v2::RepositoryWorkspaceEntry;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceRealization;
use slug_loading_v2::HostCanonicalRepositoryLoadRouteObservationKey;
use slug_workspace_v2::PathDirectoryEntries;
use slug_workspace_v2::PathDirectoryEntryKind;
use slug_workspace_v2::PathDirectoryListing;
use slug_workspace_v2::PathDirectoryListingObservationKey;

use super::*;

// Both tables are sorted. Seek directly to the sealed subtree and require
// exact equality, including the end of the listing. No symlink resolution
// or additional match is expected for bin/*.so in this Linux toolchain.
pub(super) fn matches_bin(
    state: &[RepositoryWorkspaceEntry],
    listing: &PathDirectoryEntries,
) -> bool {
    let prefix = "bin/";
    let start = state.partition_point(|entry| entry.path() < prefix);
    let mut remaining = state[start..]
        .iter()
        .map_while(|entry| {
            entry
                .path()
                .strip_prefix(prefix)
                .map(|name| (name, entry.node()))
        })
        .filter(|(name, _)| !name.contains('/'));
    let rows = listing.entries();
    if rows.len() != 10 {
        return false;
    }
    for row in rows {
        let Some((name, RepositoryWorkspaceNode::File(_))) = remaining.next() else {
            return false;
        };
        if row.kind() != PathDirectoryEntryKind::File
            || row.name().as_os_str() != OsStr::new(name)
            || name.ends_with(".so")
        {
            return false;
        }
    }
    remaining.next().is_none()
}

// The original root already asked for lib. These two consumers must
// complete from its observations, without satisfying any further needs.
pub(super) async fn verify(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
    issued: &Arc<RepositoryMaterializationRequest>,
    live: &RepositoryWorkspaceRealization,
) -> Result<(), NativeDemandSessionError> {
    let key = HostCanonicalRepositoryLoadRouteObservationKey::new(
        issued.id.workspace.clone(),
        issued.id.canonical_repo.clone(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(route))) = tx.compute(&key).await else {
        return Err(refused("missing_rust_glob_route"));
    };
    let input = route
        .result()
        .as_ref()
        .as_ref()
        .map_err(|_| refused("invalid_rust_glob_route"))?
        .input();
    let HostRepositorySourceInputDispositionView::Request(request) = input.view().disposition()
    else {
        return Err(refused("missing_rust_glob_request"));
    };
    if !Arc::ptr_eq(request, issued) && !command.repository_requests_equal(request, issued)? {
        return Err(refused("changed_rust_glob_request"));
    }
    let anchor = live
        .final_state()
        .resolution_anchor()
        .map_err(|_| refused("invalid_rust_generation_anchor"))?;
    let demand = |name: &str, op| {
        let path = NormalizedAbsolutePath::new(anchor.root().as_path().join(name))
            .map_err(|_| refused("invalid_rust_generation_path"))?;
        Ok::<_, NativeDemandSessionError>(PathObservationDemand::new(anchor.namespace(), path, op))
    };
    let observed = |epoch: &PathObservationEpoch, key: &PathObservationDemand| {
        epoch
            .get(key)
            .is_some_and(|value| command.path_observations.get(key) == Some(value))
    };
    let bin = demand("bin", PathObservationOperation::Lstat)?;
    let key = HostExternalPackageBoundaryObservationKey::new_canonical(
        input.clone(),
        PackagePath::parse("bin").unwrap(),
    );
    let Ok(SourcePreparationOutcome::Complete(Ok(boundary))) = tx.compute(&key).await else {
        return Err(refused("missing_rust_glob_boundary"));
    };
    if !boundary
        .result()
        .as_ref()
        .is_ok_and(|v| v.kind() == HostExternalPackageBoundaryKind::NoPackage)
        || !observed(boundary.observations(), &bin)
        || !observed(
            boundary.observations(),
            &demand("bin/BUILD.bazel", PathObservationOperation::Lstat)?,
        )
        || !observed(
            boundary.observations(),
            &demand("bin/BUILD", PathObservationOperation::Lstat)?,
        )
    {
        return Err(refused("changed_rust_glob_boundary"));
    }
    let entries = demand("bin", PathObservationOperation::DirectoryEntries)?;
    let key = PathDirectoryListingObservationKey::new_anchored(anchor, bin.path().as_path())
        .map_err(|_| refused("invalid_rust_glob_path"))?;
    let Ok(PathOutcome::Complete(Ok(listing))) = tx.compute(&key).await else {
        return Err(refused("missing_rust_glob_listing"));
    };
    if !observed(listing.observations(), &bin)
        || !observed(listing.observations(), &entries)
        || !matches!((listing.result(), command.path_observations.get(&entries).map(Arc::as_ref)),
            (Ok(PathDirectoryListing::Present(actual)),
             Some(PathObservationResult::DirectoryEntries(PathOperationResult::Present(raw))))
                if actual == raw)
    {
        return Err(refused("changed_rust_glob_listing"));
    }
    Ok(())
}
