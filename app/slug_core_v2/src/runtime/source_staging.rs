//! Closure-owned source staging. This never authorizes action execution.

use slug_build_api_v2::AnalysisArtifact;
use slug_build_api_v2::ArtifactInputSource;
#[cfg(test)]
use slug_build_api_v2::ArtifactInputs;
use slug_build_api_v2::FilesToRunProvider;
use slug_build_api_v2::RetainedSpawnInvocation;
use slug_build_api_v2::SpawnExecutable;
use slug_build_api_v2::SpawnSpec;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_workspace_v2::PathObservationAccumulator;

use super::*;
use crate::runtime::ObservedSourceArtifactInput;
use crate::runtime::SourceArtifactInput;
use crate::runtime::SourceArtifactInputObservationKey;

/// The same typed-family gate used before any input content observation.
pub(in crate::runtime) fn source_spawn(
    action: &slug_analysis_v2::ConfiguredAction,
) -> Result<&SpawnSpec, Arc<str>> {
    if action.cpp_compile_spec().is_some() {
        return Err(error(
            "CppCompile discovery-aware source staging is not admitted",
        ));
    }
    let spawn = action
        .spawn_spec()
        .ok_or_else(|| error("source staging requires a typed Spawn"))?;
    Ok(spawn)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(super) struct SourceStagingKey {
    build: BuildCommandRootKey,
    owner: ConfiguredTargetKey,
    action: usize,
}

/// A complete declared source-only input set selected from a validated closure.
/// Its native request has been validated; later execution must validate again
/// after transfer. CAS staging alone cannot publish an action or build result.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct PreparedSourceActionInputs {
    evaluation: Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
    owner: usize,
    action: usize,
    sources: Arc<[Arc<ObservedSourceArtifactInput>]>,
    observations: PathObservationEpoch,
    certificate: SourceCertificate,
}

impl PreparedSourceActionInputs {
    pub(super) fn check_execution_representative(&self) -> Result<(), NativeDemandSessionError> {
        require_execution_representative(
            self.evaluation.as_ref().as_ref().unwrap(),
            self.owner,
            self.action,
        )
    }

    /// Borrow the producer-selected action and its retained execution context.
    /// This conveys the staging selection, not authority to execute or publish.
    pub fn configured_action(&self) -> &slug_analysis_v2::ConfiguredAction {
        &self
            .evaluation
            .as_ref()
            .as_ref()
            .unwrap()
            .action_closure
            .owners()[self.owner]
            .actions()[self.action]
    }

    pub fn spawn(&self) -> &SpawnSpec {
        self.configured_action().spawn_spec().unwrap()
    }

    pub fn sources(&self) -> impl ExactSizeIterator<Item = &SourceArtifactInput> {
        self.sources
            .iter()
            .map(|source| source.result().as_ref().unwrap())
    }

    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }

    pub(in crate::runtime) fn observed_sources(&self) -> &[Arc<ObservedSourceArtifactInput>] {
        &self.sources
    }
}

pub(super) fn require_execution_representative(
    evaluation: &BuildCommandEvaluation,
    owner: usize,
    action: usize,
) -> Result<(), NativeDemandSessionError> {
    if !evaluation
        .action_closure
        .execution_representative(owner, action)
    {
        return Err(NativeDemandSessionError::Computation(anyhow::anyhow!(
            "selected source action is not an execution representative"
        )));
    }
    Ok(())
}

fn error(value: impl fmt::Display) -> Arc<str> {
    Arc::from(value.to_string())
}

// A bounded set of parallel key evaluations keeps the path frontier within
// the existing 32-fact anchored file continuation window.
const SOURCE_OBSERVATION_BATCH: usize = 32;

pub(super) fn source_need_fits_batch(need: &SourcePreparationNeeds) -> bool {
    need.only_path_observations()
        .is_some_and(|paths| paths.demands().len() <= SOURCE_OBSERVATION_BATCH)
}

fn extend_source_need(
    first: &mut Option<SourcePreparationNeeds>,
    next: SourcePreparationNeeds,
) -> Result<bool, Arc<str>> {
    let Some(first) = first else {
        let batchable = source_need_fits_batch(&next);
        *first = Some(next);
        return Ok(batchable);
    };
    if !source_need_fits_batch(&next) {
        return Ok(false);
    }
    // `try_union` retains the leading file-read route and exact demand owners.
    let merged = first
        .try_union(&next)
        .map_err(|value| error(format!("{value:?}")))?;
    if !source_need_fits_batch(&merged) {
        return Ok(false);
    }
    *first = merged;
    Ok(true)
}

pub(super) async fn observe_declared_sources(
    workspace: &NormalizedAbsolutePath,
    artifacts: &SmallSet<AnalysisArtifact>,
    observations: &mut PathObservationEpoch,
    ctx: &mut DiceComputations<'_>,
) -> Result<PreparationOutcome<Vec<Arc<ObservedSourceArtifactInput>>>, Arc<str>> {
    let mut sources = Vec::with_capacity(artifacts.len());
    let mut frontier = PathObservationAccumulator::from(observations.dupe());
    let mut artifacts = artifacts.iter().peekable();
    while artifacts.peek().is_some() {
        let outcomes = ctx
            .compute_join(
                artifacts.by_ref().take(SOURCE_OBSERVATION_BATCH),
                |ctx, artifact| {
                    let key = SourceArtifactInputObservationKey::new(workspace.dupe(), artifact)
                        .map_err(|value| error(format!("{value:?}")));
                    Box::pin(async move {
                        let key = key?;
                        let outcome = ctx.compute(&key).await.map_err(error)?;
                        Ok::<_, Arc<str>>(match outcome {
                            PreparationOutcome::Need(need) => PreparationOutcome::Need(need),
                            PreparationOutcome::Complete(result) => {
                                let source = result.map_err(error)?;
                                source
                                    .result()
                                    .as_ref()
                                    .map_err(|value| error(format!("{value:?}")))?;
                                PreparationOutcome::Complete(source)
                            }
                        })
                    })
                },
            )
            .await;
        let mut first_need = None;
        for outcome in outcomes {
            match outcome {
                Ok(PreparationOutcome::Need(need)) => {
                    if !extend_source_need(&mut first_need, need)? {
                        break;
                    }
                }
                Ok(PreparationOutcome::Complete(source)) if first_need.is_none() => {
                    frontier
                        .merge(source.observations())
                        .map_err(ObservedPathFrontierError::from)
                        .map_err(error)?;
                    sources.push(source);
                }
                Ok(PreparationOutcome::Complete(_)) => {}
                Err(error) if first_need.is_none() => return Err(error),
                // The earlier need wins, as in a sequential source scan.
                Err(_) => break,
            }
        }
        if let Some(need) = first_need {
            return Ok(PreparationOutcome::Need(need));
        }
    }
    *observations = frontier.finish();
    Ok(PreparationOutcome::Complete(sources))
}

fn declared_sources(spawn: &SpawnSpec) -> Result<SmallSet<AnalysisArtifact>, Arc<str>> {
    visit_files_to_run(spawn, |provider| {
        if provider.support.is_some() {
            return Err(error("runfiles support is not admitted for source staging"));
        }
        Ok(())
    })?;
    let sources = declared_artifacts(spawn)?;
    if sources
        .iter()
        .any(|artifact| !matches!(artifact, AnalysisArtifact::Source(_)))
    {
        return Err(error("generated file/tree source staging is not admitted"));
    }
    Ok(sources)
}

/// Visit typed provider occurrences without flattening or copying their depsets.
pub(in crate::runtime) fn visit_files_to_run(
    spawn: &SpawnSpec,
    mut visitor: impl FnMut(&FilesToRunProvider) -> Result<(), Arc<str>>,
) -> Result<(), Arc<str>> {
    for inputs in [spawn.inputs(), spawn.tools()] {
        for input in inputs.sources() {
            if let ArtifactInputSource::FilesToRun(provider) = input {
                visitor(provider)?;
            }
        }
    }
    if let RetainedSpawnInvocation::Executable(SpawnExecutable::FilesToRun(provider)) =
        spawn.invocation()
    {
        visitor(provider)?;
    }
    Ok(())
}

pub(in crate::runtime) fn declared_artifacts(
    spawn: &SpawnSpec,
) -> Result<SmallSet<AnalysisArtifact>, Arc<str>> {
    if spawn.unused_inputs_list().is_some() {
        return Err(error(
            "unused-input pruning is not admitted for source staging",
        ));
    }
    let mut sources = SmallSet::new();
    crate::runtime::spawn_query_inputs::visit_declared_artifacts(spawn, |artifact| {
        if !sources.contains(artifact) {
            sources.insert(artifact.clone());
        }
    })?;
    // Keep the execution-only gate after declared membership validation.
    if matches!(
        spawn.invocation(),
        RetainedSpawnInvocation::Executable(SpawnExecutable::Path(_))
    ) {
        return Err(error(
            "source staging requires an artifact-backed executable",
        ));
    }
    Ok(sources)
}

pub(super) fn checked_build_frontier(
    observations: Option<&PathObservationEpoch>,
    certificate: Option<&SourceCertificate>,
) -> Result<PathObservationEpoch, Arc<str>> {
    let observations = observations.ok_or_else(|| error("build root has no observed epoch"))?;
    if let Some(certificate) = certificate {
        for (demand, result) in certificate.observations().observations() {
            if !observations
                .get(demand)
                .is_some_and(|value| Arc::ptr_eq(value, result))
            {
                return Err(error(
                    "build source certificate is not associated with its observed epoch",
                ));
            }
        }
    }
    Ok(observations.dupe())
}

impl SourceStagingKey {
    pub(super) fn new(
        build: BuildCommandRootKey,
        owner: ConfiguredTargetKey,
        action: usize,
    ) -> Self {
        Self {
            build,
            owner,
            action,
        }
    }

    async fn prepare(
        &self,
        ctx: &mut DiceComputations<'_>,
    ) -> Result<PreparationOutcome<Arc<PreparedSourceActionInputs>>, Arc<str>> {
        let root = BuildCommandRootObservationKey::for_source_staging(self.build.clone())
            .ok_or_else(|| error("source staging requires an observed build root"))?;
        let terminal = match ctx.compute(&root).await.map_err(error)? {
            PreparationOutcome::Need(need) => return Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(result) => result.map_err(error)?,
        };
        let mut observations =
            checked_build_frontier(Some(terminal.observations()), terminal.source_certificate())?;
        let evaluation = terminal.result;
        let build = evaluation.as_ref().as_ref().map_err(error)?;
        let owner_index = build
            .action_closure
            .owners()
            .iter()
            .position(|owner| owner.configured_target_key() == Some(&self.owner))
            .ok_or_else(|| {
                error("selected source action owner is absent from the validated closure")
            })?;
        let action = build.action_closure.owners()[owner_index]
            .actions()
            .get(self.action)
            .ok_or_else(|| error("selected action ordinal is absent from the validated closure"))?;
        let spawn = source_spawn(action)?;
        // Validate the entire declared set before any content observation.
        let artifacts = declared_sources(spawn)?;
        let sources = match observe_declared_sources(
            &self.build.workspace,
            &artifacts,
            &mut observations,
            ctx,
        )
        .await?
        {
            PreparationOutcome::Need(need) => return Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(sources) => sources,
        };
        let certificate = SourceCertificate::from_epoch(observations.dupe()).map_err(error)?;
        Ok(PreparationOutcome::Complete(Arc::new(
            PreparedSourceActionInputs {
                evaluation,
                owner: owner_index,
                action: self.action,
                sources: sources.into(),
                observations,
                certificate,
            },
        )))
    }
}

impl fmt::Display for SourceStagingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "source-staging:{}:{:?}:{}",
            self.build, self.owner, self.action
        )
    }
}

#[async_trait]
impl Key for SourceStagingKey {
    type Value = PreparationOutcome<Result<Arc<PreparedSourceActionInputs>, Arc<str>>>;
    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        ctx.store_evaluation_data(EventBatch::empty())
            .expect("one source staging event batch");
        match self.prepare(ctx).await {
            Ok(outcome) => outcome.map(Ok),
            Err(error) => PreparationOutcome::Complete(Err(error)),
        }
    }
    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        Self::validity(x) && Self::validity(y) && x.complete_eq(y)
    }
    fn validity(value: &Self::Value) -> bool {
        matches!(value, PreparationOutcome::Complete(Ok(_)))
    }
}

#[async_trait]
impl NativeCommandRoot for SourceStagingKey {
    type Terminal = Arc<PreparedSourceActionInputs>;
    fn initializes_request_revision(&self) -> bool {
        true
    }
    fn observations<'a>(&self, terminal: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        Some(&terminal.observations)
    }
    fn source_certificate<'a>(
        &self,
        terminal: &'a Self::Terminal,
    ) -> Option<&'a SourceCertificate> {
        Some(&terminal.certificate)
    }
    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        ObservedSelectionAssociation::SelectedDependencySuperset
    }
    fn event_reconciliation_policy(&self, _: &Self::Terminal) -> EventReconciliationPolicy {
        EventReconciliationPolicy::SourceCertifiedCurrentClosure
    }
    async fn compute(
        &self,
        tx: &mut dice::DiceTransaction,
    ) -> Result<PreparationOutcome<Self::Terminal>, NativeDemandSessionError> {
        match tx
            .compute(self)
            .await
            .map_err(|value| NativeDemandSessionError::Computation(anyhow::anyhow!("{value}")))?
        {
            PreparationOutcome::Need(need) => Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(result) => result
                .map(PreparationOutcome::Complete)
                .map_err(|value| NativeDemandSessionError::Computation(anyhow::anyhow!("{value}"))),
        }
    }
}

#[derive(Clone)]
struct NativeSourceStagingKey(SourceStagingKey);
#[derive(Clone)]
struct NativeSourceStagingKeyTerminal {
    prepared: Arc<PreparedSourceActionInputs>,
    native: Option<crate::runtime::native_source_access::NativeSourceActionInputs>,
}
#[async_trait]
impl NativeCommandRoot for NativeSourceStagingKey {
    type Terminal = NativeSourceStagingKeyTerminal;
    fn initializes_request_revision(&self) -> bool {
        true
    }
    fn observations<'a>(&self, t: &'a Self::Terminal) -> Option<&'a PathObservationEpoch> {
        self.0.observations(&t.prepared)
    }
    fn source_certificate<'a>(&self, t: &'a Self::Terminal) -> Option<&'a SourceCertificate> {
        self.0.source_certificate(&t.prepared)
    }
    fn observed_selection_association(&self) -> ObservedSelectionAssociation {
        self.0.observed_selection_association()
    }
    fn event_reconciliation_policy(&self, t: &Self::Terminal) -> EventReconciliationPolicy {
        self.0.event_reconciliation_policy(&t.prepared)
    }

    async fn compute(
        &self,
        tx: &mut dice::DiceTransaction,
    ) -> Result<PreparationOutcome<Self::Terminal>, NativeDemandSessionError> {
        Ok(NativeCommandRoot::compute(&self.0, tx)
            .await?
            .map(|prepared| NativeSourceStagingKeyTerminal {
                prepared,
                native: None,
            }))
    }
    fn complete<'a>(
        &'a self,
        t: &'a mut Self::Terminal,
        context: NativeCommandCompletionContext<'a, '_>,
    ) -> impl std::future::Future<Output = Result<(), NativeDemandSessionError>> + 'a {
        async move {
            t.native = Some(context.native_source_inputs(t.prepared.clone())?);
            Ok(())
        }
    }
}

impl WorkspaceRuntime {
    /// Opt-in source/CAS staging only. This does not execute a build.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_source_action_inputs_with_repository_environment(
        &self,
        targets: &[TargetPattern],
        owner: ConfiguredTargetKey,
        action: usize,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<AcceptedCommand<Arc<PreparedSourceActionInputs>>, BuildCommandError> {
        let (build, request) = self.prepare_build_request(
            targets,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
        )?;
        self.drive_command(
            request,
            SourceStagingKey {
                build,
                owner,
                action,
            },
        )
        .map(|driven| driven.accepted)
        .map_err(BuildCommandError::infrastructure)
    }
}

impl WorkspaceRuntime {
    /// Prepare native source access only through current selected completion.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_native_source_action_inputs_with_repository_environment(
        &self,
        targets: &[TargetPattern],
        owner: ConfiguredTargetKey,
        action: usize,
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<
        AcceptedCommand<crate::runtime::native_source_access::NativeSourceActionInputs>,
        BuildCommandError,
    > {
        let (build, request) = self.prepare_build_request(
            targets,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
        )?;
        self.drive_command(
            request,
            NativeSourceStagingKey(SourceStagingKey {
                build,
                owner,
                action,
            }),
        )
        .map(|driven| {
            driven.accepted.map_terminal(|terminal| {
                terminal
                    .native
                    .expect("native preparation completed before acceptance")
            })
        })
        .map_err(BuildCommandError::infrastructure)
    }
}

#[cfg(test)]
#[path = "source_staging/tests.rs"]
mod tests;

#[cfg(feature = "resource-set-test-support")]
#[path = "source_staging/resource_set_counter.rs"]
mod resource_set_counter;
