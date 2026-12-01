//! Reuse a credited immutable body after verifying a fresh rooted file.
//! A different repository can contribute only a proved pinned archive emission.
use std::path::Path;

use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;

use super::*;

const COMPARISON_BYTES: usize = 1024 * 1024 * 1024;

/// Internal snapshot hint. It exposes no reader, path or origin-scope method.
pub(in crate::runtime) struct AcceptedFinalBodySource {
    prior: Arc<RepositoryPhysicalRoot>,
    current: Arc<RepositoryWorkspaceReservation>,
    archive_only: bool,
}

impl RepositoryPhysicalRoot {
    pub(in crate::runtime) fn accepted_final_body_source(
        self: Arc<Self>,
        current: &Arc<RepositoryWorkspaceReservation>,
        resources: &Arc<RepositoryRootResources>,
    ) -> Option<AcceptedFinalBodySource> {
        self.is_accepted_body_predecessor(current, resources)
            .then(|| AcceptedFinalBodySource {
                prior: self,
                current: current.clone(),
                archive_only: false,
            })
    }

    pub(in crate::runtime::repository_physical_root) fn pinned_archive_body_source(
        self: &Arc<Self>,
        current: &Arc<RepositoryWorkspaceReservation>,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        archive: &GeneratedRepositoryArchiveEffect,
    ) -> Option<AcceptedFinalBodySource> {
        let prior = self.reservation();
        let digest = archive.expected_sha256()?;
        if self._body_coverage.is_none()
            || !Arc::ptr_eq(&self.resources, resources)
            || !Arc::ptr_eq(&self.origin_scope, scope)
            || prior.workspace() != current.workspace()
            || prior.lease() != current.lease()
            || prior.repository() == current.repository()
            || prior.instance() == current.instance()
        {
            return None;
        }
        self.archive_emission_origins
            .as_ref()?
            .input(archive, digest)?;
        Some(AcceptedFinalBodySource {
            prior: self.clone(),
            current: current.clone(),
            archive_only: true,
        })
    }

    pub(in crate::runtime::repository_physical_root) fn is_accepted_body_predecessor(
        &self,
        current: &RepositoryWorkspaceReservation,
        resources: &Arc<RepositoryRootResources>,
    ) -> bool {
        let prior = self.reservation();
        self._body_coverage.is_some()
            && Arc::ptr_eq(&self.resources, resources)
            && prior.workspace() == current.workspace()
            && prior.repository() == current.repository()
            && prior.ordinal() == current.ordinal()
            && prior.owner() == current.owner()
            && prior.instance() != current.instance()
            && prior.lease() != current.lease()
    }
}

pub(in crate::runtime::repository_physical_root) struct AcceptedBodyComparison<'a> {
    source: &'a AcceptedFinalBodySource,
    compared: &'a mut usize,
}

impl AcceptedFinalBodySource {
    pub(in crate::runtime::repository_physical_root) fn has_archive_emissions(&self) -> bool {
        self.prior.archive_emission_origins.is_some()
    }

    pub(in crate::runtime::repository_physical_root) fn compare_with<'a>(
        &'a self,
        current: &Arc<RepositoryWorkspaceReservation>,
        compared: &'a mut usize,
    ) -> Result<AcceptedBodyComparison<'a>, PhysicalRootError> {
        if self.current.as_ref() != current.as_ref() {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(AcceptedBodyComparison {
            source: self,
            compared,
        })
    }
}

impl AcceptedBodyComparison<'_> {
    pub(in crate::runtime::repository_physical_root) fn archive_emissions(
        &self,
        archive: &GeneratedRepositoryArchiveEffect,
        digest: [u8; 32],
    ) -> Option<archive_emission::ArchiveEmissions> {
        archive_emission::ArchiveEmissions::new(&self.source.prior, archive, digest)
    }

    pub(in crate::runtime::repository_physical_root) fn reuse_archive_content_identity(
        &self,
        transcript: &mut RepositoryWorkspaceTranscript,
    ) {
        if !self.source.archive_only
            && self.source.current.as_ref() == transcript.reservation().as_ref()
            && let Some(prior) = &self.source.prior.pinned_archive_content_identity
        {
            transcript.reuse_pinned_archive_identity(prior);
        }
    }

    pub(in crate::runtime::repository_physical_root) fn capture(
        &mut self,
        candidates: &mut NativeBodyCandidates,
        io: &RootIo<'_>,
        path: &Path,
        framed: &libc::stat,
        length: usize,
        local: Option<&RepositoryWorkspaceBody>,
        emissions: Option<&archive_emission::ArchiveEmissions>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<RepositoryWorkspaceBody>, PhysicalRootError> {
        let prior = &self.source.prior;
        let Some(text) = path.to_str() else {
            return Ok(None);
        };
        let proved_emission = emissions.is_some_and(|proof| proof.covers(prior, text, framed));
        if self.source.archive_only && !proved_emission {
            return Ok(None);
        }
        let Some(entry) = prior.state().entry(text) else {
            return Ok(None);
        };
        let RepositoryWorkspaceNode::File(body) = entry.node() else {
            return Ok(None);
        };
        if body.len() != length || local.is_some_and(|local| local.ptr_eq(body)) {
            return Ok(None);
        }
        let Some(next) = self
            .compared
            .checked_add(length)
            .filter(|n| *n <= COMPARISON_BYTES)
        else {
            return Ok(None);
        };
        // Charge the complete candidate length before reading, even on a miss.
        *self.compared = next;
        candidates.ledger.origin.check(active)?;
        let lease = prior
            ._body_coverage
            .as_ref()
            .and_then(|set| set.storage.bodies.get(&key(body)))
            .ok_or(PhysicalRootError::Reservation)?;
        if !body.ptr_eq(lease.body())
            || !candidates.ledger.origin.resources.owns_body_block(&lease.0)
        {
            return Err(PhysicalRootError::Reservation);
        }
        if proved_emission {
            snapshot::body_recovery::verify_framed_contents(
                io, path, framed, length, scope, active,
            )?;
        } else if !snapshot::body_recovery::observed_equal_with_resources(
            io,
            path,
            framed,
            body,
            scope,
            active,
            Some(&candidates.ledger.origin.resources),
        )? {
            return Ok(None);
        }
        candidates.ledger.origin.check(active)?;
        candidates.storage.insert(lease.clone())?;
        Ok(Some(lease.body().clone()))
    }
}
