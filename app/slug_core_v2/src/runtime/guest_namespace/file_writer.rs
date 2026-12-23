//! Single-command writer for authenticated generated files. The ordinary
//! workspace driver owns the transcript, retained records and generation.
use slug_bzlmod_v2::HostSelectedExtensionOwnerKind;
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RepositoryWorkspaceNode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceRealization;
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

// The caller authenticated the selected archive, including its route. At
// reservation it can only accompany the two paths, never another action.
fn license_and_paths(companions: &SourcePreparationNeeds) -> bool {
    let Some(paths) = companions.path_observations() else {
        return false;
    };
    let Some(archive) = companions.repository_materializations().values().next() else {
        return false;
    };
    paths.demands().len() == 2
        && archive.id.canonical_repo.as_str() == "rules_license+"
        && matches!(archive.kind, RepositoryMaterializationKind::Immutable)
        && SourcePreparationNeeds::repository(archive.as_ref().clone())
            .try_union(&SourcePreparationNeeds::path(paths.clone()))
            .is_ok_and(|expected| &expected == companions)
}

// Reuse the singleton proofs for the one writer action. Only the complete
// original frontier is ever handed to progress_admitted_needs.
fn config_action(
    need: &SourcePreparationNeeds,
    companions: &SourcePreparationNeeds,
) -> Option<SourcePreparationNeeds> {
    companions.only_path_observations()?;
    let action = if let Some(demand) = need.workspace_operations().values().next() {
        SourcePreparationNeeds::repository_workspace_operation(demand.clone())
    } else {
        let request = need.repository_materializations().values().next()?;
        if !matches!(
            request.kind,
            RepositoryMaterializationKind::GeneralWorkspace(_)
        ) {
            return None;
        }
        SourcePreparationNeeds::repository(request.as_ref().clone())
    };
    (action.try_union(companions).ok()? == *need).then_some(action)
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
        if *need != SourcePreparationNeeds::repository_workspace_reservation(reservation.dupe()) {
            return Err(refused("unexpected_generated_reservation"));
        }
        Self::reserve_checked(command, need, reservation)
    }

    pub(super) fn reserve_python_config(
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        demand: &Arc<RepositoryWorkspaceReservationDemand>,
        companions: &SourcePreparationNeeds,
    ) -> Result<Self, NativeDemandSessionError> {
        let key = demand.key();
        if key.repository().as_str() != locked_query::PYTHON_CONFIG_REPO
            || key.owner().kind() != HostSelectedExtensionOwnerKind::ModuleExtension
            || key.owner().unique_name().as_str() != "rules_python++config"
            || key.ordinal() != 0
            || !host_reservation::unused(command, demand)
            || !license_and_paths(companions)
            || !SourcePreparationNeeds::repository_workspace_reservation(demand.dupe())
                .try_union(companions)
                .is_ok_and(|expected| &expected == need)
        {
            return Err(refused("unexpected_python_config_reservation"));
        }
        locked_query::verify_python_config_spec(demand.repo_spec()).map_err(refused)?;
        Self::reserve_checked(command, need, demand)
    }

    fn reserve_checked(
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        reservation: &Arc<RepositoryWorkspaceReservationDemand>,
    ) -> Result<Self, NativeDemandSessionError> {
        if command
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
        self.advance_checked(command, need, need)
    }

    pub(super) fn advance_python_config(
        &mut self,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        companions: &SourcePreparationNeeds,
    ) -> Result<(), NativeDemandSessionError> {
        if self.reservation.key().repository().as_str() != locked_query::PYTHON_CONFIG_REPO {
            return Err(refused("foreign_python_config_writer"));
        }
        let action =
            config_action(need, companions).ok_or_else(|| refused("mixed_python_config_action"))?;
        self.advance_checked(command, need, &action)
    }

    fn advance_checked(
        &mut self,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        action: &SourcePreparationNeeds,
    ) -> Result<(), NativeDemandSessionError> {
        let transcript = self.transcript(command)?;
        if self.materialized || transcript.records().len() != self.records {
            return Err(refused("stale_generated_progress"));
        }
        if !need.repository_materializations().is_empty() {
            locked_query::verify_realization(action, transcript).map_err(refused)?;
            if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Repositories {
                return Err(refused("unexpected_generated_materialization"));
            }
            self.materialized = true;
            return Ok(());
        }
        let offered = locked_query::verify_batch(action, transcript).map_err(refused)?;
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

// Prove the generation without requiring a later file observation.
pub(super) fn sealed_generation<'a>(
    command: &'a NativeDemandCommand<'_>,
    repository: &CanonicalRepoName,
    matches_slot: impl FnOnce(&RepositoryWorkspaceReservation) -> bool,
) -> Result<&'a RepositoryWorkspaceRealization, NativeDemandSessionError> {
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
    if reservation.workspace() != command.runtime.repository_materializer.workspace()
        || reservation.repository() != repository
        || !matches_slot(reservation)
        || entry.request.validate_general_workspace_binding().is_err()
        || command.current_workspace_epoch().lease() != Some(reservation.lease())
        || !generation_matches(realization, &entry.result)
    {
        return Err(refused("foreign_generated_generation"));
    }
    Ok(realization)
}

pub(super) fn generation_matches(
    realization: &RepositoryWorkspaceRealization,
    result: &RepositoryMaterializationResult,
) -> bool {
    let slot = realization.reservation();
    matches!(result,
        RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            generation_root,
            observation_instance,
            source_identity,
            path_policy: RepositoryMaterializationPathPolicy::GenerationRoot,
        }) if *observation_instance == slot.instance()
            && generation_root.as_os_str() == slot.display_root().as_path().as_os_str()
            && source_identity == realization.source_identity()
    )
}

// An earlier writer has already been dropped when a later package loads
// one of its files. Check its slot on the command's still-live realization.
pub(super) fn sealed_file(
    command: &NativeDemandCommand<'_>,
    repository: &CanonicalRepoName,
    path: &'static str,
    matches_slot: impl FnOnce(&RepositoryWorkspaceReservation) -> bool,
) -> Result<PathObservationDemand, NativeDemandSessionError> {
    let realization = sealed_generation(command, repository, matches_slot)?;
    let slot = realization.reservation();
    let file = PathObservationDemand::new(
        PathObservationNamespace::Materialization(slot.instance()),
        NormalizedAbsolutePath::new(slot.display_root().as_path().join(path))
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

#[test]
fn locked_python_config_limits_license_and_paths_to_their_own_turn() {
    use slug_bzlmod_v2::RepoRuleId;
    use slug_bzlmod_v2::RepoSpec;
    use slug_bzlmod_v2::RepositoryMaterializationRequestId;
    use slug_bzlmod_v2::RepositoryWorkspaceOperationDemand;
    use slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits;
    use slug_bzlmod_v2::RootModuleBootstrapRequest;
    use slug_workspace_v2::NeedPathObservations;
    use slug_workspace_v2::PathObservationInstanceId;

    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let path = |name: &str| {
        SourcePreparationNeeds::path(NeedPathObservations::singleton(PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(name).unwrap(),
            PathObservationOperation::Lstat,
        )))
    };
    let one = path("/workspace/a");
    let paths = one.try_union(&path("/workspace/b")).unwrap();
    let extra = SourcePreparationNeeds::root_module_bootstrap(RootModuleBootstrapRequest {
        workspace: workspace.clone(),
    });
    let spec = RepoSpec {
        rule_id: RepoRuleId {
            bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:http.bzl")
                .unwrap(),
            rule_name: "http_archive".into(),
        },
        attributes: Arc::default(),
    };
    let archive = SourcePreparationNeeds::repository(RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace: workspace.clone(),
            canonical_repo: CanonicalRepoName::new("rules_license+").unwrap(),
        },
        repo_spec: spec.clone(),
        kind: RepositoryMaterializationKind::Immutable,
    });
    let companions = archive.try_union(&paths).unwrap();
    assert!(license_and_paths(&companions));
    assert!(!license_and_paths(&archive.try_union(&one).unwrap()));
    assert!(!license_and_paths(&companions.try_union(&extra).unwrap()));

    // Envelope checks precede the independent realization and file proofs.
    let repo = CanonicalRepoName::new(locked_query::PYTHON_CONFIG_REPO).unwrap();
    let reservation = RepositoryWorkspaceReservation::new(
        workspace.clone(),
        crate::runtime::dice::physical_root_owner_for_test(),
        repo.clone(),
        0,
        Arc::new(spec.clone()),
        NormalizedAbsolutePath::new("/external/config").unwrap(),
        PathObservationInstanceId::new(1),
        7,
        RepositoryWorkspaceRetentionLimits::new(1, 1024 * 1024, 4096).unwrap(),
    )
    .unwrap();
    let tx = RepositoryWorkspaceTranscript::new(Arc::new(reservation), 0o755).unwrap();
    let realization = SourcePreparationNeeds::repository(RepositoryMaterializationRequest {
        id: RepositoryMaterializationRequestId {
            workspace,
            canonical_repo: repo,
        },
        repo_spec: spec,
        kind: RepositoryMaterializationKind::GeneralWorkspace(tx.realize_for_seal(0).unwrap()),
    });
    let file = tx
        .request(RepositoryWorkspaceOperation::File {
            path: "BUILD".into(),
            body: Vec::<u8>::new().into(),
            mode: 0o755,
        })
        .unwrap();
    let write = SourcePreparationNeeds::repository_workspace_operation(Arc::new(
        RepositoryWorkspaceOperationDemand::new(Arc::new(file), Arc::from([])).unwrap(),
    ));
    for action in [write, realization] {
        let mixed = action.try_union(&paths).unwrap();
        assert_eq!(config_action(&mixed, &paths), Some(action));
        assert!(config_action(&mixed, &one).is_none());
        assert!(config_action(&mixed.try_union(&extra).unwrap(), &paths).is_none());
        let both = mixed.try_union(&archive).unwrap();
        assert!(config_action(&both, &paths).is_none());
        assert!(config_action(&both, &companions).is_none());
        assert!(!license_and_paths(&both));
    }
}
