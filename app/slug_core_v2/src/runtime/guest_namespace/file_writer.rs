//! Single-command writer for authenticated generated files. The ordinary
//! workspace driver owns the transcript, retained records and generation.
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceReservation;
use slug_bzlmod_v2::RepositoryWorkspaceReservationDemand;
use slug_bzlmod_v2::RepositoryWorkspaceTranscript;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_identity_v2::CanonicalRepoName;

use super::*;

pub(super) struct Writer {
    pub(super) reservation: Arc<RepositoryWorkspaceReservationDemand>,
    pub(super) materialized: bool,
    records: usize,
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
            records: 0,
            files: 0,
            batches: 0,
            materialized: false,
        };
        if !writer.transcript(command)?.records().is_empty() {
            return Err(refused("reused_generated_transcript"));
        }
        Ok(writer)
    }

    pub(super) fn pending_build(
        &self,
        command: &NativeDemandCommand<'_>,
        repo: &str,
        ordinal: usize,
    ) -> Result<PathObservationDemand, NativeDemandSessionError> {
        self.pending_file(command, repo, ordinal, "BUILD.bazel")
    }

    // Remember the exact leaf before any writes. A later package witness
    // must consume that same newly issued file from the original root.
    pub(super) fn pending_file(
        &self,
        command: &NativeDemandCommand<'_>,
        repo: &str,
        ordinal: usize,
        path: &'static str,
    ) -> Result<PathObservationDemand, NativeDemandSessionError> {
        let transcript = self.transcript(command)?;
        let slot = transcript.reservation();
        if slot.repository().as_str() != repo
            || slot.ordinal() != ordinal
            || !transcript.records().is_empty()
        {
            return Err(refused("foreign_pending_build_slot"));
        }
        let file = PathObservationDemand::new(
            PathObservationNamespace::Materialization(slot.instance()),
            NormalizedAbsolutePath::new(slot.display_root().as_path().join(path))
                .map_err(|_| refused("invalid_pending_build_path"))?,
            PathObservationOperation::FileBytes,
        );
        if command.path_observations.get(&file).is_some() {
            return Err(refused("reused_pending_build"));
        }
        Ok(file)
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
        if self.materialized || transcript.records().len() != self.records {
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
        let transcript = self.transcript(command)?;
        let actual = transcript.records().len();
        if actual <= self.records || actual - self.records > offered {
            return Err(refused("invalid_generated_record_count"));
        }
        // A read barrier advances the transcript without adding a file.
        // Check its actual result before permitting another root attempt.
        if self.reservation.key().repository().as_str() == locked_query::JDK_REPO {
            locked_query::verify_jdk_prefix(transcript).map_err(refused)?;
        }
        let writes = transcript.records()[self.records..]
            .iter()
            .filter(|record| {
                matches!(
                    record.request().operation(),
                    RepositoryWorkspaceOperation::File { .. }
                        | RepositoryWorkspaceOperation::Template { .. }
                )
            })
            .count();
        self.records = actual;
        self.files += writes;
        self.batches += usize::from(writes != 0);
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
            records: self.records,
            files: self.files,
            batches: self.batches,
        }
    }
}

// Require the caller's original FileBytes observation before a witness can
// inspect the package. Its bytes must match the command's sealed realization.
pub(super) fn issued_file(
    command: &NativeDemandCommand<'_>,
    demand: &RepositoryWorkspaceReservationDemand,
    path: &'static str,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    let key = demand.key();
    if key.workspace() != command.runtime.repository_materializer.workspace() {
        return Err(refused("foreign_generated_workspace"));
    }
    sealed_file(command, key.repository(), path, |slot| demand.matches(slot))
}

// An earlier writer has already been dropped when a later package loads
// one of its files. Check its slot on the command's still-live realization.
pub(super) fn sealed_file(
    command: &NativeDemandCommand<'_>,
    repository: &CanonicalRepoName,
    path: &'static str,
    matches_slot: impl FnOnce(&RepositoryWorkspaceReservation) -> bool,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    let entry = command
        .repository_results
        .entry_for_repository(repository)
        .ok_or_else(|| refused("missing_generated_generation"))?;
    let issued = command
        .issued_requests
        .get(&entry.request.id)
        .ok_or_else(|| refused("unissued_generated_generation"))?;
    if !Arc::ptr_eq(issued, &entry.request)
        && !command.repository_requests_equal(issued, &entry.request)?
    {
        return Err(refused("changed_generated_request"));
    }
    let RepositoryMaterializationKind::GeneralWorkspace(realization) = &entry.request.kind else {
        return Err(refused("wrong_generated_kind"));
    };
    let reservation = realization.reservation();
    let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
        generation_root,
        observation_instance,
        source_identity,
        path_policy: RepositoryMaterializationPathPolicy::GenerationRoot,
    }) = &entry.result
    else {
        return Err(refused("unsealed_generated_generation"));
    };
    if reservation.workspace() != command.runtime.repository_materializer.workspace()
        || reservation.repository() != repository
        || !matches_slot(reservation)
        || entry.request.validate_general_workspace_binding().is_err()
        || command.current_workspace_epoch().lease() != Some(reservation.lease())
        || *observation_instance != reservation.instance()
        || generation_root.as_os_str() != reservation.display_root().as_path().as_os_str()
        || source_identity != realization.source_identity()
    {
        return Err(refused("foreign_generated_generation"));
    }
    let file = PathObservationDemand::new(
        PathObservationNamespace::Materialization(*observation_instance),
        NormalizedAbsolutePath::new(generation_root.join(path))
            .map_err(|_| refused("invalid_generated_path"))?,
        PathObservationOperation::FileBytes,
    );
    let Some(PathObservationResult::FileBytes(PathOperationResult::Present(bytes))) =
        command.path_observations.get(&file).map(Arc::as_ref)
    else {
        return Err(refused("missing_configured_generated_file"));
    };
    let mode = match (repository.as_str(), path) {
        (locked_query::WINSDK_REPO, _)
        | (locked_query::KOTLIN_REPO, "capabilities.bzl")
        | (locked_query::JDK_REPO, "BUILD.bazel")
        | (locked_query::PYTHON_HUB_REPO, "BUILD.bazel") => 0o644,
        _ => 0o755,
    };
    if !realization.final_state().entry(path).is_some_and(|entry| {
        entry.mode() == mode
            && matches!(entry.node(), RepositoryWorkspaceNode::File(body) if body.equals_slice(bytes))
    }) {
        return Err(refused("changed_generated_file"));
    }
    Ok(file)
}
