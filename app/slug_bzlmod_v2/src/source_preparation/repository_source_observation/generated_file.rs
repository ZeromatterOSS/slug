//! Semantic coordinates for a small authored File in the selected native generation.
use crate::REPOSITORY_WORKSPACE_FILE_FRONTIER_BYTES;
use crate::REPOSITORY_WORKSPACE_FILE_FRONTIER_LIMIT;
use crate::RepositoryWorkspaceMode;
use crate::RepositoryWorkspaceNode;
use crate::RepositoryWorkspaceOperation;
use crate::RepositoryWorkspaceResult;

use super::*;

/// Exact generated File source coordinates. The observation owns the bytes
/// and current physical instance independently of this semantic coordinate.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct VerifiedGeneratedFileSourceCoordinate {
    repository: CanonicalRepoName,
    relative: Arc<PathBuf>,
}

// Both coordinates clone their shared immutable storage.
impl Dupe for VerifiedGeneratedFileSourceCoordinate {}

impl VerifiedGeneratedFileSourceCoordinate {
    pub fn repository(&self) -> &CanonicalRepoName {
        &self.repository
    }

    pub fn relative_path(&self) -> &Arc<PathBuf> {
        &self.relative
    }
}

pub(super) fn verify(
    request: &RepositoryMaterializationRequest,
    materialization: &RepositoryMaterialization,
    resolved: &ResolvedPath,
    relative: &Arc<PathBuf>,
    bytes: &[u8],
) -> Option<VerifiedGeneratedFileSourceCoordinate> {
    if relative.extension() != Some(std::ffi::OsStr::new("bzl")) {
        return None;
    }
    let RepositoryMaterializationKind::GeneralWorkspace(workspace) = &request.kind else {
        return None;
    };
    let RepositoryMaterialization::Immutable {
        canonical_repo,
        generation_root,
        observation_instance,
        path_policy: RepositoryMaterializationPathPolicy::GenerationRoot,
        anchor: Some(anchor),
        ..
    } = materialization
    else {
        return None;
    };
    let reservation = workspace.reservation();
    let namespace = PathObservationNamespace::Materialization(*observation_instance);
    let observed = resolved.requested_path().as_path();
    if canonical_repo != &request.id.canonical_repo
        || canonical_repo != reservation.repository()
        || *observation_instance != reservation.instance()
        || generation_root.as_os_str() != reservation.display_root().as_path().as_os_str()
        || anchor.namespace() != namespace
        || anchor.root().as_path().as_os_str() != generation_root.as_os_str()
        || resolved.namespace() != namespace
        || resolved.content_origin().namespace() != namespace
        || resolved.anchor() != Some(anchor)
        || resolved.content_origin().anchor() != Some(anchor)
        || !anchor.source_anchors().is_empty()
        || !resolved.symlinks().is_empty()
        || observed.as_os_str() != resolved.real_path().as_path().as_os_str()
        || observed.strip_prefix(generation_root).ok()?.as_os_str() != relative.as_os_str()
    {
        return None;
    }
    let ResolvedPathState::Present(stat) = resolved.state() else {
        return None;
    };
    if stat.kind() != PathNodeKind::RegularFile || usize::try_from(stat.size()).ok()? != bytes.len()
    {
        return None;
    }

    let transcript = workspace.transcript();
    let [root] = transcript.initial().entries() else {
        return None;
    };
    let entries = workspace.final_state();
    if !root.path().is_empty()
        || !matches!(root.node(), RepositoryWorkspaceNode::Directory)
        || entries.mode() != RepositoryWorkspaceMode::Archive
        || transcript.records().len() > REPOSITORY_WORKSPACE_FILE_FRONTIER_LIMIT
    {
        return None;
    }
    let relative_text = relative.to_str()?;
    let mut file = None;
    let mut remaining = REPOSITORY_WORKSPACE_FILE_FRONTIER_BYTES;
    for record in transcript.records() {
        let RepositoryWorkspaceOperation::File { path, body, mode } = record.request().operation()
        else {
            return None;
        };
        if !matches!(record.result(), RepositoryWorkspaceResult::Unit) {
            return None;
        }
        remaining = remaining.checked_sub(body.len())?;
        if path.as_str() == relative_text {
            file = Some((body, *mode));
        }
    }
    let (body, mode) = file?;
    let entry = entries.entry(relative_text)?;
    let RepositoryWorkspaceNode::File(final_body) = entry.node() else {
        return None;
    };
    // Both copies are already owned by the selected history. Avoid decoding
    // a packed backing in this source-observation path.
    if entry.mode() != mode
        || (u16::try_from(stat.permissions()).ok()? & 0o7777) != mode
        || body.raw_arc()?.as_ref() != bytes
        || (!body.ptr_eq(final_body) && final_body.raw_arc()?.as_ref() != bytes)
    {
        return None;
    }
    Some(VerifiedGeneratedFileSourceCoordinate {
        repository: canonical_repo.clone(),
        relative: relative.dupe(),
    })
}

#[cfg(test)]
#[path = "generated_file_tests.rs"]
mod tests;
