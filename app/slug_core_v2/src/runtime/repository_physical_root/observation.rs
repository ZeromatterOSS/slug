//! Borrowed observation custody, minted only from the actual sealed owner.
use std::path::Path;

use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_workspace_v2::FileContentDigest;

use super::*;

/// Contains its own RootIo borrow, so an expected body cannot be paired with
/// another root's descriptor. No File, callback or constructor escapes here.
pub(in crate::runtime) struct SealedGeneralObservation<'a> {
    root: &'a RepositoryPhysicalRoot,
    io: RootIo<'a>,
    scope: &'a Arc<SourceServiceScope>,
    active: &'a dyn Fn() -> bool,
    prior: Option<&'a RepositoryPhysicalRoot>,
}
impl<'a> SealedGeneralObservation<'a> {
    pub(super) fn new(
        root: &'a RepositoryPhysicalRoot,
        scope: &'a Arc<SourceServiceScope>,
        active: &'a dyn Fn() -> bool,
        prior: Option<&'a RepositoryPhysicalRoot>,
        stage: Option<crate::runtime::repository_io::physical_roots::StagedWorkspaceRead<'_>>,
    ) -> Result<Self, PhysicalRootError> {
        root.check_observation_scope(scope, active, stage)?;
        Ok(Self {
            io: RootIo::new(&root.file, io_limits(root.mode, &root.reservation))?,
            root,
            scope,
            active,
            prior: prior.filter(|prior| {
                root._body_coverage.is_some()
                    && prior.frozen_archive_quota.is_some()
                    && prior.is_accepted_body_predecessor(&root.reservation, &root.resources)
            }),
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

    /// An observed digest stays with the exact immutable body. No prior
    /// pathname, frame or backing authority is transferred to this root.
    pub(in crate::runtime) fn earned_archive_digest(
        &self,
        relative: &Path,
        body: &RepositoryWorkspaceBody,
    ) -> Option<FileContentDigest> {
        let prior = self.prior?;
        let (entry, previous, _) = prior.canonical_file(relative.to_str()?)?;
        if !body.ptr_eq(previous) {
            return None;
        }
        Some(prior.archive_digest_receipt(entry)?.digest())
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
