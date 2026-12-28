//! rules_rust 0.73.0 repository_utils.bzl:1022–1035 and Bazel 9.2
//! tools/build_defs/repo/utils.bzl:491–511 consult HOME before downloading.
//! Only a previously observed missing Host parent can rule out that file.
use slug_bzlmod_v2::RepositoryEnvironmentNameFrontier;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_bzlmod_v2::RepositoryWorkspaceRealization;
use slug_workspace_v2::ResolvedPathObservationKey;
use slug_workspace_v2::ResolvedPathState;

use super::*;

const HOME: &str = "/__slug_module";

fn verify_home(
    env: &RepositoryEnvironmentSnapshot,
    epoch: &PathObservationEpoch,
) -> Result<(), &'static str> {
    // Even an empty NETRC would select the explicit file branch.
    if env.get("NETRC").is_some() || env.get("HOME").map(AsRef::as_ref) != Some(HOME) {
        return Err("unexpected_toolchain_environment");
    }
    let mut missing = false;
    for (key, result) in epoch.observations().iter() {
        if key.namespace() != PathObservationNamespace::Host
            || !key.path().as_path().starts_with(HOME)
        {
            continue;
        }
        if key.path().as_path() != std::path::Path::new(HOME) {
            return Err("unexpected_guest_home_descendant");
        }
        match result.as_ref() {
            PathObservationResult::DirectoryTraversal(PathOperationResult::Missing) => {
                missing = true
            }
            _ => return Err("unexpected_guest_home_observation"),
        }
    }
    missing.then_some(()).ok_or("missing_guest_home_traversal")
}

fn before(command: &NativeDemandCommand<'_>) -> Result<(), NativeDemandSessionError> {
    verify_home(
        &command.inputs.request.repository_environment,
        &command.path_observations,
    )
    .map_err(refused)
}

// The earlier slug_rust_host_tools rule already resolved the same path.
// The witness must finish entirely from the current command's facts.
pub(super) async fn verify_missing(
    tx: &mut dice::DiceTransaction,
    command: &NativeDemandCommand<'_>,
) -> Result<(), NativeDemandSessionError> {
    before(command)?;
    let host = PathObservationNamespace::Host;
    let path = NormalizedAbsolutePath::new("/__slug_module/.netrc").unwrap();
    let key = ResolvedPathObservationKey::new(host, path.clone());
    let Ok(PathOutcome::Complete(Ok(observed))) = tx.compute(&key).await else {
        return Err(refused("unresolved_toolchain_home"));
    };
    let result = observed
        .result()
        .as_ref()
        .map_err(|_| refused("invalid_toolchain_home"))?;
    if result.namespace() != host
        || result.requested_path() != &path
        || result.real_path() != &path
        || result.state() != ResolvedPathState::Missing
        || !result.symlinks().is_empty()
        || !observed
            .observations()
            .observations()
            .iter()
            .all(|(key, value)| {
                key.namespace() == host && command.path_observations.get(key) == Some(value)
            })
    {
        return Err(refused("changed_toolchain_home"));
    }
    verify_home(
        &command.inputs.request.repository_environment,
        observed.observations(),
    )
    .map_err(refused)
}

const FILES_END: usize = rust_archive::COUNT + rust_files::COUNT;

pub(super) struct Run {
    rust: toolchain_pair::RustTranscript,
    compiler: Option<compiler_frontier::Run>,
    issued: Option<Arc<RepositoryMaterializationRequest>>,
    package_paths: usize,
    environment: RepositoryEnvironmentSnapshot,
    known: RepositoryEnvironmentNameFrontier,
}

// In every case inspect the next complete request before stopping.
fn record_limit(goal: ConfiguredGoal) -> Option<usize> {
    match goal {
        ConfiguredGoal::ConsumeToolchainPair => Some(0),
        ConfiguredGoal::ConsumeRustcArchive => Some(1),
        ConfiguredGoal::ConsumeRustToolsArchives => Some(rust_archive::COUNT),
        ConfiguredGoal::ConsumeRustToolsFiles => Some(FILES_END),
        goal if path_limit(goal).is_some() => Some(FILES_END),
        _ => None,
    }
}

// None stops before issuance, Some(0) after issuance but before reads.
fn path_limit(goal: ConfiguredGoal) -> Option<usize> {
    match goal {
        ConfiguredGoal::ConsumeRustToolsGeneration => Some(0),
        ConfiguredGoal::ConsumeRustToolsPackage => Some(rust_package::SOURCE_END),
        ConfiguredGoal::ConsumeRustToolsGlob => Some(rust_package::GLOB_END),
        ConfiguredGoal::ConsumeRustToolsLibraries => Some(rust_package::LIBRARIES_END),
        ConfiguredGoal::ConsumeRustToolsTargets
        | ConfiguredGoal::ConsumeCompilerInputs
        | ConfiguredGoal::ConsumeCompilerProbe
        | ConfiguredGoal::ConsumeCompilerTools
        | ConfiguredGoal::ConsumeCompilerTemplates => Some(rust_package::TARGETS_END),
        _ => None,
    }
}

impl Run {
    pub(super) fn reserve(
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        goal: ConfiguredGoal,
    ) -> Result<Self, NativeDemandSessionError> {
        if record_limit(goal).is_none() {
            return Err(refused("unexpected_toolchain_permit"));
        }
        before(command)?;
        let run = Self {
            compiler: None,
            issued: None,
            package_paths: 0,
            environment: command.inputs.request.repository_environment.clone(),
            known: command.repository_environment_frontier.clone(),
            rust: toolchain_pair::RustTranscript::start(toolchain_pair::Pair::reserve(
                command, need,
            )?),
        };
        run.verify(command)?;
        Ok(run)
    }

    fn verify_environment(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<(), NativeDemandSessionError> {
        if self.environment != command.inputs.request.repository_environment
            || self.known != command.repository_environment_frontier
        {
            return Err(refused("changed_toolchain_environment"));
        }
        Ok(())
    }

    pub(super) fn verify(
        &self,
        command: &NativeDemandCommand<'_>,
    ) -> Result<(), NativeDemandSessionError> {
        self.verify_environment(command)?;
        if let Some(request) = &self.issued {
            let live = self.rust.generation(command, request)?;
            rust_package::next(live, &command.path_observations, self.package_paths)?;
            Ok(())
        } else {
            self.rust.verify(command)
        }
    }

    // Replay completed glob inputs only when the original root has
    // requested the next pattern or filegroup in this transaction.
    pub(super) async fn observe(
        &self,
        tx: &mut dice::DiceTransaction,
        command: &NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
    ) -> Result<Grant, NativeDemandSessionError> {
        let segments = match self.package_paths {
            rust_package::GLOB_END => &rust_glob::SEGMENTS[..1],
            rust_package::LIBRARIES_END => &rust_glob::SEGMENTS[..rust_glob::LIBRARY_SEGMENTS],
            rust_package::TARGETS_END => &rust_glob::SEGMENTS[..],
            _ => return self.verify(command).map(|()| Grant::None),
        };
        self.verify_environment(command)?;
        let request = self
            .issued
            .as_ref()
            .ok_or_else(|| refused("unissued_rust_glob"))?;
        let live = self.rust.generation(command, request)?;
        if self.package_paths == rust_package::TARGETS_END && self.compiler.is_none() {
            next_repository::report_frontier(need, "RUST_PACKAGE")?;
        }
        self.verify(command)?;
        rust_glob::verify(tx, command, request, live, segments).await?;
        if let Some(compiler) = &self.compiler {
            return compiler.observe(tx, command, &self.rust, need).await;
        }
        compiler_environment::verify(command, need)?;
        verify_package_request(live, &command.path_observations, self.package_paths, need)?;
        Ok(Grant::None)
    }

    pub(super) fn verify_search(
        &self,
        command: &NativeDemandCommand<'_>,
        goal: ConfiguredGoal,
    ) -> Result<(), NativeDemandSessionError> {
        let valid = matches!(
            (goal, self.compiler_inputs()),
            (ConfiguredGoal::ConsumeCompilerTools, Some((29, 5)))
                | (ConfiguredGoal::ConsumeCompilerTemplates, Some((29, 5..=8)))
        );
        if !valid
            || self.package_paths != rust_package::TARGETS_END
            || !self.rust.compiler_probes_complete(command)
        {
            return Err(refused("unexpected_compiler_search"));
        }
        self.verify(command)?;
        let request = self
            .issued
            .as_ref()
            .ok_or_else(|| refused("unissued_rust_tools"))?;
        verify_native_owner(command, request, self.rust.generation(command, request)?)
    }

    pub(super) fn compiler_inputs(&self) -> Option<(usize, usize)> {
        self.compiler
            .as_ref()
            .map(|compiler| (compiler.names, self.rust.compiler_len()))
    }

    pub(super) fn materialized(&self) -> bool {
        self.issued.is_some()
    }

    pub(super) fn package_paths(&self) -> usize {
        self.package_paths
    }

    pub(super) fn counts(&self) -> (usize, usize) {
        let records = self.rust.len();
        let archives = records.min(rust_archive::COUNT);
        (archives, records - archives)
    }

    // Each dispatch takes the complete original request. Recompute the
    // root after each archive, file batch, finalization and path observation.
    pub(super) fn advance(
        self,
        command: &mut NativeDemandCommand<'_>,
        need: &SourcePreparationNeeds,
        goal: ConfiguredGoal,
        scope: &source_service::SourceServiceScope,
    ) -> Result<Option<Self>, NativeDemandSessionError> {
        self.verify_environment(command)?;
        let index = self.rust.len();
        let stop = record_limit(goal).ok_or_else(|| refused("unexpected_toolchain_permit"))?;
        let paths = path_limit(goal);
        if index > stop
            || (self.materialized() && paths.is_none())
            || self.package_paths > paths.unwrap_or(0)
        {
            return Err(refused("excess_rust_toolchain_progress"));
        }
        if let Some(compiler) = &self.compiler {
            if self.package_paths != rust_package::TARGETS_END {
                return Err(refused("unexpected_compiler_progress"));
            }
            let request = self
                .issued
                .as_ref()
                .ok_or_else(|| refused("unissued_rust_tools"))?;
            let live = self.rust.generation(command, request)?;
            verify_native_owner(command, request, live)?;
            let Some(rust) = compiler.advance(command, self.rust, need, scope, goal)? else {
                return Ok(None);
            };
            let next = Self { rust, ..self };
            next.verify(command)?;
            return Ok(Some(next));
        }
        let after = match index {
            FILES_END if self.package_paths == rust_package::TARGETS_END => "RUST_TOOLS_TARGETS",
            FILES_END if self.package_paths > rust_package::LIBRARIES_END => "RUST_TARGET_READ",
            FILES_END if self.package_paths == rust_package::LIBRARIES_END => {
                "RUST_TOOLS_LIBRARIES"
            }
            FILES_END if self.package_paths > rust_package::GLOB_END => "RUST_LIBRARY_READ",
            FILES_END if self.package_paths == rust_package::GLOB_END => "RUST_TOOLS_GLOB",
            FILES_END if self.package_paths > rust_package::SOURCE_END => "RUST_GLOB_READ",
            FILES_END if self.package_paths == rust_package::SOURCE_END => "RUST_TOOLS_PACKAGE",
            FILES_END if self.package_paths > 0 => "RUST_PACKAGE_READ",
            FILES_END if self.materialized() => "RUST_TOOLS_GENERATION",
            0 => "TOOLCHAIN_PAIR",
            1 => "RUSTC_ARCHIVE",
            rust_archive::COUNT => "RUST_TOOLS_ARCHIVES",
            FILES_END => "RUST_TOOLS_FILES",
            _ => "RUST_TOOL",
        };
        check_frontier(command, need, after)?;
        if let Some(request) = &self.issued {
            let realization = self.rust.generation(command, request)?;
            verify_native_owner(command, request, realization)?;
            verify_package_request(
                realization,
                &command.path_observations,
                self.package_paths,
                need,
            )?;
            if Some(self.package_paths) == paths {
                if !matches!(
                    goal,
                    ConfiguredGoal::ConsumeCompilerInputs
                        | ConfiguredGoal::ConsumeCompilerProbe
                        | ConfiguredGoal::ConsumeCompilerTools
                        | ConfiguredGoal::ConsumeCompilerTemplates
                ) {
                    return Ok(None);
                }
                let compiler = compiler_frontier::Run::start(command, need, goal)?;
                let next = Self {
                    compiler: Some(compiler),
                    known: command.repository_environment_frontier.clone(),
                    ..self
                };
                next.verify(command)?;
                return Ok(Some(next));
            }
            let prior = scope.snapshot();
            mixed_paths(command, need)?;
            let after = scope.snapshot();
            let decoded = after.decoded_bytes - prior.decoded_bytes;
            eprintln!(
                "SLUG_LOCKED_RUST_PACKAGE_READ index={} decoded={decoded}",
                self.package_paths
            );
            let expected = if self.package_paths + 1 == rust_package::SOURCE_END {
                rust_files::BUILD_LEN as u64
            } else {
                0
            };
            if prior.source_attempts != after.source_attempts
                || prior.transferred_bytes != after.transferred_bytes
                || prior.written_bytes != after.written_bytes
                || decoded != expected
            {
                return Err(refused("unexpected_rust_package_source"));
            }
            let next = Self {
                package_paths: self.package_paths + 1,
                ..self
            };
            next.verify(command)?;
            return Ok(Some(next));
        }
        self.rust.verify(command)?;
        if index == FILES_END {
            let request = need
                .repository_materializations()
                .values()
                .next()
                .filter(|request| {
                    self.rust
                        .pending_realization(command.current_workspace_epoch(), request)
                })
                .ok_or_else(|| refused("unexpected_rust_toolchain_realization"))?;
            verify_mixed(
                need,
                SourcePreparationNeeds::repository(request.as_ref().clone()),
            )?;
            if paths.is_none() {
                return Ok(None);
            }
            let prior = scope.snapshot();
            if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Repositories {
                return Err(refused("unexpected_rust_generation_progress"));
            }
            let after = scope.snapshot();
            if prior.source_attempts != after.source_attempts
                || prior.transferred_bytes != after.transferred_bytes
            {
                return Err(refused("unexpected_rust_generation_source"));
            }
            let next = Self {
                issued: Some(request.clone()),
                ..self
            };
            next.verify(command)?;
            return Ok(Some(next));
        }
        let demand = need
            .workspace_operations()
            .values()
            .next()
            .ok_or_else(|| refused("missing_rust_toolchain_request"))?;
        verify_mixed(
            need,
            SourcePreparationNeeds::repository_workspace_operation(demand.clone()),
        )?;
        if !self.rust.rust_request(command, demand) {
            return Err(refused("unexpected_toolchain_successor"));
        }
        if index == rust_archive::COUNT {
            rust_files::verify(command, demand)?;
            eprintln!(
                "SLUG_LOCKED_RUST_TOOLS_BUDGET attempts={} limit={}",
                scope.snapshot().source_attempts,
                scope.limits().source_attempts,
            );
        } else {
            rust_archive::verify(demand, index)?;
        }
        if index == stop {
            return Ok(None);
        }
        let rust = if index == rust_archive::COUNT {
            let prior = scope.snapshot();
            if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Workspaces {
                return Err(refused("unexpected_rust_file_progress"));
            }
            let after = scope.snapshot();
            if after.source_attempts != prior.source_attempts
                || after.transferred_bytes != prior.transferred_bytes
            {
                return Err(refused("unexpected_rust_file_source"));
            }
            self.rust.after_files(command, demand)?
        } else {
            acquire_archive(command, need, index, scope)?;
            self.rust.after_archive(command, demand)?
        };
        let next = Self { rust, ..self };
        next.verify(command)?;
        Ok(Some(next))
    }
}

fn acquire_archive(
    command: &mut NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    index: usize,
    scope: &source_service::SourceServiceScope,
) -> Result<(), NativeDemandSessionError> {
    let size = rust_archive::size(index).ok_or_else(|| refused("unknown_tool_archive"))?;
    let prior = scope.snapshot();
    if command.progress_admitted_needs(need, false)? != NativeDemandProgress::Workspaces {
        return Err(refused("unexpected_tool_archive_progress"));
    }
    let after = scope.snapshot();
    // The reviewed offline profile has a digest-addressed entry for
    // each tool. Reuse still verifies the entire compressed input.
    let attempts = after.source_attempts - prior.source_attempts;
    let transferred = after.transferred_bytes - prior.transferred_bytes;
    let decoded = after.decoded_bytes - prior.decoded_bytes;
    let written = after.written_bytes - prior.written_bytes;
    if index == 0 {
        eprintln!(
            "SLUG_LOCKED_RUSTC_SOURCE attempts={attempts} transferred={transferred} decoded={decoded} written={written}"
        );
    } else {
        eprintln!(
            "SLUG_LOCKED_RUST_TOOL_SOURCE index={index} attempts={attempts} transferred={transferred} decoded={decoded} written={written}"
        );
    }
    if attempts != 1 || transferred != size {
        return Err(refused("unexpected_tool_archive_source_cost"));
    }
    Ok(())
}

fn check_frontier(
    command: &NativeDemandCommand<'_>,
    need: &SourcePreparationNeeds,
    after: &'static str,
) -> Result<(), NativeDemandSessionError> {
    before(command)?;
    let names = need
        .repository_environment()
        .map_or(0, |env| env.names().len());
    let paths = need.path_observations().map_or(0, |p| p.demands().len());
    eprintln!(
        "SLUG_LOCKED_{after}_STOP environment={names} paths={paths} operations={} reservations={} materializations={}",
        need.workspace_operations().len(),
        need.workspace_reservations().len(),
        need.repository_materializations().len()
    );
    compiler_environment::verify(command, need)
}

fn verify_mixed(
    need: &SourcePreparationNeeds,
    request: SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    let environment = need
        .repository_environment()
        .ok_or_else(|| refused("missing_compiler_environment"))?;
    let expected = SourcePreparationNeeds::environment(environment.clone())
        .try_union(&request)
        .map_err(|_| refused("toolchain_request_conflict"))?;
    if expected != *need {
        return Err(refused("unexpected_toolchain_successor"));
    }
    Ok(())
}

// The result epoch alone does not prove that the command still owns the
// physical root. Select the one live association after the retry drains.
fn verify_native_owner(
    command: &NativeDemandCommand<'_>,
    request: &Arc<RepositoryMaterializationRequest>,
    realization: &RepositoryWorkspaceRealization,
) -> Result<(), NativeDemandSessionError> {
    let selected = command
        .runtime
        .repository_materializer
        .selected_epoch(command.repository_session, std::slice::from_ref(request))
        .map_err(NativeDemandSessionError::Repository)?;
    let repo = &request.id.canonical_repo;
    let entry = command
        .repository_results
        .entry_for_repository(repo)
        .ok_or_else(|| refused("missing_rust_generation"))?;
    if !selected.entry_for_repository(repo).is_some_and(|live| {
        Arc::ptr_eq(&live.request, &entry.request)
            && file_writer::generation_matches(realization, &live.result)
    }) {
        return Err(refused("changed_rust_generation_owner"));
    }
    Ok(())
}

pub(super) fn verify_package_request(
    realization: &RepositoryWorkspaceRealization,
    observed: &PathObservationEpoch,
    completed: usize,
    need: &SourcePreparationNeeds,
) -> Result<(), NativeDemandSessionError> {
    if let Some(next) = rust_package::next(realization, observed, completed)? {
        return verify_mixed(need, SourcePreparationNeeds::path(next));
    }
    let environment = need
        .repository_environment()
        .ok_or_else(|| refused("missing_compiler_environment"))?;
    (need == &SourcePreparationNeeds::environment(environment.clone()))
        .then_some(())
        .ok_or_else(|| refused("unexpected_rust_package_successor"))
}

#[test]
fn locked_rust_tools_archives_preserve_the_earlier_stops() {
    assert_eq!(record_limit(ConfiguredGoal::ConsumePythonPaths), None);
    assert_eq!(record_limit(ConfiguredGoal::ConsumeToolchainPair), Some(0));
    assert_eq!(record_limit(ConfiguredGoal::ConsumeRustcArchive), Some(1));
    assert_eq!(
        record_limit(ConfiguredGoal::ConsumeRustToolsArchives),
        Some(6)
    );
    assert_eq!(record_limit(ConfiguredGoal::ConsumeRustToolsFiles), Some(9));
    assert_eq!(
        record_limit(ConfiguredGoal::ConsumeRustToolsGeneration),
        Some(9)
    );
    assert_eq!(
        record_limit(ConfiguredGoal::ConsumeRustToolsPackage),
        Some(9)
    );
    assert_eq!(record_limit(ConfiguredGoal::ConsumeRustToolsGlob), Some(9));
    assert_eq!(path_limit(ConfiguredGoal::ConsumeRustToolsFiles), None);
    assert_eq!(
        path_limit(ConfiguredGoal::ConsumeRustToolsGeneration),
        Some(0)
    );
    assert_eq!(path_limit(ConfiguredGoal::ConsumeRustToolsPackage), Some(5));
    assert_eq!(path_limit(ConfiguredGoal::ConsumeRustToolsGlob), Some(9));
    assert_eq!(
        record_limit(ConfiguredGoal::ConsumeRustToolsLibraries),
        Some(9)
    );
    assert_eq!(
        path_limit(ConfiguredGoal::ConsumeRustToolsLibraries),
        Some(24)
    );
    assert_eq!(
        record_limit(ConfiguredGoal::ConsumeRustToolsTargets),
        Some(9)
    );
    assert_eq!(
        path_limit(ConfiguredGoal::ConsumeRustToolsTargets),
        Some(37)
    );
}

#[test]
fn locked_toolchain_pair_requires_a_missing_parent_and_no_credential_override() {
    use slug_bzlmod_v2::RepositoryEnvironmentEntry as Entry;
    let snapshot = |entries| RepositoryEnvironmentSnapshot::from_canonical(entries).unwrap();
    let home = Entry::new("HOME", HOME);
    let env = snapshot(vec![home.clone()]);
    let host = PathObservationNamespace::Host;
    let parent = (
        PathObservationDemand::new(
            host,
            NormalizedAbsolutePath::new(HOME).unwrap(),
            PathObservationOperation::DirectoryTraversal,
        ),
        PathObservationResult::DirectoryTraversal(PathOperationResult::Missing),
    );
    let missing = PathObservationEpoch::new([parent.clone()]).unwrap();
    assert!(verify_home(&env, &missing).is_ok());
    assert!(verify_home(&env, &PathObservationEpoch::empty()).is_err());
    for entries in [
        vec![],
        vec![Entry::new("HOME", "")],
        vec![Entry::new("HOME", "/other")],
        vec![home, Entry::new("NETRC", "")],
    ] {
        assert!(verify_home(&snapshot(entries), &missing).is_err());
    }
    for path in [HOME, "/__slug_module/.netrc"] {
        let key = PathObservationDemand::new(
            host,
            NormalizedAbsolutePath::new(path).unwrap(),
            PathObservationOperation::Lstat,
        );
        let row = (
            key,
            PathObservationResult::Lstat(PathOperationResult::Missing),
        );
        assert!(verify_home(&env, &PathObservationEpoch::new([row.clone()]).unwrap()).is_err());
        {
            assert!(
                verify_home(
                    &env,
                    &PathObservationEpoch::new([parent.clone(), row]).unwrap()
                )
                .is_err()
            );
        }
    }
}
