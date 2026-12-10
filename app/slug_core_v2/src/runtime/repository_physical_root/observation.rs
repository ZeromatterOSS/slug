//! Borrowed observation custody, minted only from the actual sealed owner.
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceNode;

use super::*;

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
