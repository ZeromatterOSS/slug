/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file.
 */

use std::fmt;
use std::ops::ControlFlow;
use std::sync::Arc;

use allocative::Allocative;
use async_trait::async_trait;
use dice::DiceComputations;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;
use slug_bzlmod_v2::HostCanonicalRepositoryRoute;
use slug_bzlmod_v2::HostCanonicalRepositorySourceInput;
use slug_bzlmod_v2::HostCanonicalRepositorySourceInputError;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_bzlmod_v2::host_canonical_repository_source_input_with_filesystem_realization;
use slug_identity_v2::CanonicalRepoName;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::ObservedPathFrontierError;
use slug_workspace_v2::PathObservationEpoch;

use crate::HostCanonicalRepositoryRouteError;
use crate::HostCanonicalRepositoryRouteKey;
use crate::HostCanonicalRepositoryRouteObservationError;
use crate::HostCanonicalRepositoryRouteObservationKey;
use crate::HostSelectedRepositoryFileEffectError;
use crate::HostSelectedRepositoryFileEffectKey;
use crate::HostSelectedRepositoryFileEffectObservationError;
use crate::HostSelectedRepositoryFileEffectObservationKey;
use crate::dependency_cycle::compute_guarded;
use crate::registration_diagnostic::write_canonical_repository_effect;

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct HostCanonicalRepositoryLoadRoute {
    input: HostCanonicalRepositorySourceInput,
}

impl HostCanonicalRepositoryLoadRoute {
    pub fn input(&self) -> &HostCanonicalRepositorySourceInput {
        &self.input
    }

    pub fn route(&self) -> &Arc<HostCanonicalRepositoryRoute> {
        self.input.view().route()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum HostCanonicalRepositoryLoadRouteErrorKind {
    Route(HostCanonicalRepositoryRouteError),
    RouteCompute(Arc<str>),
    Effect(HostSelectedRepositoryFileEffectError),
    EffectCompute(Arc<str>),
    Projection(HostCanonicalRepositorySourceInputError),
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct HostCanonicalRepositoryLoadRouteError {
    pub(crate) canonical_repo: CanonicalRepoName,
    pub(crate) kind: HostCanonicalRepositoryLoadRouteErrorKind,
}

impl HostCanonicalRepositoryLoadRouteError {
    pub fn is_effect_error(&self) -> bool {
        matches!(
            self.kind,
            HostCanonicalRepositoryLoadRouteErrorKind::Effect(_)
                | HostCanonicalRepositoryLoadRouteErrorKind::EffectCompute(_)
        )
    }

    pub(super) fn generated_route_error(&self) -> Option<&HostCanonicalRepositoryRouteError> {
        match &self.kind {
            HostCanonicalRepositoryLoadRouteErrorKind::Route(error)
                if error.has_generated_lookup() =>
            {
                Some(error)
            }
            _ => None,
        }
    }

    #[doc(hidden)]
    pub fn direct_local_include_cycle(
        &self,
        route: &slug_bzlmod_v2::RootRepositoryRoute,
    ) -> Option<slug_bzlmod_v2::DirectLocalUnsupportedCycle> {
        let HostCanonicalRepositoryLoadRouteErrorKind::Route(error) = &self.kind else {
            return None;
        };
        if &self.canonical_repo != route.canonical_repo()
            || &error.canonical_repo != route.canonical_repo()
        {
            return None;
        }
        error
            .selected_definition_error()?
            .direct_local_include_cycle(route)
    }
}

impl fmt::Display for HostCanonicalRepositoryLoadRouteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let HostCanonicalRepositoryLoadRouteErrorKind::Route(error) = &self.kind
            && let Some(definition) = error.selected_definition_error()
            && let Some(cycle) = definition.nonregistry_include_cycle()
        {
            return cycle.fmt(f);
        }
        if let Some(error) = self.generated_route_error() {
            return error.fmt(f);
        }
        let HostCanonicalRepositoryLoadRouteErrorKind::Effect(effect) = &self.kind else {
            return write!(
                f,
                "canonical repository load route '{}': {:?}",
                self.canonical_repo, self.kind
            );
        };
        let HostSelectedRepositoryFileEffectError::Invocation {
            ordinal, message, ..
        } = effect
        else {
            return write_canonical_repository_effect(f, &self.canonical_repo, effect);
        };
        write!(
            f,
            "canonical repository load route '{}': Effect(Invocation ordinal={ordinal}): ",
            self.canonical_repo
        )?;
        if let Some((end, _)) = message.char_indices().nth(512) {
            f.write_str(&message[..end])?;
            return f.write_str("…");
        }
        f.write_str(message.as_str())
    }
}

impl std::error::Error for HostCanonicalRepositoryLoadRouteError {}

#[doc(hidden)]
pub type HostCanonicalRepositoryLoadRouteOutcome = SourcePreparationOutcome<
    Arc<Result<HostCanonicalRepositoryLoadRoute, HostCanonicalRepositoryLoadRouteError>>,
>;

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct HostCanonicalRepositoryLoadRouteKey {
    workspace: NormalizedAbsolutePath,
    canonical_repo: CanonicalRepoName,
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct HostCanonicalRepositoryLoadRouteObservationKey(HostCanonicalRepositoryLoadRouteKey);

impl HostCanonicalRepositoryLoadRouteKey {
    pub fn new(workspace: NormalizedAbsolutePath, canonical_repo: CanonicalRepoName) -> Self {
        Self {
            workspace,
            canonical_repo,
        }
    }
}

impl HostCanonicalRepositoryLoadRouteObservationKey {
    pub fn new(workspace: NormalizedAbsolutePath, canonical_repo: CanonicalRepoName) -> Self {
        Self(HostCanonicalRepositoryLoadRouteKey::new(
            workspace,
            canonical_repo,
        ))
    }
}

impl fmt::Display for HostCanonicalRepositoryLoadRouteKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "host-canonical-repository-load-route:{}:{}",
            self.workspace, self.canonical_repo
        )
    }
}

impl fmt::Display for HostCanonicalRepositoryLoadRouteObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

type CanonicalLoadRouteResult =
    Arc<Result<HostCanonicalRepositoryLoadRoute, HostCanonicalRepositoryLoadRouteError>>;

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ObservedHostCanonicalRepositoryLoadRoute {
    result: CanonicalLoadRouteResult,
    observations: PathObservationEpoch,
}

impl ObservedHostCanonicalRepositoryLoadRoute {
    pub fn result(&self) -> &CanonicalLoadRouteResult {
        &self.result
    }

    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub enum HostCanonicalRepositoryLoadRouteObservationError {
    Route(HostCanonicalRepositoryRouteObservationError),
    Effect {
        route: Arc<HostCanonicalRepositoryRoute>,
        error: HostSelectedRepositoryFileEffectObservationError,
    },
    Merge {
        route: Arc<HostCanonicalRepositoryRoute>,
        error: ObservedPathFrontierError,
    },
}

impl Dupe for HostCanonicalRepositoryLoadRouteObservationError {}

impl HostCanonicalRepositoryLoadRouteObservationError {
    #[doc(hidden)]
    pub fn selected_frontier(&self) -> slug_bzlmod_v2::HostSelectedObservationFrontier {
        match self {
            Self::Route(error) => error.selected_frontier(),
            Self::Effect { error, .. } => error.selected_frontier(),
            Self::Merge { error, .. } => {
                slug_bzlmod_v2::HostSelectedObservationFrontier::Path(error.clone())
            }
        }
    }
}

#[derive(Clone, Copy)]
enum CanonicalLoadRouteMode {
    Legacy,
    Observed,
}

type CanonicalLoadRouteDriverOutcome = SourcePreparationOutcome<
    Result<
        (CanonicalLoadRouteResult, PathObservationEpoch),
        HostCanonicalRepositoryLoadRouteObservationError,
    >,
>;

fn complete_load_route(
    result: Result<HostCanonicalRepositoryLoadRoute, HostCanonicalRepositoryLoadRouteError>,
    observations: PathObservationEpoch,
) -> CanonicalLoadRouteDriverOutcome {
    SourcePreparationOutcome::Complete(Ok((Arc::new(result), observations)))
}

fn merge_load_route_observations(
    route: &PathObservationEpoch,
    effect: &PathObservationEpoch,
) -> Result<PathObservationEpoch, ObservedPathFrontierError> {
    let result = route
        .try_union(effect)
        .map_err(ObservedPathFrontierError::from);
    #[cfg(feature = "native-probe-observer")]
    crate::observation_union_probe::record(
        crate::observation_union_probe::Helper::CanonicalLoadRoute,
        route.observations().len(),
        effect.observations().len(),
        result
            .as_ref()
            .ok()
            .map(|epoch| crate::observation_union_probe::Returned {
                rows: epoch.observations().len(),
                reused_left: std::ptr::eq(epoch.observations(), route.observations()),
                reused_right: std::ptr::eq(epoch.observations(), effect.observations()),
            }),
    );
    result
}

async fn compute_route_predecessor(
    ctx: &mut DiceComputations<'_>,
    key: &HostCanonicalRepositoryLoadRouteKey,
    mode: CanonicalLoadRouteMode,
) -> SourcePreparationOutcome<
    Result<
        ControlFlow<
            (CanonicalLoadRouteResult, PathObservationEpoch),
            (Arc<HostCanonicalRepositoryRoute>, PathObservationEpoch),
        >,
        HostCanonicalRepositoryLoadRouteObservationError,
    >,
> {
    let (result, observations) = match mode {
        CanonicalLoadRouteMode::Legacy => match compute_guarded(
            ctx,
            &HostCanonicalRepositoryRouteKey::new(
                key.workspace.clone(),
                key.canonical_repo.clone(),
            ),
        )
        .await
        {
            Ok(SourcePreparationOutcome::Need(need)) => {
                return SourcePreparationOutcome::Need(need);
            }
            Ok(SourcePreparationOutcome::Complete(result)) => {
                (result, PathObservationEpoch::empty())
            }
            Err(error) => {
                return SourcePreparationOutcome::Complete(Ok(ControlFlow::Break((
                    Arc::new(Err(HostCanonicalRepositoryLoadRouteError {
                        canonical_repo: key.canonical_repo.clone(),
                        kind: HostCanonicalRepositoryLoadRouteErrorKind::RouteCompute(
                            error.to_string().into(),
                        ),
                    })),
                    PathObservationEpoch::empty(),
                ))));
            }
        },
        CanonicalLoadRouteMode::Observed => match compute_guarded(
            ctx,
            &HostCanonicalRepositoryRouteObservationKey::new(
                key.workspace.clone(),
                key.canonical_repo.clone(),
            ),
        )
        .await
        {
            Ok(SourcePreparationOutcome::Need(need)) => {
                return SourcePreparationOutcome::Need(need);
            }
            Ok(SourcePreparationOutcome::Complete(Err(error))) => {
                return SourcePreparationOutcome::Complete(Err(
                    HostCanonicalRepositoryLoadRouteObservationError::Route(error),
                ));
            }
            Ok(SourcePreparationOutcome::Complete(Ok(observed))) => {
                (observed.result().clone(), observed.observations().dupe())
            }
            Err(error) => {
                return SourcePreparationOutcome::Complete(Ok(ControlFlow::Break((
                    Arc::new(Err(HostCanonicalRepositoryLoadRouteError {
                        canonical_repo: key.canonical_repo.clone(),
                        kind: HostCanonicalRepositoryLoadRouteErrorKind::RouteCompute(
                            error.to_string().into(),
                        ),
                    })),
                    PathObservationEpoch::empty(),
                ))));
            }
        },
    };
    match result.as_ref() {
        Ok(route) => SourcePreparationOutcome::Complete(Ok(ControlFlow::Continue((
            Arc::new(route.clone()),
            observations,
        )))),
        Err(error) => SourcePreparationOutcome::Complete(Ok(ControlFlow::Break((
            Arc::new(Err(HostCanonicalRepositoryLoadRouteError {
                canonical_repo: key.canonical_repo.clone(),
                kind: HostCanonicalRepositoryLoadRouteErrorKind::Route(error.clone()),
            })),
            observations,
        )))),
    }
}

async fn compute_generated_effect(
    ctx: &mut DiceComputations<'_>,
    key: &HostCanonicalRepositoryLoadRouteKey,
    route: Arc<HostCanonicalRepositoryRoute>,
    route_observations: PathObservationEpoch,
    mode: CanonicalLoadRouteMode,
) -> SourcePreparationOutcome<
    Result<
        ControlFlow<
            (CanonicalLoadRouteResult, PathObservationEpoch),
            (
                Option<slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan>,
                Option<slug_bzlmod_v2::RepositoryFilesystemRealization>,
                Option<slug_bzlmod_v2::RepositoryWorkspaceRealization>,
                PathObservationEpoch,
            ),
        >,
        HostCanonicalRepositoryLoadRouteObservationError,
    >,
> {
    let Some(seed) = route.view().generated_effect_seed() else {
        return SourcePreparationOutcome::Complete(Ok(ControlFlow::Continue((
            None,
            None,
            None,
            route_observations,
        ))));
    };
    let (result, effect_observations) = match mode {
        CanonicalLoadRouteMode::Legacy => match compute_guarded(
            ctx,
            &HostSelectedRepositoryFileEffectKey::new(
                key.workspace.clone(),
                seed.owner().clone(),
                seed.ordinal(),
            ),
        )
        .await
        {
            Ok(SourcePreparationOutcome::Need(need)) => {
                return SourcePreparationOutcome::Need(need);
            }
            Ok(SourcePreparationOutcome::Complete(result)) => {
                (result, PathObservationEpoch::empty())
            }
            Err(error) => {
                return SourcePreparationOutcome::Complete(Ok(ControlFlow::Break((
                    Arc::new(Err(HostCanonicalRepositoryLoadRouteError {
                        canonical_repo: key.canonical_repo.clone(),
                        kind: HostCanonicalRepositoryLoadRouteErrorKind::EffectCompute(
                            error.to_string().into(),
                        ),
                    })),
                    route_observations,
                ))));
            }
        },
        CanonicalLoadRouteMode::Observed => match compute_guarded(
            ctx,
            &HostSelectedRepositoryFileEffectObservationKey::new(
                key.workspace.clone(),
                seed.owner().clone(),
                seed.ordinal(),
            ),
        )
        .await
        {
            Ok(SourcePreparationOutcome::Need(need)) => {
                return SourcePreparationOutcome::Need(need);
            }
            Ok(SourcePreparationOutcome::Complete(Err(error))) => {
                return SourcePreparationOutcome::Complete(Err(
                    HostCanonicalRepositoryLoadRouteObservationError::Effect { route, error },
                ));
            }
            Ok(SourcePreparationOutcome::Complete(Ok(observed))) => {
                (observed.result().clone(), observed.observations().dupe())
            }
            Err(error) => {
                return SourcePreparationOutcome::Complete(Ok(ControlFlow::Break((
                    Arc::new(Err(HostCanonicalRepositoryLoadRouteError {
                        canonical_repo: key.canonical_repo.clone(),
                        kind: HostCanonicalRepositoryLoadRouteErrorKind::EffectCompute(
                            error.to_string().into(),
                        ),
                    })),
                    route_observations,
                ))));
            }
        },
    };
    let observations =
        match merge_load_route_observations(&route_observations, &effect_observations) {
            Ok(value) => value,
            Err(error) => {
                return SourcePreparationOutcome::Complete(Err(
                    HostCanonicalRepositoryLoadRouteObservationError::Merge { route, error },
                ));
            }
        };
    match result.as_ref() {
        Ok(effect) => SourcePreparationOutcome::Complete(Ok(ControlFlow::Continue((
            Some(effect.plan().clone()),
            effect.filesystem_realization().cloned(),
            effect.workspace_realization().cloned(),
            observations,
        )))),
        Err(error) => SourcePreparationOutcome::Complete(Ok(ControlFlow::Break((
            Arc::new(Err(HostCanonicalRepositoryLoadRouteError {
                canonical_repo: key.canonical_repo.clone(),
                kind: HostCanonicalRepositoryLoadRouteErrorKind::Effect(error.clone()),
            })),
            observations,
        )))),
    }
}

async fn compute_load_route(
    ctx: &mut DiceComputations<'_>,
    key: &HostCanonicalRepositoryLoadRouteKey,
    mode: CanonicalLoadRouteMode,
) -> CanonicalLoadRouteDriverOutcome {
    let (route, observations) = match compute_route_predecessor(ctx, key, mode).await {
        SourcePreparationOutcome::Need(need) => return SourcePreparationOutcome::Need(need),
        SourcePreparationOutcome::Complete(Err(error)) => {
            return SourcePreparationOutcome::Complete(Err(error));
        }
        SourcePreparationOutcome::Complete(Ok(ControlFlow::Continue(value))) => value,
        SourcePreparationOutcome::Complete(Ok(ControlFlow::Break(value))) => {
            return SourcePreparationOutcome::Complete(Ok(value));
        }
    };
    let (plan, filesystem_realization, workspace_realization, observations) =
        match compute_generated_effect(ctx, key, route.clone(), observations, mode).await {
            SourcePreparationOutcome::Need(need) => return SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => {
                return SourcePreparationOutcome::Complete(Err(error));
            }
            SourcePreparationOutcome::Complete(Ok(ControlFlow::Continue(value))) => value,
            SourcePreparationOutcome::Complete(Ok(ControlFlow::Break(value))) => {
                return SourcePreparationOutcome::Complete(Ok(value));
            }
        };
    let result = if let Some(realization) = workspace_realization {
        slug_bzlmod_v2::host_canonical_repository_source_input_with_workspace_realization(
            route,
            realization,
        )
    } else {
        host_canonical_repository_source_input_with_filesystem_realization(
            route,
            plan,
            filesystem_realization,
        )
    }
    .map(|input| HostCanonicalRepositoryLoadRoute { input })
    .map_err(|error| HostCanonicalRepositoryLoadRouteError {
        canonical_repo: key.canonical_repo.clone(),
        kind: HostCanonicalRepositoryLoadRouteErrorKind::Projection(error),
    });
    complete_load_route(result, observations)
}

#[async_trait]
impl Key for HostCanonicalRepositoryLoadRouteKey {
    type Value = HostCanonicalRepositoryLoadRouteOutcome;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        match compute_load_route(ctx, self, CanonicalLoadRouteMode::Legacy).await {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                debug_assert!(observations.observations().is_empty());
                SourcePreparationOutcome::Complete(result)
            }
            SourcePreparationOutcome::Complete(Err(_)) => {
                unreachable!("legacy canonical load route has no observed outer")
            }
        }
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

#[async_trait]
impl Key for HostCanonicalRepositoryLoadRouteObservationKey {
    fn allow_batched_verified_match(&self) -> bool {
        true
    }

    type Value = SourcePreparationOutcome<
        Result<
            ObservedHostCanonicalRepositoryLoadRoute,
            HostCanonicalRepositoryLoadRouteObservationError,
        >,
    >;

    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        match compute_load_route(ctx, &self.0, CanonicalLoadRouteMode::Observed).await {
            SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
            SourcePreparationOutcome::Complete(Err(error)) => {
                SourcePreparationOutcome::Complete(Err(error))
            }
            SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                SourcePreparationOutcome::Complete(Ok(ObservedHostCanonicalRepositoryLoadRoute {
                    result,
                    observations,
                }))
            }
        }
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}
