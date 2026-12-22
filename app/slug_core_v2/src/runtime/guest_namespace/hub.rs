//! Single-command writer for the authenticated crate hub. The ordinary
//! workspace driver owns the transcript, retained records and generation.
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
use slug_bzlmod_v2::SourcePreparationNeeds;

use super::*;

pub(super) struct Hub {
    pub(super) reservation: Arc<RepositoryWorkspaceReservationDemand>,
    pub(super) materialized: bool,
    files: usize,
    batches: usize,
}

impl Hub {
    // Called only after verify_frontier has matched the entire reservation
    // Need against the certificate returned in this command.
    pub(super) fn reserve(
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<Self, NativeDemandSessionError> {
        let reservation = need
            .workspace_reservations()
            .values()
            .next()
            .ok_or_else(|| refused("missing_hub_reservation"))?;
        if reservation
            .find_in(command.current_workspace_epoch())
            .map_err(|_| refused("foreign_hub_epoch"))?
            .is_some()
            || command.progress_admitted_needs(need, false)? != NativeDemandProgress::Workspaces
        {
            return Err(refused("unexpected_hub_reservation"));
        }
        let hub = Self {
            reservation: reservation.dupe(),
            files: 0,
            batches: 0,
            materialized: false,
        };
        if !hub.transcript(command)?.records().is_empty() {
            return Err(refused("reused_hub_transcript"));
        }
        Ok(hub)
    }

    fn transcript<'a>(
        &self,
        command: &'a NativeDemandCommand<'_>,
    ) -> Result<&'a RepositoryWorkspaceTranscript, NativeDemandSessionError> {
        self.reservation
            .find_in(command.current_workspace_epoch())
            .map_err(|_| refused("foreign_hub_epoch"))?
            .ok_or_else(|| refused("missing_hub_transcript"))
    }

    pub(super) fn advance(
        &mut self,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<(), NativeDemandSessionError> {
        let transcript = self.transcript(command)?;
        if self.materialized || transcript.records().len() != self.files {
            return Err(refused("stale_hub_progress"));
        }
        if !need.repository_materializations().is_empty() {
            locked_query::verify_realization(need, transcript).map_err(refused)?;
            if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Repositories {
                return Err(refused("unexpected_hub_materialization"));
            }
            self.materialized = true;
            return Ok(());
        }
        let offered = locked_query::verify_batch(need, transcript).map_err(refused)?;
        if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Workspaces {
            return Err(refused("unexpected_hub_progress"));
        }
        let actual = self.transcript(command)?.records().len();
        if actual <= self.files || actual - self.files > offered {
            return Err(refused("invalid_hub_record_count"));
        }
        self.files = actual;
        self.batches += 1;
        Ok(())
    }

    pub(super) fn check_stop(
        &self,
        need: &SourcePreparationNeeds,
    ) -> Result<(), NativeDemandSessionError> {
        let repo = self.reservation.key().repository();
        if need.selected_extension_process_request().is_some()
            || !need.repository_executes().is_empty()
            || !need.selected_extension_downloads().is_empty()
            || need
                .workspace_reservations()
                .keys()
                .any(|key| key.repository() == repo)
            || need
                .workspace_operations()
                .keys()
                .any(|id| id.reservation().repository() == repo)
            || need
                .repository_materializations()
                .keys()
                .any(|id| &id.canonical_repo == repo)
        {
            return Err(refused("unexpected_hub_successor"));
        }
        eprintln!(
            "SLUG_LOCKED_HUB_STOP reservations={} operations={} materializations={} paths={}",
            need.workspace_reservations().len(),
            need.workspace_operations().len(),
            need.repository_materializations().len(),
            need.path_observations().map_or(0, |p| p.demands().len()),
        );
        Ok(())
    }

    pub(super) fn receipt(&self, path_retries: usize, registry_reads: usize) -> ConfiguredReceipt {
        ConfiguredReceipt {
            path_retries,
            registry_reads,
            ordinal: self.reservation.key().ordinal(),
            hub: Some(locked_query::HubReceipt {
                files: self.files,
                batches: self.batches,
            }),
        }
    }
}
