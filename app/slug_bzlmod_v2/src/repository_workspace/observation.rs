//! Exact command context and transcript observations for DICE consumers.
use std::num::NonZeroU64;

use async_trait::async_trait;
use dice::DiceComputations;
use dice::DiceProjectionComputations;
use dice::DiceTransactionUpdater;
use dice::Key;
use dice::ProjectionKey;
use dice_futures::cancellation::CancellationContext;

use super::*;
use crate::source_preparation::RepositoryWorkspaceStableKey;
use crate::versioned_input;

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RepositoryWorkspaceContext {
    workspace: NormalizedAbsolutePath,
    lease: u64,
    request_lease: NonZeroU64,
    limits: RepositoryWorkspaceRetentionLimits,
}
impl RepositoryWorkspaceContext {
    /// Observe the actual command context without constructing or retaining an
    /// epoch. A revoked or foreign epoch never becomes an empty command.
    pub fn from_epoch(
        epoch: &RepositoryWorkspaceEpoch,
        workspace: &NormalizedAbsolutePath,
    ) -> Result<Arc<Self>, RepositoryWorkspaceError> {
        Self::bound_context(epoch, workspace, None)
    }

    /// Bind a fresh writer epoch to the initial lease of the same request.
    pub fn from_stage(
        epoch: &RepositoryWorkspaceEpoch,
        previous: &Self,
    ) -> Result<Arc<Self>, RepositoryWorkspaceError> {
        Self::bound_context(epoch, previous.workspace(), Some(previous))
    }

    fn bound_context(
        epoch: &RepositoryWorkspaceEpoch,
        workspace: &NormalizedAbsolutePath,
        previous: Option<&Self>,
    ) -> Result<Arc<Self>, RepositoryWorkspaceError> {
        let actual = epoch.workspace().ok_or(RepositoryWorkspaceError::Revoked)?;
        let lease = epoch
            .lease()
            .and_then(NonZeroU64::new)
            .ok_or(RepositoryWorkspaceError::Revoked)?;
        let limits = epoch.limits().ok_or(RepositoryWorkspaceError::Revoked)?;
        if actual != workspace || previous.is_some_and(|context| context.limits() != limits) {
            return Err(RepositoryWorkspaceError::ForeignReservation);
        }
        Ok(Arc::new(Self {
            workspace: actual.clone(),
            lease: lease.get(),
            request_lease: previous.map_or(lease, |context| context.request_lease),
            limits,
        }))
    }
    pub fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.workspace
    }
    pub fn lease(&self) -> u64 {
        self.lease
    }
    pub fn request_lease(&self) -> u64 {
        self.request_lease.get()
    }
    pub fn limits(&self) -> RepositoryWorkspaceRetentionLimits {
        self.limits
    }
}

#[doc(hidden)]
#[derive(Clone, PartialEq, Eq, Allocative, dupe::Dupe)]
pub enum RepositoryWorkspaceContextInput {
    LegacyEpoch,
    Scoped(Result<Arc<RepositoryWorkspaceContext>, RepositoryWorkspaceError>),
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RepositoryWorkspaceContextInputKey(NormalizedAbsolutePath);

impl RepositoryWorkspaceContextInputKey {
    pub fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self(workspace)
    }

    pub fn stage(
        self,
        updater: &mut DiceTransactionUpdater,
        value: RepositoryWorkspaceContextInput,
    ) -> anyhow::Result<()> {
        versioned_input::stage(updater, [(self, value)])
    }

    pub async fn observe(
        &self,
        ctx: &mut DiceComputations<'_>,
    ) -> anyhow::Result<RepositoryWorkspaceContextObservation> {
        Ok(match versioned_input::observe(self, ctx).await? {
            RepositoryWorkspaceContextInput::Scoped(context) => {
                RepositoryWorkspaceContextObservation::Scoped(context?)
            }
            RepositoryWorkspaceContextInput::LegacyEpoch => {
                let epoch = ctx
                    .compute_opaque(&RepositoryWorkspaceEpochKey::new(self.0.clone()))
                    .await?;
                let context = ctx.projection(
                    &epoch,
                    &RepositoryWorkspaceContextProjection::new(self.0.clone()),
                )??;
                RepositoryWorkspaceContextObservation::Legacy(context)
            }
        })
    }

    /// Published observations depend on the request and their exact slot.
    /// Current observations also require the live writer lease.
    pub async fn observe_transcript(
        &self,
        ctx: &mut DiceComputations<'_>,
        demand: &RepositoryWorkspaceReservationDemand,
    ) -> anyhow::Result<Arc<RepositoryWorkspaceTranscriptObservation>> {
        let opaque = ctx.compute_opaque(self).await?;
        let Some((workspace, request_lease, limits)) =
            ctx.projection(&opaque, &WorkspaceRequestProjection)??
        else {
            return self.observe(ctx).await?.transcript(ctx, demand).await;
        };
        let input = versioned_input::observe(
            &RepositoryWorkspaceTranscriptInputKey::new(demand.key().clone()),
            ctx,
        )
        .await?;
        let context = if let Some(published) = input
            .as_ref()
            .filter(|input| input.publication_request.is_some())
        {
            Arc::new(RepositoryWorkspaceContext {
                workspace,
                lease: published.transcript.reservation().lease(),
                request_lease,
                limits,
            })
        } else {
            self.observe(ctx).await?.context().clone()
        };
        Ok(RepositoryWorkspaceTranscriptObservation::from_input(
            context, demand, input,
        )?)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative)]
struct WorkspaceRequestProjection;

impl fmt::Display for WorkspaceRequestProjection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("repository-workspace-request")
    }
}

impl ProjectionKey for WorkspaceRequestProjection {
    type DeriveFromKey = RepositoryWorkspaceContextInputKey;
    type Value = Result<
        Option<(
            NormalizedAbsolutePath,
            NonZeroU64,
            RepositoryWorkspaceRetentionLimits,
        )>,
        RepositoryWorkspaceError,
    >;

    fn compute(
        &self,
        value: &versioned_input::VersionedInput<RepositoryWorkspaceContextInput>,
        _: &DiceProjectionComputations,
    ) -> Self::Value {
        match value
            .as_ref()
            .map_err(|_| RepositoryWorkspaceError::Revoked)?
        {
            RepositoryWorkspaceContextInput::LegacyEpoch => Ok(None),
            RepositoryWorkspaceContextInput::Scoped(context) => context
                .as_ref()
                .map(|context| {
                    Some((
                        context.workspace.clone(),
                        context.request_lease,
                        context.limits,
                    ))
                })
                .map_err(Clone::clone),
        }
    }

    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        a == b
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

impl fmt::Display for RepositoryWorkspaceContextInputKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "repository-workspace-context-input:{}", self.0)
    }
}

#[async_trait]
impl Key for RepositoryWorkspaceContextInputKey {
    type Value = versioned_input::VersionedInput<RepositoryWorkspaceContextInput>;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        versioned_input::historical(self, ctx, RepositoryWorkspaceContextInput::LegacyEpoch).await
    }

    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        versioned_input::equality(a, b)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

#[doc(hidden)]
pub enum RepositoryWorkspaceContextObservation {
    Legacy(Arc<RepositoryWorkspaceContext>),
    Scoped(Arc<RepositoryWorkspaceContext>),
}

impl RepositoryWorkspaceContextObservation {
    pub fn context(&self) -> &Arc<RepositoryWorkspaceContext> {
        match self {
            Self::Legacy(context) | Self::Scoped(context) => context,
        }
    }

    pub async fn transcript(
        &self,
        ctx: &mut DiceComputations<'_>,
        demand: &RepositoryWorkspaceReservationDemand,
    ) -> anyhow::Result<Arc<RepositoryWorkspaceTranscriptObservation>> {
        match self {
            Self::Legacy(context) => {
                let epoch = ctx
                    .compute_opaque(&RepositoryWorkspaceEpochKey::new(
                        context.workspace().clone(),
                    ))
                    .await?;
                Ok(ctx.projection(
                    &epoch,
                    &RepositoryWorkspaceTranscriptProjection::new(Arc::new(demand.clone())),
                )??)
            }
            Self::Scoped(context) => {
                let transcript = versioned_input::observe(
                    &RepositoryWorkspaceTranscriptInputKey::new(demand.key().clone()),
                    ctx,
                )
                .await?;
                Ok(RepositoryWorkspaceTranscriptObservation::from_input(
                    context.clone(),
                    demand,
                    transcript,
                )?)
            }
        }
    }
}

/// A versioned replay input. Native mutation still requires the live writer
/// epoch. The request lease binds immutable publications to their request even
/// after it advances to another writer lease.
#[doc(hidden)]
#[derive(Clone, PartialEq, Eq, Allocative, dupe::Dupe)]
pub struct RepositoryWorkspaceTranscriptInput {
    transcript: RepositoryWorkspaceTranscript,
    publication_request: Option<NonZeroU64>,
}

impl RepositoryWorkspaceTranscriptInput {
    pub fn current(transcript: RepositoryWorkspaceTranscript) -> Self {
        Self {
            transcript,
            publication_request: None,
        }
    }

    pub fn published_workspace(
        realization: &RepositoryWorkspaceRealization,
        origin: &RepositoryWorkspaceContext,
    ) -> Result<Self, RepositoryWorkspaceError> {
        let mut input = Self::current(realization.transcript().clone());
        input.check_context(origin)?;
        input.publication_request = Some(origin.request_lease);
        Ok(input)
    }

    fn check_context(
        &self,
        context: &RepositoryWorkspaceContext,
    ) -> Result<(), RepositoryWorkspaceError> {
        let reservation = self.transcript.reservation();
        let bound = match self.publication_request {
            Some(request) => request == context.request_lease,
            None => reservation.lease() == context.lease(),
        };
        if !bound
            || reservation.workspace() != context.workspace()
            || reservation.request_lease() != context.request_lease()
            || reservation.limits() != context.limits()
        {
            return Err(RepositoryWorkspaceError::ForeignReservation);
        }
        Ok(())
    }
}

/// One structural slot. Its value retains the exact reservation, including the
/// lease and RepoSpec, so a conflicting demand can be refused.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, dupe::Dupe)]
pub struct RepositoryWorkspaceTranscriptInputKey(Arc<RepositoryWorkspaceStableKey>);

impl RepositoryWorkspaceTranscriptInputKey {
    pub fn new(key: Arc<RepositoryWorkspaceStableKey>) -> Self {
        Self(key)
    }

    pub fn from_reservation(
        reservation: &RepositoryWorkspaceReservation,
    ) -> Result<Self, RepositoryWorkspaceError> {
        Ok(Self::new(Arc::new(RepositoryWorkspaceStableKey::new(
            reservation.workspace().clone(),
            reservation.owner().clone(),
            reservation.repository().clone(),
            reservation.ordinal(),
        )?)))
    }

    pub fn stage(
        updater: &mut DiceTransactionUpdater,
        updates: impl IntoIterator<Item = (Self, Option<RepositoryWorkspaceTranscript>)>,
    ) -> anyhow::Result<()> {
        Self::stage_inputs(
            updater,
            updates.into_iter().map(|(key, transcript)| {
                (
                    key,
                    transcript.map(RepositoryWorkspaceTranscriptInput::current),
                )
            }),
        )
    }

    pub fn stage_inputs(
        updater: &mut DiceTransactionUpdater,
        updates: impl IntoIterator<Item = (Self, Option<RepositoryWorkspaceTranscriptInput>)>,
    ) -> anyhow::Result<()> {
        versioned_input::stage(updater, updates)
    }

    pub(crate) async fn check_published_workspace(
        ctx: &mut DiceComputations<'_>,
        context: &RepositoryWorkspaceContext,
        realization: &RepositoryWorkspaceRealization,
    ) -> anyhow::Result<()> {
        let key = Self::from_reservation(realization.reservation())?;
        let input = versioned_input::observe(&key, ctx)
            .await?
            .ok_or(RepositoryWorkspaceError::ForeignReservation)?;
        input.check_context(context)?;
        if input.publication_request.is_none() || &input.transcript != realization.transcript() {
            return Err(RepositoryWorkspaceError::ForeignReservation.into());
        }
        Ok(())
    }
}

impl fmt::Display for RepositoryWorkspaceTranscriptInputKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "repository-workspace-transcript-input:{}",
            self.0.repository()
        )
    }
}

#[async_trait]
impl Key for RepositoryWorkspaceTranscriptInputKey {
    type Value = versioned_input::VersionedInput<Option<RepositoryWorkspaceTranscriptInput>>;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        versioned_input::historical(self, ctx, None).await
    }

    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        versioned_input::equality(a, b)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RepositoryWorkspaceContextProjection {
    workspace: NormalizedAbsolutePath,
}
impl RepositoryWorkspaceContextProjection {
    pub fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self { workspace }
    }
}
impl fmt::Display for RepositoryWorkspaceContextProjection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "repository-workspace-context:{}", self.workspace)
    }
}
impl ProjectionKey for RepositoryWorkspaceContextProjection {
    type DeriveFromKey = RepositoryWorkspaceEpochKey;
    type Value = Result<Arc<RepositoryWorkspaceContext>, RepositoryWorkspaceError>;
    fn compute(
        &self,
        epoch: &RepositoryWorkspaceEpoch,
        _: &DiceProjectionComputations,
    ) -> Self::Value {
        RepositoryWorkspaceContext::from_epoch(epoch, &self.workspace)
    }
    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        a == b
    }
    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

#[doc(hidden)]
#[derive(Clone, PartialEq, Eq, Allocative)]
pub struct RepositoryWorkspaceTranscriptObservation {
    context: Arc<RepositoryWorkspaceContext>,
    transcript: Option<RepositoryWorkspaceTranscript>,
    published: bool,
}
impl RepositoryWorkspaceTranscriptObservation {
    pub fn from_epoch(
        epoch: &RepositoryWorkspaceEpoch,
        demand: &RepositoryWorkspaceReservationDemand,
    ) -> Result<Arc<Self>, RepositoryWorkspaceError> {
        let context = RepositoryWorkspaceContext::from_epoch(epoch, demand.key().workspace())?;
        let transcript = demand.find_in(epoch)?.cloned();
        Ok(Arc::new(Self {
            context,
            transcript,
            published: false,
        }))
    }
    fn from_input(
        context: Arc<RepositoryWorkspaceContext>,
        demand: &RepositoryWorkspaceReservationDemand,
        input: Option<RepositoryWorkspaceTranscriptInput>,
    ) -> Result<Arc<Self>, RepositoryWorkspaceError> {
        if context.workspace() != demand.key().workspace() {
            return Err(RepositoryWorkspaceError::ForeignReservation);
        }
        if let Some(input) = &input {
            input.check_context(&context)?;
            if !demand.matches(input.transcript.reservation()) {
                return Err(RepositoryWorkspaceError::ForeignReservation);
            }
        }
        Ok(Arc::new(Self {
            context,
            published: input
                .as_ref()
                .is_some_and(|input| input.publication_request.is_some()),
            transcript: input.map(|input| input.transcript),
        }))
    }
    pub fn context(&self) -> &Arc<RepositoryWorkspaceContext> {
        &self.context
    }
    pub fn is_published(&self) -> bool {
        self.published
    }
    /// Requests reconstructed from this exact transcript are UNADMITTED. Core
    /// must check its actual full command epoch before any new native effect.
    pub fn transcript(&self) -> Option<&RepositoryWorkspaceTranscript> {
        self.transcript.as_ref()
    }
}
impl fmt::Debug for RepositoryWorkspaceTranscriptObservation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepositoryWorkspaceTranscriptObservation")
            .field("context", &self.context)
            .field(
                "records",
                &self.transcript.as_ref().map(|t| t.records().len()),
            )
            .finish()
    }
}

#[doc(hidden)]
#[derive(Clone, PartialEq, Eq, Allocative)]
pub struct RepositoryWorkspaceTranscriptProjection {
    demand: Arc<RepositoryWorkspaceReservationDemand>,
}
impl RepositoryWorkspaceTranscriptProjection {
    pub fn new(demand: Arc<RepositoryWorkspaceReservationDemand>) -> Self {
        Self { demand }
    }
}
impl Hash for RepositoryWorkspaceTranscriptProjection {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.demand.key().hash(state);
    }
}
impl fmt::Debug for RepositoryWorkspaceTranscriptProjection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepositoryWorkspaceTranscriptProjection")
            .field("workspace", self.demand.key().workspace())
            .field("repository", self.demand.key().repository())
            .field("ordinal", &self.demand.key().ordinal())
            .finish_non_exhaustive()
    }
}
impl fmt::Display for RepositoryWorkspaceTranscriptProjection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "repository-workspace-transcript:{}",
            self.demand.key().repository()
        )
    }
}
impl ProjectionKey for RepositoryWorkspaceTranscriptProjection {
    type DeriveFromKey = RepositoryWorkspaceEpochKey;
    type Value = Result<Arc<RepositoryWorkspaceTranscriptObservation>, RepositoryWorkspaceError>;
    fn compute(
        &self,
        epoch: &RepositoryWorkspaceEpoch,
        _: &DiceProjectionComputations,
    ) -> Self::Value {
        RepositoryWorkspaceTranscriptObservation::from_epoch(epoch, &self.demand)
    }
    fn equality(a: &Self::Value, b: &Self::Value) -> bool {
        a == b
    }
    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

#[cfg(test)]
#[path = "observation_tests.rs"]
mod tests;
