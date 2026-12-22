//! Single-command writer for authenticated generated files. The ordinary
//! workspace driver owns the transcript, retained records and generation.
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
use slug_bzlmod_v2::SourcePreparationNeeds;

use super::*;

pub(super) struct Writer {
    pub(super) reservation: Arc<RepositoryWorkspaceReservationDemand>,
    pub(super) materialized: bool,
    files: usize,
    batches: usize,
}

impl Writer {
    // The caller checks the specific rule against the observed route.
    // Require a fresh, unmixed reservation again at the mutation boundary.
    pub(super) fn reserve(
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<Self, NativeDemandSessionError> {
        let reservation = need
            .workspace_reservations()
            .values()
            .next()
            .ok_or_else(|| refused("missing_generated_reservation"))?;
        if *need != SourcePreparationNeeds::repository_workspace_reservation(reservation.dupe())
            || command
                .repository_results
                .entry_for_repository(reservation.key().repository())
                .is_some()
            || reservation
                .find_in(command.current_workspace_epoch())
                .map_err(|_| refused("foreign_generated_epoch"))?
                .is_some()
            || command.progress_admitted_needs(need, false)? != NativeDemandProgress::Workspaces
        {
            return Err(refused("unexpected_generated_reservation"));
        }
        let writer = Self {
            reservation: reservation.dupe(),
            files: 0,
            batches: 0,
            materialized: false,
        };
        if !writer.transcript(command)?.records().is_empty() {
            return Err(refused("reused_generated_transcript"));
        }
        Ok(writer)
    }

    fn transcript<'a>(
        &self,
        command: &'a NativeDemandCommand<'_>,
    ) -> Result<&'a RepositoryWorkspaceTranscript, NativeDemandSessionError> {
        self.reservation
            .find_in(command.current_workspace_epoch())
            .map_err(|_| refused("foreign_generated_epoch"))?
            .ok_or_else(|| refused("missing_generated_transcript"))
    }

    pub(super) fn advance(
        &mut self,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<(), NativeDemandSessionError> {
        let transcript = self.transcript(command)?;
        if self.materialized || transcript.records().len() != self.files {
            return Err(refused("stale_generated_progress"));
        }
        if !need.repository_materializations().is_empty() {
            locked_query::verify_realization(need, transcript).map_err(refused)?;
            if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Repositories {
                return Err(refused("unexpected_generated_materialization"));
            }
            self.materialized = true;
            return Ok(());
        }
        let offered = locked_query::verify_batch(need, transcript).map_err(refused)?;
        if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Workspaces {
            return Err(refused("unexpected_generated_progress"));
        }
        let actual = self.transcript(command)?.records().len();
        if actual <= self.files || actual - self.files > offered {
            return Err(refused("invalid_generated_record_count"));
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
            return Err(refused("unexpected_generated_successor"));
        }
        Ok(())
    }

    pub(super) fn receipt(&self) -> locked_query::FileReceipt {
        locked_query::FileReceipt {
            files: self.files,
            batches: self.batches,
        }
    }
}
