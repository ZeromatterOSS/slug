//! DICE-owned source preparation for selected actions and requested forests.

use slug_build_api_v2::AnalysisArtifact;

use super::source_staging::checked_build_frontier;
use super::source_staging::observe_declared_sources;
use super::*;
use crate::runtime::ActionPrerequisitePlan;
use crate::runtime::ObservedSourceArtifactInput;
use crate::runtime::PlannedAction;
use crate::runtime::RequestedActionPrerequisitePlan;
use crate::runtime::SourceArtifactInput;

#[path = "action_chain_staging/runfiles.rs"]
mod runfiles;
pub use runfiles::PreparedRunfilesAction;
#[path = "action_chain_staging/symlink.rs"]
mod symlink;
pub use symlink::PreparedArtifactSymlink;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(super) struct ActionChainStagingKey {
    build: BuildCommandRootKey,
    selection: ActionSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
enum ActionSelection {
    Selected {
        owner: ConfiguredTargetKey,
        action: usize,
    },
    Requested,
}

/// Immutable action order with an explicit distinction between a selected action
/// and a complete requested-artifact forest. Neither conveys execution authority.
#[derive(Debug, Eq, PartialEq, Allocative)]
pub enum PreparedActionPlan {
    Selected(ActionPrerequisitePlan),
    Requested(RequestedActionPrerequisitePlan),
}

impl PreparedActionPlan {
    pub fn actions(&self) -> &[PlannedAction] {
        match self {
            Self::Selected(plan) => plan.actions(),
            Self::Requested(plan) => plan.actions(),
        }
    }

    pub fn requested(&self) -> Option<&RequestedActionPrerequisitePlan> {
        match self {
            Self::Selected(_) => None,
            Self::Requested(plan) => Some(plan),
        }
    }

    pub fn selected_action(&self) -> Option<&slug_analysis_v2::ConfiguredAction> {
        match self {
            Self::Selected(plan) => plan.actions().last().map(PlannedAction::action),
            Self::Requested(_) => None,
        }
    }
}

impl ActionSelection {
    fn plan(&self, build: &BuildCommandEvaluation) -> Result<PreparedActionPlan, Arc<str>> {
        match self {
            Self::Selected { owner, action } => build
                .action_prerequisites(owner, *action)
                .map(PreparedActionPlan::Selected),
            Self::Requested => build
                .requested_action_prerequisites()
                .map(PreparedActionPlan::Requested),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct ActionChainPlanningKey(ActionChainStagingKey);

// Source demand advances independently from the analyzed build frontier.
// Retain the pure selection and ordered source set across those retries.
#[derive(Allocative)]
struct PlannedActionChain {
    evaluation: Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
    observations: PathObservationEpoch,
    plan: Result<Arc<PreparedActionPlan>, Arc<str>>,
    sources: SmallSet<AnalysisArtifact>,
}

/// Complete reachable source metadata, associated with the retained build frontier.
/// Transport effects and producer results never enter this DICE-owned value.
/// Requested preparation can retain a failed build; inspect `evaluation()` before
/// using its metadata. Such failures have no action sources or executable plan.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct PreparedActionChainInputs {
    workspace: NormalizedAbsolutePath,
    evaluation: Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
    selection: ActionSelection,
    plan: Result<Arc<PreparedActionPlan>, Arc<str>>,
    sources: Arc<[Arc<ObservedSourceArtifactInput>]>,
    observations: PathObservationEpoch,
    certificate: SourceCertificate,
}

impl PreparedActionChainInputs {
    pub fn evaluation(&self) -> Result<&BuildCommandEvaluation, &BuildCommandError> {
        self.evaluation.as_ref().as_ref()
    }

    pub fn plan(&self) -> Result<&PreparedActionPlan, Arc<str>> {
        self.plan.as_deref().map_err(Arc::clone)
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

fn error(value: impl fmt::Display) -> Arc<str> {
    Arc::from(value.to_string())
}

impl ActionChainStagingKey {
    pub(super) fn new(
        build: BuildCommandRootKey,
        owner: ConfiguredTargetKey,
        action: usize,
    ) -> Self {
        Self {
            build,
            selection: ActionSelection::Selected { owner, action },
        }
    }

    pub(super) fn requested(build: BuildCommandRootKey) -> Self {
        Self {
            build,
            selection: ActionSelection::Requested,
        }
    }

    #[cfg(all(
        feature = "installed-cquery-diagnostic",
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.build.workspace
    }

    async fn prepare(
        &self,
        ctx: &mut DiceComputations<'_>,
    ) -> Result<PreparationOutcome<Arc<PreparedActionChainInputs>>, Arc<str>> {
        let planned = match ctx
            .compute(&ActionChainPlanningKey(self.clone()))
            .await
            .map_err(error)?
        {
            PreparationOutcome::Need(need) => return Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(result) => result?,
        };
        let mut observations = planned.observations.dupe();
        let sources = match observe_declared_sources(
            &self.build.workspace,
            &planned.sources,
            &mut observations,
            ctx,
        )
        .await?
        {
            PreparationOutcome::Need(need) => return Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(sources) => sources,
        };
        let certificate = SourceCertificate::from_epoch(observations.dupe()).map_err(error)?;
        let prepared = PreparedActionChainInputs {
            workspace: self.build.workspace.dupe(),
            evaluation: planned.evaluation.clone(),
            selection: self.selection.clone(),
            plan: planned.plan.clone(),
            sources: sources.into(),
            observations,
            certificate,
        };
        // Pure preflight of all support ownership and physical topology before effects.
        if let Ok(plan) = &prepared.plan {
            for step in plan.actions() {
                prepared.prepare_runfiles_action(step.action())?;
                prepared.prepare_artifact_symlink(step.action())?;
            }
        }
        Ok(PreparationOutcome::Complete(Arc::new(prepared)))
    }
}

impl ActionChainPlanningKey {
    async fn prepare(
        &self,
        ctx: &mut DiceComputations<'_>,
    ) -> Result<PreparationOutcome<Arc<PlannedActionChain>>, Arc<str>> {
        let root = BuildCommandRootObservationKey::for_source_staging(self.0.build.clone())
            .ok_or_else(|| error("action chain staging requires an observed build root"))?;
        let terminal = match ctx.compute(&root).await.map_err(error)? {
            PreparationOutcome::Need(need) => return Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(result) => result.map_err(error)?,
        };
        let observations =
            checked_build_frontier(Some(terminal.observations()), terminal.source_certificate())?;
        let evaluation = terminal.result;
        if let Err(failure) = evaluation.as_ref()
            && matches!(self.0.selection, ActionSelection::Requested)
        {
            let plan = Err(error(failure));
            return Ok(PreparationOutcome::Complete(Arc::new(PlannedActionChain {
                evaluation,
                observations,
                plan,
                sources: SmallSet::new(),
            })));
        }
        let build = evaluation.as_ref().as_ref().map_err(error)?;
        // Validate the entire reachable plan before observing source content.
        let plan = self.0.selection.plan(build)?;
        let mut artifacts = SmallSet::new();
        if let Some(requested) = plan.requested() {
            for artifact in requested.selection().artifacts() {
                if matches!(artifact, AnalysisArtifact::Source(_)) {
                    artifacts.insert(artifact.clone());
                }
            }
        }
        for step in plan.actions() {
            if let Some(spec) = step.action().runfiles_support_spec() {
                for artifact in spec.support().layout().map_err(error)?.constituents() {
                    if matches!(artifact, AnalysisArtifact::Source(_)) {
                        artifacts.insert(artifact.clone());
                    }
                }
            }
            for input in step.inputs() {
                if matches!(input.artifact(), AnalysisArtifact::Source(_)) {
                    artifacts.insert(input.artifact().clone());
                }
            }
        }
        Ok(PreparationOutcome::Complete(Arc::new(PlannedActionChain {
            evaluation,
            observations,
            plan: Ok(Arc::new(plan)),
            sources: artifacts,
        })))
    }
}

impl fmt::Display for ActionChainPlanningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "action-chain-planning:{}:{:?}",
            self.0.build, self.0.selection
        )
    }
}

#[async_trait]
impl Key for ActionChainPlanningKey {
    type Value = PreparationOutcome<Result<Arc<PlannedActionChain>, Arc<str>>>;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        match self.prepare(ctx).await {
            Ok(outcome) => outcome.map(Ok),
            Err(error) => PreparationOutcome::Complete(Err(error)),
        }
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        // Preserve the validated build's exact observation owners upon recompute.
        matches!((x, y), (PreparationOutcome::Complete(Ok(x)), PreparationOutcome::Complete(Ok(y)))
            if Arc::ptr_eq(x, y) && x.plan.is_ok())
    }

    fn validity(value: &Self::Value) -> bool {
        // Typed requested-build failures still own a diagnostic closure. They
        // remain valid through this projection without cutting off changes.
        matches!(value, PreparationOutcome::Complete(Ok(_)))
    }
}

impl fmt::Display for ActionChainStagingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "action-chain-staging:{}:{:?}",
            self.build, self.selection
        )
    }
}

#[async_trait]
impl Key for ActionChainStagingKey {
    type Value = PreparationOutcome<Result<Arc<PreparedActionChainInputs>, Arc<str>>>;
    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        let (value, events) = match self.prepare(ctx).await {
            Ok(PreparationOutcome::Complete(inputs)) => match inputs.warning_events() {
                Ok(events) => (PreparationOutcome::Complete(Ok(inputs)), events),
                Err(error) => (
                    PreparationOutcome::Complete(Err(error)),
                    EventBatch::empty(),
                ),
            },
            Ok(PreparationOutcome::Need(need)) => {
                (PreparationOutcome::Need(need), EventBatch::empty())
            }
            Err(error) => (
                PreparationOutcome::Complete(Err(error)),
                EventBatch::empty(),
            ),
        };
        ctx.store_evaluation_data(events)
            .expect("one action chain staging event batch");
        value
    }
    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        matches!(x, PreparationOutcome::Complete(Ok(inputs)) if inputs.evaluation().is_ok())
            && matches!(y, PreparationOutcome::Complete(Ok(inputs)) if inputs.evaluation().is_ok())
            && x.complete_eq(y)
    }
    fn validity(value: &Self::Value) -> bool {
        // Retain the observed build's diagnostic closure for typed failures,
        // while equality above prevents those failures from cutting off changes.
        matches!(value, PreparationOutcome::Complete(Ok(_)))
    }
}

#[async_trait]
impl NativeCommandRoot for ActionChainStagingKey {
    type Terminal = Arc<PreparedActionChainInputs>;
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
    fn allows_unavailable_terminal_roots(&self, terminal: &Self::Terminal) -> bool {
        matches!(self.selection, ActionSelection::Requested)
            && matches!(terminal.evaluation(), Err(error) if error.is_analysis_error())
    }
    fn terminal_demand_association(&self, terminal: &Self::Terminal) -> TerminalDemandAssociation {
        if self.allows_unavailable_terminal_roots(terminal) {
            TerminalDemandAssociation::TransientTerminalLocal
        } else {
            TerminalDemandAssociation::ClosureOnly
        }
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
struct NativeActionChainStagingKey(ActionChainStagingKey);
#[derive(Clone)]
struct NativeActionChainStagingKeyTerminal {
    prepared: Arc<PreparedActionChainInputs>,
    native: Option<crate::runtime::native_source_access::NativeActionChainInputs>,
}
#[async_trait]
impl NativeCommandRoot for NativeActionChainStagingKey {
    type Terminal = NativeActionChainStagingKeyTerminal;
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
    fn allows_unavailable_terminal_roots(&self, t: &Self::Terminal) -> bool {
        self.0.allows_unavailable_terminal_roots(&t.prepared)
    }
    fn terminal_demand_association(&self, t: &Self::Terminal) -> TerminalDemandAssociation {
        self.0.terminal_demand_association(&t.prepared)
    }
    async fn compute(
        &self,
        tx: &mut dice::DiceTransaction,
    ) -> Result<PreparationOutcome<Self::Terminal>, NativeDemandSessionError> {
        Ok(NativeCommandRoot::compute(&self.0, tx)
            .await?
            .map(|prepared| NativeActionChainStagingKeyTerminal {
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
            t.native = Some(context.native_action_chain_inputs(t.prepared.clone())?);
            Ok(())
        }
    }
}

impl WorkspaceRuntime {
    /// Observe the complete source frontier of a selected prerequisite chain.
    /// This metadata alone does not authorize execution or publication.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_action_chain_inputs_with_repository_environment(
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
    ) -> Result<AcceptedCommand<Arc<PreparedActionChainInputs>>, BuildCommandError> {
        let (build, request) = self.prepare_build_request(
            targets,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
        )?;
        self.drive_command(request, ActionChainStagingKey::new(build, owner, action))
            .map(|driven| driven.accepted)
            .map_err(BuildCommandError::infrastructure)
    }

    /// Observe all selected sources and reachable action inputs for one requested
    /// forest, including zero-action roots. This metadata does not authorize execution.
    /// A source-certified build failure is retained in the accepted inputs;
    /// inspect `PreparedActionChainInputs::evaluation()` to distinguish it.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_requested_action_inputs_with_repository_environment(
        &self,
        targets: &[TargetPattern],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<AcceptedCommand<Arc<PreparedActionChainInputs>>, BuildCommandError> {
        let (build, request) = self.prepare_build_request(
            targets,
            command_policy,
            environment_policy,
            lockfile_mode,
            registry_urls,
            repository_environment,
            configuration_overlay,
        )?;
        self.drive_command(request, ActionChainStagingKey::requested(build))
            .map(|driven| driven.accepted)
            .map_err(BuildCommandError::infrastructure)
    }
}

impl WorkspaceRuntime {
    /// Prepare native source access only through current selected completion.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_native_action_chain_inputs_with_repository_environment(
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
        AcceptedCommand<crate::runtime::native_source_access::NativeActionChainInputs>,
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
            NativeActionChainStagingKey(ActionChainStagingKey::new(build, owner, action)),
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
    /// Prepare native source access only through current selected completion.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_native_requested_action_inputs_with_repository_environment(
        &self,
        targets: &[TargetPattern],
        command_policy: BzlmodCommandPolicyKey,
        environment_policy: BzlmodEnvironmentPolicyKey,
        lockfile_mode: LockfileMode,
        registry_urls: &[String],
        repository_environment: slug_bzlmod_v2::RepositoryEnvironmentSnapshot,
        configuration_overlay: CommandConfigurationOverlay,
    ) -> Result<
        AcceptedCommand<crate::runtime::native_source_access::NativeActionChainInputs>,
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
            NativeActionChainStagingKey(ActionChainStagingKey::requested(build)),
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
#[path = "action_chain_staging/tests.rs"]
mod tests;

#[cfg(feature = "resource-set-test-support")]
#[path = "action_chain_staging/resource_set_counter.rs"]
mod resource_set_counter;
