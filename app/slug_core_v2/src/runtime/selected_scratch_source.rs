//! Normally computed first-process prefixes, consumed only by private staging.
//! Staging storage is neither a materialization namespace nor process scratch.

use std::fs::File;
use std::io;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

use sha2::Digest;
use slug_bzlmod_v2::HostRepositoryLabelPathSource;
use slug_bzlmod_v2::SelectedScratchEntry;
use slug_bzlmod_v2::SelectedScratchOperation;
use slug_bzlmod_v2::SelectedScratchPrefix;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_loading_v2::HostSelectedExtensionScratchPrefixKey;
use slug_loading_v2::ObservedSelectedExtensionScratchPrefix;
use slug_loading_v2::SelectedScratchPreparationDeadline;
use slug_workspace_v2::BudgetedImageBlock;
use slug_workspace_v2::ImageDescriptorBudgetRefusal;
use slug_workspace_v2::ImageDescriptorReservation;

use super::*;
use crate::runtime::input_image;
use crate::runtime::input_image::CaptureStageDirectory;
use crate::runtime::input_image::CaptureStageParent;
use crate::runtime::input_image::LogicalByteReservation;
use crate::runtime::input_image::ScopedImageSource;

#[cfg(all(test, target_os = "linux"))]
#[path = "selected_scratch_source/tests.rs"]
mod tests;

#[derive(Debug)]
enum ScratchSourceFailure {
    Unauthorized,
    Cancelled,
    StaleSource,
    UnsupportedPlatform,
    InvalidPrefix,
    NoProgress,
    RefreshDescriptor {
        stage: &'static str,
        rows: usize,
        refusal: ImageDescriptorBudgetRefusal,
    },
    RefreshCoverage {
        expected: usize,
        observed: usize,
    },
    Io(io::Error),
}
impl fmt::Display for ScratchSourceFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "selected scratch source I/O: {error}"),
            Self::RefreshDescriptor {
                stage,
                rows,
                refusal:
                    ImageDescriptorBudgetRefusal::Limit {
                        used,
                        requested,
                        limit,
                    },
            } => write!(
                f,
                "raw source refresh ({stage}, rows={rows}, debit_bytes={requested}, remaining_bytes={}, limit_bytes={limit})",
                limit - used
            ),
            Self::RefreshDescriptor {
                stage,
                rows,
                refusal,
            } => write!(f, "raw source refresh ({stage}, rows={rows}, {refusal:?})"),
            Self::RefreshCoverage { expected, observed } => write!(
                f,
                "raw source refresh returned different demand coverage (expected_rows={expected}, observed_rows={observed})"
            ),
            _ => write!(f, "selected scratch source: {self:?}"),
        }
    }
}
impl std::error::Error for ScratchSourceFailure {}
fn failure(reason: ScratchSourceFailure) -> NativeDemandSessionError {
    NativeDemandSessionError::Computation(anyhow::Error::new(reason))
}
pub(super) fn is_stale_source(error: &NativeDemandSessionError) -> bool {
    matches!(error, NativeDemandSessionError::Computation(error)
        if matches!(error.downcast_ref::<ScratchSourceFailure>(), Some(ScratchSourceFailure::StaleSource)))
}
fn io_failure(error: io::Error) -> NativeDemandSessionError {
    failure(ScratchSourceFailure::Io(error))
}

struct StageOwner {
    observed: Option<ObservedSelectedExtensionScratchPrefix>,
    // Factory-minted pins preserve real Label roots across command discard.
    sources: Vec<ScopedImageSource>,
    root: File,
    stage: Option<CaptureStageDirectory>,
    logical: Option<LogicalByteReservation>,
}
impl Drop for StageOwner {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(observed) = &self.observed {
            // Restore parent access first. A mode may have removed read,
            // search or write permission from the owner of this private tree.
            for entry in observed.prefix().entries() {
                if let SelectedScratchEntry::Directory { path, mode } = entry {
                    if mode & 0o700 != 0o700 {
                        let _ = fs::restore_directory(&self.root, path.relative());
                    }
                }
            }
        }
        if self
            .stage
            .take()
            .is_some_and(|stage| stage.close().is_err())
        {
            // Storage was not proved removed: do not issue its credit again.
            if let Some(logical) = self.logical.take() {
                std::mem::forget(logical);
            }
        }
    }
}

/// No production path/FD accessor exists. Full immutable provenance and all
/// storage credits remain pinned through the shared allocation's actual Drop.
#[derive(Clone, Dupe)]
pub(super) struct SelectedScratchSourceLease(BudgetedImageBlock<StageOwner>);
impl fmt::Debug for SelectedScratchSourceLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SelectedScratchSourceLease")
            .finish_non_exhaustive()
    }
}
impl SelectedScratchSourceLease {
    pub(super) fn with_read_root<R>(
        &self,
        visitor: impl FnOnce(&File, &ObservedSelectedExtensionScratchPrefix) -> R,
    ) -> R {
        let owner = self.0.get();
        visitor(
            &owner.root,
            owner.observed.as_ref().expect("promoted prefix"),
        )
    }

    #[allow(dead_code)]
    pub(super) fn observed(&self) -> &ObservedSelectedExtensionScratchPrefix {
        self.0.get().observed.as_ref().expect("promoted prefix")
    }
    #[cfg(test)]
    pub(super) fn test_path(&self) -> &Path {
        self.0.get().stage.as_ref().expect("live stage").path()
    }
}

pub(super) struct PreparedStage {
    // Owner drops before credit, including early errors and panic unwinding.
    owner: Option<StageOwner>,
    reservation: Option<ImageDescriptorReservation>,
    attempted: bool,
}
impl PreparedStage {
    pub(super) fn new(
        runtime: &WorkspaceRuntime,
        parent: Option<&CaptureStageParent>,
    ) -> Result<Self, NativeDemandSessionError> {
        #[cfg(target_os = "linux")]
        {
            let reservation = runtime
                .scratch_resources
                .descriptor_budget()
                .try_reserve(4352)
                .map_err(|error| NativeDemandSessionError::InputImage(error.into()))?;
            let stage =
                CaptureStageDirectory::new("slug-selected-prefix-", parent).map_err(io_failure)?;
            let normalized = NormalizedAbsolutePath::new(stage.path().to_owned())
                .map_err(|_| failure(ScratchSourceFailure::Unauthorized))?;
            let root = input_image::open_image_anchor(&normalized)
                .map_err(NativeDemandSessionError::InputImage)?;
            if stage.path().starts_with(&runtime.workspace) {
                return Err(failure(ScratchSourceFailure::Unauthorized));
            }
            Ok(Self {
                owner: Some(StageOwner {
                    observed: None,
                    sources: Vec::new(),
                    root,
                    stage: Some(stage),
                    logical: None,
                }),
                reservation: Some(reservation),
                attempted: false,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (runtime, parent);
            Err(failure(ScratchSourceFailure::UnsupportedPlatform))
        }
    }
    #[cfg(test)]
    pub(in crate::runtime::dice) fn visit_stage_paths(&self, visitor: &mut dyn FnMut(&Path)) {
        if let Some(owner) = &self.owner {
            if let Some(stage) = &owner.stage {
                visitor(stage.path());
            }
        }
    }
    pub(super) fn capture_retaining(
        &mut self,
        command: &NativeDemandCommand<'_>,
        key: &HostSelectedExtensionScratchPrefixKey,
        observed: ObservedSelectedExtensionScratchPrefix,
        reachable: &SelectedWorkspaceDemands,
        deadline: Instant,
    ) -> Result<SelectedScratchSourceLease, NativeDemandSessionError> {
        if self.attempted
            || !self.reservation.as_ref().is_some_and(|r| {
                r.same_budget(command.runtime.scratch_resources.descriptor_budget())
            })
        {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
        verify_current(command, key, &observed, reachable, deadline)?;
        self.attempted = true;
        pin_sources(command, &observed, self, deadline)?;
        self.owner.as_mut().unwrap().logical = Some(
            command
                .runtime
                .image_resources
                .reserve_logical(
                    u64::try_from(observed.prefix().occurrence_bytes())
                        .map_err(|_| failure(ScratchSourceFailure::InvalidPrefix))?,
                )
                .map_err(NativeDemandSessionError::InputImage)?,
        );
        write_prefix(
            &self.owner.as_ref().unwrap().root,
            observed.prefix(),
            command.runtime,
            &|| active(command, deadline),
            #[cfg(test)]
            None,
        )?;
        verify_current(command, key, &observed, reachable, deadline)?;
        self.seal(observed, &|| active(command, deadline))
    }

    fn seal(
        &mut self,
        observed: ObservedSelectedExtensionScratchPrefix,
        active: &dyn Fn() -> Result<(), NativeDemandSessionError>,
    ) -> Result<SelectedScratchSourceLease, NativeDemandSessionError> {
        let owner = self.owner.as_mut().expect("partial scratch owner");
        // Keep the certified modes available to Drop even on a partial seal.
        owner.observed = Some(observed);
        #[cfg(target_os = "linux")]
        for entry in owner
            .observed
            .as_ref()
            .unwrap()
            .prefix()
            .entries()
            .iter()
            .rev()
        {
            if let SelectedScratchEntry::Directory { path, mode } = entry {
                if *mode == 0o755 {
                    continue;
                }
                active()?;
                let directory = fs::directory(&owner.root, path.relative(), false, active)?;
                fs::mode(&directory, *mode)?;
            }
        }
        active()?;
        self.promote()
    }

    fn promote(&mut self) -> Result<SelectedScratchSourceLease, NativeDemandSessionError> {
        let owner = self.owner.take().expect("partial scratch owner");
        match self
            .reservation
            .take()
            .expect("scratch owner credit")
            .freeze_preserving(owner)
        {
            Ok(block) => Ok(SelectedScratchSourceLease(block)),
            Err((error, owner, reservation)) => {
                self.owner = Some(owner);
                self.reservation = Some(reservation);
                Err(NativeDemandSessionError::InputImage(error.into()))
            }
        }
    }
}

pub(super) enum PrefixAttempt {
    Need(slug_bzlmod_v2::SourcePreparationNeeds),
    Complete(
        ObservedSelectedExtensionScratchPrefix,
        NativeDemandTerminalSelection,
    ),
}

#[allow(dead_code)]
impl WorkspaceRuntime {
    pub(super) fn stage_selected_scratch_source(
        &self,
        key: HostSelectedExtensionScratchPrefixKey,
    ) -> Result<SelectedScratchSourceLease, NativeDemandSessionError> {
        self.stage_selected_scratch_source_inner(
            key,
            #[cfg(test)]
            None,
        )
    }

    fn stage_selected_scratch_source_inner(
        &self,
        key: HostSelectedExtensionScratchPrefixKey,
        #[cfg(test)] hook: Option<&dyn Fn(StagePhase) -> Result<(), NativeDemandSessionError>>,
    ) -> Result<SelectedScratchSourceLease, NativeDemandSessionError> {
        if key.workspace().as_path() != self.workspace {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(60);
        let attempts = key
            .policy()
            .limits()
            .max_operations
            .checked_mul(4)
            .and_then(|n| n.checked_add(self.workspace.components().count()))
            .and_then(|n| n.checked_add(key.policy().limits().max_depth))
            .and_then(|n| n.checked_add(6))
            .ok_or_else(|| failure(ScratchSourceFailure::InvalidPrefix))?;
        // This must precede command preflight/normal Label ancestor facts.
        let mut stage = PreparedStage::new(self, None)?;
        #[cfg(test)]
        if let Some(hook) = hook {
            hook(StagePhase::Prepared(
                stage
                    .owner
                    .as_ref()
                    .unwrap()
                    .stage
                    .as_ref()
                    .expect("prepared stage")
                    .path(),
            ))?;
        }
        let mut guard =
            NativeDemandAbortGuard::new(self.begin_native_demand_command()?.into_command());
        let result = (|| {
            for _ in 0..attempts {
                active(guard.command(), deadline)?;
                guard.begin_attempt()?;
                let attempt = self.runtime.block_on(async {
                    tokio::time::timeout_at(
                        tokio::time::Instant::from_std(deadline),
                        prefix_attempt(self, &mut guard, &key, deadline),
                    )
                    .await
                    .map_err(|_| failure(ScratchSourceFailure::Cancelled))?
                });
                // Dropped transaction/future and drained workers precede ALL
                // progress, source I/O, capture, retries and restoration.
                self.runtime.block_on(self.dice.wait_for_idle());
                active(guard.command(), deadline)?;
                match attempt? {
                    PrefixAttempt::Need(need) => {
                        let progress = guard.progress(&need)?;
                        if matches!(
                            progress,
                            NativeDemandProgress::Repositories | NativeDemandProgress::Downloads
                        ) {
                            #[cfg(test)]
                            if let Some(hook) = hook {
                                hook(StagePhase::BeforeRefresh)?;
                            }
                            refresh_after_progress(
                                guard.command.as_mut().expect("live command"),
                                deadline,
                                #[cfg(test)]
                                hook,
                            )?;
                        }
                    }
                    PrefixAttempt::Complete(observed, selected) => {
                        let command = guard.command();
                        let reachable = selected.sidecars().demands();
                        validate(command, &key, &observed, reachable, deadline)?;
                        #[cfg(test)]
                        if let Some(hook) = hook {
                            hook(StagePhase::BeforeCopy)?;
                        }
                        active(command, deadline)?;
                        if !stage
                            .reservation
                            .as_ref()
                            .unwrap()
                            .same_budget(self.scratch_resources.descriptor_budget())
                        {
                            return Err(failure(ScratchSourceFailure::Unauthorized));
                        }
                        pin_sources(command, &observed, &mut stage, deadline)?;
                        verify_current(command, &key, &observed, reachable, deadline)?;
                        stage.owner.as_mut().unwrap().logical = Some(
                            self.image_resources
                                .reserve_logical(
                                    u64::try_from(observed.prefix().occurrence_bytes()).map_err(
                                        |_| failure(ScratchSourceFailure::InvalidPrefix),
                                    )?,
                                )
                                .map_err(NativeDemandSessionError::InputImage)?,
                        );
                        write_prefix(
                            &stage.owner.as_ref().unwrap().root,
                            observed.prefix(),
                            self,
                            &|| active(command, deadline),
                            #[cfg(test)]
                            hook,
                        )?;
                        #[cfg(test)]
                        if let Some(hook) = hook {
                            hook(StagePhase::AfterCopy)?;
                        }
                        verify_current(command, &key, &observed, reachable, deadline)?;
                        drop(selected);
                        return stage.seal(observed, &|| active(command, deadline));
                    }
                }
            }
            Err(failure(ScratchSourceFailure::NoProgress))
        })();
        // Even success is discard-only; lease export waits for restoration.
        let suppression = guard.suppress_attempt();
        let restoration = guard
            .command
            .as_mut()
            .expect("staging command")
            .discard_in_place();
        match restoration {
            Ok(()) => {
                guard.phase = NativeDemandAbortPhase::Closed;
                guard.command = None;
                suppression?;
                if Instant::now() >= deadline {
                    return Err(failure(ScratchSourceFailure::Cancelled));
                }
                result
            }
            Err(error) => {
                guard.phase = NativeDemandAbortPhase::FailClosed;
                Err(error)
            }
        }
    }
}

pub(super) fn active(
    command: &NativeDemandCommand<'_>,
    deadline: Instant,
) -> Result<(), NativeDemandSessionError> {
    command.check_source_scope()?;
    if Instant::now() >= deadline
        || !command
            .runtime
            .repository_materializer
            .session_is_active(command.repository_session)
    {
        return Err(failure(ScratchSourceFailure::Cancelled));
    }
    Ok(())
}

pub(super) fn reserve_raw_refresh<'a>(
    command: &NativeDemandCommand<'_>,
    stage: &'static str,
    mut demands: impl Iterator<Item = &'a PathObservationDemand>,
) -> Result<ImageDescriptorReservation, NativeDemandSessionError> {
    // Pay the raw demand vector, replacement maps and retained Arc/header
    // overlap. There is no image declaration or image observer in this batch.
    let row = std::mem::size_of::<(PathObservationDemand, Arc<PathObservationResult>)>();
    let (rows, charge) = demands.try_fold((0usize, 512usize), |(rows, total), demand| {
        if matches!(demand.operation(), PathObservationOperation::InputImage(_)) {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
        demand
            .path()
            .as_path()
            .as_os_str()
            .len()
            .checked_add(row)
            .and_then(|n| n.checked_mul(16))
            .and_then(|n| total.checked_add(n))
            .map(|charge| (rows + 1, charge))
            .ok_or_else(|| failure(ScratchSourceFailure::InvalidPrefix))
    })?;
    command
        .runtime
        .scratch_resources
        .descriptor_budget()
        .try_reserve_reported(charge)
        .map_err(|refusal| {
            failure(ScratchSourceFailure::RefreshDescriptor {
                stage,
                rows,
                refusal,
            })
        })
}

pub(super) fn repository_execute_refresh_context(
    error: NativeDemandSessionError,
) -> NativeDemandSessionError {
    use crate::runtime::path_observation::PathObservationKernelError;
    use crate::runtime::repository_io::RepositorySessionError;

    let detail: std::borrow::Cow<'static, str> = match &error {
        NativeDemandSessionError::SourceService(cause)
        | NativeDemandSessionError::Repository(
            RepositorySessionError::SourceService(cause)
            | RepositorySessionError::NativeObservation(PathObservationKernelError::SourceService(
                cause,
            )),
        ) => cause.to_string().into(),
        NativeDemandSessionError::Repository(RepositorySessionError::NativeObservation(_)) => {
            "native path observation refused".into()
        }
        NativeDemandSessionError::Repository(RepositorySessionError::NativeWorkspace(_)) => {
            "repository root observation refused".into()
        }
        NativeDemandSessionError::Repository(_) => "repository session refused".into(),
        NativeDemandSessionError::StaleLease => "stale workspace lease".into(),
        NativeDemandSessionError::PathEpoch(_) => "raw epoch construction refused".into(),
        NativeDemandSessionError::Computation(cause) => {
            match cause.downcast_ref::<ScratchSourceFailure>() {
                Some(
                    ScratchSourceFailure::RefreshDescriptor { .. }
                    | ScratchSourceFailure::RefreshCoverage { .. },
                ) => return error,
                Some(ScratchSourceFailure::Cancelled) => "raw observation scope expired".into(),
                Some(ScratchSourceFailure::InvalidPrefix) => {
                    "raw descriptor charge overflow".into()
                }
                Some(ScratchSourceFailure::Unauthorized) => "unauthorized raw observation".into(),
                _ => "source computation refused".into(),
            }
        }
        _ => "source refresh refused".into(),
    };
    NativeDemandSessionError::Computation(anyhow::Error::new(error).context(format!(
        "refreshing source inputs after repository Execute ({detail})"
    )))
}

pub(super) fn refresh_after_progress(
    command: &mut NativeDemandCommand<'_>,
    deadline: Instant,
    #[cfg(test)] hook: Option<&dyn Fn(StagePhase) -> Result<(), NativeDemandSessionError>>,
) -> Result<(), NativeDemandSessionError> {
    active(command, deadline)?;
    let previous = &command.path_observations;
    let _credit = reserve_raw_refresh(command, "observe_raw", previous.observations().keys())?;
    let demands = previous.observations().keys().cloned().collect();
    active(command, deadline)?;
    let fresh = input_image_bridge::observe_raw_command_paths(command, demands)?;
    if fresh.observations().len() != previous.observations().len()
        || fresh
            .observations()
            .keys()
            .zip(previous.observations().keys())
            .any(|(left, right)| left != right)
    {
        return Err(failure(ScratchSourceFailure::RefreshCoverage {
            expected: previous.observations().len(),
            observed: fresh.observations().len(),
        }));
    }
    active(command, deadline)?;
    #[cfg(test)]
    if let Some(hook) = hook {
        hook(StagePhase::Refreshed {
            previous,
            fresh: &fresh,
        })?;
    }
    // Only transport facts change. The next guarded compute derives a NEW
    // normal certificate from this complete epoch; no completed prefix is patched.
    if &fresh != previous {
        command.path_observations = super::preserve_equal_observation_arcs(previous, &fresh);
    }
    Ok(())
}

pub(super) async fn prefix_attempt(
    runtime: &WorkspaceRuntime,
    guard: &mut NativeDemandAbortGuard<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
    deadline: Instant,
) -> Result<PrefixAttempt, NativeDemandSessionError> {
    let mut data = guard.attempt_user_computation_data()?;
    data.data
        .set(SelectedScratchPreparationDeadline::new(deadline));
    let mut updater = runtime.dice.updater_with_data(data);
    guard.inject_attempt(&mut updater)?;
    let mut transaction = runtime.request_revision.commit(updater).await;
    let observed = match slug_loading_v2::compute_selected_scratch_prefix(&mut transaction, key)
        .await
        .map_err(|_| failure(ScratchSourceFailure::InvalidPrefix))?
    {
        SourcePreparationOutcome::Need(need) => {
            guard.seal_retry()?;
            return Ok(PrefixAttempt::Need(need));
        }
        SourcePreparationOutcome::Complete(result) => {
            result.map_err(|_| failure(ScratchSourceFailure::InvalidPrefix))?
        }
    };
    let selected = guard.select_prepared_inputs(&transaction).await?;
    validate(
        guard.command(),
        key,
        &observed,
        selected.sidecars().demands(),
        deadline,
    )?;
    Ok(PrefixAttempt::Complete(observed, selected))
}

pub(super) fn validate(
    command: &NativeDemandCommand<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
    observed: &ObservedSelectedExtensionScratchPrefix,
    reachable: &SelectedWorkspaceDemands,
    deadline: Instant,
) -> Result<(), NativeDemandSessionError> {
    active(command, deadline)?;
    let runtime = command.runtime;
    let prefix = observed.prefix();
    if !observed.matches_key(key)
        || !observed.same_resources(&runtime.scratch_resources)
        || key.workspace().as_path() != runtime.workspace
        || prefix.workspace().as_path() != runtime.workspace
        || prefix.owner() != key.owner()
        || prefix.policy() != key.policy()
        || observed.inputs().owner() != key.owner()
        || observed.inherited_environment() != &command.inputs.request.repository_environment
        || observed.platform()
            != &runtime
                .process_host
                .repository_platform()
                .map_err(|_| failure(ScratchSourceFailure::Unauthorized))?
    {
        return Err(failure(ScratchSourceFailure::Unauthorized));
    }
    for (index, witness) in observed.label_sources().iter().enumerate() {
        active(command, deadline)?;
        let selected = witness.selection();
        let recipe = selected.recipe();
        let image = selected.image_key();
        if !selected.same_budget(runtime.scratch_resources.descriptor_budget())
            || recipe.workspace().as_path() != runtime.workspace
            || witness.event_index() >= prefix.operation_count()
            || index > 0
                && observed.label_sources()[index - 1].event_index() >= witness.event_index()
            || !matches!(prefix.operation_at(witness.event_index()), Some(SelectedScratchOperation::ExternalPath { path })
                if path.event_index() == witness.event_index()
                    && Some(path.spelling()) == selected.selected_file().as_path().to_str())
        {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
        match (recipe.source(), selected.repository()) {
            (HostRepositoryLabelPathSource::Root(root), None)
                if root.as_path() == runtime.workspace
                    && image.namespace() == PathObservationNamespace::Host
                    && image.anchor_root() == root
                    && recipe.label().package().repo().is_root() => {}
            (HostRepositoryLabelPathSource::External(route), Some((request, result))) => {
                let slug_bzlmod_v2::RepositoryMaterialization::Immutable {
                    canonical_repo,
                    repo_spec,
                    generation_root,
                    observation_instance,
                    ..
                } = result
                else {
                    return Err(failure(ScratchSourceFailure::Unauthorized));
                };
                if !route.is_immutable_materialization()
                    || route.workspace().as_path() != runtime.workspace
                    || request.id.workspace.as_path() != runtime.workspace
                    || canonical_repo != &request.id.canonical_repo
                    || canonical_repo != route.canonical_repo()
                    || canonical_repo != recipe.label().package().repo()
                    || repo_spec != &request.repo_spec
                    || image.namespace()
                        != PathObservationNamespace::Materialization(*observation_instance)
                    || image.anchor_root().as_path() != generation_root
                    || !reachable.repository_requests().contains(request)
                {
                    return Err(failure(ScratchSourceFailure::Unauthorized));
                }
            }
            _ => return Err(failure(ScratchSourceFailure::Unauthorized)),
        }
        for (demand, expected) in selected.observations().observations() {
            let scoped = selected.repository().is_some_and(|(request, _)| {
                reachable
                    .repository_validations()
                    .iter()
                    .any(|scope| scope.request() == request && scope.paths().contains(demand))
            });
            if observed.observations().get(demand) != Some(expected)
                || !(reachable.unscoped_paths().contains(demand) || scoped)
            {
                return Err(failure(ScratchSourceFailure::Unauthorized));
            }
        }
    }
    for (index, operation) in prefix.operations().enumerate() {
        active(command, deadline)?;
        if matches!(operation, SelectedScratchOperation::ExternalPath { .. })
            && !observed
                .label_sources()
                .iter()
                .any(|witness| witness.event_index() == index)
        {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
    }
    for operand in prefix.process().arguments() {
        active(command, deadline)?;
        if let Some(path) = operand.external_path() {
            if !matches!(prefix.operation_at(path.event_index()),
                Some(SelectedScratchOperation::ExternalPath { path: issued }) if issued == path)
            {
                return Err(failure(ScratchSourceFailure::Unauthorized));
            }
        }
    }
    for (demand, expected) in observed.observations().observations() {
        active(command, deadline)?;
        if matches!(demand.operation(), PathObservationOperation::InputImage(_)) {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
        let in_closure = reachable.unscoped_paths().contains(demand)
            || reachable.repository_validations().iter().any(|scope| {
                scope.paths().contains(demand)
                    && reachable.repository_requests().contains(scope.request())
            });
        if !in_closure || command.path_observations.get(demand) != Some(expected) {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
    }
    for request in observed.download_requests() {
        active(command, deadline)?;
        if request.workspace().as_path() != runtime.workspace
            || request.owner() != key.owner()
            || !reachable.download_requests().contains(request)
            || !command
                .download_results
                .get(request.owner())
                .is_some_and(|result| result.request() == request)
        {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
    }
    for operation in prefix.operations() {
        active(command, deadline)?;
        if let SelectedScratchOperation::File { blob, .. }
        | SelectedScratchOperation::Download { blob, .. } = operation
        {
            if !blob.same_resources(&runtime.scratch_resources) {
                return Err(failure(ScratchSourceFailure::Unauthorized));
            }
        }
        if let SelectedScratchOperation::Download { blob, path } = operation {
            let verified = blob
                .download()
                .ok_or_else(|| failure(ScratchSourceFailure::Unauthorized))?;
            let request = verified.request();
            if !observed.download_requests().contains(request)
                || request.output().as_path() != Path::new(path.relative())
                || !command
                    .download_results
                    .get(request.owner())
                    .is_some_and(|current| current == verified)
            {
                return Err(failure(ScratchSourceFailure::Unauthorized));
            }
        }
    }
    // Check every reachable materialization binding, including Bzl definition
    // sources that are not issued Label operands. This owner check does no IO.
    for request in reachable.repository_requests() {
        if request.id.workspace.as_path() != runtime.workspace {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
    }
    let epoch_charge = reachable
        .repository_requests()
        .len()
        .checked_mul(4 * 4096 + 512)
        .ok_or_else(|| failure(ScratchSourceFailure::InvalidPrefix))?;
    let _epoch_credit = runtime
        .scratch_resources
        .descriptor_budget()
        .try_reserve(epoch_charge)
        .map_err(|error| NativeDemandSessionError::InputImage(error.into()))?;
    let _current = runtime
        .repository_materializer
        .selected_epoch(command.repository_session, reachable.repository_requests())
        .map_err(NativeDemandSessionError::Repository)?;
    // All known request bindings checked above; no source I/O has occurred.
    Ok(())
}

pub(super) fn pin_sources(
    command: &NativeDemandCommand<'_>,
    observed: &ObservedSelectedExtensionScratchPrefix,
    stage: &mut PreparedStage,
    deadline: Instant,
) -> Result<(), NativeDemandSessionError> {
    let first_root = |index: usize| {
        let selected = observed.label_sources()[index].selection();
        !observed.label_sources()[..index].iter().any(|earlier| {
            let earlier = earlier.selection();
            earlier.image_key().namespace() == selected.image_key().namespace()
                && earlier.image_key().anchor_root() == selected.image_key().anchor_root()
                && earlier.repository() == selected.repository()
        })
    };
    let mut count: usize = 0;
    for index in 0..observed.label_sources().len() {
        active(command, deadline)?;
        if first_root(index) {
            count += 1;
        }
    }
    let charge = count
        .checked_mul(std::mem::size_of::<ScopedImageSource>() + 4 * 4096)
        .ok_or_else(|| failure(ScratchSourceFailure::InvalidPrefix))?;
    stage
        .reservation
        .as_mut()
        .unwrap()
        .try_grow(charge)
        .map_err(|error| NativeDemandSessionError::InputImage(error.into()))?;
    stage
        .owner
        .as_mut()
        .unwrap()
        .sources
        .try_reserve_exact(count)
        .map_err(|_| failure(ScratchSourceFailure::InvalidPrefix))?;
    for (index, witness) in observed.label_sources().iter().enumerate() {
        active(command, deadline)?;
        if !first_root(index) {
            continue;
        }
        let selected = witness.selection();
        stage.owner.as_mut().unwrap().sources.push(
            command
                .runtime
                .repository_materializer
                .image_source(
                    command.repository_session,
                    selected.image_key().namespace(),
                    selected.image_key().anchor_root(),
                    selected.repository(),
                )
                .map_err(NativeDemandSessionError::Repository)?,
        );
    }
    Ok(())
}

pub(super) fn verify_current(
    command: &NativeDemandCommand<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
    observed: &ObservedSelectedExtensionScratchPrefix,
    reachable: &SelectedWorkspaceDemands,
    deadline: Instant,
) -> Result<(), NativeDemandSessionError> {
    validate(command, key, observed, reachable, deadline)?;
    let count = observed.observations().observations().len();
    let charge = count
        .checked_mul(
            std::mem::size_of::<(PathObservationDemand, Arc<PathObservationResult>)>() * 16,
        )
        .and_then(|n| n.checked_add(512))
        .ok_or_else(|| failure(ScratchSourceFailure::InvalidPrefix))?;
    let _credit = command
        .runtime
        .scratch_resources
        .descriptor_budget()
        .try_reserve(charge)
        .map_err(|error| NativeDemandSessionError::InputImage(error.into()))?;
    let fresh = input_image_bridge::observe_command_paths(
        command,
        observed
            .observations()
            .observations()
            .iter()
            .map(|(demand, _)| demand.clone())
            .collect(),
    )?;
    if &fresh != observed.observations() {
        return Err(failure(ScratchSourceFailure::StaleSource));
    }
    let _factory_credit = command
        .runtime
        .scratch_resources
        .descriptor_budget()
        .try_reserve(4 * 4096 + 256)
        .map_err(|error| NativeDemandSessionError::InputImage(error.into()))?;
    // Exact materialization session/request/result checked again via its factory.
    for witness in observed.label_sources() {
        let selected = witness.selection();
        let _pin = command
            .runtime
            .repository_materializer
            .image_source(
                command.repository_session,
                selected.image_key().namespace(),
                selected.image_key().anchor_root(),
                selected.repository(),
            )
            .map_err(NativeDemandSessionError::Repository)?;
    }
    validate(command, key, observed, reachable, deadline)
}

#[cfg(test)]
#[derive(Clone, Copy)]
pub(super) enum StagePhase<'a> {
    Prepared(&'a Path),
    BeforeCopy,
    Chunk,
    AfterCopy,
    BeforeRefresh,
    Refreshed {
        previous: &'a PathObservationEpoch,
        fresh: &'a PathObservationEpoch,
    },
}

fn write_prefix(
    root: &File,
    prefix: &SelectedScratchPrefix,
    runtime: &WorkspaceRuntime,
    active: &dyn Fn() -> Result<(), NativeDemandSessionError>,
    #[cfg(test)] hook: Option<&dyn Fn(StagePhase) -> Result<(), NativeDemandSessionError>>,
) -> Result<(), NativeDemandSessionError> {
    #[cfg(target_os = "linux")]
    {
        let _scratch = runtime
            .scratch_resources
            .descriptor_budget()
            .try_reserve(64 * 1024 + 3 * 4096 + 256)
            .map_err(|error| NativeDemandSessionError::InputImage(error.into()))?;
        for (path, blob, mode) in prefix.seed_files() {
            active()?;
            let mut output = fs::file(root, path, true, active)?;
            let mut hash = sha2::Sha256::new();
            for chunk in blob.bytes().chunks(64 * 1024) {
                active()?;
                let mut remaining = chunk;
                while !remaining.is_empty() {
                    active()?;
                    let written = output.write(remaining).map_err(io_failure)?;
                    if written == 0 {
                        return Err(io_failure(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "staging made no write progress",
                        )));
                    }
                    remaining = &remaining[written..];
                }
                hash.update(chunk);
                #[cfg(test)]
                if let Some(hook) = hook {
                    hook(StagePhase::Chunk)?;
                }
            }
            active()?;
            if blob
                .download()
                .is_some_and(|verified| hash.finalize().as_slice() != verified.request().sha256())
            {
                return Err(failure(ScratchSourceFailure::StaleSource));
            }
            fs::mode(&output, mode)?;
        }
        let mut buffer = [0u8; 64 * 1024];
        for entry in prefix.entries() {
            active()?;
            match entry {
                SelectedScratchEntry::Directory { path, .. } => {
                    fs::directory(root, path.relative(), true, active)?;
                }
                SelectedScratchEntry::File { path, blob, .. } => {
                    let mut file = fs::file(root, path.relative(), false, active)?;
                    let metadata = file.metadata().map_err(io_failure)?;
                    use std::os::unix::fs::PermissionsExt;
                    if metadata.len() != blob.bytes().len() as u64
                        || metadata.permissions().mode() & 0o7777 != entry.mode()
                    {
                        return Err(failure(ScratchSourceFailure::StaleSource));
                    }
                    let mut offset = 0;
                    loop {
                        active()?;
                        let n = file.read(&mut buffer).map_err(io_failure)?;
                        if n == 0 {
                            break;
                        }
                        if blob.bytes().get(offset..offset + n) != Some(&buffer[..n]) {
                            return Err(failure(ScratchSourceFailure::StaleSource));
                        }
                        offset += n;
                    }
                    if offset != blob.bytes().len() {
                        return Err(failure(ScratchSourceFailure::StaleSource));
                    }
                }
            }
        }
        active()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (root, prefix, runtime, active);
        #[cfg(test)]
        let _ = hook;
        Err(failure(ScratchSourceFailure::UnsupportedPlatform))
    }
}

#[cfg(target_os = "linux")]
mod fs {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    use std::os::fd::FromRawFd;

    use super::*;

    fn name(component: &str) -> Result<CString, NativeDemandSessionError> {
        if component.is_empty() || matches!(component, "." | "..") || component.contains('/') {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
        CString::new(component).map_err(|_| failure(ScratchSourceFailure::Unauthorized))
    }
    fn opened(fd: libc::c_int) -> Result<File, NativeDemandSessionError> {
        if fd < 0 {
            Err(io_failure(io::Error::last_os_error()))
        } else {
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    }
    pub(super) fn directory(
        root: &File,
        relative: &str,
        create: bool,
        active: &dyn Fn() -> Result<(), NativeDemandSessionError>,
    ) -> Result<File, NativeDemandSessionError> {
        let mut current = root.try_clone().map_err(io_failure)?;
        if relative.is_empty() {
            if create {
                mode(&current, 0o755)?;
            }
            return Ok(current);
        }
        for component in relative.split('/') {
            active()?;
            let component = name(component)?;
            if create {
                let result =
                    unsafe { libc::mkdirat(current.as_raw_fd(), component.as_ptr(), 0o755) };
                if result != 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EEXIST) {
                    return Err(io_failure(io::Error::last_os_error()));
                }
            }
            current = opened(unsafe {
                libc::openat(
                    current.as_raw_fd(),
                    component.as_ptr(),
                    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
                )
            })?;
            if create {
                mode(&current, 0o755)?;
            }
        }
        Ok(current)
    }
    pub(super) fn file(
        root: &File,
        relative: &str,
        write: bool,
        active: &dyn Fn() -> Result<(), NativeDemandSessionError>,
    ) -> Result<File, NativeDemandSessionError> {
        let (parent, basename) = relative.rsplit_once('/').unwrap_or(("", relative));
        let parent = directory(root, parent, write, active)?;
        let basename = name(basename)?;
        active()?;
        let flags = libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if write {
                libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC
            } else {
                libc::O_RDONLY
            };
        let file =
            opened(unsafe { libc::openat(parent.as_raw_fd(), basename.as_ptr(), flags, 0o600) })?;
        if !file.metadata().map_err(io_failure)?.is_file() {
            return Err(failure(ScratchSourceFailure::Unauthorized));
        }
        Ok(file)
    }
    pub(super) fn restore_directory(
        root: &File,
        relative: &str,
    ) -> Result<(), NativeDemandSessionError> {
        if relative.is_empty() {
            return mode(root, 0o700);
        }
        let (parent, basename) = relative.rsplit_once('/').unwrap_or(("", relative));
        let parent = directory(root, parent, false, &|| Ok(()))?;
        let basename = name(basename)?;
        let path = opened(unsafe {
            libc::openat(
                parent.as_raw_fd(),
                basename.as_ptr(),
                libc::O_PATH | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
            )
        })?;
        // An O_PATH directory handle also works when the captured mode
        // prevents obtaining an ordinary read descriptor.
        let status = unsafe {
            libc::syscall(
                libc::SYS_fchmodat2,
                path.as_raw_fd(),
                c"".as_ptr(),
                0o700 as libc::mode_t,
                libc::AT_EMPTY_PATH,
            )
        };
        if status != 0 {
            return Err(io_failure(io::Error::last_os_error()));
        }
        Ok(())
    }

    pub(super) fn mode(file: &File, mode: u32) -> Result<(), NativeDemandSessionError> {
        if unsafe { libc::fchmod(file.as_raw_fd(), mode) } != 0 {
            return Err(io_failure(io::Error::last_os_error()));
        }
        Ok(())
    }

    #[cfg(test)]
    #[test]
    fn restores_private_stage_directory_access_parent_first() {
        use std::os::unix::fs::PermissionsExt;

        let temporary = tempfile::tempdir().unwrap();
        let path = temporary.path();
        std::fs::create_dir_all(path.join("parent/child")).unwrap();
        let root = File::open(path).unwrap();
        for relative in ["parent/child", "parent", ""] {
            std::fs::set_permissions(path.join(relative), std::fs::Permissions::from_mode(0))
                .unwrap();
        }
        for relative in ["", "parent", "parent/child"] {
            restore_directory(&root, relative).unwrap();
            assert_eq!(
                std::fs::metadata(path.join(relative))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        temporary.close().unwrap();
    }
}
