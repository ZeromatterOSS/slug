//! Reuse a credited immutable body after verifying a fresh rooted file.
//! A different repository can contribute only a proved pinned archive emission.
use std::num::NonZeroUsize;
use std::path::Path;

use slug_bzlmod_v2::GeneratedRepositoryArchiveEffect;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;

use super::*;
use crate::runtime::repository_root_io::RootedFrame;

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
        if !Arc::ptr_eq(&self.origin_scope, scope) || self.reservation().lease() != current.lease()
        {
            return None;
        }
        self.archive_body_source(current, resources, archive)
    }

    /// The materializer selects the exact provisional publication in the active
    /// request. This projects only file allocation coverage from its sealed state.
    pub(in crate::runtime) fn published_archive_body_source(
        self: &Arc<Self>,
        publication: &RepositoryWorkspaceRealization,
        current: &Arc<RepositoryWorkspaceReservation>,
        resources: &Arc<RepositoryRootResources>,
        archive: &GeneratedRepositoryArchiveEffect,
    ) -> Option<AcceptedFinalBodySource> {
        if publication.reservation() != self.reservation()
            || !Arc::ptr_eq(publication.final_state(), self.state())
        {
            return None;
        }
        self.archive_body_source(current, resources, archive)
    }

    fn archive_body_source(
        self: &Arc<Self>,
        current: &Arc<RepositoryWorkspaceReservation>,
        resources: &Arc<RepositoryRootResources>,
        archive: &GeneratedRepositoryArchiveEffect,
    ) -> Option<AcceptedFinalBodySource> {
        let prior = self.reservation();
        let digest = archive.expected_sha256()?;
        if self._body_coverage.is_none()
            || !Arc::ptr_eq(&self.resources, resources)
            || prior.workspace() != current.workspace()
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
    source: ComparisonSource<'a>,
    compared: &'a mut usize,
}

#[derive(Clone, Copy)]
enum ComparisonSource<'a> {
    Final {
        source: &'a AcceptedFinalBodySource,
        projected_input: Option<NonZeroUsize>,
    },
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    Projected {
        state: &'a RepositoryWorkspaceState,
        ledger: &'a NativeBodyLedger,
    },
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
            source: ComparisonSource::Final {
                source: self,
                projected_input: None,
            },
            compared,
        })
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    pub(in crate::runtime::repository_physical_root) fn compare_projected_with<'a>(
        &'a self,
        current: &Arc<RepositoryWorkspaceReservation>,
        archive: &GeneratedRepositoryArchiveEffect,
        digest: [u8; 32],
        compared: &'a mut usize,
    ) -> Result<AcceptedBodyComparison<'a>, PhysicalRootError> {
        if self.current.as_ref() != current.as_ref() || archive.expected_sha256() != Some(digest) {
            return Err(PhysicalRootError::Reservation);
        }
        let projected_input = if self.archive_only {
            Some(
                self.prior
                    .archive_emission_origins
                    .as_ref()
                    .and_then(|origins| origins.input(archive, digest))
                    .ok_or(PhysicalRootError::Reservation)?,
            )
        } else {
            None
        };
        Ok(AcceptedBodyComparison {
            source: ComparisonSource::Final {
                source: self,
                projected_input,
            },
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
        match self.source {
            ComparisonSource::Final { source, .. } => {
                archive_emission::ArchiveEmissions::new(&source.prior, archive, digest)
            }
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            ComparisonSource::Projected { .. } => None,
        }
    }

    pub(in crate::runtime::repository_physical_root) fn reuse_archive_content_identity(
        &self,
        transcript: &mut RepositoryWorkspaceTranscript,
        scope: &SourceServiceScope,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        match self.source {
            ComparisonSource::Final { source, .. } => {
                if !source.archive_only
                    && source.current.as_ref() == transcript.reservation().as_ref()
                    && let Some(prior) = &source.prior.pinned_archive_content_identity
                {
                    transcript.reuse_pinned_archive_identity(prior, || check(scope, active))?;
                }
            }
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            ComparisonSource::Projected { .. } => {}
        }
        Ok(())
    }

    pub(in crate::runtime::repository_physical_root) fn capture(
        &mut self,
        candidates: &mut NativeBodyCandidates,
        io: &RootIo<'_>,
        path: &Path,
        framed: &RootedFrame,
        length: usize,
        local: Option<&RepositoryWorkspaceBody>,
        emissions: Option<&archive_emission::ArchiveEmissions>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Option<RepositoryWorkspaceBody>, PhysicalRootError> {
        let Some(text) = path.to_str() else {
            return Ok(None);
        };
        let (entry, proved_emission) = match self.source {
            ComparisonSource::Final {
                source,
                projected_input,
            } => {
                let prior = &source.prior;
                let state = prior.state();
                let Some(index) = state.entry_index(text) else {
                    return Ok(None);
                };
                let proved = projected_input.is_none()
                    && emissions.is_some_and(|proof| proof.covers(prior, index, framed));
                if source.archive_only && !proved {
                    let member = projected_input.is_some_and(|input| {
                        prior
                            .archive_emission_origins
                            .as_ref()
                            .is_some_and(|origins| origins.is_member(input, index))
                    });
                    if !member {
                        return Ok(None);
                    }
                }
                (&state.entries()[index], proved)
            }
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            ComparisonSource::Projected { state, .. } => {
                let Some(entry) = state.entry(text) else {
                    return Ok(None);
                };
                (entry, false)
            }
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
        let lease = match self.source {
            ComparisonSource::Final { source, .. } => source
                .prior
                ._body_coverage
                .as_ref()
                .and_then(|set| set.storage.bodies.get(&key(body)))
                .cloned(),
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            ComparisonSource::Projected { ledger, .. } => ledger.lookup(body, active)?,
        }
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
        } else if !snapshot::body_recovery::observed_equal_in_capture(
            io,
            path,
            framed,
            body,
            scope,
            active,
            &candidates.ledger.origin.resources,
            true,
        )? {
            return Ok(None);
        }
        candidates.ledger.origin.check(active)?;
        let body = lease.body().clone();
        candidates.storage.insert(lease)?;
        Ok(Some(body))
    }
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl<'a> AcceptedBodyComparison<'a> {
    /// The command supplies the first completed state from this lower's producer.
    /// A peer still compares the entire current rooted file before sharing a lease.
    pub(in crate::runtime::repository_physical_root) fn projected(
        state: &'a RepositoryWorkspaceState,
        ledger: &'a NativeBodyLedger,
        compared: &'a mut usize,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        ledger.check_origin(resources, scope, state.reservation(), active)?;
        Ok(Self {
            source: ComparisonSource::Projected { state, ledger },
            compared,
        })
    }
}
