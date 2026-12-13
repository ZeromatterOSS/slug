/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

//! Public loading-query evaluation facade.

use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;
use std::path::PathBuf;
use std::sync::Arc;

use allocative::Allocative;
use async_trait::async_trait;
use compact_str::CompactString;
use dice::CancellationContext;
use dice::DiceComputations;
use dice::Key;
use dupe::Dupe;
use slug_bzlmod_v2::RootModuleLoadingAnchorKey;
use slug_bzlmod_v2::RootModuleLoadingAnchorObservationKey;
use slug_bzlmod_v2::SourcePreparationNeeds;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::TargetName;
use slug_identity_v2::TargetPattern;
use slug_loading_v2::LoadingPreparationOutcome;
use slug_loading_v2::LoadingQueryCursorDisposition as CursorDisposition;
use slug_loading_v2::LoadingQueryPhase as Phase;
use slug_loading_v2::LoadingQueryWork as Work;
use slug_workspace_v2::ImageDescriptorBudgetError;
use slug_workspace_v2::ImageDescriptorReservation;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::ObservedPathFrontierError;
use slug_workspace_v2::PathObservationEpoch;
use starlark_map::Hashed;
use starlark_map::small_map::BoundedMapError;
use starlark_map::small_set::SmallSet;

use crate::QueryPolicy;
use crate::generic::QueryEvaluator;
use crate::graph::QueryError;
use crate::graph::QueryGraphProjection;
use crate::graph::QueryLabel;
use crate::graph::QueryLabelRef;
use crate::loading_environment::LoadingQueryEnvironment;
use crate::loading_environment::PendingDependency;
use crate::loading_receipt::admits_loading_graph_receipt;
pub use crate::output::QueryOrder;
pub use crate::output::QueryOutput;
use crate::parse_query_expression;
use crate::validate_loading_query;

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq, Hash, Allocative)]
pub enum QueryOutputCompletion {
    #[default]
    Standard,
    LabelKind,
    BootstrapDepsReceipt,
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct RootQueryCommandKey {
    workspace: NormalizedAbsolutePath,
    source: CompactString,
    order: QueryOrder,
    policy: QueryPolicy,
    completion: QueryOutputCompletion,
}

#[doc(hidden)]
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct RootQueryCommandObservationKey(RootQueryCommandKey);

#[doc(hidden)]
#[derive(Debug, Clone, Eq, PartialEq, Allocative, Dupe)]
pub struct ObservedRootQueryCommand {
    result: Arc<Result<QueryOutput, QueryError>>,
    observations: PathObservationEpoch,
}

impl ObservedRootQueryCommand {
    #[doc(hidden)]
    pub fn result(&self) -> &Arc<Result<QueryOutput, QueryError>> {
        &self.result
    }

    #[doc(hidden)]
    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }

    #[doc(hidden)]
    pub fn into_result(self) -> Arc<Result<QueryOutput, QueryError>> {
        self.result
    }
}

impl RootQueryCommandKey {
    pub fn new(
        workspace: NormalizedAbsolutePath,
        source: impl Into<CompactString>,
        order: QueryOrder,
        policy: QueryPolicy,
        completion: QueryOutputCompletion,
    ) -> Result<Self, QueryError> {
        let source = source.into();
        let expression = parse_query_expression(&source)
            .map_err(|error| QueryError::syntax(error.to_string()))?;
        validate_loading_query(&expression)
            .map_err(|error| QueryError::syntax(error.to_string()))?;
        if completion == QueryOutputCompletion::BootstrapDepsReceipt
            && !admits_loading_graph_receipt(&expression)
        {
            return Err(QueryError::syntax(
                "--slug_graph_receipt requires deps(//app/slug_cli_v2:slug) without a depth",
            ));
        }
        Ok(Self {
            workspace,
            source,
            order,
            policy,
            completion,
        })
    }
}

impl RootQueryCommandObservationKey {
    #[doc(hidden)]
    pub fn new(
        workspace: NormalizedAbsolutePath,
        source: impl Into<CompactString>,
        order: QueryOrder,
        policy: QueryPolicy,
        completion: QueryOutputCompletion,
    ) -> Result<Self, QueryError> {
        RootQueryCommandKey::new(workspace, source, order, policy, completion).map(Self)
    }

    #[doc(hidden)]
    pub fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.0.workspace
    }

    /// Construct a provisional traversal under the command's optional
    /// descriptor credit, separately from mandatory source admission.
    #[doc(hidden)]
    pub fn path_frontier(
        &self,
        mut credit: ImageDescriptorReservation,
    ) -> Option<QueryPathFrontier> {
        let expression = parse_query_expression(&self.0.source).ok()?;
        let deps = depthless_single_deps(&expression)?;
        let literal = deps.target();
        let fixed = self
            .0
            .workspace
            .retained_storage_bytes()?
            .checked_add(literal.len())?;
        credit.try_grow(fixed).ok()?;
        Some(QueryPathFrontier {
            workspace: self.0.workspace.dupe(),
            policy: self.0.policy,
            completion: self.0.completion,
            literal: Box::from(literal),
            seen: SmallSet::new(),
            packages: SmallSet::new(),
            apparent: SmallSet::new(),
            paid_names: SmallSet::new(),
            next: 0,
            seen_backing: 0,
            package_backing: 0,
            apparent_backing: 0,
            name_backing: 0,
            credit,
        })
    }
}

fn depthless_single_deps(expression: &crate::QueryExpression) -> Option<crate::expr::CqueryDepsSpec> {
    let deps = expression.cquery_deps_spec()?;
    (deps.depth().is_none()
        && matches!(TargetPattern::parse(deps.target()).ok()?, TargetPattern::Single(_)))
        .then_some(deps)
}

fn graph_projection(expression: &crate::QueryExpression) -> QueryGraphProjection {
    if depthless_single_deps(expression).is_some() {
        QueryGraphProjection::Dependencies
    } else {
        QueryGraphProjection::Full
    }
}

/// Logical FIFO labels and membership for one command's provisional path discovery.
#[doc(hidden)]
pub struct QueryPathFrontier {
    workspace: NormalizedAbsolutePath,
    policy: QueryPolicy,
    completion: QueryOutputCompletion,
    literal: Box<str>,
    seen: SmallSet<CursorLabel>,
    packages: SmallSet<CursorPackage>,
    apparent: SmallSet<Arc<ApparentRepoName>>,
    // Package prototypes retain the storage behind these addresses.
    paid_names: SmallSet<usize>,
    // New labels append in first-seen order. The unprocessed suffix of
    // the ordered set is the FIFO, including after suspension.
    next: usize,
    seen_backing: usize,
    package_backing: usize,
    apparent_backing: usize,
    name_backing: usize,
    credit: ImageDescriptorReservation,
}

// The first real canonical label in a package supplies validated thin
// handles and the exact mapping provenance. Its target allocation is paid
// by that first row and can be replaced on the stack for lookups.
#[derive(Clone)]
struct CursorPackage(CanonicalLabel);
impl Dupe for CursorPackage {}

impl PartialEq for CursorPackage {
    fn eq(&self, other: &Self) -> bool {
        self.0.package() == other.0.package() && self.0.mapping_id() == other.0.mapping_id()
    }
}
impl Eq for CursorPackage {}
impl Hash for CursorPackage {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.package().hash(state);
        self.0.mapping_id().hash(state);
    }
}

#[derive(Clone)]
struct CursorLabel {
    package: u32,
    apparent: Option<std::num::NonZeroU32>,
    target: TargetName,
}
impl Dupe for CursorLabel {}

impl PartialEq for CursorLabel {
    fn eq(&self, other: &Self) -> bool {
        self.package == other.package && self.target == other.target
    }
}
impl Eq for CursorLabel {}
impl Hash for CursorLabel {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.package.hash(state);
        self.target.hash(state);
    }
}

#[derive(Debug)]
enum CursorAdmissionError {
    Budget(usize),
    Other,
}

fn grow_cursor(
    credit: &mut ImageDescriptorReservation,
    bytes: usize,
) -> Result<(), CursorAdmissionError> {
    credit.try_grow(bytes).map_err(|error| match error {
        ImageDescriptorBudgetError::ResourceLimit => {
            // This exact prospective debit includes any simultaneous old and
            // replacement tables. ResourceLimit means the sum fit usize.
            CursorAdmissionError::Budget(credit.charged_bytes() + bytes)
        }
        _ => CursorAdmissionError::Other,
    })
}

impl QueryPathFrontier {
    // Admission consumes the cursor. Any failure drops its names, labels and
    // credit together instead of exposing a partially admitted append.
    fn enqueue(mut self, label: QueryLabel) -> Result<Self, CursorAdmissionError> {
        let label = label.borrowed();
        let canonical = label.canonical;
        let package = CursorPackage(canonical.clone());
        let existing = self.packages.get_index_of(&package);
        let package_id = u32::try_from(existing.unwrap_or(self.packages.len()))
            .map_err(|_| CursorAdmissionError::Other)?;
        let mut row = CursorLabel {
            package: package_id,
            apparent: None,
            target: canonical.target().clone(),
        };
        if self.seen.contains(&row) {
            return Ok(self);
        }
        label.owner_ref().map_err(|_| CursorAdmissionError::Other)?;
        grow_cursor(&mut self.credit, row.target.retained_capacity_bytes())?;
        if existing.is_none() {
            let repo = canonical.package().repo();
            let path = canonical.package().package();
            for (id, bytes) in [
                repo.storage_identity()
                    .map(|id| (id, repo.retained_capacity_bytes())),
                path.storage_identity()
                    .map(|id| (id, path.retained_capacity_bytes())),
                canonical
                    .mapping_id()
                    .map(|id| (id.as_str().as_ptr() as usize, id.retained_capacity_bytes())),
            ]
            .into_iter()
            .flatten()
            {
                if !self.paid_names.contains(&id) {
                    grow_cursor(&mut self.credit, bytes)?;
                    append_cursor_row(
                        &mut self.paid_names,
                        id,
                        &mut self.name_backing,
                        &mut self.credit,
                    )?;
                }
            }
            append_cursor_row(
                &mut self.packages,
                package,
                &mut self.package_backing,
                &mut self.credit,
            )?;
        }
        if let Some(apparent) = label.apparent_owner() {
            let existing = self.apparent.get_index_of(apparent.as_ref());
            row.apparent = u32::try_from(existing.unwrap_or(self.apparent.len()))
                .ok()
                .and_then(|id| id.checked_add(1))
                .and_then(std::num::NonZeroU32::new);
            if row.apparent.is_none() {
                return Err(CursorAdmissionError::Other);
            }
            if existing.is_none() {
                let bytes = (std::mem::size_of::<[usize; 2]>()
                    + std::mem::size_of::<ApparentRepoName>())
                .checked_add(apparent.retained_capacity_bytes())
                .ok_or(CursorAdmissionError::Other)?;
                grow_cursor(&mut self.credit, bytes)?;
                append_cursor_row(
                    &mut self.apparent,
                    apparent.dupe(),
                    &mut self.apparent_backing,
                    &mut self.credit,
                )?;
            }
        }
        append_cursor_row(
            &mut self.seen,
            row,
            &mut self.seen_backing,
            &mut self.credit,
        )?;
        Ok(self)
    }

    fn package(&self, row: &CursorLabel) -> &CanonicalLabel {
        &self
            .packages
            .get_index(row.package as usize)
            .expect("retained Query package")
            .0
    }

    fn apparent(&self, row: &CursorLabel) -> Option<&Arc<ApparentRepoName>> {
        row.apparent.map(|id| {
            self.apparent
                .get_index(id.get() as usize - 1)
                .expect("retained Query spelling")
        })
    }

    /// Core may resume a returned cursor only after an exact pure-path append
    /// in the same scoped command. None selects the ordinary RetryWhole pass.
    #[doc(hidden)]
    pub async fn advance(
        mut self,
        ctx: &mut DiceComputations<'_>,
        cancellations: &CancellationContext,
        refused_cursor_bytes: &mut Option<usize>,
    ) -> Option<(Self, SourcePreparationNeeds)> {
        if cancellations.is_cancelled() {
            return None;
        }
        let query_work = Work::from_ctx(ctx);
        let note = |disposition| Work::cursor_disposition(query_work.as_ref(), disposition);
        let mut remember_budget = |error: &CursorAdmissionError| {
            if let CursorAdmissionError::Budget(bytes) = error {
                *refused_cursor_bytes = Some(*bytes);
                note(CursorDisposition::Budget);
            }
        };
        let workspace = self.workspace.dupe();
        let anchor = match ctx
            .compute(&RootModuleLoadingAnchorObservationKey::new(
                workspace.dupe(),
            ))
            .await
            .ok()?
        {
            LoadingPreparationOutcome::Complete(Ok(anchor)) => anchor,
            LoadingPreparationOutcome::Need(need) if self.seen.is_empty() => {
                return finish_cursor_need(self, need, cancellations, note);
            }
            _ => return None,
        };
        if cancellations.is_cancelled() || anchor.result().is_err() {
            return None;
        }
        let mut environment = LoadingQueryEnvironment::new_root_observed(
            ctx,
            workspace,
            self.policy,
            anchor.observations().dupe(),
        )
        .with_graph_projection(QueryGraphProjection::Dependencies);
        environment.query_work = query_work.clone();
        if self.seen.is_empty() {
            match environment.discover_literal_label(&self.literal).await {
                Ok(label) => {
                    if cancellations.is_cancelled() {
                        return None;
                    }
                    self = self
                        .enqueue(label?)
                        .inspect_err(&mut remember_budget)
                        .ok()?;
                }
                Err(error) if error.is_preparation_restart() => {
                    let need = environment.take_preparation_needs()?;
                    return finish_cursor_need(self, need, cancellations, note);
                }
                Err(_) => return None,
            }
        }
        while self.next < self.seen.len() {
            if cancellations.is_cancelled() {
                return None;
            }
            let discovered = {
                let row = self.seen.get_index(self.next)?;
                let canonical = self.package(row).with_target(row.target.clone());
                let label = QueryLabelRef::from_parts(&canonical, self.apparent(row));
                environment.discover_dependencies(label).await
            };
            match discovered {
                Ok(children) => {
                    if cancellations.is_cancelled() {
                        return None;
                    }
                    self.next += 1;
                    for child in children.children() {
                        self = self
                            .enqueue(child.dupe())
                            .inspect_err(&mut remember_budget)
                            .ok()?;
                    }
                }
                Err(error) if error.is_preparation_restart() => {
                    if cancellations.is_cancelled() {
                        return None;
                    }
                    let first = environment.take_preparation_needs()?;
                    if first.only_path_observations().is_none() {
                        note(CursorDisposition::Barrier);
                        return None;
                    }
                    let need = if self.completion == QueryOutputCompletion::BootstrapDepsReceipt
                        && self.seen.len() - self.next > 1
                    {
                        environment
                            .batch_provisional_path_need(
                                first,
                                self.seen
                                    .iter()
                                    .skip(self.next + 1)
                                    .map(|row| PendingDependency::Packed {
                                        package: self.package(row),
                                        target: &row.target,
                                        apparent: self.apparent(row),
                                    }),
                            )
                            .await
                    } else {
                        first
                    };
                    return finish_cursor_need(self, need, cancellations, note);
                }
                Err(_) => return None,
            }
        }
        note(CursorDisposition::Drained);
        None
    }
}

fn finish_cursor_need(
    cursor: QueryPathFrontier,
    need: SourcePreparationNeeds,
    cancellations: &CancellationContext,
    note: impl FnOnce(CursorDisposition),
) -> Option<(QueryPathFrontier, SourcePreparationNeeds)> {
    if cancellations.is_cancelled() {
        return None;
    }
    if need.only_path_observations().is_none() {
        note(CursorDisposition::Barrier);
        return None;
    }
    note(CursorDisposition::PathNeed);
    Some((cursor, need))
}

fn append_cursor_row<T: Dupe + std::hash::Hash>(
    set: &mut SmallSet<T>,
    row: T,
    backing: &mut usize,
    credit: &mut ImageDescriptorReservation,
) -> Result<(), CursorAdmissionError> {
    let mut replacement = 0;
    set.try_insert_unique_hashed_bounded(Hashed::new(row), |_, bytes| {
        if bytes != 0 {
            // Prepay the replacement while the old ordered table is live.
            if replacement != 0 {
                return Err(CursorAdmissionError::Other);
            }
            grow_cursor(credit, bytes)?;
            replacement = bytes;
        }
        Ok(())
    })
    .map_err(|error| match error {
        BoundedMapError::Operation(error) => error,
        _ => CursorAdmissionError::Other,
    })?;
    if replacement != 0 {
        let retained = credit
            .charged_bytes()
            .checked_sub(*backing)
            .ok_or(CursorAdmissionError::Other)?;
        credit
            .shrink_to(retained)
            .map_err(|_| CursorAdmissionError::Other)?;
        *backing = replacement;
    }
    Ok(())
}

impl fmt::Display for RootQueryCommandKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "root-query-command:{}", self.source)
    }
}

impl fmt::Display for RootQueryCommandObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

#[derive(Clone, Copy)]
enum RootQueryMode {
    Legacy,
    Observed,
}

type ObservedRootQueryValue =
    LoadingPreparationOutcome<Result<ObservedRootQueryCommand, ObservedPathFrontierError>>;

fn root_query_complete(
    result: Result<QueryOutput, QueryError>,
    observations: PathObservationEpoch,
) -> ObservedRootQueryValue {
    LoadingPreparationOutcome::Complete(Ok(ObservedRootQueryCommand {
        result: Arc::new(result),
        observations,
    }))
}

#[async_trait]
impl Key for RootQueryCommandKey {
    type Value = LoadingPreparationOutcome<Arc<Result<QueryOutput, QueryError>>>;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        match compute_root_query_command(self, ctx, RootQueryMode::Legacy).await {
            LoadingPreparationOutcome::Need(need) => LoadingPreparationOutcome::Need(need),
            LoadingPreparationOutcome::Complete(Ok(value)) => {
                LoadingPreparationOutcome::Complete(value.result)
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                panic!("legacy root query produced observed outer error: {error}")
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
impl Key for RootQueryCommandObservationKey {
    type Value = ObservedRootQueryValue;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        compute_root_query_command(&self.0, ctx, RootQueryMode::Observed).await
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

async fn compute_root_query_command(
    key: &RootQueryCommandKey,
    ctx: &mut DiceComputations<'_>,
    mode: RootQueryMode,
) -> ObservedRootQueryValue {
    let query_work = Work::from_ctx(ctx);
    let anchor_timer = Work::timer(query_work.as_ref(), Phase::Anchor);
    let observations = match mode {
        RootQueryMode::Legacy => match ctx
            .compute(&RootModuleLoadingAnchorKey::new(key.workspace.clone()))
            .await
            .expect("root module loading anchor DICE invariant")
        {
            LoadingPreparationOutcome::Need(need) => {
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(anchor) => match anchor.as_ref() {
                Ok(_) => PathObservationEpoch::empty(),
                Err(error) => {
                    return root_query_complete(
                        Err(QueryError::package_loading(error.to_string())),
                        PathObservationEpoch::empty(),
                    );
                }
            },
        },
        RootQueryMode::Observed => match ctx
            .compute(&RootModuleLoadingAnchorObservationKey::new(
                key.workspace.clone(),
            ))
            .await
            .expect("observed root module loading anchor DICE invariant")
        {
            LoadingPreparationOutcome::Need(need) => {
                if let Some(work) = &query_work {
                    work.leading_need(Phase::Anchor);
                }
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(anchor)) => match anchor.result() {
                Ok(_) => anchor.observations().dupe(),
                Err(error) => {
                    return root_query_complete(
                        Err(QueryError::package_loading(error.to_string())),
                        anchor.observations().dupe(),
                    );
                }
            },
        },
    };

    drop(anchor_timer);
    let expression = match parse_query_expression(&key.source) {
        Ok(expression) => expression,
        Err(error) => {
            return root_query_complete(Err(QueryError::syntax(error.to_string())), observations);
        }
    };
    let mut environment = match mode {
        RootQueryMode::Legacy => {
            LoadingQueryEnvironment::new_root(ctx, key.workspace.clone(), key.policy)
        }
        RootQueryMode::Observed => LoadingQueryEnvironment::new_root_observed(
            ctx,
            key.workspace.clone(),
            key.policy,
            observations,
        ),
    }
    .with_graph_projection(graph_projection(&expression));
    environment.query_work = query_work;
    let mut evaluator = QueryEvaluator::new(environment);
    let result =
        evaluate_parsed_query(&mut evaluator, &expression, key.order, key.completion).await;
    if result
        .as_ref()
        .is_err_and(QueryError::is_preparation_restart)
    {
        return LoadingPreparationOutcome::Need(
            evaluator
                .environment
                .take_preparation_needs()
                .expect("query restart sentinel requires typed preparation Needs"),
        );
    }
    if result
        .as_ref()
        .is_err_and(QueryError::is_observation_restart)
    {
        return LoadingPreparationOutcome::Complete(Err(evaluator
            .environment
            .take_observation_outer()
            .expect("query observation sentinel requires typed outer failure")));
    }
    assert!(
        evaluator.environment.take_preparation_needs().is_none(),
        "typed query Needs require the private restart sentinel"
    );
    assert!(
        evaluator.environment.take_observation_outer().is_none(),
        "typed query outer failures require the private restart sentinel"
    );
    let observations = evaluator.environment.take_observations();
    root_query_complete(result, observations)
}

pub async fn evaluate_loading_query(
    ctx: &mut DiceComputations<'_>,
    workspace: PathBuf,
    source: &str,
    order: QueryOrder,
) -> Result<QueryOutput, QueryError> {
    evaluate_loading_query_with_policy(ctx, workspace, source, order, QueryPolicy::default()).await
}

pub async fn evaluate_loading_query_with_policy(
    ctx: &mut DiceComputations<'_>,
    workspace: PathBuf,
    source: &str,
    order: QueryOrder,
    policy: QueryPolicy,
) -> Result<QueryOutput, QueryError> {
    evaluate_loading_query_with_policy_and_output_completion(
        ctx,
        workspace,
        source,
        order,
        policy,
        QueryOutputCompletion::Standard,
    )
    .await
}

pub async fn evaluate_loading_query_with_policy_and_output_completion(
    ctx: &mut DiceComputations<'_>,
    workspace: PathBuf,
    source: &str,
    order: QueryOrder,
    policy: QueryPolicy,
    completion: QueryOutputCompletion,
) -> Result<QueryOutput, QueryError> {
    let expression =
        parse_query_expression(source).map_err(|error| QueryError::syntax(error.to_string()))?;
    validate_loading_query(&expression).map_err(|error| QueryError::syntax(error.to_string()))?;
    let environment = LoadingQueryEnvironment::new(ctx, workspace, policy)
        .with_graph_projection(graph_projection(&expression));
    let mut evaluator = QueryEvaluator::new(environment);
    evaluate_parsed_query(&mut evaluator, &expression, order, completion).await
}

async fn evaluate_parsed_query(
    evaluator: &mut QueryEvaluator<LoadingQueryEnvironment<'_, '_>>,
    expression: &crate::QueryExpression,
    order: QueryOrder,
    completion: QueryOutputCompletion,
) -> Result<QueryOutput, QueryError> {
    if completion == QueryOutputCompletion::BootstrapDepsReceipt {
        evaluator.environment.start_loading_graph_receipt(expression);
    }
    let targets = evaluator.evaluate(&expression).await?;
    let _output_timer = Work::timer(evaluator.environment.query_work.as_ref(), Phase::Output);
    evaluator.environment.complete_deferred_dependency_edges();
    if completion == QueryOutputCompletion::LabelKind {
        evaluator.environment.complete_label_kinds(&targets).await?;
    }
    let graph = evaluator.environment.selected_graph(&targets, completion);
    let labels: Vec<CompactString> = if order == QueryOrder::Full {
        evaluator
            .environment
            .selected_full_order(&targets)
            .into_iter()
            .map(|label| label.output_label())
            .collect()
    } else {
        let mut labels = targets
            .unique_output_labels(&evaluator.environment.candidates)
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        if !expression.is_top_level_somepath() {
            labels.sort_unstable();
        }
        labels
            .into_iter()
            .map(|label| label.output_label())
            .collect()
    };
    let loading_receipt = evaluator
        .environment
        .finish_loading_graph_receipt(graph.nodes.len(), labels.len());
    Ok(QueryOutput {
        labels: labels.into(),
        graph,
        loading_receipt,
    })
}


#[cfg(test)]
mod query_cursor_storage_tests {
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::CanonicalRepoName;
    use slug_identity_v2::PackageIdentifier;
    use slug_identity_v2::PackagePath;
    use slug_identity_v2::RepositoryMapping;
    use slug_identity_v2::RepositoryMappingId;
    use slug_workspace_v2::ImageDescriptorBudget;
    use starlark_map::small_map::SmallMap;

    use super::*;

    fn cursor_key() -> RootQueryCommandObservationKey {
        RootQueryCommandObservationKey::new(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            "deps(//:root)",
            QueryOrder::Auto,
            QueryPolicy::default(),
            QueryOutputCompletion::Standard,
        )
        .unwrap()
    }

    fn packed_label(
        cursor: &QueryPathFrontier,
        index: usize,
    ) -> (CanonicalLabel, Option<&Arc<ApparentRepoName>>) {
        let row = cursor.seen.get_index(index).unwrap();
        (
            cursor.package(row).with_target(row.target.clone()),
            cursor.apparent(row),
        )
    }

    #[test]
    fn packed_cursor_first_routes_and_foreign_mapping_are_exact() {
        let package = PackageIdentifier::new(
            CanonicalRepoName::new("dep+real_repository").unwrap(),
            PackagePath::parse("pkg").unwrap(),
        );
        let route = |name| Arc::new(ApparentRepoName::new(name).unwrap());
        let first = QueryLabel::in_typed_package(&package, "a", Some(route("first"))).unwrap();
        let alternate =
            QueryLabel::in_typed_package(&package, "a", Some(route("alternate"))).unwrap();
        let second = QueryLabel::in_typed_package(&package, "b", Some(route("alternate"))).unwrap();
        let another = QueryLabel::in_typed_package(&package, "c", Some(route("first"))).unwrap();
        assert_eq!(first, alternate);
        let mut mapping = RepositoryMapping::new(RepositoryMappingId::new("foreign-map").unwrap());
        mapping.insert(
            ApparentRepoName::new("first").unwrap(),
            package.repo().clone(),
        );
        let foreign = QueryLabel::from_canonical(
            ApparentLabel::parse("@first//pkg:a")
                .unwrap()
                .resolve(&mapping),
        );
        assert_ne!(foreign, first);
        let budget = ImageDescriptorBudget::new(1 << 20);
        let cursor = cursor_key()
            .path_frontier(budget.try_reserve(0).unwrap())
            .unwrap()
            .enqueue(first.dupe())
            .unwrap();
        let charged = budget.used_bytes();
        let malformed_duplicate = QueryLabel::in_typed_package(
            &package,
            "a",
            Some(Arc::new(ApparentRepoName::root())),
        )
        .unwrap();
        assert!(malformed_duplicate.owner_ref().is_err());
        let cursor = cursor.enqueue(alternate).unwrap();
        let cursor = cursor.enqueue(malformed_duplicate).unwrap();
        assert_eq!(budget.used_bytes(), charged);
        let cursor = cursor
            .enqueue(second.dupe())
            .unwrap()
            .enqueue(another)
            .unwrap()
            .enqueue(foreign.dupe())
            .unwrap();
        assert_eq!(cursor.packages.len(), 2);
        assert_eq!(cursor.apparent.len(), 2);
        assert_eq!(cursor.seen.len(), 4);
        for (index, expected) in [
            (0, Some("first")),
            (1, Some("alternate")),
            (2, Some("first")),
            (3, None),
        ] {
            let (canonical, route) = packed_label(&cursor, index);
            assert_eq!(
                QueryLabelRef::from_parts(&canonical, route)
                    .receipt_routing()
                    .2,
                expected
            );
        }
        let mut graph = SmallMap::new();
        graph.insert(first, 1);
        graph.insert(second, 2);
        {
            let (canonical, route) = packed_label(&cursor, 0);
            assert_eq!(
                graph.get(&QueryLabelRef::from_parts(&canonical, route)),
                Some(&1)
            );
        }
        {
            let (canonical, route) = packed_label(&cursor, 3);
            assert!(
                graph
                    .get(&QueryLabelRef::from_parts(&canonical, route))
                    .is_none()
            );
            graph.insert(foreign, 3);
            assert_eq!(
                graph.get(&QueryLabelRef::from_parts(&canonical, route)),
                Some(&3)
            );
        }
        drop(cursor);
        assert_eq!(budget.used_bytes(), 0);
    }

    #[test]
    fn packed_cursor_pays_exact_replacement_overlap_and_refunds_on_refusal() {
        let key = cursor_key();
        let package = PackageIdentifier::new(
            CanonicalRepoName::new("dep+real_repository").unwrap(),
            PackagePath::parse("pkg").unwrap(),
        );
        let label = |name| QueryLabel::in_typed_package(&package, name, None).unwrap();
        let create = |budget: &ImageDescriptorBudget| {
            key.path_frontier(budget.try_reserve(0).unwrap()).unwrap()
        };
        let fill = |budget: &ImageDescriptorBudget| {
            create(budget)
                .enqueue(label("first"))
                .and_then(|cursor| cursor.enqueue(label("second")))
        };

        let budget = ImageDescriptorBudget::new(1 << 20);
        let cursor = fill(&budget).unwrap();
        let exact_peak = budget.peak_reserved_bytes();
        assert!(exact_peak > budget.used_bytes());
        assert_eq!(cursor.packages.len(), 1);
        drop(cursor);
        assert_eq!(budget.used_bytes(), 0);

        let exact = ImageDescriptorBudget::new(exact_peak);
        let cursor = fill(&exact).unwrap();
        assert_eq!(exact.peak_reserved_bytes(), exact_peak);
        drop(cursor);
        assert_eq!(exact.used_bytes(), 0);

        let short = ImageDescriptorBudget::new(exact_peak - 1);
        assert!(
            matches!(fill(&short), Err(CursorAdmissionError::Budget(bytes)) if bytes == exact_peak)
        );
        assert_eq!(short.used_bytes(), 0);
    }
}
