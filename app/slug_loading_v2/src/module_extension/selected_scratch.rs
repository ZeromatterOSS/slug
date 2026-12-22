//! Normally computed process checkpoints and replay of a completed selected owner.
use std::time::Duration;
use std::time::Instant;

use slug_bzlmod_v2::MAX_SELECTED_SCRATCH_PROCESSES;
use slug_bzlmod_v2::ObservedSelectedLabelSource;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshot;
use slug_bzlmod_v2::RepositoryEnvironmentSnapshotKey;
use slug_bzlmod_v2::SelectedLabelSourceKey;
use slug_bzlmod_v2::SelectedScratchError;
use slug_bzlmod_v2::SelectedScratchExternalPath;
use slug_bzlmod_v2::SelectedScratchOperation;
use slug_bzlmod_v2::SelectedScratchPolicy;
use slug_bzlmod_v2::SelectedScratchPrefix;
use slug_bzlmod_v2::SelectedScratchResources;
use slug_workspace_v2::BudgetedImageBlock;
use slug_workspace_v2::ImageChargedPath;
use slug_workspace_v2::ImageDescriptorBudget;
use slug_workspace_v2::ImageDescriptorReservation;
use slug_workspace_v2::PathObservationKey;

use super::*;
mod context;
mod replay;
pub(super) use context::CheckpointContext;
use context::CheckpointRecorder;
use context::DiscardPrint;
use context::RecordingContext;
use replay::DiscoveryPurpose;
use replay::ReplayObservationMeter;
use replay::SelectedExtensionCommandOrigin;
use replay::SelectedExtensionDiscovery;
pub use replay::SelectedExtensionProcessInput;
pub use replay::SelectedExtensionProcessInputKey;
pub use replay::SelectedExtensionReplay;
pub use replay::SelectedExtensionReplayMemo;
pub use replay::SelectedExtensionReplayObservationWork;
pub use replay::SelectedExtensionReplayWorkTiming;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative)]
enum CheckpointMode {
    Private,
    Ordinary,
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct HostSelectedExtensionScratchPrefixKey {
    workspace: NormalizedAbsolutePath,
    owner: Arc<HostSelectedExtensionOwner>,
    policy: SelectedScratchPolicy,
    process_index: u8,
    mode: CheckpointMode,
}
impl HostSelectedExtensionScratchPrefixKey {
    pub fn new(
        workspace: NormalizedAbsolutePath,
        owner: Arc<HostSelectedExtensionOwner>,
        policy: SelectedScratchPolicy,
    ) -> Self {
        Self {
            workspace,
            owner,
            policy,
            process_index: 0,
            mode: CheckpointMode::Private,
        }
    }
    fn ordinary(
        workspace: NormalizedAbsolutePath,
        owner: Arc<HostSelectedExtensionOwner>,
        policy: SelectedScratchPolicy,
        process_index: u8,
    ) -> Self {
        Self {
            mode: CheckpointMode::Ordinary,
            process_index,
            ..Self::new(workspace, owner, policy)
        }
    }
    pub(crate) fn is_ordinary(&self) -> bool {
        self.mode == CheckpointMode::Ordinary
    }
    pub fn after_process(&self) -> Option<Self> {
        let process_index = self.process_index + 1;
        (!self.is_ordinary() && usize::from(process_index) < MAX_SELECTED_SCRATCH_PROCESSES).then(
            || Self {
                process_index,
                ..self.clone()
            },
        )
    }
    pub fn process_index(&self) -> usize {
        self.process_index.into()
    }
    pub fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.workspace
    }
    pub fn owner(&self) -> &Arc<HostSelectedExtensionOwner> {
        &self.owner
    }
    pub fn policy(&self) -> &SelectedScratchPolicy {
        &self.policy
    }
}
impl fmt::Display for HostSelectedExtensionScratchPrefixKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "selected-scratch-prefix:{}:{}:{}",
            self.workspace,
            self.owner.unique_name(),
            self.process_index
        )?;
        if self.is_ordinary() {
            f.write_str(":ordinary")?;
        }
        Ok(())
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, Copy, Allocative)]
pub struct SelectedScratchPreparationDeadline(#[allocative(skip)] Instant);
impl SelectedScratchPreparationDeadline {
    pub fn new(deadline: Instant) -> Self {
        Self(deadline)
    }
    pub fn deadline(&self) -> Instant {
        self.0
    }
}

#[derive(Clone, PartialEq, Eq, Allocative, Dupe)]
enum PrefixErrorKind {
    Shared(SelectedScratchError),
    Label(SelectedLabelSourceError),
    Owner(OwnerPureResult),
    Observation(HostSelectedExtensionOwnerPureObservationError),
    Operational,
    Replay(ReplayError),
    Unsupported,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Allocative, Dupe)]
enum ReplayError {
    Inactive,
    Foreign,
    ChangedInvocation,
    ChangedCall,
    UnreachedCheckpoint,
    CheckpointInstanceMismatch,
}
#[doc(hidden)]
#[derive(Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct SelectedScratchPrefixError(PrefixErrorKind);
impl SelectedScratchPrefixError {
    pub(crate) fn operational() -> Self {
        Self(PrefixErrorKind::Operational)
    }
    pub(super) fn unsupported() -> Self {
        Self(PrefixErrorKind::Unsupported)
    }
    pub fn is_transient(&self) -> bool {
        match &self.0 {
            PrefixErrorKind::Shared(e) => e.is_transient(),
            PrefixErrorKind::Label(e) => e.is_transient(),
            PrefixErrorKind::Owner(e) => e
                .as_ref()
                .as_ref()
                .err()
                .is_some_and(|error| error.is_transient()),
            PrefixErrorKind::Observation(_)
            | PrefixErrorKind::Operational
            | PrefixErrorKind::Replay(_) => true,
            PrefixErrorKind::Unsupported => false,
        }
    }
}
impl fmt::Debug for SelectedScratchPrefixError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Retained source witnesses include raw environment; diagnostics expose none.
        let mut debug = f.debug_struct("SelectedScratchPrefixError");
        debug.field("transient", &self.is_transient());
        if let PrefixErrorKind::Replay(reason) = self.0 {
            debug.field("replay", &reason);
        }
        debug.finish()
    }
}
impl fmt::Display for SelectedScratchPrefixError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("selected scratch preparation refused")
    }
}
impl std::error::Error for SelectedScratchPrefixError {}
impl From<ReplayError> for SelectedScratchPrefixError {
    fn from(value: ReplayError) -> Self {
        Self(PrefixErrorKind::Replay(value))
    }
}
impl From<SelectedScratchError> for SelectedScratchPrefixError {
    fn from(e: SelectedScratchError) -> Self {
        Self(PrefixErrorKind::Shared(e))
    }
}
impl From<SelectedLabelSourceError> for SelectedScratchPrefixError {
    fn from(e: SelectedLabelSourceError) -> Self {
        Self(PrefixErrorKind::Label(e))
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct SelectedScratchLabelSource {
    event: SelectedScratchExternalPath,
    selection: ObservedSelectedLabelSource,
    process_input: bool,
}
impl SelectedScratchLabelSource {
    pub fn event_index(&self) -> usize {
        self.event.event_index()
    }
    pub fn selection(&self) -> &ObservedSelectedLabelSource {
        &self.selection
    }
    pub fn is_process_input(&self) -> bool {
        self.process_input
    }
}
#[derive(Debug, PartialEq, Eq, Allocative)]
struct PrefixInner {
    prefix: SelectedScratchPrefix,
    origin: CheckpointOrigin,
    execute_site: Option<ObservedExtensionExecuteSite>,
    inputs: Arc<HostSelectedExtensionOwnerInputs>,
    first: Arc<OwnerProjection>,
    factors: Arc<SelectedExtensionEvalFactors>,
    platform: RepositoryPlatform,
    observations: PathObservationEpoch,
    labels: Vec<SelectedScratchLabelSource>,
    downloads: Vec<Arc<SelectedExtensionDownloadRequest>>,
}

/// The opening-parenthesis span of Execute in the observed defining Bzl source.
#[doc(hidden)]
#[derive(Debug, PartialEq, Eq, Allocative)]
pub struct ObservedExtensionExecuteSite {
    label: CanonicalLabel,
    source_digest: [u8; 32],
    start: u32,
    end: u32,
}

impl ObservedExtensionExecuteSite {
    pub fn label(&self) -> &CanonicalLabel {
        &self.label
    }

    pub fn source_digest(&self) -> &[u8; 32] {
        &self.source_digest
    }

    /// Inclusive byte offset in the exact source named by `source_digest`.
    pub fn start(&self) -> u32 {
        self.start
    }

    /// Exclusive byte offset in the exact source named by `source_digest`.
    pub fn end(&self) -> u32 {
        self.end
    }
}

#[derive(Debug, PartialEq, Eq, Allocative)]
enum CheckpointOrigin {
    Private,
    Ordinary(SelectedExtensionCommandOrigin),
}

impl CheckpointOrigin {
    fn mode(&self) -> CheckpointMode {
        match self {
            Self::Private => CheckpointMode::Private,
            Self::Ordinary(_) => CheckpointMode::Ordinary,
        }
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ObservedSelectedExtensionScratchPrefix(BudgetedImageBlock<PrefixInner>);
impl ObservedSelectedExtensionScratchPrefix {
    pub fn prefix(&self) -> &SelectedScratchPrefix {
        &self.0.get().prefix
    }
    pub fn execute_site(&self) -> Option<&ObservedExtensionExecuteSite> {
        self.0.get().execute_site.as_ref()
    }
    pub fn inputs(&self) -> &Arc<HostSelectedExtensionOwnerInputs> {
        &self.0.get().inputs
    }
    pub fn platform(&self) -> &RepositoryPlatform {
        &self.0.get().platform
    }
    pub fn inherited_environment(&self) -> &RepositoryEnvironmentSnapshot {
        self.prefix().process().inherited_environment()
    }
    pub fn observations(&self) -> &PathObservationEpoch {
        &self.0.get().observations
    }
    pub fn label_sources(&self) -> &[SelectedScratchLabelSource] {
        &self.0.get().labels
    }
    /// Resolve a typed argv operand to its recorded Label selection. Equal
    /// spellings can come from distinct derivations or literal strings.
    pub fn issued_process_label(&self, index: usize) -> Option<&ObservedSelectedLabelSource> {
        let arguments = self.prefix().process().arguments();
        let token = arguments.get(index)?.external_path()?;
        let labels = self.label_sources();
        let issued = labels
            .binary_search_by_key(&token.event_index(), |label| label.event_index())
            .ok()?;
        let label = &labels[issued];
        (label.is_process_input()
            && &label.event == token
            && label.selection().selected_file().as_path().to_str() == Some(token.spelling()))
        .then_some(label.selection())
    }
    pub fn download_requests(&self) -> &[Arc<SelectedExtensionDownloadRequest>] {
        &self.0.get().downloads
    }
    pub fn checkpoint_key(&self) -> HostSelectedExtensionScratchPrefixKey {
        let prefix = self.prefix();
        HostSelectedExtensionScratchPrefixKey {
            workspace: prefix.workspace().normalized_ref().dupe(),
            owner: prefix.owner().dupe(),
            policy: *prefix.policy(),
            process_index: u8::try_from(prefix.process_index())
                .expect("checkpoint ordinal is bounded by its key"),
            mode: self.0.get().origin.mode(),
        }
    }
    pub fn matches_key(&self, key: &HostSelectedExtensionScratchPrefixKey) -> bool {
        self.0.get().origin.mode() == key.mode
            && self.prefix().workspace().as_path() == key.workspace.as_path()
            && self.prefix().owner() == &key.owner
            && self.prefix().policy() == &key.policy
            && self.inputs().owner() == &key.owner
            && self.prefix().process_index() == key.process_index()
    }
    pub fn same_resources(&self, resources: &SelectedScratchResources) -> bool {
        self.0.same_budget(resources.descriptor_budget())
            && self.prefix().same_resources(resources)
            && self
                .label_sources()
                .iter()
                .all(|label| label.selection().same_budget(resources.descriptor_budget()))
    }

    pub(crate) fn matches_discovery(&self, authority: &SelectedExtensionDiscovery) -> bool {
        matches!(&self.0.get().origin, CheckpointOrigin::Ordinary(origin)
            if origin == &authority.origin)
    }

    pub(crate) fn matches_ordinary_checkpoint(
        &self,
        key: &HostSelectedExtensionScratchPrefixKey,
        authority: &SelectedExtensionDiscovery,
    ) -> bool {
        self.matches_key(key)
            && self.matches_discovery(authority)
            && authority.matches_predecessor(self.prefix())
    }
}

pub(crate) async fn require_replay(
    ctx: &mut DiceComputations<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
) -> Result<(), SelectedScratchPrefixError> {
    let resources = ctx
        .per_transaction_data()
        .data
        .get::<SelectedScratchResources>()
        .map_err(|_| SelectedScratchPrefixError::operational())?
        .dupe();
    replay::live(ctx, key, &resources).await.map(|_| ())
}

type Outcome = SourcePreparationOutcome<
    Result<ObservedSelectedExtensionScratchPrefix, SelectedScratchPrefixError>,
>;
#[derive(Debug, Clone, Allocative, Dupe)]
pub(crate) enum Evaluation {
    Checkpoint(ObservedSelectedExtensionScratchPrefix),
    Owner(OwnerPureDriver),
}

#[derive(Clone, Copy)]
enum EvaluationMode<'a> {
    Checkpoint,
    ReplayTerminal,
    Discover {
        authority: &'a Arc<SelectedExtensionDiscovery>,
        checkpoint_only: bool,
    },
}

impl EvaluationMode<'_> {
    fn can_complete_owner(self) -> bool {
        matches!(
            self,
            Self::ReplayTerminal
                | Self::Discover {
                    checkpoint_only: false,
                    ..
                }
        )
    }
}

type DiscoveryOutcome = Result<SourcePreparationOutcome<Evaluation>, SelectedScratchPrefixError>;

/// A completed checkpoint stays available in the live attempt that produced its Need.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct ExtensionDiscoveryKey(HostSelectedExtensionScratchPrefixKey);

impl fmt::Display for ExtensionDiscoveryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ordinary-discovery:{}", self.0)
    }
}

#[async_trait]
impl Key for ExtensionDiscoveryKey {
    type Value = DiscoveryOutcome;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        cancellation: &CancellationContext,
    ) -> Self::Value {
        let authority = active_discovery(ctx, &self.0).await?;
        let child_only = !matches!(authority.purpose(), DiscoveryPurpose::Ordinary);
        let ordinal = self.0.process_index();
        let successor = authority.purpose().is_pair() && ordinal == 1;
        let terminal =
            matches!(authority.purpose(), DiscoveryPurpose::ScratchChildOwner(_)) && ordinal == 2;
        if child_only && ordinal != 0 && !successor && !terminal {
            return Err(ReplayError::Foreign.into());
        }
        let outcome = evaluate(
            ctx,
            &self.0,
            cancellation,
            EvaluationMode::Discover {
                authority: &authority,
                checkpoint_only: child_only && !terminal
                    || ordinal < authority.completed(self.0.owner()),
            },
        )
        .await?;
        if successor || terminal {
            // Resuming may demand more path observations, including watches
            // after Generate. Never forward a mixed Need or a new download.
            let accepted = match &outcome {
                SourcePreparationOutcome::Need(need) => need.only_path_observations().is_some(),
                SourcePreparationOutcome::Complete(Evaluation::Checkpoint(observed)) => {
                    successor && observed.prefix().process_index() == 1
                }
                SourcePreparationOutcome::Complete(Evaluation::Owner(
                    SourcePreparationOutcome::Complete(Ok((result, _))),
                )) => terminal && result.is_ok(),
                _ => false,
            };
            if !accepted {
                return Err(SelectedScratchPrefixError::unsupported());
            }
        } else if child_only {
            // No new demand or terminal can escape the initial retry or
            // revalidation of that checkpoint during replay.
            let SourcePreparationOutcome::Complete(Evaluation::Checkpoint(observed)) = &outcome
            else {
                return Err(SelectedScratchPrefixError::unsupported());
            };
            let prefix = observed.prefix();
            if prefix.process_index() != 0
                || !prefix
                    .operations()
                    .any(|op| matches!(op, SelectedScratchOperation::Child { .. }))
            {
                return Err(SelectedScratchPrefixError::unsupported());
            }
        }
        Ok(outcome)
    }

    fn equality(_: &Self::Value, _: &Self::Value) -> bool {
        false
    }

    fn validity(value: &Self::Value) -> bool {
        // The tracked Discover dependency binds this value to the originating
        // command. Consumers still check the live authority before warm reuse.
        matches!(
            value,
            Ok(SourcePreparationOutcome::Complete(Evaluation::Checkpoint(
                _
            )))
        )
    }

    fn retain_transient_activation(value: &Self::Value) -> bool {
        let Ok(SourcePreparationOutcome::Complete(Evaluation::Owner(
            SourcePreparationOutcome::Complete(Ok((result, _))),
        ))) = value
        else {
            return false;
        };
        result
            .as_ref()
            .as_ref()
            .err()
            .is_none_or(|error| !error.is_transient())
    }
}

async fn active_discovery(
    ctx: &mut DiceComputations<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
) -> Result<Arc<SelectedExtensionDiscovery>, SelectedScratchPrefixError> {
    if !key.is_ordinary() {
        return Err(ReplayError::Foreign.into());
    }
    let input = ctx
        .compute(&SelectedExtensionProcessInputKey::new(key.workspace.dupe()))
        .await
        .map_err(|_| SelectedScratchPrefixError::operational())?;
    let Some(SelectedExtensionProcessInput::Discover(discovery)) = input else {
        return Err(ReplayError::Inactive.into());
    };
    let authority = ctx
        .per_transaction_data()
        .data
        .get::<SelectedExtensionProcessInput>();
    if discovery.workspace == key.workspace
        && discovery.policy == key.policy
        && discovery.selects_owner(key.owner())
        && key.process_index() <= discovery.completed(key.owner())
        && matches!(authority, Ok(SelectedExtensionProcessInput::Discover(authority))
            if Arc::ptr_eq(authority, &discovery))
    {
        Ok(discovery)
    } else {
        Err(ReplayError::Inactive.into())
    }
}

async fn compute_extension_discovery(
    ctx: &mut DiceComputations<'_>,
    key: HostSelectedExtensionScratchPrefixKey,
    authority: &SelectedExtensionDiscovery,
) -> DiscoveryOutcome {
    let deadline = discovery_deadline(ctx)?;
    let resources = ctx
        .per_transaction_data()
        .data
        .get::<SelectedScratchResources>()
        .map_err(|_| SelectedScratchPrefixError::operational())?
        .dupe();
    let outcome =
        crate::dependency_cycle::compute_guarded(ctx, &ExtensionDiscoveryKey(key.clone()))
            .await
            .map_err(|_| SelectedScratchPrefixError::operational())?;
    if Instant::now() >= deadline {
        return Err(SelectedScratchPrefixError::operational());
    }
    if let Ok(SourcePreparationOutcome::Complete(Evaluation::Checkpoint(observed))) = &outcome {
        if !observed.same_resources(&resources)
            || !observed.matches_ordinary_checkpoint(&key, authority)
        {
            return Err(ReplayError::Foreign.into());
        }
    }
    outcome
}

fn discovery_deadline(ctx: &DiceComputations<'_>) -> Result<Instant, SelectedScratchPrefixError> {
    let deadline = ctx
        .per_transaction_data()
        .data
        .get::<SelectedScratchPreparationDeadline>()
        .map_err(|_| SelectedScratchPrefixError::operational())?
        .deadline();
    if Instant::now() >= deadline {
        return Err(SelectedScratchPrefixError::operational());
    }
    Ok(deadline)
}

pub(crate) async fn ordinary_checkpoint_authority(
    ctx: &mut DiceComputations<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
) -> Result<Option<(Arc<SelectedExtensionDiscovery>, Instant)>, SelectedScratchPrefixError> {
    if key.is_ordinary() {
        let authority = active_ordinary_checkpoint(ctx, key).await?;
        if matches!(authority.purpose(), DiscoveryPurpose::ProbeScratchChild) {
            return Err(ReplayError::Inactive.into());
        }
        return Ok(Some((authority, discovery_deadline(ctx)?)));
    }
    Ok(None)
}

async fn active_ordinary_checkpoint(
    ctx: &mut DiceComputations<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
) -> Result<Arc<SelectedExtensionDiscovery>, SelectedScratchPrefixError> {
    let authority = active_discovery(ctx, key).await?;
    if key.process_index() != authority.completed(key.owner())
        || key.process_index() >= MAX_SELECTED_SCRATCH_PROCESSES
        || authority.purpose().is_pair() && key.process_index() >= 2
    {
        return Err(ReplayError::Foreign.into());
    }
    Ok(authority)
}

pub(crate) async fn reobserve_ordinary_checkpoint(
    ctx: &mut DiceComputations<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
    expected_authority: Option<&SelectedExtensionProcessInput>,
) -> Result<Outcome, SelectedScratchPrefixError> {
    let authority = active_ordinary_checkpoint(ctx, key).await?;
    // Only an explicit claim can re-observe the refusal-only checkpoint.
    if matches!(authority.purpose(), DiscoveryPurpose::ProbeScratchChild)
        && expected_authority.is_none()
    {
        return Err(ReplayError::Inactive.into());
    }
    if expected_authority.is_some_and(|expected| {
        !matches!(expected, SelectedExtensionProcessInput::Discover(expected)
            if Arc::ptr_eq(expected, &authority))
    }) {
        return Err(ReplayError::Inactive.into());
    }
    observe_ordinary_at(ctx, key, &authority).await
}

// Replay may inspect earlier ordinals without granting preparation authority for them.
async fn observe_ordinary_at(
    ctx: &mut DiceComputations<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
    authority: &SelectedExtensionDiscovery,
) -> Result<Outcome, SelectedScratchPrefixError> {
    let outcome = compute_extension_discovery(ctx, key.clone(), authority).await?;
    match outcome {
        SourcePreparationOutcome::Need(need) => Ok(SourcePreparationOutcome::Need(need)),
        SourcePreparationOutcome::Complete(Evaluation::Checkpoint(observed)) => {
            Ok(SourcePreparationOutcome::Complete(Ok(observed)))
        }
        _ => Err(ReplayError::Foreign.into()),
    }
}

/// Claim the checkpoint behind this command's Need in its original live attempt.
#[doc(hidden)]
pub async fn claim_discovered_extension_checkpoint(
    ctx: &mut DiceComputations<'_>,
    authority: &SelectedExtensionProcessInput,
    prefix: &SelectedScratchPrefix,
) -> Result<ObservedSelectedExtensionScratchPrefix, SelectedScratchPrefixError> {
    let key = HostSelectedExtensionScratchPrefixKey::ordinary(
        prefix.workspace().normalized_ref().dupe(),
        prefix.owner().dupe(),
        *prefix.policy(),
        u8::try_from(prefix.process_index()).map_err(|_| ReplayError::Foreign)?,
    );
    match reobserve_ordinary_checkpoint(ctx, &key, Some(authority)).await? {
        SourcePreparationOutcome::Complete(Ok(observed))
            if observed.prefix().same_instance(prefix) =>
        {
            Ok(observed)
        }
        SourcePreparationOutcome::Complete(Ok(_)) => {
            Err(ReplayError::CheckpointInstanceMismatch.into())
        }
        SourcePreparationOutcome::Need(_) => Err(ReplayError::UnreachedCheckpoint.into()),
        SourcePreparationOutcome::Complete(Err(_)) => Err(ReplayError::Foreign.into()),
    }
}

pub(super) fn discard_print() -> &'static dyn PrintHandler {
    &DiscardPrint
}

pub(super) async fn compute_observed_owner(
    ctx: &mut DiceComputations<'_>,
    owner: &HostSelectedExtensionOwnerPureKey,
    cancellation: &CancellationContext,
) -> (OwnerPureDriver, bool) {
    let selected = ctx
        .compute(&SelectedExtensionProcessInputKey::new(
            owner.workspace.dupe(),
        ))
        .await;
    let authority = ctx
        .per_transaction_data()
        .data
        .get::<SelectedExtensionProcessInput>()
        .ok();
    let active = |input: &SelectedExtensionProcessInput| {
        authority.is_some_and(|authority| authority.same_instance(input))
    };
    let discovering = matches!(
        &selected,
        Ok(Some(input @ SelectedExtensionProcessInput::Discover(_))) if input.for_owner(owner)
    );
    let terminal = match selected {
        Ok(Some(input)) if input.for_owner(owner) => match input {
            _ if !active(&input) => Err(ReplayError::Inactive.into()),
            SelectedExtensionProcessInput::Replay(replay) => {
                let key = replay.completion_key(owner);
                evaluate(ctx, &key, cancellation, EvaluationMode::ReplayTerminal).await
            }
            SelectedExtensionProcessInput::First(key) => first_process_need(ctx, &key).await,
            SelectedExtensionProcessInput::Discover(discovery)
                if !discovery.selects_owner(&owner.owner) =>
            {
                Err(ReplayError::Foreign.into())
            }
            SelectedExtensionProcessInput::Discover(discovery) => {
                let completed = discovery.completed(&owner.owner);
                // A claimed result must be revalidated against the recorder.
                // A newly successful pure evaluation cannot bypass that check.
                if completed == 0
                    && !matches!(discovery.purpose(), DiscoveryPurpose::Ordinary)
                    && let Some(pure) =
                        try_owner_pure(ctx, owner, PureInvocationsMode::Observed, true).await
                {
                    if !matches!(discovery.purpose(), DiscoveryPurpose::ScratchChildOwner(_))
                        || !pure.is_complete()
                    {
                        return (pure, false);
                    }
                    Err(ReplayError::UnreachedCheckpoint.into())
                } else {
                    let key = HostSelectedExtensionScratchPrefixKey::ordinary(
                        owner.workspace.dupe(),
                        owner.owner.clone(),
                        discovery.policy,
                        completed as u8,
                    );
                    compute_extension_discovery(ctx, key, &discovery).await
                }
            }
        },
        _ if authority.is_some_and(|replay| replay.for_owner(owner)) => {
            Err(ReplayError::Inactive.into())
        }
        _ => {
            return (
                compute_owner_pure(ctx, owner, PureInvocationsMode::Observed).await,
                false,
            );
        }
    };
    let outcome = match terminal {
        Ok(SourcePreparationOutcome::Need(need)) => SourcePreparationOutcome::Need(need),
        Ok(SourcePreparationOutcome::Complete(Evaluation::Owner(owner))) => owner,
        Ok(SourcePreparationOutcome::Complete(Evaluation::Checkpoint(checkpoint))) => {
            SourcePreparationOutcome::Need(SourcePreparationNeeds::selected_extension_process(
                checkpoint.prefix().dupe(),
            ))
        }
        Err(error) => owner_complete(
            Err(HostSelectedExtensionOwnerPureError::Replay(error)),
            PathObservationEpoch::empty(),
        ),
    };
    (outcome, discovering)
}

async fn first_process_need(
    ctx: &mut DiceComputations<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
) -> Result<SourcePreparationOutcome<Evaluation>, SelectedScratchPrefixError> {
    if key.is_ordinary() || key.process_index() != 0 {
        return Err(ReplayError::Foreign.into());
    }
    let outcome = crate::dependency_cycle::compute_selected_scratch_prefix(ctx, key).await?;
    let need = match outcome {
        SourcePreparationOutcome::Need(need) => need,
        SourcePreparationOutcome::Complete(observed) => {
            SourcePreparationNeeds::selected_extension_process(observed?.prefix().dupe())
        }
    };
    Ok(SourcePreparationOutcome::Need(need))
}

#[async_trait]
impl Key for HostSelectedExtensionScratchPrefixKey {
    type Value = Outcome;
    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        cancellation: &CancellationContext,
    ) -> Self::Value {
        match evaluate(ctx, self, cancellation, EvaluationMode::Checkpoint).await {
            Ok(SourcePreparationOutcome::Need(need)) => SourcePreparationOutcome::Need(need),
            Ok(SourcePreparationOutcome::Complete(Evaluation::Checkpoint(checkpoint))) => {
                SourcePreparationOutcome::Complete(Ok(checkpoint))
            }
            Ok(SourcePreparationOutcome::Complete(Evaluation::Owner(_))) => {
                unreachable!("a checkpoint cannot publish an invocation")
            }
            Err(error) => SourcePreparationOutcome::Complete(Err(error)),
        }
    }
    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        Self::validity(a) && Self::validity(b) && a.complete_eq(b)
    }
    fn validity(value: &Self::Value) -> bool {
        match value {
            SourcePreparationOutcome::Need(_) => false,
            SourcePreparationOutcome::Complete(result) => {
                result.as_ref().err().is_none_or(|e| !e.is_transient())
            }
        }
    }
}

fn lower(
    outcome: OwnerPureDriver,
    mode: EvaluationMode<'_>,
) -> Result<SourcePreparationOutcome<Evaluation>, SelectedScratchPrefixError> {
    if mode.can_complete_owner() {
        return Ok(match outcome {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            terminal => SourcePreparationOutcome::Complete(Evaluation::Owner(terminal)),
        });
    }
    match outcome {
        SourcePreparationOutcome::Need(need) => Ok(SourcePreparationOutcome::Need(need)),
        SourcePreparationOutcome::Complete(Err(e)) => {
            Err(SelectedScratchPrefixError(PrefixErrorKind::Observation(e)))
        }
        SourcePreparationOutcome::Complete(Ok((result, _))) => {
            if result.as_ref().is_err() {
                Err(SelectedScratchPrefixError(PrefixErrorKind::Owner(result)))
            } else {
                Err(SelectedScratchPrefixError::operational())
            }
        }
    }
}

async fn evaluate(
    ctx: &mut DiceComputations<'_>,
    key: &HostSelectedExtensionScratchPrefixKey,
    cancellation: &CancellationContext,
    mode: EvaluationMode<'_>,
) -> Result<SourcePreparationOutcome<Evaluation>, SelectedScratchPrefixError> {
    let ordinary = match mode {
        EvaluationMode::Discover { authority, .. } => Some(authority.as_ref()),
        _ => None,
    };
    let discovering = ordinary.is_some();
    let owner_terminal = ordinary.is_some_and(|authority| {
        matches!(authority.purpose(), DiscoveryPurpose::ScratchChildOwner(_))
            && key.process_index() == 2
    });
    if key.is_ordinary() != discovering {
        return Err(ReplayError::Foreign.into());
    }
    let resources = ctx
        .per_transaction_data()
        .data
        .get::<SelectedScratchResources>()
        .map_err(|_| SelectedScratchPrefixError::operational())?
        .dupe();
    let deadline = match ctx
        .per_transaction_data()
        .data
        .get::<SelectedScratchPreparationDeadline>()
    {
        Ok(deadline) => deadline.deadline(),
        Err(_) if discovering => {
            return Err(SelectedScratchPrefixError::operational());
        }
        Err(_) => Instant::now() + Duration::from_secs(60),
    };
    let active = || !cancellation.is_cancelled() && Instant::now() < deadline;
    if !active() {
        return Err(SelectedScratchPrefixError::operational());
    }
    let replay = match replay::authorize(ctx, key, &resources, ordinary).await? {
        SourcePreparationOutcome::Need(need) => return Ok(SourcePreparationOutcome::Need(need)),
        SourcePreparationOutcome::Complete(replay) => replay,
    };
    let replay_memo = if discovering && replay.is_some() {
        ctx.per_transaction_data()
            .data
            .get::<SelectedExtensionReplayMemo>()
            .ok()
            .filter(|memo| memo.same_resources(&resources))
            .cloned()
    } else {
        None
    };
    let mut work = ReplayObservationMeter::new(replay_memo);
    let pure_key = HostSelectedExtensionOwnerPureKey::new(key.workspace.dupe(), key.owner.clone());
    let owner_invocation::PreparedOwnerInvocation {
        inputs,
        first,
        host,
        factors,
        modules,
        owner,
        ready,
        module,
        mut observations,
        root_usage,
    } = match owner_invocation::prepare_owner_invocation(
        ctx,
        &pure_key,
        PureInvocationsMode::Observed,
    )
    .await
    {
        Ok(value) => value,
        Err(outcome) => return lower(outcome, mode),
    };
    let inherited = ctx
        .compute(&RepositoryEnvironmentSnapshotKey::new(key.workspace.dupe()))
        .await
        .map_err(|_| SelectedScratchPrefixError::operational())?;
    let transaction = ctx
        .per_transaction_data()
        .data
        .get::<RepositoryHostInputTransaction>()
        .map_err(|_| SelectedScratchPrefixError::operational())?;
    if transaction.snapshot() != &inherited {
        return Err(SelectedScratchPrefixError::operational());
    }
    let definition = module
        .module
        .get_assigned(inputs.request().parts().1)
        .expect("authenticated export")
        .0
        .downcast::<FrozenModuleExtensionDefinition>()
        .expect("authenticated kind");
    let mut ready_paths = SelectedPathReady::default();
    let mut ready_environment = Vec::new();
    loop {
        if !active() {
            return Err(SelectedScratchPrefixError::operational());
        }
        let download = Arc::new(SelectedDownloadInvocation::new(
            key.workspace.dupe(),
            key.owner.clone(),
            ready.clone(),
        ));
        let watch = Arc::new(SelectedWatchInvocation::new());
        let path = SelectedPathInvocation::new(ready_paths.clone())?;
        let getenv = Arc::new(SelectedGetenvInvocation::new(ready_environment.clone()));
        let recorder = CheckpointRecorder::new(key, &resources, &inherited, replay.as_ref())?;
        let capture = (mode.can_complete_owner()
            && ctx
                .per_transaction_data()
                .data
                .get::<CaptureEvaluationEvents>()
                .is_ok())
        .then(InvocationPrintCapture::default);
        let (returned, calls) = work.measure(
            |work| &mut work.evaluator,
            || {
                let invocation = Module::new();
                let modules = modules
                    .iter()
                    .cloned()
                    .map(|module| module.materialize(invocation.frozen_heap()))
                    .collect::<Vec<_>>()
                    .into();
                let base =
                    InvocationContext::new_modules(modules, &owner, root_usage, Some(host.clone()))
                        .with_selected_download(download.clone())
                        .with_selected_watch(watch.clone())
                        .with_selected_path(path.clone())
                        .with_selected_getenv(getenv.clone());
                let context = CheckpointContext::new(base, recorder.clone(), observations.dupe());
                let context = if discovering {
                    invocation.heap().alloc_simple(RecordingContext(context))
                } else {
                    invocation.heap().alloc_simple(context)
                };
                let repository_rules =
                    RepositoryRuleInvocationState::new().with_bzl_manifest(&module.manifest);
                let mut eval = Evaluator::new(&invocation);
                eval.extra = Some(&repository_rules);
                let print: &dyn PrintHandler =
                    capture.as_ref().map_or(&DiscardPrint, |capture| capture);
                eval.set_print_handler(print);
                eval.set_check_cancelled(Box::new(|| !active()));
                let returned =
                    eval.eval_function(definition.implementation.to_value(), &[context], &[]);
                let returned = if mode.can_complete_owner() {
                    returned
                        .map_err(|error| CompactString::from(error.to_string()))
                        .and_then(|value| {
                            returned_metadata(value)
                                .map_err(|error| CompactString::from(error.to_string()))
                        })
                } else {
                    returned
                        .map(|_| ModuleExtensionMetadata::default())
                        .map_err(|_| CompactString::default())
                };
                drop(eval);
                (returned, repository_rules.records())
            },
        );
        if !active() {
            return Err(SelectedScratchPrefixError::operational());
        }
        let reads = getenv
            .reads()
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        let invocation_factors = Arc::new(factors.with_dynamic_environment(&reads));
        if let Some(name) = getenv
            .pending()
            .map_err(|_| SelectedScratchPrefixError::operational())?
        {
            let value = match observe_selected_getenv(ctx, &key.workspace, name.clone()).await {
                SourcePreparationOutcome::Need(need) => {
                    return Ok(SourcePreparationOutcome::Need(need));
                }
                SourcePreparationOutcome::Complete(Err(_)) => {
                    return Err(SelectedScratchPrefixError::operational());
                }
                SourcePreparationOutcome::Complete(Ok(value)) => value,
            };
            ready_environment.push((name, value));
            continue;
        }
        if let Some(need) = download
            .need()
            .map_err(|_| SelectedScratchPrefixError::operational())?
        {
            return Ok(SourcePreparationOutcome::Need(
                SourcePreparationNeeds::selected_extension_download((*need).clone()),
            ));
        }
        let pending_path = path
            .pending()
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        let used = download
            .used()
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        if let Some(used) = &used {
            if owner_terminal
                && !replay
                    .as_ref()
                    .is_some_and(|previous| previous.observed().download_requests().contains(used))
            {
                return Err(ReplayError::ChangedInvocation.into());
            }
            ctx.compute(&UsedDownloadRequestKey::new(used.clone()))
                .await
                .map_err(|_| SelectedScratchPrefixError::operational())?;
        }
        let watched = watch
            .called()
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        observations = match observe_selected_watches(
            ctx,
            &pure_key,
            &inputs,
            &first,
            &calls,
            &watched,
            observations,
        )
        .await
        {
            Ok(value) => value,
            Err(outcome) => {
                return lower(factor_owner_terminal(&invocation_factors, outcome), mode);
            }
        };
        if let Some(error) = path.operation_error() {
            return lower(
                factor_owner_terminal(
                    &invocation_factors,
                    owner_complete(Err(source_owner_after(&inputs, calls, error)), observations),
                ),
                mode,
            );
        }
        if let Some(label) = pending_path {
            let (prepared, next) = match observe_selected_path_label(
                ctx,
                &pure_key,
                &inputs,
                &first,
                &calls,
                &label,
                observations,
            )
            .await
            {
                Ok(value) => value,
                Err(outcome) => {
                    return lower(factor_owner_terminal(&invocation_factors, outcome), mode);
                }
            };
            observations = next;
            ready_paths = ready_paths.append(prepared)?;
            continue;
        }
        if let Some(demand) = recorder.pending_read()? {
            let observed = match ctx
                .compute(&PathObservationKey::new(demand.dupe()))
                .await
                .map_err(|_| SelectedScratchPrefixError::operational())?
            {
                PathOutcome::Need(need) => {
                    return Ok(SourcePreparationOutcome::Need(
                        SourcePreparationNeeds::path(need),
                    ));
                }
                PathOutcome::Complete(result) => result,
            };
            let bytes = PathObservationEpoch::from_shared([(demand, observed)])
                .map_err(|_| SelectedScratchPrefixError::operational())?;
            let mut credit = resources
                .descriptor_budget()
                .try_reserve(0)
                .map_err(|_| SelectedScratchPrefixError::operational())?;
            observations = work.measure(
                |work| &mut work.frontier_merge,
                || merge_checkpoint_frontier(&mut credit, &observations, &bytes),
            )?;
            continue;
        }
        if matches!(mode, EvaluationMode::Checkpoint) && !calls.is_empty() {
            return Err(SelectedScratchPrefixError::unsupported());
        }
        // ReplayTerminal requires exactly the supplied records and rejects
        // any further Execute before checkpoint observation or event capture.
        let recorded = recorder.take(
            returned.is_err(),
            if owner_terminal {
                EvaluationMode::ReplayTerminal
            } else {
                mode
            },
        )?;
        let mut credit = resources
            .descriptor_budget()
            .try_reserve(
                recorded
                    .labels
                    .get()
                    .len()
                    .checked_mul(std::mem::size_of::<SelectedScratchLabelSource>())
                    .and_then(|n| n.checked_add(256))
                    .ok_or_else(SelectedScratchPrefixError::operational)?,
            )
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        let mut labels = Vec::new();
        labels
            .try_reserve_exact(recorded.labels.get().len())
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        for issued in recorded.labels.get().iter() {
            let selection = match crate::dependency_cycle::compute_selected_label_source(
                ctx,
                &SelectedLabelSourceKey::new(issued.recipe.dupe()),
            )
            .await?
            {
                SourcePreparationOutcome::Need(need) => {
                    return Ok(SourcePreparationOutcome::Need(need));
                }
                SourcePreparationOutcome::Complete(value) => value?,
            };
            if selection.recipe() != &issued.recipe || selection.selected_file() != &issued.spelling
            {
                return Err(SelectedScratchPrefixError::operational());
            }
            labels.push(SelectedScratchLabelSource {
                event: issued.event.dupe(),
                selection,
                process_input: issued.process_input,
            });
        }
        observations = work.measure(
            |work| &mut work.frontier_merge,
            || {
                merge_checkpoint_frontiers(&mut credit, &observations, || {
                    labels.iter().map(|label| label.selection().observations())
                })
            },
        )?;
        if recorded.prefix.is_none() {
            drop(labels);
            if !active() {
                return Err(SelectedScratchPrefixError::operational());
            }
            let (publish_capture, mut outcome) = work.measure(
                |work| &mut work.owner_finish,
                || {
                    let result = owner_invocation::finish(
                        inputs,
                        invocation_factors.clone(),
                        calls,
                        returned,
                        root_usage,
                    );
                    (
                        result.is_ok() || discovering && !owner_terminal,
                        owner_complete(result, observations),
                    )
                },
            );
            if let EvaluationMode::Discover {
                authority,
                checkpoint_only: false,
            } = mode
                && let SourcePreparationOutcome::Complete(Ok((pure, _))) = &mut outcome
                && key.process_index() != 0
                && pure.is_ok()
            {
                let data = &ctx.per_transaction_data().data;
                if let (Ok(memo), Ok(budget)) = (
                    data.get::<SelectedExtensionReplayMemo>(),
                    data.get::<ImageDescriptorBudget>(),
                ) && memo.same_resources(&resources)
                    && budget.same_instance(resources.descriptor_budget())
                {
                    if let Some(retained) = work.measure(
                        |work| &mut work.pure_memo,
                        || memo.intern_pure(key, authority, pure, &inherited, deadline, active),
                    ) {
                        *pure = retained;
                    }
                    if !active() {
                        return Err(SelectedScratchPrefixError::operational());
                    }
                }
            }
            if publish_capture {
                if let Some(capture) = capture {
                    ctx.store_evaluation_data(capture.into_batch())
                        .expect("selected terminal replay stores one event batch");
                }
            }
            return Ok(SourcePreparationOutcome::Complete(Evaluation::Owner(
                factor_owner_terminal(&invocation_factors, outcome),
            )));
        }
        credit
            .try_grow(std::mem::size_of::<Arc<SelectedExtensionDownloadRequest>>())
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        let mut downloads = Vec::new();
        if let Some(used) = used {
            downloads
                .try_reserve_exact(1)
                .map_err(|_| SelectedScratchPrefixError::operational())?;
            downloads.push(used);
        }
        if !active() {
            return Err(SelectedScratchPrefixError::operational());
        }
        if let Some(site) = &recorded.execute_site {
            credit
                .try_grow(site.label().retained_text_bytes())
                .map_err(|_| SelectedScratchPrefixError::operational())?;
        }
        let output = credit
            .freeze(PrefixInner {
                prefix: recorded
                    .prefix
                    .ok_or_else(SelectedScratchPrefixError::operational)?,
                origin: match ordinary {
                    Some(authority) => CheckpointOrigin::Ordinary(authority.origin.dupe()),
                    None => CheckpointOrigin::Private,
                },
                execute_site: recorded.execute_site,
                inputs,
                first,
                factors: invocation_factors,
                platform: host.platform.clone(),
                observations,
                labels,
                downloads,
            })
            .map_err(|_| SelectedScratchPrefixError::operational())?;
        return Ok(SourcePreparationOutcome::Complete(Evaluation::Checkpoint(
            ObservedSelectedExtensionScratchPrefix(output),
        )));
    }
}

/// Merge newly owned checkpoint rows only after reserving copy/replacement peaks.
pub(super) fn merge_checkpoint_frontier(
    credit: &mut ImageDescriptorReservation,
    observations: &PathObservationEpoch,
    incoming: &PathObservationEpoch,
) -> Result<PathObservationEpoch, SelectedScratchPrefixError> {
    merge_checkpoint_frontiers(credit, observations, || std::iter::once(incoming))
}

/// A retained frontier is assembled once from already owned, current source rows.
pub(super) fn merge_checkpoint_frontiers<'a, I>(
    credit: &mut ImageDescriptorReservation,
    baseline: &'a PathObservationEpoch,
    incoming: impl Fn() -> I,
) -> Result<PathObservationEpoch, SelectedScratchPrefixError>
where
    I: Iterator<Item = &'a PathObservationEpoch>,
{
    let added = incoming()
        .try_fold(0usize, |count, frontier| {
            count.checked_add(frontier.observations().len())
        })
        .ok_or_else(SelectedScratchPrefixError::operational)?;
    if added == 0 {
        return Ok(baseline.dupe());
    }
    let bytes = added
        .checked_add(baseline.observations().len())
        .and_then(|rows| {
            rows.checked_mul(
                std::mem::size_of::<(
                    slug_workspace_v2::PathObservationDemand,
                    Arc<slug_workspace_v2::PathObservationResult>,
                )>() * 16,
            )
        })
        .and_then(|n| n.checked_add(512))
        .ok_or_else(SelectedScratchPrefixError::operational)?;
    credit
        .try_grow(bytes)
        .map_err(|_| SelectedScratchPrefixError::operational())?;
    PathObservationEpoch::from_shared(std::iter::once(baseline).chain(incoming()).flat_map(
        |frontier| {
            frontier
                .observations()
                .iter()
                .map(|(demand, result)| (demand.dupe(), result.dupe()))
        },
    ))
    .map_err(|_| SelectedScratchPrefixError::operational())
}
