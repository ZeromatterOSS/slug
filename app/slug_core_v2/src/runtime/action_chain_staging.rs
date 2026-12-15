//! DICE-owned source preparation for selected actions and requested forests.

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
use std::sync::Weak;
#[cfg(feature = "installed-cquery-diagnostic")]
use std::sync::atomic::AtomicU64;
#[cfg(feature = "installed-cquery-diagnostic")]
use std::sync::atomic::Ordering;
#[cfg(feature = "installed-cquery-diagnostic")]
use std::time::Instant;

use slug_build_api_v2::AnalysisArtifact;

use super::source_staging::checked_build_frontier;
use super::source_staging::observe_declared_sources;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
use super::source_staging::source_need_fits_batch;
use super::*;
use crate::runtime::ActionPrerequisitePlan;
use crate::runtime::ObservedSourceArtifactInput;
use crate::runtime::PlannedAction;
use crate::runtime::RequestedActionPrerequisitePlan;
use crate::runtime::SourceArtifactInput;
#[cfg(all(
    feature = "installed-cquery-diagnostic",
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
use crate::runtime::action_prerequisites::BootstrapProducerSelection;

#[path = "action_chain_staging/runfiles.rs"]
mod runfiles;
pub use runfiles::PreparedRunfilesAction;
#[path = "action_chain_staging/symlink.rs"]
mod symlink;
pub use symlink::PreparedArtifactSymlink;

#[cfg(feature = "installed-cquery-diagnostic")]
enum QualificationStagingPhase {
    ObservedBuild,
    Plan,
    DeclaredSources,
    SupportPreflight,
}

/// Protected command telemetry shared across attempt transactions. No receipt
/// or ownership used for analysis or publication is retained here.
#[cfg(feature = "installed-cquery-diagnostic")]
#[derive(Default)]
pub(super) struct QualificationActionStaging {
    phases: [QualificationStagingTiming; QualificationStagingPhase::SupportPreflight as usize + 1],
}

#[cfg(feature = "installed-cquery-diagnostic")]
#[derive(Default)]
struct QualificationStagingTiming {
    started: AtomicU64,
    ready: AtomicU64,
    elapsed_us: AtomicU64,
}

#[cfg(feature = "installed-cquery-diagnostic")]
impl QualificationActionStaging {
    fn from_dice(ctx: &DiceComputations<'_>) -> Option<Arc<Self>> {
        ctx.per_transaction_data()
            .data
            .get::<Arc<Self>>()
            .ok()
            .cloned()
    }

    fn start(&self, phase: QualificationStagingPhase) -> QualificationStagingSpan<'_> {
        let timing = &self.phases[phase as usize];
        timing.started.fetch_add(1, Ordering::Relaxed);
        QualificationStagingSpan {
            timing,
            started: Instant::now(),
        }
    }

    /// Started, ready and elapsed milliseconds, in Build, plan, sources and
    /// preflight order. These spans have no parent with an overlapping span.
    pub(super) fn snapshot(&self) -> [(u64, u64, u64); 4] {
        self.phases.each_ref().map(|phase| {
            (
                phase.started.load(Ordering::Relaxed),
                phase.ready.load(Ordering::Relaxed),
                phase.elapsed_us.load(Ordering::Relaxed) / 1000,
            )
        })
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
struct QualificationStagingSpan<'a> {
    timing: &'a QualificationStagingTiming,
    started: Instant,
}

#[cfg(feature = "installed-cquery-diagnostic")]
impl QualificationStagingSpan<'_> {
    fn finish(self, ready: bool) {
        if ready {
            self.timing.ready.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(feature = "installed-cquery-diagnostic")]
impl Drop for QualificationStagingSpan<'_> {
    fn drop(&mut self) {
        self.timing
            .elapsed_us
            .fetch_add(self.started.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
}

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
    #[cfg(all(
        feature = "installed-cquery-diagnostic",
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    BootstrapProducer(BootstrapProducerSelection),
    Requested,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[derive(Default)]
pub(super) struct ActionSourceLookahead {
    state: Mutex<ActionSourceLookaheadState>,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[derive(Default)]
enum ActionSourceLookaheadState {
    #[default]
    Available,
    Armed(Arc<ActionSourceLookaheadSeed>),
    Spent,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
struct ActionSourceLookaheadSeed {
    key: ActionChainStagingKey,
    scope: Weak<source_service::SourceServiceScope>,
    sources: Arc<SmallSet<AnalysisArtifact>>,
    observations: PathObservationEpoch,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl ActionSourceLookahead {
    pub(super) fn clear(&self) {
        let mut state = self.state.lock().unwrap();
        if matches!(*state, ActionSourceLookaheadState::Armed(_)) {
            *state = ActionSourceLookaheadState::Spent;
        }
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[derive(Clone)]
pub(super) struct ActionSourceLookaheadFrame {
    store: Arc<ActionSourceLookahead>,
    scope: Arc<source_service::SourceServiceScope>,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl ActionSourceLookaheadFrame {
    pub(super) fn new(
        store: Arc<ActionSourceLookahead>,
        scope: Arc<source_service::SourceServiceScope>,
    ) -> Self {
        Self { store, scope }
    }

    fn seed(&self, key: &ActionChainStagingKey) -> Option<Arc<ActionSourceLookaheadSeed>> {
        let mut state = self.store.state.lock().unwrap();
        match &*state {
            ActionSourceLookaheadState::Armed(seed)
                if &seed.key == key && seed.scope.as_ptr() == Arc::as_ptr(&self.scope) =>
            {
                Some(Arc::clone(seed))
            }
            ActionSourceLookaheadState::Armed(_) => {
                *state = ActionSourceLookaheadState::Spent;
                None
            }
            _ => None,
        }
    }

    fn arm(
        &self,
        key: &ActionChainStagingKey,
        sources: &Arc<SmallSet<AnalysisArtifact>>,
        observations: &PathObservationEpoch,
    ) {
        // Keep at most one bounded, already-owned seed while the full Build
        // is suspended. Neither the action plan nor its receipts are retained.
        if sources.len() > 65_536
            || observations.observations().len() > 131_072
            || self.scope.check().is_err()
        {
            return;
        }
        let mut state = self.store.state.lock().unwrap();
        if matches!(*state, ActionSourceLookaheadState::Available) {
            *state = ActionSourceLookaheadState::Armed(Arc::new(ActionSourceLookaheadSeed {
                key: key.clone(),
                scope: Arc::downgrade(&self.scope),
                sources: Arc::clone(sources),
                observations: observations.dupe(),
            }));
        }
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(super) enum ActionSourceLookaheadOutcome {
    Inactive,
    Needs(slug_bzlmod_v2::SourcePreparationNeeds),
    Replan,
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct ActionSourceLookaheadKey(ActionChainStagingKey);

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
impl fmt::Display for ActionSourceLookaheadKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "action-source-lookahead:{}", self.0)
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[async_trait]
impl Key for ActionSourceLookaheadKey {
    type Value = Option<slug_bzlmod_v2::SourcePreparationNeeds>;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        let frame = ctx
            .per_transaction_data()
            .data
            .get::<ActionSourceLookaheadFrame>()
            .ok()?
            .clone();
        frame.scope.check().ok()?;
        let seed = frame.seed(&self.0)?;
        let mut observations = seed.observations.dupe();
        let result = observe_declared_sources(
            &self.0.build.workspace,
            &seed.sources,
            &mut observations,
            ctx,
        )
        .await;
        match result {
            Ok(PreparationOutcome::Need(need)) if source_need_fits_batch(&need) => Some(need),
            _ => None,
        }
    }

    fn equality(_: &Self::Value, _: &Self::Value) -> bool {
        false
    }

    fn validity(_: &Self::Value) -> bool {
        false
    }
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
            #[cfg(all(
                feature = "installed-cquery-diagnostic",
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            Self::BootstrapProducer(selector) => {
                let (owner, ordinal, expected, legacy_format) = {
                    let requested = build.requested_action_prerequisites()?;
                    selector.resolve(requested.actions())?
                };
                let selected = build.action_prerequisites(&owner, ordinal)?;
                let step = selected
                    .actions()
                    .last()
                    .ok_or("bootstrap producer plan is empty")?;
                if step.action().context().owner() != &owner
                    || step.bootstrap_owner_ordinal() != ordinal
                    || step.bootstrap_producer_sha256_for_diagnostic(legacy_format)? != expected
                {
                    return Err(
                        "selected execution representative changed the bootstrap producer".into(),
                    );
                }
                Ok(PreparedActionPlan::Selected(selected))
            }
            Self::Requested => build
                .requested_action_prerequisites()
                .map(PreparedActionPlan::Requested),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
struct ActionChainPlanningKey(ActionChainStagingKey);

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
type PlannedActionSources = Arc<SmallSet<AnalysisArtifact>>;
#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
type PlannedActionSources = SmallSet<AnalysisArtifact>;

// Source demand advances independently from the analyzed build frontier.
// Retain the pure selection and ordered source set across those retries.
#[derive(Allocative)]
struct PlannedActionChain {
    evaluation: Arc<Result<BuildCommandEvaluation, BuildCommandError>>,
    observations: PathObservationEpoch,
    plan: Result<Arc<PreparedActionPlan>, Arc<str>>,
    sources: PlannedActionSources,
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

    #[cfg(all(
        feature = "installed-cquery-diagnostic",
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn bootstrap_producer(
        build: BuildCommandRootKey,
        selector: BootstrapProducerSelection,
    ) -> Self {
        Self {
            build,
            selection: ActionSelection::BootstrapProducer(selector),
        }
    }

    pub(super) fn requested(build: BuildCommandRootKey) -> Self {
        Self {
            build,
            selection: ActionSelection::Requested,
        }
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.build.workspace
    }

    /// This attempt can issue source path demands only. The caller discards
    /// its activation closure before re-entering the full root on `Replan`.
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) async fn provisional_source_needs(
        &self,
        tx: &mut dice::DiceTransaction,
        frame: &ActionSourceLookaheadFrame,
    ) -> ActionSourceLookaheadOutcome {
        if frame.seed(self).is_none() {
            return ActionSourceLookaheadOutcome::Inactive;
        }
        if frame.scope.check().is_ok()
            && let Ok(Some(need)) = tx.compute(&ActionSourceLookaheadKey(self.clone())).await
            && frame.scope.check().is_ok()
            && frame.seed(self).is_some()
        {
            return ActionSourceLookaheadOutcome::Needs(need);
        }
        frame.store.clear();
        ActionSourceLookaheadOutcome::Replan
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
        #[cfg(feature = "installed-cquery-diagnostic")]
        let qualification = QualificationActionStaging::from_dice(ctx);
        #[cfg(feature = "installed-cquery-diagnostic")]
        let source_span = qualification
            .as_ref()
            .map(|timing| timing.start(QualificationStagingPhase::DeclaredSources));
        let sources = match observe_declared_sources(
            &self.build.workspace,
            &planned.sources,
            &mut observations,
            ctx,
        )
        .await?
        {
            PreparationOutcome::Need(need) => {
                #[cfg(all(
                    target_os = "linux",
                    target_arch = "x86_64",
                    target_pointer_width = "64"
                ))]
                if matches!(self.selection, ActionSelection::Requested)
                    && planned.plan.is_ok()
                    && source_need_fits_batch(&need)
                    && let Ok(frame) = ctx
                        .per_transaction_data()
                        .data
                        .get::<ActionSourceLookaheadFrame>()
                {
                    frame.arm(self, &planned.sources, &planned.observations);
                }
                return Ok(PreparationOutcome::Need(need));
            }
            PreparationOutcome::Complete(sources) => sources,
        };
        #[cfg(feature = "installed-cquery-diagnostic")]
        if let Some(span) = source_span {
            span.finish(true);
        }
        #[cfg(feature = "installed-cquery-diagnostic")]
        let preflight_span = qualification
            .as_ref()
            .map(|timing| timing.start(QualificationStagingPhase::SupportPreflight));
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
        #[cfg(feature = "installed-cquery-diagnostic")]
        if let Some(span) = preflight_span {
            span.finish(prepared.plan.is_ok());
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
        #[cfg(feature = "installed-cquery-diagnostic")]
        let qualification = QualificationActionStaging::from_dice(ctx);
        #[cfg(feature = "installed-cquery-diagnostic")]
        let build_span = qualification
            .as_ref()
            .map(|timing| timing.start(QualificationStagingPhase::ObservedBuild));
        let terminal = match ctx.compute(&root).await.map_err(error)? {
            PreparationOutcome::Need(need) => return Ok(PreparationOutcome::Need(need)),
            PreparationOutcome::Complete(result) => result.map_err(error)?,
        };
        #[cfg(feature = "installed-cquery-diagnostic")]
        if let Some(span) = build_span {
            span.finish(terminal.result.is_ok());
        }
        #[cfg(feature = "installed-cquery-diagnostic")]
        let plan_span = qualification
            .as_ref()
            .map(|timing| timing.start(QualificationStagingPhase::Plan));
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
                sources: Default::default(),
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
        #[cfg(feature = "installed-cquery-diagnostic")]
        if let Some(span) = plan_span {
            span.finish(true);
        }
        Ok(PreparationOutcome::Complete(Arc::new(PlannedActionChain {
            evaluation,
            observations,
            plan: Ok(Arc::new(plan)),
            sources: artifacts.into(),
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

#[cfg(all(test, feature = "installed-cquery-diagnostic"))]
#[test]
fn qualification_staging_distinguishes_ready_and_interrupted_phases() {
    let progress = QualificationActionStaging::default();
    drop(progress.start(QualificationStagingPhase::ObservedBuild));
    progress
        .start(QualificationStagingPhase::ObservedBuild)
        .finish(true);
    progress
        .start(QualificationStagingPhase::Plan)
        .finish(false);
    let snapshot = progress
        .snapshot()
        .map(|(started, ready, _)| (started, ready));
    assert_eq!(snapshot, [(2, 1), (1, 0), (0, 0), (0, 0)]);
}

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[test]
fn action_source_lookahead_is_single_use_and_exact_scope_owned() {
    let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
    let now = std::time::Instant::now();
    let deadline = now + std::time::Duration::from_secs(10);
    let scope = || {
        source_service::SourceServiceScope::new_for_test(
            workspace.dupe(),
            deadline,
            deadline,
            Default::default(),
        )
        .unwrap()
    };
    let key = |target: &str| {
        ActionChainStagingKey::requested(
            BuildCommandRootKey::new(
                workspace.dupe(),
                &[TargetPattern::parse(target).unwrap()],
                ConfigurationKey::target("abc123").unwrap(),
            )
            .unwrap(),
        )
    };
    let requested = key("//:first");
    let sources = Arc::new(SmallSet::new());
    let observations = PathObservationEpoch::empty();

    for mismatch in ["scope", "key", "clear"] {
        let store = Arc::new(ActionSourceLookahead::default());
        let frame = ActionSourceLookaheadFrame::new(Arc::clone(&store), scope());
        store.clear();
        frame.arm(&requested, &sources, &observations);
        assert!(Arc::ptr_eq(
            &frame.seed(&requested).unwrap().sources,
            &sources
        ));
        match mismatch {
            "scope" => {
                let foreign = ActionSourceLookaheadFrame::new(Arc::clone(&store), scope());
                assert!(foreign.seed(&requested).is_none());
            }
            "key" => assert!(frame.seed(&key("//:other")).is_none()),
            _ => store.clear(),
        }
        frame.arm(&requested, &sources, &observations);
        assert!(frame.seed(&requested).is_none());
    }
}

#[cfg(feature = "resource-set-test-support")]
#[path = "action_chain_staging/resource_set_counter.rs"]
mod resource_set_counter;
