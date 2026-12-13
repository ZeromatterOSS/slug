/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

//! Loading-query evaluation backed by the retained DICE transaction.

use std::collections::VecDeque;
use std::hash::Hash;
use std::hash::Hasher;
use std::num::NonZeroU32;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use compact_str::CompactString;
use dice::DiceComputations;
use dupe::Dupe;
use regex::Regex;
use slug_bzlmod_v2::HostRootPackageBoundaryKey;
use slug_bzlmod_v2::HostRootPackageBoundaryKind;
use slug_bzlmod_v2::HostRootPackageBoundaryObservationKey;
use slug_bzlmod_v2::HostSelectedObservationFrontier;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;
use slug_identity_v2::PackagePath;
use slug_identity_v2::TargetName;
use slug_identity_v2::TargetPattern;
use slug_loading_v2::HostCanonicalRepositoryLoadRouteKey;
use slug_loading_v2::HostCanonicalRepositoryLoadRouteObservationKey;
use slug_loading_v2::HostRootRepositoryLoadRoute;
use slug_loading_v2::HostRootRepositoryLoadRouteKey;
use slug_loading_v2::HostRootRepositoryLoadRouteObservationKey;
use slug_loading_v2::LoadingPreparationNeeds;
use slug_loading_v2::LoadingPreparationOutcome;
use slug_loading_v2::LoadingQueryPhase as Phase;
use slug_loading_v2::LoadingQueryWork as Work;
use slug_loading_v2::OrderedPathNeedLookahead;
use slug_loading_v2::RepositoryPackageLoadKey;
use slug_loading_v2::RepositoryPackageLoadObservationKey;
use slug_loading_v2::RootPackageLoadKey;
use slug_loading_v2::RootPackageLoadObservationKey;
use slug_loading_v2::RootSubtreePackageSetKey;
use slug_loading_v2::RootSubtreePackageSetObservationKey;
use slug_loading_v2::RuleVisibility;
use slug_loading_v2::TestRuleKind;
use slug_loading_v2::discover_build_file_companion;
use slug_loading_v2::keys::PackageLoadKey;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::ObservedPathFrontierError;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::PathObservationAccumulator;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathOutcome;
use slug_workspace_v2::ResolvedPathKey;
use slug_workspace_v2::ResolvedPathObservationKey;
use slug_workspace_v2::ResolvedPathState;
use starlark_map::Equivalent;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

use crate::QueryPolicy;
use crate::evaluator::QueryOutputCompletion;
use crate::generic::QueryEnvironment;
use crate::generic::TargetSet;
use crate::generic::TestSuiteAttribute;
use crate::generic::TestTargetInfo;
use crate::generic::TestTargetKind;
use crate::graph::DependencyPackageGraphKey;
use crate::graph::ExternalQueryRoute;
use crate::graph::ExternalUnconfiguredPackageGraphKey;
use crate::graph::ExternalUnconfiguredPackageGraphObservationKey;
use crate::graph::QueryEdgeKind;
use crate::graph::QueryError;
use crate::graph::QueryGraphProjection;
use crate::graph::QueryLabel;
use crate::graph::QueryLabelRef;
use crate::graph::QueryNode;
use crate::graph::QueryObservationMode;
use crate::graph::RootUnconfiguredPackageGraphKey;
use crate::graph::RootUnconfiguredPackageGraphObservationKey;
use crate::graph::SubtreePackageSetKey;
use crate::graph::UnconfiguredPackageGraph;
use crate::graph::UnconfiguredPackageGraphKey;
use crate::graph::validate_external_alias_actual;
use crate::loading_receipt::LoadingGraphReceipt;
use crate::loading_receipt::LoadingGraphReceiptCapture;
use crate::output::SelectedQueryGraph;
use crate::output::SelectedQueryGraphNode;
use crate::provenance::QueryCandidate;
use crate::provenance::QueryCandidateArena;
use crate::provenance::QueryCandidateBatches;
use crate::provenance::QueryCandidateId;
use crate::provenance::QueryPackageIdentity;
use crate::provenance::QueryPackageRef;
use crate::traversal::ResolvedGraph;

fn map_external_load_error(error: &slug_loading_v2::RepositoryPackageLoadError) -> QueryError {
    if error.is_unsupported_feature() {
        QueryError::unsupported_feature(error.to_string())
    } else {
        QueryError::evaluation(error.to_string())
    }
}

// One parent keeps at most 256 KiB across both query-local lookup tables and
// their retained key/name storage. The DICE values remain shared with their
// authoritative owners and are never copied into a new graph body.
const QUERY_REPOSITORY_MEMO_BYTES: usize = 96 << 10;
const QUERY_PACKAGE_MEMO_BYTES: usize = 160 << 10;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DependencyVisit {
    Record,
    Probe,
    Discover,
}

pub(crate) enum PendingDependency<'a> {
    Candidate(QueryCandidateId),
    Packed {
        package: &'a CanonicalLabel,
        target: &'a TargetName,
        apparent: Option<&'a Arc<ApparentRepoName>>,
    },
}

pub(crate) struct DiscoveredDependencyRow(Arc<UnconfiguredPackageGraph>, usize);

impl DiscoveredDependencyRow {
    pub(crate) fn children(&self) -> impl Iterator<Item = &QueryLabel> {
        let node = self.0.nodes.get_index(self.1).expect("resolved Query row").1;
        node.edges.iter().map(|edge| &edge.target)
    }
}

// Candidate identity coalesces apparent spellings. Lookups use the exact
// retained resolution role, including each verified apparent spelling.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct QueryRepositoryRef<'a>(Option<&'a CanonicalRepoName>, Option<&'a ApparentRepoName>);

impl<'a> From<QueryPackageRef<'a>> for QueryRepositoryRef<'a> {
    fn from(owner: QueryPackageRef<'a>) -> Self {
        Self(owner.canonical_repo, owner.apparent_repo)
    }
}

impl QueryRepositoryRef<'_> {
    fn name_bytes(self) -> Option<usize> {
        self.0
            .map_or(0, CanonicalRepoName::retained_capacity_bytes)
            .checked_add(self.1.map_or(0, ApparentRepoName::retained_capacity_bytes))
    }
}

#[derive(PartialEq, Eq)]
struct QueryRepositoryLookupKey(CanonicalRepoName, Option<ApparentRepoName>);

impl QueryRepositoryLookupKey {
    fn new(reference: QueryRepositoryRef<'_>) -> Self {
        Self(
            reference.0.cloned().unwrap_or_else(CanonicalRepoName::root),
            reference.1.cloned(),
        )
    }

    fn reference(&self) -> QueryRepositoryRef<'_> {
        QueryRepositoryRef((!self.0.is_root()).then_some(&self.0), self.1.as_ref())
    }
}

impl Hash for QueryRepositoryLookupKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.reference().hash(state);
    }
}

impl Equivalent<QueryRepositoryLookupKey> for QueryRepositoryRef<'_> {
    fn equivalent(&self, key: &QueryRepositoryLookupKey) -> bool {
        *self == key.reference()
    }
}

#[derive(PartialEq, Eq)]
struct QueryPackageLookupKey(QueryRepositoryLookupKey, PackagePath);

impl QueryPackageLookupKey {
    fn new(owner: QueryPackageRef<'_>) -> Self {
        Self(
            QueryRepositoryLookupKey::new(owner.into()),
            owner.package.clone(),
        )
    }

    fn reference(&self) -> QueryPackageRef<'_> {
        let QueryRepositoryRef(canonical_repo, apparent_repo) = self.0.reference();
        QueryPackageRef {
            canonical_repo,
            apparent_repo,
            package: &self.1,
        }
    }

    fn name_bytes(owner: QueryPackageRef<'_>) -> Option<usize> {
        QueryRepositoryRef::from(owner)
            .name_bytes()?
            .checked_add(owner.package.retained_capacity_bytes())
    }
}

impl Hash for QueryPackageLookupKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.reference().hash(state);
    }
}

impl Equivalent<QueryPackageLookupKey> for QueryPackageRef<'_> {
    fn equivalent(&self, key: &QueryPackageLookupKey) -> bool {
        *self == key.reference()
    }
}

/// Reserve the fixed table before retaining new keys. Name bytes occupy the
/// remainder. Saturation leaves existing hits and the normal DICE path intact.
struct QueryLookupMemo<K, V, const LIMIT: usize> {
    rows: SmallMap<K, V>,
    max_rows: usize,
    name_bytes: usize,
}

impl<K, V, const LIMIT: usize> Default for QueryLookupMemo<K, V, LIMIT> {
    fn default() -> Self {
        Self {
            rows: SmallMap::new(),
            max_rows: 0,
            name_bytes: 0,
        }
    }
}

impl<K, V, const LIMIT: usize> QueryLookupMemo<K, V, LIMIT> {
    fn admit(&mut self, names: Option<usize>) -> bool {
        let Some(names) = names else { return false };
        if self.max_rows == 0 {
            let available = LIMIT.saturating_sub(std::mem::size_of::<Self>());
            // Leave room for guarded strings beside the actual table.
            let table_limit = available / 5 * 3;
            let mut accepted = 0;
            let mut refused = table_limit + 1;
            while accepted + 1 < refused {
                let candidate = accepted + (refused - accepted) / 2;
                if SmallMap::<K, V>::storage_bytes_for_capacity(candidate)
                    .is_some_and(|bytes| bytes <= table_limit)
                {
                    accepted = candidate;
                } else {
                    refused = candidate;
                }
            }
            let table_bytes = SmallMap::<K, V>::storage_bytes_for_capacity(accepted)
                .expect("bounded query memo fitting table");
            if accepted == 0 || names > available - table_bytes {
                return false;
            }
            self.rows = SmallMap::with_capacity(accepted);
            self.max_rows = accepted;
            self.name_bytes = available - table_bytes;
        }
        if self.rows.len() == self.max_rows || names > self.name_bytes {
            return false;
        }
        self.name_bytes -= names;
        true
    }
}

/// Append-only graph for one loading attempt. A shared edge buffer replaces
/// separately allocated children for each visited target.
#[derive(Default)]
struct RecordedQueryGraph {
    labels: SmallSet<QueryLabel>,
    outgoing: Vec<RecordedSuccessors>,
    edges: Vec<RecordedEdge>,
}

#[derive(Default)]
struct RecordedSuccessors {
    first: Option<NonZeroU32>,
    last: Option<NonZeroU32>,
}

struct RecordedEdge {
    target: u32,
    next: Option<NonZeroU32>,
}

impl RecordedQueryGraph {
    fn add_node(&mut self, label: &QueryLabel) -> usize {
        if let Some(index) = self.labels.get_index_of(label) {
            return index;
        }
        let index = self.outgoing.len();
        self.labels.insert(label.dupe());
        self.outgoing.push(RecordedSuccessors::default());
        index
    }

    fn contains(&self, label: &QueryLabel) -> bool {
        self.labels.contains(label)
    }

    fn edge_slot(id: NonZeroU32) -> usize {
        (id.get() - 1) as usize
    }

    fn record_edge(&mut self, from: &QueryLabel, to: &QueryLabel) {
        let from = self.add_node(from);
        let to = u32::try_from(self.add_node(to)).expect("query graph exceeds u32 node capacity");
        let outgoing = &mut self.outgoing[from];
        let mut current = outgoing.first;
        while let Some(id) = current {
            let edge = &self.edges[Self::edge_slot(id)];
            if edge.target == to {
                return;
            }
            current = edge.next;
        }

        let index = u32::try_from(self.edges.len()).expect("query graph exceeds u32 edge capacity");
        let id = index
            .checked_add(1)
            .and_then(NonZeroU32::new)
            .expect("query graph exceeds u32 edge capacity");
        self.edges.push(RecordedEdge {
            target: to,
            next: None,
        });
        if let Some(previous) = outgoing.last.replace(id) {
            self.edges[Self::edge_slot(previous)].next = Some(id);
        } else {
            outgoing.first = Some(id);
        }
    }

    fn record_dependency_edges(&mut self, source: &QueryLabel, node: &QueryNode) {
        for edge in node.edges.iter() {
            self.record_edge(source, &edge.target);
        }
    }

    fn successors(&self, label: &QueryLabel) -> impl Iterator<Item = &QueryLabel> {
        let mut next = self
            .labels
            .get_index_of(label)
            .and_then(|index| self.outgoing[index].first);
        std::iter::from_fn(move || {
            let edge = &self.edges[Self::edge_slot(next?)];
            next = edge.next;
            Some(
                self.labels
                    .get_index(edge.target as usize)
                    .expect("recorded query label"),
            )
        })
    }
}

pub(crate) struct LoadingQueryEnvironment<'a, 'd> {
    ctx: &'a mut DiceComputations<'d>,
    workspace: PathBuf,
    root_workspace: Option<NormalizedAbsolutePath>,
    preparation_needs: Option<LoadingPreparationNeeds>,
    observation_outer: Option<ObservedPathFrontierError>,
    observations: PathObservationAccumulator,
    observation_mode: QueryObservationMode,
    repository_memo:
        QueryLookupMemo<QueryRepositoryLookupKey, ExternalQueryRoute, QUERY_REPOSITORY_MEMO_BYTES>,
    package_memo: QueryLookupMemo<
        QueryPackageLookupKey,
        Arc<UnconfiguredPackageGraph>,
        QUERY_PACKAGE_MEMO_BYTES,
    >,
    policy: QueryPolicy,
    graph_projection: QueryGraphProjection,
    pub(crate) query_work: Option<Arc<Work>>,
    reported_query_need: bool,
    evaluation_graph: RecordedQueryGraph,
    loading_receipt: Option<LoadingGraphReceiptCapture>,
    node_kinds: SmallMap<QueryLabel, RecordedNodeKind>,
    generated_file_labels: SmallSet<QueryLabel>,
    pub(crate) candidates: QueryCandidateArena,
}

impl<'a, 'd> LoadingQueryEnvironment<'a, 'd> {
    pub(crate) fn new(
        ctx: &'a mut DiceComputations<'d>,
        workspace: PathBuf,
        policy: QueryPolicy,
    ) -> Self {
        Self {
            ctx,
            workspace,
            root_workspace: None,
            preparation_needs: None,
            observation_outer: None,
            observations: PathObservationAccumulator::default(),
            observation_mode: QueryObservationMode::Legacy,
            repository_memo: QueryLookupMemo::default(),
            package_memo: QueryLookupMemo::default(),
            policy,
            graph_projection: QueryGraphProjection::Full,
            query_work: None,
            reported_query_need: false,
            evaluation_graph: RecordedQueryGraph::default(),
            loading_receipt: None,
            node_kinds: SmallMap::new(),
            generated_file_labels: SmallSet::new(),
            candidates: QueryCandidateArena::new(),
        }
    }

    pub(crate) fn new_root(
        ctx: &'a mut DiceComputations<'d>,
        workspace: NormalizedAbsolutePath,
        policy: QueryPolicy,
    ) -> Self {
        Self {
            ctx,
            workspace: workspace.as_path().to_path_buf(),
            root_workspace: Some(workspace),
            preparation_needs: None,
            observation_outer: None,
            observations: PathObservationAccumulator::default(),
            observation_mode: QueryObservationMode::Legacy,
            repository_memo: QueryLookupMemo::default(),
            package_memo: QueryLookupMemo::default(),
            policy,
            graph_projection: QueryGraphProjection::Full,
            query_work: None,
            reported_query_need: false,
            evaluation_graph: RecordedQueryGraph::default(),
            loading_receipt: None,
            node_kinds: SmallMap::new(),
            generated_file_labels: SmallSet::new(),
            candidates: QueryCandidateArena::new(),
        }
    }

    pub(crate) fn new_root_observed(
        ctx: &'a mut DiceComputations<'d>,
        workspace: NormalizedAbsolutePath,
        policy: QueryPolicy,
        observations: PathObservationEpoch,
    ) -> Self {
        let mut environment = Self::new_root(ctx, workspace, policy);
        environment.observation_mode = QueryObservationMode::Observed;
        environment.observations = observations.into();
        environment
    }

    pub(crate) fn take_preparation_needs(&mut self) -> Option<LoadingPreparationNeeds> {
        self.preparation_needs.take()
    }

    pub(crate) fn take_observation_outer(&mut self) -> Option<ObservedPathFrontierError> {
        self.observation_outer.take()
    }

    pub(crate) fn take_observations(&mut self) -> PathObservationEpoch {
        self.repository_memo = QueryLookupMemo::default();
        self.package_memo = QueryLookupMemo::default();
        std::mem::take(&mut self.observations).finish()
    }

    fn merge_observations(&mut self, incoming: &PathObservationEpoch) -> Result<(), QueryError> {
        let _timer = Work::timer(self.query_work.as_ref(), Phase::Merge);
        self.observations
            .merge(incoming)
            .map_err(|error| self.observation_restart(error.into()))
    }

    fn observation_restart(&mut self, error: ObservedPathFrontierError) -> QueryError {
        self.observation_outer.get_or_insert(error);
        QueryError::observation_restart()
    }

    fn timed_preparation_restart(
        &mut self,
        phase: Phase,
        need: LoadingPreparationNeeds,
    ) -> QueryError {
        if !self.reported_query_need
            && let Some(work) = &self.query_work
        {
            work.leading_need(phase);
            self.reported_query_need = true;
        }
        self.preparation_restart(need)
    }

    fn preparation_restart(&mut self, need: LoadingPreparationNeeds) -> QueryError {
        self.preparation_needs = Some(match self.preparation_needs.take() {
            Some(existing) => existing
                .try_union(&need)
                .expect("query preparation Needs must be compatible"),
            None => need,
        });
        QueryError::preparation_restart()
    }

    pub(crate) fn with_graph_projection(mut self, projection: QueryGraphProjection) -> Self {
        self.graph_projection = projection;
        self
    }

    async fn package_graph(
        &mut self,
        package: &str,
    ) -> Result<Arc<UnconfiguredPackageGraph>, QueryError> {
        if let Some(workspace) = self.root_workspace.clone() {
            let package = PackagePath::parse(package).map_err(QueryError::evaluation)?;
            return match self.observation_mode {
                QueryObservationMode::Legacy => match self
                    .ctx
                    .compute(&RootUnconfiguredPackageGraphKey::new(
                        workspace,
                        package,
                        self.graph_projection,
                    ))
                    .await
                    .expect("root query graph DICE invariant")
                {
                    LoadingPreparationOutcome::Need(need) => Err(self.preparation_restart(need)),
                    LoadingPreparationOutcome::Complete(value) => value.as_ref().clone(),
                },
                QueryObservationMode::Observed => match Work::measure(
                    self.query_work.as_ref(),
                    Phase::RootPackage,
                    self.ctx
                        .compute(&RootUnconfiguredPackageGraphObservationKey::new(
                            workspace,
                            package,
                            self.graph_projection,
                        )),
                )
                .await
                .expect("observed root query graph DICE invariant")
                {
                    LoadingPreparationOutcome::Need(need) => {
                        Err(self.timed_preparation_restart(Phase::RootPackage, need))
                    }
                    LoadingPreparationOutcome::Complete(Err(error)) => {
                        Err(self.observation_restart(error))
                    }
                    LoadingPreparationOutcome::Complete(Ok(value)) => {
                        self.merge_observations(value.observations())?;
                        value.result().as_ref().clone()
                    }
                },
            };
        }
        let key = UnconfiguredPackageGraphKey {
            workspace: self.workspace.clone(),
            package: PathBuf::from(package),
        };
        match self.graph_projection {
            QueryGraphProjection::Full => self.ctx.compute(&key).await,
            QueryGraphProjection::Dependencies => {
                self.ctx.compute(&DependencyPackageGraphKey(key)).await
            }
        }
        .map_err(|error| QueryError::evaluation(error.to_string()))?
        .as_ref()
        .clone()
    }

    async fn repository_route(
        &mut self,
        apparent_repo: &slug_identity_v2::ApparentRepoName,
    ) -> Result<HostRootRepositoryLoadRoute, QueryError> {
        let workspace = self.root_workspace.clone().ok_or_else(|| {
            QueryError::evaluation("external repository query requires Host mode")
        })?;
        let key = HostRootRepositoryLoadRouteKey::new(workspace.clone(), apparent_repo.clone())
            .map_err(QueryError::evaluation)?;
        match self.observation_mode {
            QueryObservationMode::Legacy => match self
                .ctx
                .compute(&key)
                .await
                .expect("root repository route DICE invariant")
            {
                LoadingPreparationOutcome::Need(need) => Err(self.preparation_restart(need)),
                LoadingPreparationOutcome::Complete(value) => value
                    .as_ref()
                    .as_ref()
                    .cloned()
                    .map_err(|error| QueryError::evaluation(error.to_string())),
            },
            QueryObservationMode::Observed => match Work::measure(
                self.query_work.as_ref(),
                Phase::Route,
                self.ctx.compute(
                    &HostRootRepositoryLoadRouteObservationKey::new(
                        workspace,
                        apparent_repo.clone(),
                    )
                    .map_err(QueryError::evaluation)?,
                ),
            )
            .await
            .expect("observed root repository route DICE invariant")
            {
                LoadingPreparationOutcome::Need(need) => {
                    Err(self.timed_preparation_restart(Phase::Route, need))
                }
                LoadingPreparationOutcome::Complete(Err(error)) => {
                    Err(self.repository_frontier_error(error.selected_frontier()))
                }
                LoadingPreparationOutcome::Complete(Ok(value)) => {
                    self.merge_observations(value.observations())?;
                    match value.result().as_ref() {
                        Ok(route) => Ok(route.clone()),
                        Err(error) => Err(QueryError::evaluation(error.to_string())),
                    }
                }
            },
        }
    }

    fn repository_frontier_error(
        &mut self,
        frontier: HostSelectedObservationFrontier,
    ) -> QueryError {
        match frontier {
            HostSelectedObservationFrontier::Path(error) => self.observation_restart(error),
            HostSelectedObservationFrontier::Infrastructure(message) => {
                QueryError::evaluation(message.to_string())
            }
        }
    }

    async fn verified_repository_route(
        &mut self,
        owner: QueryPackageRef<'_>,
    ) -> Result<ExternalQueryRoute, QueryError> {
        let canonical_repo = owner.canonical_repo.ok_or_else(|| {
            QueryError::evaluation("external package owner lost its canonical repository")
        })?;
        let key = QueryRepositoryRef::from(owner);
        if let Some(route) = self.repository_memo.rows.get(&key) {
            return Ok(route.clone());
        }
        self.observe_memo_miss(Phase::Route, false);
        let route = if let Some(apparent_repo) = owner.apparent_repo {
            let route = self.repository_route(apparent_repo).await?;
            if route.canonical_repo() != canonical_repo {
                return Err(QueryError::evaluation(format!(
                    "apparent repository '{}' now resolves to '{}' instead of retained '{}'",
                    apparent_repo,
                    route.canonical_repo(),
                    canonical_repo
                )));
            }
            ExternalQueryRoute::apparent(&route)
        } else {
            self.canonical_repository_route(canonical_repo).await?
        };
        // The first lookup has already recorded the DICE dependency and merged
        // its observations into this evaluation's accumulator.
        let names = key
            .name_bytes()
            .and_then(|bytes| bytes.checked_add(route.memo_name_bytes()));
        if self.repository_memo.admit(names) {
            self.repository_memo
                .rows
                .insert(QueryRepositoryLookupKey::new(key), route.clone());
        } else {
            self.observe_memo_miss(Phase::Route, true);
        }
        Ok(route)
    }

    async fn canonical_repository_route(
        &mut self,
        repo: &CanonicalRepoName,
    ) -> Result<ExternalQueryRoute, QueryError> {
        let workspace = self.root_workspace.dupe().ok_or_else(|| {
            QueryError::evaluation("external repository query requires Host mode")
        })?;
        match self.observation_mode {
            QueryObservationMode::Legacy => {
                let route = self
                    .ctx
                    .compute(&HostCanonicalRepositoryLoadRouteKey::new(
                        workspace,
                        repo.clone(),
                    ))
                    .await
                    .expect("canonical repository route DICE invariant");
                match route {
                    LoadingPreparationOutcome::Need(need) => Err(self.preparation_restart(need)),
                    LoadingPreparationOutcome::Complete(result) => result
                        .as_ref()
                        .as_ref()
                        .map(ExternalQueryRoute::canonical)
                        .map_err(|error| QueryError::evaluation(error.to_string())),
                }
            }
            QueryObservationMode::Observed => {
                let route = Work::measure(
                    self.query_work.as_ref(),
                    Phase::Route,
                    self.ctx
                        .compute(&HostCanonicalRepositoryLoadRouteObservationKey::new(
                            workspace,
                            repo.clone(),
                        )),
                )
                .await
                .expect("observed canonical repository route DICE invariant");
                match route {
                    LoadingPreparationOutcome::Need(need) => {
                        Err(self.timed_preparation_restart(Phase::Route, need))
                    }
                    LoadingPreparationOutcome::Complete(Err(error)) => {
                        Err(self.repository_frontier_error(error.selected_frontier()))
                    }
                    LoadingPreparationOutcome::Complete(Ok(value)) => {
                        self.merge_observations(value.observations())?;
                        value
                            .result()
                            .as_ref()
                            .as_ref()
                            .map(ExternalQueryRoute::canonical)
                            .map_err(|error| QueryError::evaluation(error.to_string()))
                    }
                }
            }
        }
    }

    async fn package_graph_for_owner(
        &mut self,
        owner: QueryPackageRef<'_>,
    ) -> Result<Arc<UnconfiguredPackageGraph>, QueryError> {
        if let Some(graph) = self.package_memo.rows.get(&owner) {
            return Ok(graph.dupe());
        }
        let root = owner.canonical_repo.is_none();
        let phase = if root {
            Phase::RootPackage
        } else {
            Phase::ExternalPackage
        };
        self.observe_memo_miss(phase, false);
        let graph = if root {
            self.package_graph(owner.package.as_str()).await
        } else {
            self.external_package_graph_for_owner(owner).await
        }?;
        if self
            .package_memo
            .admit(QueryPackageLookupKey::name_bytes(owner))
        {
            self.package_memo
                .rows
                .insert(QueryPackageLookupKey::new(owner), graph.dupe());
        } else {
            self.observe_memo_miss(phase, true);
        }
        Ok(graph)
    }

    fn observe_memo_miss(&self, phase: Phase, saturated: bool) {
        if self.observation_mode == QueryObservationMode::Observed
            && let Some(work) = &self.query_work
        {
            work.lookup_memo(phase, saturated);
        }
    }

    async fn external_package_graph_for_owner(
        &mut self,
        owner: QueryPackageRef<'_>,
    ) -> Result<Arc<UnconfiguredPackageGraph>, QueryError> {
        let route = self.verified_repository_route(owner).await?;
        match self.observation_mode {
            QueryObservationMode::Legacy => match self
                .ctx
                .compute(&ExternalUnconfiguredPackageGraphKey::new(
                    route,
                    owner.package.clone(),
                    self.graph_projection,
                ))
                .await
                .expect("external query graph DICE invariant")
            {
                LoadingPreparationOutcome::Need(need) => Err(self.preparation_restart(need)),
                LoadingPreparationOutcome::Complete(value) => value.as_ref().clone(),
            },
            QueryObservationMode::Observed => match Work::measure(
                self.query_work.as_ref(),
                Phase::ExternalPackage,
                self.ctx
                    .compute(&ExternalUnconfiguredPackageGraphObservationKey::new(
                        route,
                        owner.package.clone(),
                        self.graph_projection,
                    )),
            )
            .await
            .expect("observed external query graph DICE invariant")
            {
                LoadingPreparationOutcome::Need(need) => {
                    Err(self.timed_preparation_restart(Phase::ExternalPackage, need))
                }
                LoadingPreparationOutcome::Complete(Err(error)) => {
                    Err(self.observation_restart(error))
                }
                LoadingPreparationOutcome::Complete(Ok(value)) => {
                    self.merge_observations(value.observations())?;
                    value.result().as_ref().clone()
                }
            },
        }
    }

    async fn lookup_single(&mut self, label: QueryLabel) -> Result<QueryNode, QueryError> {
        let (graph, slot) = self.lookup_single_row(&label).await?;
        Ok(graph
            .nodes
            .get_index(slot)
            .expect("resolved package row")
            .1
            .clone())
    }

    async fn lookup_single_row(
        &mut self,
        label: &QueryLabel,
    ) -> Result<(Arc<UnconfiguredPackageGraph>, usize), QueryError> {
        self.lookup_row(label.borrowed()).await
    }

    async fn lookup_row(
        &mut self,
        label: QueryLabelRef<'_>,
    ) -> Result<(Arc<UnconfiguredPackageGraph>, usize), QueryError> {
        let owner = label.owner_ref()?;
        let graph = self
            .package_graph_for_owner(owner)
            .await
            .map_err(|error| {
                if label.is_root_repository() {
                    if error.is_preparation_restart() {
                        return error;
                    }
                    if error.message.contains("no BUILD.bazel or BUILD file")
                        || error.message.contains("package directory is absent")
                    {
                        error.with_message(format!(
                            "no such package '{}': BUILD file not found",
                            label.package()
                        ))
                    } else {
                        error
                    }
                } else {
                    error
                }
            })?;
        let slot = graph.nodes.get_index_of(&label).ok_or_else(|| {
            if label.is_root_repository() {
                QueryError::target_missing(format!(
                    "no such target '{}': target '{}' not declared in package '{}'",
                    label,
                    label.target(),
                    label.package()
                ))
            } else {
                let build_file = graph
                    .nodes
                    .values()
                    .next()
                    .map(|node| node.build_file.as_ref())
                    .unwrap_or("<output_base>/external/unknown/BUILD.bazel");
                QueryError::target_missing(format!(
                    "no such target '{}': target '{}' not declared in package '{}' defined by {}",
                    label,
                    label.target(),
                    label.package(),
                    build_file
                ))
            }
        })?;
        Ok((graph, slot))
    }

    async fn package_load_provenance(
        &mut self,
        package: &str,
    ) -> Result<(PathBuf, Arc<[slug_loading_v2::BzlModuleIdentity]>), QueryError> {
        if let Some(workspace) = self.root_workspace.clone() {
            let package = PackagePath::parse(package).map_err(QueryError::evaluation)?;
            return match self.observation_mode {
                QueryObservationMode::Legacy => match self
                    .ctx
                    .compute(&RootPackageLoadKey::new(workspace, package))
                    .await
                    .expect("root package loading DICE invariant")
                {
                    LoadingPreparationOutcome::Need(need) => Err(self.preparation_restart(need)),
                    LoadingPreparationOutcome::Complete(value) => value
                        .as_ref()
                        .as_ref()
                        .map(|loaded| (loaded.build_file.clone(), loaded.reachable_loads.clone()))
                        .map_err(|error| QueryError::evaluation(error.to_string())),
                },
                QueryObservationMode::Observed => match self
                    .ctx
                    .compute(&RootPackageLoadObservationKey::new(workspace, package))
                    .await
                    .expect("observed root package loading DICE invariant")
                {
                    LoadingPreparationOutcome::Need(need) => Err(self.preparation_restart(need)),
                    LoadingPreparationOutcome::Complete(Err(error)) => {
                        Err(self.observation_restart(error))
                    }
                    LoadingPreparationOutcome::Complete(Ok(value)) => {
                        self.merge_observations(value.observations())?;
                        match value.result().as_ref() {
                            Ok(loaded) => {
                                Ok((loaded.build_file.clone(), loaded.reachable_loads.clone()))
                            }
                            Err(error) => Err(QueryError::evaluation(error.to_string())),
                        }
                    }
                },
            };
        }
        let value = self
            .ctx
            .compute(&PackageLoadKey {
                workspace: self.workspace.clone(),
                package: self.workspace.join(package),
            })
            .await
            .map_err(|error| QueryError::evaluation(error.to_string()))?;
        value
            .as_ref()
            .as_ref()
            .map(|loaded| (loaded.build_file.clone(), loaded.reachable_loads.clone()))
            .map_err(|error| QueryError::evaluation(error.to_string()))
    }

    async fn package_load_provenance_for_owner(
        &mut self,
        owner: &QueryPackageIdentity,
    ) -> Result<(PathBuf, Arc<[slug_loading_v2::BzlModuleIdentity]>), QueryError> {
        if owner.canonical_repo().is_none() {
            return self.package_load_provenance(owner.package().as_str()).await;
        }
        let route = self.verified_repository_route(owner.route_ref()).await?;
        match self.observation_mode {
            QueryObservationMode::Legacy => match self
                .ctx
                .compute(&RepositoryPackageLoadKey::for_unconfigured_query(
                    route.source().clone(),
                    owner.package().clone(),
                ))
                .await
                .expect("external package loading DICE invariant")
            {
                LoadingPreparationOutcome::Need(need) => Err(self.preparation_restart(need)),
                LoadingPreparationOutcome::Complete(value) => {
                    let loaded = value.as_ref().as_ref().map_err(map_external_load_error)?;
                    Ok((loaded.build_file.clone(), loaded.reachable_loads.clone()))
                }
            },
            QueryObservationMode::Observed => match self
                .ctx
                .compute(
                    &RepositoryPackageLoadObservationKey::for_unconfigured_query(
                        route.source().clone(),
                        owner.package().clone(),
                    ),
                )
                .await
                .expect("observed external package loading DICE invariant")
            {
                LoadingPreparationOutcome::Need(need) => Err(self.preparation_restart(need)),
                LoadingPreparationOutcome::Complete(Err(error)) => {
                    Err(self.observation_restart(error))
                }
                LoadingPreparationOutcome::Complete(Ok(value)) => {
                    self.merge_observations(value.observations())?;
                    let loaded = match value.result().as_ref() {
                        Ok(loaded) => loaded,
                        Err(error) => return Err(map_external_load_error(error)),
                    };
                    Ok((loaded.build_file.clone(), loaded.reachable_loads.clone()))
                }
            },
        }
    }

    async fn resolve_single(&mut self, label: QueryLabel) -> Result<QueryNode, QueryError> {
        let node = self.lookup_single(label.dupe()).await?;
        self.record_resolved_node(&label, &node);
        Ok(node)
    }

    fn record_resolved_node(&mut self, label: &QueryLabel, node: &QueryNode) {
        if matches!(node.kind, crate::QueryNodeKind::GeneratedFile) {
            self.generated_file_labels.insert(label.dupe());
        }
        self.record_node(node);
    }

    async fn visit_dependency_label(
        &mut self,
        label: &QueryLabel,
        visit: DependencyVisit,
    ) -> Result<(), QueryError> {
        let (graph, slot) = self.lookup_single_row(label).await?;
        if visit == DependencyVisit::Record {
            let (_, node) = graph.nodes.get_index(slot).expect("resolved package row");
            self.record_resolved_node(label, node);
        }
        Ok(())
    }

    async fn visit_dependencies(
        &mut self,
        target: QueryCandidateId,
        visit: DependencyVisit,
    ) -> Result<Vec<QueryCandidateId>, QueryError> {
        let record = visit == DependencyVisit::Record;
        let candidate = self.candidates.get(target).clone();
        let Some(label) = candidate.evaluation_graph_label().cloned() else {
            if record && self.loading_receipt.is_some() {
                self.complete_deferred_dependency_edges();
                if let Some(receipt) = &mut self.loading_receipt {
                    receipt.refuse("synthetic_query_candidate");
                }
            }
            return Ok(Vec::new());
        };
        self.visit_real_dependencies(label.borrowed(), Some((&label, target)), visit)
            .await
            .map(|(recorded, _)| recorded)
    }

    pub(crate) async fn discover_literal_label(
        &mut self,
        literal: &str,
    ) -> Result<Option<QueryLabel>, QueryError> {
        let matches = self.resolve_literal(literal).await?;
        let targets = self.eval_all(&matches);
        let mut ids = targets.iter();
        let Some(&id) = ids.next() else {
            return Ok(None);
        };
        if ids.next().is_some() {
            return Ok(None);
        }
        Ok(self.candidates.get(id).evaluation_graph_label().cloned())
    }

    pub(crate) async fn discover_dependencies(
        &mut self,
        label: QueryLabelRef<'_>,
    ) -> Result<DiscoveredDependencyRow, QueryError> {
        let (_, row) = self
            .visit_real_dependencies(label, None, DependencyVisit::Discover)
            .await?;
        Ok(row.expect("successful discovery row"))
    }

    async fn visit_real_dependencies(
        &mut self,
        label: QueryLabelRef<'_>,
        candidate: Option<(&QueryLabel, QueryCandidateId)>,
        visit: DependencyVisit,
    ) -> Result<(Vec<QueryCandidateId>, Option<DiscoveredDependencyRow>), QueryError> {
        let record = visit == DependencyVisit::Record;
        let defer_edges = record
            && self
                .loading_receipt
                .as_ref()
                .is_some_and(LoadingGraphReceiptCapture::defers_edges);
        let (graph, slot) = match self.lookup_row(label).await {
            Ok(row) => row,
            Err(error) => {
                if (visit == DependencyVisit::Discover || record && self.loading_receipt.is_some())
                    && self.observation_mode == QueryObservationMode::Observed
                    && error.is_preparation_restart()
                    && let Some(work) = &self.query_work
                    && let Some(paths) = self
                        .preparation_needs
                        .as_ref()
                        .and_then(LoadingPreparationNeeds::only_path_observations)
                {
                    let (canonical, routing, apparent) = label.receipt_routing();
                    work.note_fifo_lookup_need(canonical, routing, apparent, paths);
                }
                return Err(error);
            }
        };
        let (_, node) = graph.nodes.get_index(slot).expect("resolved package row");
        if record {
            self.record_resolved_node(candidate.expect("recorded Query candidate").0, node);
        }
        if let Some(error) = deferred_edge_error(node, None)? {
            return Err(error);
        }
        let external_filegroup_owner = if matches!(&node.kind, crate::QueryNodeKind::Rule(rule) if rule == "filegroup rule")
        {
            let owner = node.label.owner_ref()?;
            owner.canonical_repo.is_some().then_some(owner)
        } else {
            None
        };
        let mut dependencies = if record {
            Vec::with_capacity(node.edges.len())
        } else {
            Vec::new()
        };
        let alias = matches!(&node.kind, crate::QueryNodeKind::Rule(rule) if rule == "alias rule");
        for edge in node.edges.iter() {
            if is_external_alias_actual_edge(node, edge) {
                let (destination, slot) = self.lookup_single_row(&edge.target).await?;
                let (_, destination) = destination
                    .nodes
                    .get_index(slot)
                    .expect("resolved alias row");
                validate_external_alias_actual(node, destination)?;
            } else if alias
                && edge.kind == QueryEdgeKind::SelectorCondition
                && node.label.crosses_external_package(&edge.target)
            {
                // Loading follows selector keys and leaves condition-kind
                // enforcement to configured analysis.
                self.lookup_single_row(&edge.target).await?;
            }
            if matches!(
                edge.kind,
                crate::QueryEdgeKind::Ordinary | crate::QueryEdgeKind::SelectorCondition
            ) {
                if let Some(owner) = &external_filegroup_owner {
                    let target_owner = edge.target.owner_ref()?;
                    if (target_owner.canonical_repo, target_owner.package)
                        != (owner.canonical_repo, owner.package)
                    {
                        self.visit_dependency_label(&edge.target, visit)
                            .await
                            .map_err(|error| {
                                if error.is_preparation_restart() {
                                    return error;
                                }
                                let message = format!("in 'srcs' of rule {}: {error}", node.label);
                                error.with_message(message)
                            })?;
                    }
                }
            }
            if record {
                if !defer_edges {
                    self.evaluation_graph
                        .record_edge(candidate.expect("recorded Query candidate").0, &edge.target);
                }
                dependencies.push(
                    self.candidates
                        .intern(QueryCandidate::real(edge.target.dupe())),
                );
            }
        }
        if (record || visit == DependencyVisit::Discover)
            && let Some(work) = &self.query_work
        {
            work.successful_visit();
        }
        if record {
            if let Some(receipt) = &mut self.loading_receipt {
                let _timer = Work::timer(self.query_work.as_ref(), Phase::Receipt);
                let evaluation_graph = &mut self.evaluation_graph;
                receipt.record_row(
                    &self.candidates,
                    candidate.expect("recorded Query candidate").1,
                    graph,
                    slot,
                    |label, node| {
                        if defer_edges {
                            evaluation_graph.record_dependency_edges(label, node);
                        }
                    },
                );
            }
            return Ok((dependencies, None));
        }
        Ok((
            dependencies,
            (visit == DependencyVisit::Discover).then_some(DiscoveredDependencyRow(graph, slot)),
        ))
    }

    pub(crate) async fn batch_provisional_path_need<'b>(
        &mut self,
        first: LoadingPreparationNeeds,
        pending: impl Iterator<Item = PendingDependency<'b>> + Send,
    ) -> LoadingPreparationNeeds {
        let _timer = Work::timer(self.query_work.as_ref(), Phase::Probe);
        let mut window = match OrderedPathNeedLookahead::start(self.ctx, first).await {
            Ok(window) => window,
            Err(first) => return first,
        };
        for target in pending {
            if !window.can_inspect_next() {
                break;
            }
            let result = match target {
                PendingDependency::Candidate(id) => self
                    .visit_dependencies(id, DependencyVisit::Probe)
                    .await
                    .map(drop),
                PendingDependency::Packed {
                    package,
                    target,
                    apparent,
                } => {
                    let canonical = package.with_target(target.clone());
                    self.visit_real_dependencies(
                        QueryLabelRef::from_parts(&canonical, apparent),
                        None,
                        DependencyVisit::Probe,
                    )
                    .await
                    .map(drop)
                }
            };
            let result = match result {
                Ok(()) => Ok(()),
                Err(later) if later.is_preparation_restart() => {
                    Err(self.take_preparation_needs().expect("lookahead path Need"))
                }
                Err(_) => {
                    self.take_observation_outer();
                    break;
                }
            };
            if let ControlFlow::Break(earlier) = window.observe(self.ctx, result).await {
                return earlier;
            }
        }
        window
            .finish()
            .expect("leading path Need survives lookahead")
    }

    fn record_node(&mut self, node: &QueryNode) {
        self.record_node_kind(node);
        self.evaluation_graph.add_node(&node.label);
    }

    fn record_node_kind(&mut self, node: &QueryNode) {
        self.node_kinds
            .insert(node.label.dupe(), RecordedNodeKind::from_node(node));
    }

    fn same_package_or_java(owner: &QueryPackageIdentity, target: &QueryLabel) -> bool {
        let caller_package = owner.package().as_str();
        caller_package == target.package()
            || matches!(
                (
                    caller_package.strip_prefix("javatests/"),
                    target.package().strip_prefix("java/")
                ),
                (Some(caller_suffix), Some(target_suffix)) if caller_suffix == target_suffix
            )
    }

    async fn visible_in_package_group(
        &mut self,
        top_level: &QueryLabel,
        caller_package: &slug_identity_v2::PackageIdentifier,
    ) -> Result<bool, QueryError> {
        enum WorkItem {
            Enter(QueryLabel),
            Contents(Arc<slug_loading_v2::PackageGroupContents>),
        }

        let mut seen = SmallSet::new();
        let mut work = vec![WorkItem::Enter(top_level.clone())];
        let mut matches = false;
        while let Some(item) = work.pop() {
            match item {
                WorkItem::Contents(contents) => {
                    matches |= contents.contains_package(caller_package);
                }
                WorkItem::Enter(label) => {
                    if !seen.insert(label.clone()) {
                        continue;
                    }
                    let node = self.lookup_single(label).await.map_err(|error| {
                        if error.is_preparation_restart() {
                            return error;
                        }
                        let message = error.to_string();
                        error.with_message(format!(
                            "Invalid visibility label '{}': {message}",
                            top_level
                        ))
                    })?;
                    if !matches!(node.kind, crate::QueryNodeKind::PackageGroup) {
                        continue;
                    }
                    let Some(contents) = node.package_group_contents else {
                        continue;
                    };
                    let includes = node
                        .edges
                        .iter()
                        .filter(|edge| {
                            matches!(edge.kind, crate::QueryEdgeKind::PackageGroupInclude)
                        })
                        .map(|edge| edge.target.clone())
                        .collect::<Vec<_>>();
                    // LIFO work uses reverse-pushed includes. This evaluates
                    // source-order includes before this group's local contents.
                    work.push(WorkItem::Contents(contents));
                    for include in includes.into_iter().rev() {
                        work.push(WorkItem::Enter(include));
                    }
                }
            }
        }
        Ok(matches)
    }

    async fn visible_to(
        &mut self,
        caller: QueryCandidateId,
        target: QueryCandidateId,
    ) -> Result<bool, QueryError> {
        let caller_owner = self.candidates.get(caller).owner_identity()?;
        let target = self.candidates.get(target).clone();
        let Some(label) = target.evaluation_graph_label().cloned() else {
            return Ok(true);
        };
        let node = self.lookup_single(label).await?;
        let same_package_or_java = Self::same_package_or_java(&caller_owner, &node.label);
        match &node.effective_visibility {
            RuleVisibility::Public => Ok(true),
            RuleVisibility::Private => Ok(same_package_or_java),
            RuleVisibility::Restricted(restricted) => {
                let caller_package = caller_owner.canonical_package();
                let target_owner = node.label.owner_identity()?;
                let mut visible = restricted
                    .direct_packages()
                    .contains_package(&caller_package);
                // Do not short-circuit: Bazel resolves every top-level root so
                // a positive alternative cannot mask a later missing group.
                for group in restricted.package_groups() {
                    let group = if target_owner.canonical_repo().is_some() {
                        QueryLabel::from_canonical_in_owner(group, &target_owner)?
                    } else {
                        QueryLabel::from_canonical(group.clone())
                    };
                    visible |= self
                        .visible_in_package_group(&group, &caller_package)
                        .await?;
                }
                Ok(same_package_or_java || visible)
            }
        }
    }

    fn record_pattern_graph(
        &mut self,
        graph: &UnconfiguredPackageGraph,
        selected: &TargetSet<QueryLabel>,
    ) -> Result<(), QueryError> {
        for node in graph.nodes.values() {
            if !selected.contains(&node.label) {
                continue;
            }
            if let Some(error) = deferred_alias_error(node) {
                return Err(error);
            }
            self.record_node(node);
            for edge in node
                .edges
                .iter()
                .filter(|edge| selected.contains(&edge.target))
            {
                if is_external_alias_actual_edge(node, edge) {
                    let destination = graph
                        .nodes
                        .get(&edge.target)
                        .expect("selected pattern edge has a declared destination");
                    validate_external_alias_actual(node, destination)?;
                }
                self.evaluation_graph
                    .record_edge(&node.label, &edge.target);
            }
        }
        Ok(())
    }

    async fn resolve_recursive(
        &mut self,
        prefix: &str,
    ) -> Result<TargetSet<QueryLabel>, QueryError> {
        let packages: Arc<[CompactString]> = if let Some(workspace) = self.root_workspace.clone() {
            let prefix = PackagePath::parse(prefix).map_err(QueryError::evaluation)?;
            let packages = match self.observation_mode {
                QueryObservationMode::Legacy => match self
                    .ctx
                    .compute(&RootSubtreePackageSetKey::new(workspace, prefix))
                    .await
                    .expect("root subtree package-set DICE invariant")
                {
                    LoadingPreparationOutcome::Need(need) => {
                        return Err(self.preparation_restart(need));
                    }
                    LoadingPreparationOutcome::Complete(packages) => packages,
                },
                QueryObservationMode::Observed => match self
                    .ctx
                    .compute(&RootSubtreePackageSetObservationKey::new(workspace, prefix))
                    .await
                    .expect("observed root subtree package-set DICE invariant")
                {
                    LoadingPreparationOutcome::Need(need) => {
                        return Err(self.preparation_restart(need));
                    }
                    LoadingPreparationOutcome::Complete(Err(error)) => {
                        return Err(self.observation_restart(error));
                    }
                    LoadingPreparationOutcome::Complete(Ok(packages)) => {
                        self.merge_observations(packages.observations())?;
                        packages.result().dupe()
                    }
                },
            };
            packages
                .as_ref()
                .as_ref()
                .map_err(|error| QueryError::evaluation(error.to_string()))?
                .packages()
                .dupe()
        } else {
            let packages = self
                .ctx
                .compute(&SubtreePackageSetKey {
                    workspace: self.workspace.clone(),
                    prefix: PathBuf::from(prefix),
                })
                .await
                .map_err(|error| QueryError::evaluation(error.to_string()))?;
            packages
                .as_ref()
                .as_ref()
                .map_err(|error| error.clone())?
                .packages
                .dupe()
        };
        let mut result = TargetSet::default();
        let mut graphs = Vec::with_capacity(packages.len());
        for package in packages.iter() {
            let graph = self.package_graph(package).await?;
            for (label, node) in graph.nodes.iter() {
                if node.kind.is_rule() {
                    result.insert(label.clone());
                }
            }
            graphs.push(graph);
        }
        if result.iter().next().is_none() {
            return Err(QueryError::evaluation(format!(
                "no targets found beneath '{prefix}'"
            )));
        }
        for graph in graphs {
            self.record_pattern_graph(&graph, &result)?;
        }
        Ok(result)
    }

    async fn root_build_file_companion(
        &mut self,
        package: &PackagePath,
    ) -> Result<Option<QueryLabel>, QueryError> {
        let workspace = self
            .root_workspace
            .clone()
            .expect("root companion lookup requires root query mode");
        let selected_root = match self.observation_mode {
            QueryObservationMode::Legacy => match self
                .ctx
                .compute(&HostRootPackageBoundaryKey::new(workspace, package.clone()))
                .await
                .expect("Host package-boundary DICE invariant")
            {
                PathOutcome::Need(need) => {
                    return Err(self.preparation_restart(LoadingPreparationNeeds::path(need)));
                }
                PathOutcome::Complete(value) => match value.as_ref() {
                    Err(error) => return Err(QueryError::evaluation(error.to_string())),
                    Ok(boundary) if boundary.kind() != HostRootPackageBoundaryKind::Package => {
                        return Ok(None);
                    }
                    Ok(boundary) => boundary
                        .selected_package_root()
                        .expect("Package boundary retains its selected root")
                        .clone(),
                },
            },
            QueryObservationMode::Observed => match self
                .ctx
                .compute(&HostRootPackageBoundaryObservationKey::new(
                    workspace,
                    package.clone(),
                ))
                .await
                .expect("observed Host package-boundary DICE invariant")
            {
                PathOutcome::Need(need) => {
                    return Err(self.preparation_restart(LoadingPreparationNeeds::path(need)));
                }
                PathOutcome::Complete(Err(error)) => {
                    return Err(self.observation_restart(error));
                }
                PathOutcome::Complete(Ok(value)) => {
                    self.merge_observations(value.observations())?;
                    match value.result() {
                        Err(error) => return Err(QueryError::evaluation(error.to_string())),
                        Ok(boundary) if boundary.kind() != HostRootPackageBoundaryKind::Package => {
                            return Ok(None);
                        }
                        Ok(boundary) => boundary
                            .selected_package_root()
                            .expect("Package boundary retains its selected root")
                            .clone(),
                    }
                }
            },
        };
        let mut selected = None;
        for basename in ["BUILD.bazel", "BUILD"] {
            let marker = NormalizedAbsolutePath::new(
                selected_root
                    .as_path()
                    .join(package.as_str())
                    .join(basename),
            )
            .expect("selected BUILD marker remains absolute");
            let state = match self.observation_mode {
                QueryObservationMode::Legacy => match self
                    .ctx
                    .compute(&ResolvedPathKey::new(
                        PathObservationNamespace::Host,
                        marker,
                    ))
                    .await
                    .expect("resolved BUILD marker DICE invariant")
                {
                    PathOutcome::Need(need) => {
                        return Err(self.preparation_restart(LoadingPreparationNeeds::path(need)));
                    }
                    PathOutcome::Complete(result) => result
                        .as_ref()
                        .as_ref()
                        .map(|resolved| resolved.state().clone())
                        .map_err(|error| QueryError::evaluation(format!("{error:?}")))?,
                },
                QueryObservationMode::Observed => match self
                    .ctx
                    .compute(&ResolvedPathObservationKey::new(
                        PathObservationNamespace::Host,
                        marker,
                    ))
                    .await
                    .expect("observed resolved BUILD marker DICE invariant")
                {
                    PathOutcome::Need(need) => {
                        return Err(self.preparation_restart(LoadingPreparationNeeds::path(need)));
                    }
                    PathOutcome::Complete(Err(error)) => {
                        return Err(self.observation_restart(error));
                    }
                    PathOutcome::Complete(Ok(value)) => {
                        self.merge_observations(value.observations())?;
                        value
                            .result()
                            .as_ref()
                            .map(|resolved| resolved.state().clone())
                            .map_err(|error| QueryError::evaluation(format!("{error:?}")))?
                    }
                },
            };
            if matches!(
                state,
                ResolvedPathState::Present(lstat)
                    if matches!(
                        lstat.kind(),
                        PathNodeKind::RegularFile | PathNodeKind::SpecialFile
                    )
            ) {
                selected = Some(basename);
                break;
            }
        }
        let basename = selected.expect("Package boundary selected one BUILD marker");
        Ok(Some(QueryLabel::from_canonical(
            CanonicalLabel::parse(&format!("@@//{}:{basename}", package.as_str()))
                .expect("typed package and BUILD basename form a canonical label"),
        )))
    }

    fn real_delivery(
        &mut self,
        labels: impl IntoIterator<Item = QueryLabel>,
    ) -> QueryCandidateBatches {
        QueryCandidateBatches::from_delivery(
            &mut self.candidates,
            labels.into_iter().map(QueryCandidate::real),
        )
    }

    pub(crate) fn start_loading_graph_receipt(&mut self, expression: &crate::QueryExpression) {
        self.loading_receipt = Some(LoadingGraphReceiptCapture::new(expression));
    }

    pub(crate) fn complete_deferred_dependency_edges(&mut self) {
        if let Some(receipt) = &mut self.loading_receipt {
            let _timer = Work::timer(self.query_work.as_ref(), Phase::Receipt);
            let evaluation_graph = &mut self.evaluation_graph;
            receipt.flush(&self.candidates, |label, node| {
                evaluation_graph.record_dependency_edges(label, node);
            });
        }
    }

    pub(crate) fn finish_loading_graph_receipt(
        &mut self,
        graph_nodes: usize,
        labels: usize,
    ) -> Option<Arc<LoadingGraphReceipt>> {
        let _timer = Work::timer(self.query_work.as_ref(), Phase::Receipt);
        self.loading_receipt
            .take()
            .map(|capture| Arc::new(capture.finish(graph_nodes, labels)))
    }

    pub(crate) fn selected_graph(
        &self,
        targets: &QueryCandidateBatches,
        completion: QueryOutputCompletion,
    ) -> SelectedQueryGraph {
        let materialized = targets.materialized_by_label(&self.candidates);
        let mut included = SmallMap::<QueryLabel, bool>::new();
        for (label, id) in materialized {
            let candidate = self.candidates.get(id);
            let real = candidate.evaluation_graph_label().is_some();
            if !real
                || self.evaluation_graph.contains(&label)
                || completion == QueryOutputCompletion::LabelKind
            {
                included.insert(label, real);
            }
        }

        let has_selected_generated_files = included
            .keys()
            .any(|label| self.generated_file_labels.contains(label));
        let mut selected = included.keys().cloned().collect::<Vec<_>>();
        if !has_selected_generated_files {
            // Preserve the established ordinary-query graph order. Generated
            // outputs retain callback/materialization order because sorting
            // here would erase producer order before Bazel's reverse visitor.
            selected.sort_unstable();
        }
        let mut target_to_index = SmallMap::with_capacity(selected.len());
        let mut nodes = Vec::with_capacity(selected.len());
        let mut generated_file_labels = SmallSet::new();
        for label in selected {
            let index: u32 = nodes
                .len()
                .try_into()
                .expect("query graph exceeds u32 node capacity");
            target_to_index.insert(label.clone(), index);
            if self.generated_file_labels.contains(&label) {
                generated_file_labels.insert(label.output_label());
            }
            let kind = if included.get(&label).copied() == Some(true) {
                self.node_kinds.get(&label).map(RecordedNodeKind::render)
            } else {
                // Load/build provenance candidates have no loadable query
                // node, but Bazel reports them as input files.
                Some(CompactString::const_new("source file"))
            };
            nodes.push(SelectedQueryGraphNode {
                label: label.output_label(),
                kind,
                successors: Vec::new(),
            });
        }
        for (label, real) in &included {
            if !real {
                continue;
            }
            for child in self.evaluation_graph.successors(label) {
                if included.get(child).copied() == Some(true)
                    && let (Some(from), Some(to)) =
                        (target_to_index.get(label), target_to_index.get(child))
                {
                    nodes[*from as usize].successors.push(*to);
                }
            }
        }
        for node in &mut nodes {
            node.successors.sort_unstable();
        }
        SelectedQueryGraph {
            nodes,
            generated_file_labels,
        }
    }

    pub(crate) async fn complete_label_kinds(
        &mut self,
        targets: &QueryCandidateBatches,
    ) -> Result<(), QueryError> {
        for (label, id) in targets.materialized_by_label(&self.candidates) {
            if self.candidates.get(id).evaluation_graph_label().is_none()
                || self.node_kinds.contains_key(&label)
            {
                continue;
            }
            let node = self.lookup_single(label).await?;
            self.record_node_kind(&node);
        }
        Ok(())
    }

    // Text FULL is an existing public ordering contract. Keep its reverse
    // postorder implementation separate from graph rendering, whose Bazel
    // formatter uses its own graph visitor order.
    pub(crate) fn selected_full_order(&self, targets: &QueryCandidateBatches) -> Vec<QueryLabel> {
        let materialized = targets.materialized_by_label(&self.candidates);
        let mut included = SmallMap::<QueryLabel, bool>::new();
        for (label, id) in materialized {
            let candidate = self.candidates.get(id);
            let real = candidate.evaluation_graph_label().is_some();
            if !real || self.evaluation_graph.contains(&label) {
                included.insert(label, real);
            }
        }

        let mut labels = included.keys().cloned().collect::<Vec<_>>();
        labels.sort_unstable();
        let mut renderer = ResolvedGraph::new();
        for label in labels {
            renderer.record_node(label);
        }
        for (label, real) in &included {
            if !real {
                continue;
            }
            for child in self.evaluation_graph.successors(label) {
                if included.get(child).copied() == Some(true) {
                    renderer.record_edge(label.clone(), child.clone());
                }
            }
        }
        renderer.deterministic_topological_order()
    }
}

// Rule classes are already owned compact strings. Delay rendering the
// suffix until the attempt has settled and the node was selected.
enum RecordedNodeKind {
    SourceFile,
    GeneratedFile,
    PackageGroup,
    Rule(CompactString),
}

impl RecordedNodeKind {
    fn from_node(node: &QueryNode) -> Self {
        match &node.kind {
            crate::QueryNodeKind::BuildFile | crate::QueryNodeKind::SourceFile => Self::SourceFile,
            crate::QueryNodeKind::GeneratedFile => Self::GeneratedFile,
            crate::QueryNodeKind::PackageGroup => Self::PackageGroup,
            crate::QueryNodeKind::Rule(_) | crate::QueryNodeKind::DeferredAlias(_) => {
                let capability = node
                    .rule_capability
                    .as_ref()
                    .expect("query rule node must retain a RuleCapability");
                Self::Rule(capability.rule_class.clone())
            }
        }
    }

    fn render(&self) -> CompactString {
        match self {
            Self::SourceFile => CompactString::const_new("source file"),
            Self::GeneratedFile => CompactString::const_new("generated file"),
            Self::PackageGroup => CompactString::const_new("package group"),
            Self::Rule(class) => compact_str::format_compact!("{class} rule"),
        }
    }
}

fn deferred_alias_error(node: &QueryNode) -> Option<QueryError> {
    match &node.kind {
        crate::QueryNodeKind::DeferredAlias(actual) => Some(actual.error(&node.label)),
        _ => None,
    }
}

fn deferred_external_filegroup_source_error(
    node: &QueryNode,
) -> Result<Option<QueryError>, QueryError> {
    if !matches!(&node.kind, crate::QueryNodeKind::Rule(rule) if rule == "filegroup rule") {
        return Ok(None);
    }
    let owner = node.label.owner_ref()?;
    if owner.canonical_repo.is_none() {
        return Ok(None);
    }
    for edge in node
        .edges
        .iter()
        .filter(|edge| edge.kind == crate::QueryEdgeKind::Ordinary)
    {
        // A filegroup may point into another package of its own repository.
        // That destination is resolved through its independently loaded package
        // graph when selected. A different repository still lacks an admitted
        // source route for this native-filegroup slice.
        if edge.target.owner_ref()?.canonical_repo != owner.canonical_repo {
            return Ok(Some(QueryError::unsupported_feature(format!(
                "external repository foreign-repository filegroup source traversal is deferred: {} -> {}",
                node.label, edge.target
            ))));
        }
    }
    Ok(None)
}

fn is_external_alias_actual_edge(node: &QueryNode, edge: &crate::QueryEdge) -> bool {
    edge.kind == QueryEdgeKind::Ordinary
        && node.label.shares_external_repository(&edge.target)
        && matches!(&node.kind, crate::QueryNodeKind::Rule(rule) if rule == "alias rule")
}

fn deferred_edge_error(
    node: &QueryNode,
    attribute: Option<&str>,
) -> Result<Option<QueryError>, QueryError> {
    // Deferred aliases do not retain a complete native-attribute row. Even a
    // query for an attribute other than `actual` must not mistake that absence
    // for an empty value.
    if let Some(error) = deferred_alias_error(node) {
        return Ok(Some(error));
    }
    if attribute.is_none_or(|name| name == "srcs") {
        return deferred_external_filegroup_source_error(node);
    }
    Ok(None)
}

fn attr_matches_node(
    node: &QueryNode,
    attribute_name: &str,
    regex: &Regex,
) -> Result<bool, QueryError> {
    if !node.kind.is_rule() {
        return Ok(false);
    }
    if let Some(error) = deferred_edge_error(node, Some(attribute_name))? {
        return Err(error);
    }
    let Some(attribute) = node
        .attributes
        .iter()
        .find(|attribute| attribute.name == attribute_name)
    else {
        return Ok(false);
    };
    let Some(value) = attribute.value.as_ref() else {
        return Ok(false);
    };
    let candidates = value
        .attr_visible_candidates(|label| node.label.output_attribute_label(label))
        .map_err(|error| {
            QueryError::evaluation(format!(
                "in '{}' of rule {}: {error}",
                attribute.name, node.label
            ))
        })?;
    Ok(candidates
        .iter()
        .any(|candidate| regex.find(candidate.as_str()).is_some()))
}

#[async_trait]
impl QueryEnvironment for LoadingQueryEnvironment<'_, '_> {
    type Target = QueryCandidateId;
    type Set = QueryCandidateBatches;

    fn one_delivery(&self, sets: &[Self::Set]) -> Self::Set {
        let mut seen = SmallSet::new();
        let mut ids = Vec::new();
        for set in sets {
            for (label, id) in set.materialized_by_label(&self.candidates) {
                if seen.insert(label) {
                    ids.push(id);
                }
            }
        }
        QueryCandidateBatches::from_materialized_ids(ids)
    }

    fn union(&self, left: Self::Set, right: Self::Set) -> Self::Set {
        left.union(right)
    }

    fn intersection(&self, left: &Self::Set, right: &Self::Set) -> Self::Set {
        left.intersection(&self.candidates, right)
    }

    fn except(&self, left: &Self::Set, right: &Self::Set) -> Self::Set {
        left.except(&self.candidates, right)
    }

    fn eval_all(&self, set: &Self::Set) -> TargetSet<Self::Target> {
        let mut result = TargetSet::default();
        if let Some(batch) = set.eval_all(&self.candidates) {
            for id in batch.ids() {
                result.insert(*id);
            }
        }
        result
    }

    fn lift_one_delivery(&self, targets: TargetSet<Self::Target>) -> Self::Set {
        QueryCandidateBatches::from_materialized_ids(targets.iter().copied().collect())
    }

    async fn resolve_literal(&mut self, literal: &str) -> Result<Self::Set, QueryError> {
        if literal == "//..." {
            let labels = self.resolve_recursive("").await?;
            return Ok(self.real_delivery(labels.iter().cloned()));
        }
        if literal.starts_with('@') && !literal.starts_with("@@") && literal.ends_with("//...") {
            return Err(QueryError::evaluation(format!(
                "external repository query patterns are deferred: {literal}"
            )));
        }
        let pattern = TargetPattern::parse(literal).map_err(QueryError::evaluation)?;
        match pattern {
            TargetPattern::Single(label) => {
                if !label.repo().is_root() && label.target().as_str() == "*" {
                    return Err(QueryError::evaluation(format!(
                        "external repository query patterns are deferred: {literal}"
                    )));
                }
                let label = if label.repo().is_root() {
                    QueryLabel::parse_root(&label.to_string())?
                } else {
                    let route = self.repository_route(label.repo()).await?;
                    QueryLabel::from_apparent_route(&label, route.canonical_repo())?
                };
                self.resolve_single(label.clone()).await?;
                Ok(self.real_delivery([label]))
            }
            TargetPattern::PackageWildcard {
                repo,
                package,
                wildcard,
            } => {
                if !repo.is_root() && !wildcard.rules_only() {
                    return Err(QueryError::evaluation(format!(
                        "external repository query patterns are deferred: {literal}"
                    )));
                }
                if !wildcard.rules_only() {
                    return Err(QueryError::evaluation(format!(
                        "all-target package patterns are deferred: {literal}"
                    )));
                }
                let graph = if repo.is_root() {
                    self.package_graph(package.as_str()).await?
                } else {
                    let route = self.repository_route(&repo).await?;
                    let owner = QueryPackageIdentity::external(
                        route.canonical_repo().clone(),
                        repo,
                        package,
                    )?;
                    let graph = self.package_graph_for_owner(owner.route_ref()).await?;
                    // Bazel gives an explicit target named `all` precedence over
                    // this wildcard, even for files. Its warning is deferred.
                    if graph.nodes.keys().any(|label| label.target() == "all") {
                        return Err(QueryError::evaluation(format!(
                            "external package wildcard conflicts with target named all are deferred: {literal}"
                        )));
                    }
                    graph
                };
                let mut result = TargetSet::default();
                for (label, node) in graph.nodes.iter() {
                    if node.kind.is_rule() {
                        result.insert(label.clone());
                    }
                }
                self.record_pattern_graph(&graph, &result)?;
                Ok(self.real_delivery(result.iter().cloned()))
            }
            TargetPattern::Recursive {
                repo,
                package,
                wildcard,
            } => {
                if !repo.is_root() {
                    return Err(QueryError::evaluation(format!(
                        "external repository query patterns are deferred: {literal}"
                    )));
                }
                if wildcard.is_some_and(|wildcard| !wildcard.rules_only()) {
                    return Err(QueryError::evaluation(format!(
                        "all-target recursive patterns are deferred: {literal}"
                    )));
                }
                let labels = self.resolve_recursive(package.as_str()).await?;
                Ok(self.real_delivery(labels.iter().cloned()))
            }
        }
    }

    async fn dependencies(
        &mut self,
        target: &Self::Target,
    ) -> Result<Arc<[Self::Target]>, QueryError> {
        self.visit_dependencies(*target, DependencyVisit::Record)
            .await
            .map(Arc::from)
    }

    async fn finish_dependency_error(
        &mut self,
        error: QueryError,
        pending: &VecDeque<(Self::Target, i32)>,
        max_depth: Option<i32>,
    ) -> QueryError {
        if self.observation_mode != QueryObservationMode::Observed
            || self.loading_receipt.is_none()
            || !error.is_preparation_restart()
            || self
                .preparation_needs
                .as_ref()
                .and_then(LoadingPreparationNeeds::only_path_observations)
                .is_none()
        {
            return error;
        }
        if pending
            .front()
            .is_none_or(|(_, depth)| max_depth.is_some_and(|limit| *depth >= limit))
        {
            return error;
        }

        let first = self.take_preparation_needs().expect("leading path Need");
        self.preparation_needs = Some(self.batch_provisional_path_need(
            first,
            pending
                .iter()
                .take_while(|(_, depth)| max_depth.is_none_or(|limit| *depth < limit))
                .map(|(target, _)| PendingDependency::Candidate(*target)),
        ).await);
        error
    }

    async fn same_pkg_direct_rdeps(
        &mut self,
        targets: &TargetSet<Self::Target>,
    ) -> Result<TargetSet<Self::Target>, QueryError> {
        let mut by_package = SmallMap::<QueryPackageIdentity, SmallSet<QueryLabel>>::new();
        for target in targets.iter() {
            let Some(target) = self
                .candidates
                .get(*target)
                .evaluation_graph_label()
                .cloned()
            else {
                continue;
            };
            let owner = target.owner_identity()?;
            by_package.entry(owner).or_default().insert(target);
        }

        let mut result = TargetSet::default();
        for (package, package_targets) in by_package {
            let graph = self.package_graph_for_owner(package.route_ref()).await?;
            for target in package_targets.iter() {
                let node = graph.nodes.get(target).ok_or_else(|| {
                    QueryError::target_missing(format!("target not found: {target}"))
                })?;
                if let Some(error) = deferred_alias_error(node) {
                    return Err(error);
                }
            }
            for node in graph.nodes.values() {
                self.record_node(node);
                for edge in node.edges.iter() {
                    if is_external_alias_actual_edge(node, edge)
                        && let Some(destination) = graph.nodes.get(&edge.target)
                        && let Err(error) = validate_external_alias_actual(node, destination)
                    {
                        if package_targets.contains(&edge.target) {
                            return Err(error);
                        }
                        continue;
                    }
                    self.evaluation_graph
                        .record_edge(&node.label, &edge.target);
                }
                if node
                    .edges
                    .iter()
                    .any(|edge| package_targets.contains(&edge.target))
                {
                    result.insert(
                        self.candidates
                            .intern(QueryCandidate::real(node.label.clone())),
                    );
                }
            }
        }
        Ok(result)
    }

    async fn siblings(&mut self, targets: &Self::Set) -> Result<Self::Set, QueryError> {
        let packages = targets.sibling_packages(&self.candidates)?;
        let mut result = QueryCandidateBatches::empty();
        for package in packages.iter() {
            let graph = self.package_graph_for_owner(package.route_ref()).await?;
            let mut labels = Vec::with_capacity(graph.nodes.len());
            for node in graph.nodes.values() {
                self.record_node(node);
                labels.push(node.label.clone());
            }
            result = result.union(self.real_delivery(labels));
        }
        Ok(result)
    }

    async fn loading_files(
        &mut self,
        targets: &Self::Set,
        include_buildfiles: bool,
    ) -> Result<Self::Set, QueryError> {
        let mut seen_packages = SmallSet::new();
        let mut seen_bzl_labels = SmallSet::new();
        let mut seen_output_labels = SmallSet::new();
        let mut result = QueryCandidateBatches::empty();

        for batch in targets.batches() {
            let ids = batch.ids().to_vec();
            let mut delivered = Vec::new();
            for id in ids {
                let candidate = self.candidates.get(id).clone();
                let owner = candidate.owner_identity()?;
                if !seen_packages.insert(owner.dupe()) {
                    continue;
                }
                let (build_file, reachable_loads) =
                    self.package_load_provenance_for_owner(&owner).await?;

                let mut package_build_label = None;
                if include_buildfiles {
                    let basename = build_file
                        .file_name()
                        .and_then(|value| value.to_str())
                        .ok_or_else(|| {
                            QueryError::evaluation("loaded BUILD file has no UTF-8 basename")
                        })?;
                    let label = QueryLabel::in_owner_package(&owner, basename)?;
                    package_build_label = Some(label.clone());
                    if seen_output_labels.insert(label.clone()) {
                        delivered.push(QueryCandidate::real(label));
                    }
                }

                for load in reachable_loads.iter() {
                    let label = if owner.canonical_repo().is_some() {
                        QueryLabel::from_canonical_in_owner(&load.label, &owner)?
                    } else {
                        QueryLabel::from_canonical(load.label.clone())
                    };
                    if !seen_bzl_labels.insert(label.clone()) {
                        continue;
                    }
                    if seen_output_labels.insert(label.clone()) {
                        delivered.push(QueryCandidate::fake(label.clone(), owner.dupe()));
                    }
                    if include_buildfiles {
                        let companion = if owner.canonical_repo().is_some() {
                            package_build_label.clone()
                        } else if self.root_workspace.is_some() {
                            self.root_build_file_companion(load.label.package().package())
                                .await?
                        } else {
                            let load_package =
                                self.workspace.join(load.label.package().package().as_str());
                            discover_build_file_companion(self.ctx, &self.workspace, &load_package)
                                .await
                                .map_err(|error| QueryError::evaluation(error.to_string()))?
                                .map(|companion| QueryLabel::from_canonical(companion.label))
                        };
                        if let Some(label) = companion {
                            if seen_output_labels.insert(label.clone()) {
                                delivered.push(QueryCandidate::fake(label, owner.dupe()));
                            }
                        }
                    }
                }
            }
            result = result.union(QueryCandidateBatches::from_delivery(
                &mut self.candidates,
                delivered,
            ));
        }
        Ok(result)
    }

    async fn labels(
        &mut self,
        attribute: &str,
        targets: &Self::Set,
    ) -> Result<Self::Set, QueryError> {
        let mut labels = SmallSet::new();
        for (_, id) in targets.materialized_by_label(&self.candidates) {
            let candidate = self.candidates.get(id).clone();
            let Some(label) = candidate.evaluation_graph_label().cloned() else {
                continue;
            };
            let node = self.resolve_single(label.clone()).await?;
            if !node.kind.is_rule() {
                continue;
            }
            if let Some(error) = deferred_edge_error(&node, Some(attribute))? {
                return Err(error);
            }
            let Some(attribute) = node
                .attributes
                .iter()
                .find(|projection| projection.name == attribute)
            else {
                continue;
            };
            let alias_actual = attribute.name == "actual"
                && matches!(&node.kind, crate::QueryNodeKind::Rule(rule) if rule == "alias rule");
            for label in attribute.labels.iter().cloned() {
                let destination = self.resolve_single(label.clone()).await.map_err(|error| {
                    if error.is_preparation_restart() {
                        return error;
                    }
                    let message =
                        format!("in '{}' of rule {}: {error}", attribute.name, node.label);
                    error.with_message(message)
                })?;
                if alias_actual && node.label.shares_external_repository(&label) {
                    validate_external_alias_actual(&node, &destination)?;
                }
                labels.insert(label);
            }
        }
        Ok(self.real_delivery(labels))
    }

    async fn attr(
        &mut self,
        attribute: &str,
        regex: &Regex,
        targets: &Self::Set,
    ) -> Result<Self::Set, QueryError> {
        let mut result = QueryCandidateBatches::empty();
        for batch in targets.batches() {
            let ids = batch.ids().to_vec();
            let mut delivered = Vec::with_capacity(ids.len());
            for id in ids {
                let candidate = self.candidates.get(id).clone();
                let Some(label) = candidate.evaluation_graph_label().cloned() else {
                    continue;
                };
                let node = self.resolve_single(label).await?;
                if attr_matches_node(&node, attribute, regex)? {
                    delivered.push(id);
                }
            }
            result = result.union(QueryCandidateBatches::from_delivery_ids(delivered));
        }
        Ok(result)
    }

    async fn executables(&mut self, targets: &Self::Set) -> Result<Self::Set, QueryError> {
        let mut result = QueryCandidateBatches::empty();
        for batch in targets.batches() {
            let mut delivered = Vec::with_capacity(batch.ids().len());
            for id in batch.ids().iter().copied() {
                let Some(label) = self.candidates.get(id).evaluation_graph_label().cloned() else {
                    // Fake candidates have no loaded target and must neither
                    // be classified nor create a graph node/edge.
                    continue;
                };
                let node = self.resolve_single(label).await?;
                if node.rule_capability.as_ref().is_some_and(|capability| {
                    capability.executable && !capability.rule_class.ends_with("_test")
                }) {
                    delivered.push(id);
                }
            }
            result = result.union(QueryCandidateBatches::from_delivery_ids(delivered));
        }
        Ok(result)
    }

    async fn filter(
        &mut self,
        regex: &Regex,
        targets: &Self::Set,
    ) -> Result<Self::Set, QueryError> {
        let mut result = QueryCandidateBatches::empty();
        for batch in targets.batches() {
            let delivered = batch
                .ids()
                .iter()
                .copied()
                .filter(|id| {
                    regex
                        .find(
                            self.candidates
                                .get(*id)
                                .printed_label()
                                .output_label()
                                .as_str(),
                        )
                        .is_some()
                })
                .collect();
            result = result.union(QueryCandidateBatches::from_delivery_ids(delivered));
        }
        Ok(result)
    }

    async fn kind(&mut self, regex: &Regex, targets: &Self::Set) -> Result<Self::Set, QueryError> {
        let mut result = QueryCandidateBatches::empty();
        for batch in targets.batches() {
            let ids = batch.ids().to_vec();
            let mut delivered = Vec::with_capacity(ids.len());
            for id in ids {
                let candidate = self.candidates.get(id).clone();
                let kind = match candidate.evaluation_graph_label().cloned() {
                    None => CompactString::const_new("source file"),
                    Some(label) => {
                        let node = self.lookup_single(label).await?;
                        RecordedNodeKind::from_node(&node).render()
                    }
                };
                if regex.find(kind.as_str()).is_some() {
                    delivered.push(id);
                }
            }
            result = result.union(QueryCandidateBatches::from_delivery_ids(delivered));
        }
        Ok(result)
    }

    async fn visible(
        &mut self,
        callers: &TargetSet<Self::Target>,
        targets: &Self::Set,
    ) -> Result<Self::Set, QueryError> {
        let mut result = QueryCandidateBatches::empty();
        for batch in targets.batches() {
            for target in batch.ids().iter().copied() {
                let mut visible = true;
                for caller in callers.iter().copied() {
                    if !self.visible_to(caller, target).await? {
                        visible = false;
                        break;
                    }
                }
                if visible {
                    // VisibleFunction passes every retained candidate through
                    // its own callback invocation; retain that delivery shape.
                    result = result.union(QueryCandidateBatches::from_delivery_ids(vec![target]));
                }
            }
        }
        Ok(result)
    }

    fn query_policy(&self) -> QueryPolicy {
        self.policy
    }

    async fn test_target_info(
        &mut self,
        target: &Self::Target,
    ) -> Result<TestTargetInfo, QueryError> {
        let candidate = self.candidates.get(*target).clone();
        let label = CompactString::new(candidate.printed_label().to_string());
        let Some(graph_label) = candidate.evaluation_graph_label().cloned() else {
            return Ok(TestTargetInfo {
                label,
                kind: TestTargetKind::Other,
                tags: Arc::from([]),
                size: None,
            });
        };
        let node = self.resolve_single(graph_label).await?;
        let kind = match node
            .rule_capability
            .as_ref()
            .and_then(|capability| capability.test_kind)
        {
            Some(TestRuleKind::Test) => TestTargetKind::Test,
            Some(TestRuleKind::Suite) => TestTargetKind::Suite,
            None => TestTargetKind::Other,
        };
        let metadata = node.test_metadata;
        Ok(TestTargetInfo {
            label,
            kind,
            tags: metadata
                .as_ref()
                .map_or_else(|| Arc::from([]), |metadata| metadata.tags.clone()),
            size: metadata.and_then(|metadata| metadata.size),
        })
    }

    async fn test_suite_members(
        &mut self,
        suite: &Self::Target,
        attribute: TestSuiteAttribute,
    ) -> Result<Arc<[Self::Target]>, QueryError> {
        let candidate = self.candidates.get(*suite).clone();
        let Some(suite_label) = candidate.evaluation_graph_label().cloned() else {
            return Ok(Arc::from([]));
        };
        let node = self.resolve_single(suite_label.clone()).await?;
        let Some(attribute) = node
            .attributes
            .iter()
            .find(|projection| projection.name == attribute.name())
        else {
            return Ok(Arc::from([]));
        };
        let mut members = Vec::with_capacity(attribute.labels.len());
        for label in attribute.labels.iter().cloned() {
            self.evaluation_graph
                .record_edge(&suite_label, &label);
            self.resolve_single(label.clone()).await?;
            members.push(self.candidates.intern(QueryCandidate::real(label)));
        }
        Ok(members.into())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering;
    use std::time::SystemTime;

    use dice::DetectCycles;
    use dice::Dice;
    use regex::Regex;
    use slug_bzlmod_v2 as bzlmod;
    use slug_bzlmod_v2::BzlmodCommandPolicyKey;
    use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
    use slug_bzlmod_v2::LockfileMode;
    use slug_bzlmod_v2::inject_root_module_request_inputs;
    use slug_identity_v2 as identity;
    use slug_loading_v2::AttributeKind;
    use slug_loading_v2::AttributeProvenance;
    use slug_loading_v2::AttributeQueryValue;
    use slug_loading_v2::CoercedAttributeValue;
    use slug_loading_v2::VisibilitySource;
    use slug_loading_v2::keys::WorkspaceDirectoryEntry;
    use slug_loading_v2::keys::WorkspaceDirectoryEntryKind;
    use slug_loading_v2::keys::WorkspaceDirectorySnapshot;
    use slug_loading_v2::keys::WorkspaceDirectorySnapshotKey;
    use slug_loading_v2::keys::WorkspaceDirectoryValue;
    use slug_loading_v2::keys::WorkspaceFileValue;
    use slug_loading_v2::keys::WorkspaceSnapshot;
    use slug_loading_v2::keys::WorkspaceSnapshotKey;
    use slug_workspace_v2::PathDirectoryEntries as DirectoryEntries;
    use slug_workspace_v2::PathLstat;
    use slug_workspace_v2::PathObservationDemand as Demand;
    use slug_workspace_v2::PathObservationEpoch as Epoch;
    use slug_workspace_v2::PathObservationEpochKey as EpochKey;
    use slug_workspace_v2::PathObservationOperation as Operation;
    use slug_workspace_v2::PathObservationResult as Observation;
    use slug_workspace_v2::PathOperationResult as OperationResult;
    use slug_workspace_v2::WorkspaceRawFileValue;
    use slug_workspace_v2::WorkspaceRawSnapshot;
    use slug_workspace_v2::WorkspaceRawSnapshotKey;

    use super::*;

    #[test]
    fn recorded_query_graph_keeps_interleaved_successors_in_first_seen_order() {
        use slug_identity_v2::ApparentLabel;
        use slug_identity_v2::RepositoryMapping;
        use slug_identity_v2::RepositoryMappingId;

        let a = QueryLabel::parse_root("//pkg:a").unwrap();
        let b = QueryLabel::parse_root("//pkg:b").unwrap();
        let c = QueryLabel::parse_root("//pkg:c").unwrap();
        let d = QueryLabel::parse_root("//pkg:d").unwrap();
        let isolated = QueryLabel::parse_root("//pkg:isolated").unwrap();

        let mut graph = RecordedQueryGraph::default();
        graph.add_node(&isolated);
        for (from, to) in [(&a, &b), (&c, &d), (&a, &d), (&a, &b), (&b, &a)] {
            graph.record_edge(from, to);
        }
        assert!(graph.contains(&isolated));
        assert_eq!(graph.successors(&isolated).count(), 0);
        assert_eq!(graph.successors(&a).collect::<Vec<_>>(), [&b, &d]);
        assert_eq!(graph.successors(&b).collect::<Vec<_>>(), [&a]);
        assert_eq!(graph.successors(&c).collect::<Vec<_>>(), [&d]);
        let mapped = |mapping| {
            QueryLabel::from_canonical(ApparentLabel::parse("//pkg:node").unwrap().resolve(
                &RepositoryMapping::new(RepositoryMappingId::new(mapping).unwrap()),
            ))
        };
        let first = mapped("first");
        let second = mapped("second");
        graph.record_edge(&a, &first);
        graph.record_edge(&a, &second);
        graph.record_edge(&a, &first);
        assert_ne!(first, second);
        assert_eq!(first.output_label(), second.output_label());
        assert_eq!(graph.successors(&a).collect::<Vec<_>>(), [&b, &d, &first, &second]);
        assert_eq!(graph.edges.len(), 6);
        assert_eq!(std::mem::size_of::<RecordedSuccessors>(), 8);
        assert_eq!(std::mem::size_of::<RecordedEdge>(), 8);
    }

    #[tokio::test]
    async fn recorded_node_kinds_keep_first_routing_and_graph_membership() {
        use slug_identity_v2::ApparentLabel;
        use slug_loading_v2::RuleCapability;

        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut transaction = dice.updater().commit().await;
        let mut environment = LoadingQueryEnvironment::new(
            &mut transaction,
            PathBuf::from("/workspace"),
            QueryPolicy::default(),
        );
        let repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent = QueryLabel::from_apparent_route(
            &ApparentLabel::parse("@dep//pkg:probe").unwrap(),
            &repo,
        )
        .unwrap();
        let canonical = QueryLabel::in_external_package(
            &repo,
            None,
            &PackagePath::parse("pkg").unwrap(),
            "probe",
        )
        .unwrap();
        assert_eq!(canonical, apparent);

        let mut rule = attr_test_node(crate::QueryNodeKind::Rule("rule".into()), None);
        rule.label = apparent.dupe();
        rule.rule_capability = Some(RuleCapability {
            rule_class: "first".into(),
            executable: false,
            test_kind: None,
        });
        environment.record_node(&rule);
        rule.label = canonical;
        rule.rule_capability.as_mut().unwrap().rule_class = "real_exported_rule_class".into();
        environment.record_node(&rule);
        let (first, _) = environment.node_kinds.get_index(0).unwrap();
        assert_eq!(first.output_label(), "@dep//pkg:probe");

        let mut source = attr_test_node(crate::QueryNodeKind::SourceFile, None);
        source.label = QueryLabel::parse_root("//pkg:completion-only").unwrap();
        environment.record_node_kind(&source);
        let targets = environment.real_delivery([apparent.dupe(), source.label.dupe()]);
        let output = crate::QueryOutput {
            labels: Arc::from([apparent.output_label(), source.label.output_label()]),
            graph: environment.selected_graph(&targets, QueryOutputCompletion::Standard),
            loading_receipt: None,
        };
        assert_eq!(
            output.graph_stdout(false, true),
            "digraph mygraph {\n  node [shape=box];\n  \"@dep//pkg:probe\"\n}\n"
        );
        let output = crate::QueryOutput {
            graph: environment.selected_graph(&targets, QueryOutputCompletion::LabelKind),
            ..output
        };
        assert_eq!(
            output.label_kind_stdout(),
            "real_exported_rule_class rule @dep//pkg:probe\nsource file //pkg:completion-only\n"
        );
    }

    #[tokio::test]
    async fn loading_query_accumulates_exact_observations_and_rejects_conflicts_in_order() {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut transaction = dice.updater().commit().await;
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let demand = |path| {
            Demand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(path).unwrap(),
                Operation::FileBytes,
            )
        };
        let result = |body: &[u8]| {
            Arc::new(Observation::FileBytes(OperationResult::Present(Arc::from(
                body,
            ))))
        };
        let z = demand("/workspace/z");
        let b = demand("/workspace/b");
        let a = demand("/workspace/a");
        let first_z = result(b"first");
        let base = Epoch::from_shared([(z.dupe(), first_z.clone())]).unwrap();
        let equal_again = Epoch::from_shared([(z.dupe(), result(b"first"))]).unwrap();
        let distinct_b = result(b"second");
        let growth =
            Epoch::from_shared([(z.dupe(), result(b"first")), (b.dupe(), distinct_b.clone())])
                .unwrap();
        let old_union = |left: &Epoch, right: &Epoch| {
            Epoch::from_shared(
                left.observations()
                    .iter()
                    .chain(right.observations())
                    .map(|(demand, result)| (demand.dupe(), result.dupe())),
            )
        };

        let mut environment = LoadingQueryEnvironment::new_root_observed(
            &mut transaction,
            workspace,
            QueryPolicy::default(),
            base.dupe(),
        );
        for _ in 0..3 {
            environment.merge_observations(&equal_again).unwrap();
        }
        assert!(environment.take_observations().shares_observations(&base));
        assert!(environment.take_observations().observations().is_empty());

        environment.merge_observations(&base).unwrap();
        environment.merge_observations(&growth).unwrap();
        environment.merge_observations(&equal_again).unwrap();
        let expected = old_union(&base, &growth).unwrap();
        let competing = Epoch::from_shared([
            (z.dupe(), result(b"changed")),
            (a.dupe(), result(b"new")),
            (b.dupe(), result(b"changed")),
        ])
        .unwrap();
        let conflict = old_union(&expected, &competing).unwrap_err();
        assert_eq!(
            conflict,
            slug_workspace_v2::PathObservationEpochError::ConflictingDemand(b.dupe()),
        );
        assert!(
            environment
                .merge_observations(&competing)
                .unwrap_err()
                .is_observation_restart()
        );
        assert_eq!(
            environment.take_observation_outer(),
            Some(ObservedPathFrontierError::from(conflict)),
        );

        let actual = environment.take_observations();
        assert_eq!(actual, expected);
        assert!(Arc::ptr_eq(actual.get(&z).unwrap(), &first_z));
        assert!(Arc::ptr_eq(actual.get(&b).unwrap(), &distinct_b));
        assert!(actual.get(&a).is_none());
    }

    struct AttrScratch(PathBuf);

    impl Drop for AttrScratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn attr_scratch() -> AttrScratch {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "slug-query-attr-{}-{nanos}-{serial}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        AttrScratch(path)
    }

    fn attr_write(path: impl AsRef<Path>, content: &str) {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    fn attr_observations(root: &Path) -> (WorkspaceSnapshot, WorkspaceDirectorySnapshot) {
        let mut pending = vec![root.to_path_buf()];
        let mut files = Vec::new();
        let mut directories = Vec::new();
        while let Some(directory) = pending.pop() {
            let mut entries = Vec::new();
            for entry in fs::read_dir(&directory).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let file_type = entry.file_type().unwrap();
                let kind = if file_type.is_file() {
                    files.push((
                        path,
                        WorkspaceFileValue::Present(Arc::new(
                            fs::read_to_string(entry.path()).unwrap(),
                        )),
                    ));
                    WorkspaceDirectoryEntryKind::RegularFile
                } else if file_type.is_dir() {
                    pending.push(path);
                    WorkspaceDirectoryEntryKind::Directory
                } else if file_type.is_symlink() {
                    WorkspaceDirectoryEntryKind::Symlink
                } else {
                    WorkspaceDirectoryEntryKind::Other
                };
                entries.push(WorkspaceDirectoryEntry {
                    name: entry.file_name().to_str().unwrap().into(),
                    kind,
                });
            }
            directories.push((directory, WorkspaceDirectoryValue::present(entries)));
        }
        (
            WorkspaceSnapshot {
                files: Arc::new(files.into_iter().collect()),
            },
            WorkspaceDirectorySnapshot {
                directories: Arc::new(directories.into_iter().collect()),
            },
        )
    }

    async fn attr_transaction(dice: &Arc<Dice>, workspace: &Path) -> dice::DiceTransaction {
        let (files, directories) = attr_observations(workspace);
        let raw_files = Arc::new(WorkspaceRawSnapshot {
            files: Arc::new(
                files
                    .files
                    .iter()
                    .map(|(path, value)| {
                        let value = match value {
                            WorkspaceFileValue::Present(source) => {
                                WorkspaceRawFileValue::Present(Arc::from(source.as_bytes()))
                            }
                            WorkspaceFileValue::Absent => WorkspaceRawFileValue::Absent,
                            WorkspaceFileValue::ReadError(error) => {
                                WorkspaceRawFileValue::ReadError(error.clone())
                            }
                        };
                        (path.clone(), value)
                    })
                    .collect(),
            ),
        });
        let mut updater = dice.updater();
        updater
            .changed_to(vec![(
                WorkspaceSnapshotKey {
                    workspace: workspace.to_path_buf(),
                },
                Arc::new(files),
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceRawSnapshotKey {
                    workspace: workspace.to_path_buf(),
                },
                raw_files,
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceDirectorySnapshotKey {
                    workspace: workspace.to_path_buf(),
                },
                Arc::new(directories),
            )])
            .unwrap();
        inject_root_module_request_inputs(
            &mut updater,
            workspace,
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
        )
        .unwrap();
        updater.commit().await
    }

    fn attr_test_node(kind: crate::QueryNodeKind, value: Option<AttributeQueryValue>) -> QueryNode {
        QueryNode {
            label: QueryLabel::parse_root("//pkg:probe").unwrap(),
            kind,
            rule_capability: None,
            test_metadata: None,
            build_file: "pkg/BUILD.bazel".into(),
            effective_visibility: RuleVisibility::Public,
            visibility_source: VisibilitySource::AlwaysPublic,
            package_group_contents: None,
            edges: Arc::from([]),
            attributes: Arc::from([crate::QueryAttribute {
                name: "candidate".into(),
                labels: Arc::from([]),
                explicit: true,
                value,
            }]),
        }
    }

    fn attr_query_value(kind: AttributeKind, value: CoercedAttributeValue) -> AttributeQueryValue {
        AttributeQueryValue {
            kind,
            provenance: AttributeProvenance::Explicit,
            value,
        }
    }

    #[test]
    fn attr_matcher_renders_repository_labels_and_requires_typed_rule_values() {
        let labels = CoercedAttributeValue::label_list([
            CanonicalLabel::parse("@@//pkg:main").unwrap(),
            CanonicalLabel::parse("@@ext+//leaf:external").unwrap(),
            CanonicalLabel::parse("@@bazel_tools//tools/test:test_wrapper").unwrap(),
        ]);
        let rule = attr_test_node(
            crate::QueryNodeKind::Rule("probe rule".into()),
            Some(attr_query_value(AttributeKind::LabelList, labels)),
        );

        for pattern in [
            r"^\[//pkg:main, @@ext\+//leaf:external, @@bazel_tools//tools/test:test_wrapper\]$",
            r"@@ext\+//leaf:external",
            r"@@bazel_tools//tools/test:test_wrapper",
        ] {
            assert!(attr_matches_node(&rule, "candidate", &Regex::new(pattern).unwrap()).unwrap());
        }
        assert!(!attr_matches_node(&rule, "missing", &Regex::new(".*").unwrap()).unwrap());

        let untyped_rule = attr_test_node(crate::QueryNodeKind::Rule("probe rule".into()), None);
        assert!(
            !attr_matches_node(&untyped_rule, "candidate", &Regex::new(".*").unwrap()).unwrap()
        );
        for kind in [
            crate::QueryNodeKind::SourceFile,
            crate::QueryNodeKind::GeneratedFile,
            crate::QueryNodeKind::PackageGroup,
        ] {
            let non_rule = attr_test_node(
                kind,
                Some(attr_query_value(
                    AttributeKind::String,
                    CoercedAttributeValue::String("visible".into()),
                )),
            );
            assert!(
                !attr_matches_node(&non_rule, "candidate", &Regex::new("visible").unwrap())
                    .unwrap()
            );
        }
    }

    #[test]
    fn attr_matcher_surfaces_contextual_typed_candidate_errors() {
        let invalid = CoercedAttributeValue::Concatenation(
            Arc::new(CoercedAttributeValue::label(
                CanonicalLabel::parse("@@//pkg:left").unwrap(),
            )),
            Arc::new(CoercedAttributeValue::label(
                CanonicalLabel::parse("@@//pkg:right").unwrap(),
            )),
        );
        let node = attr_test_node(
            crate::QueryNodeKind::Rule("probe rule".into()),
            Some(attr_query_value(AttributeKind::Label, invalid)),
        );

        assert_eq!(
            attr_matches_node(&node, "candidate", &Regex::new(".*").unwrap())
                .unwrap_err()
                .to_string(),
            "in 'candidate' of rule //pkg:probe: cannot concatenate attribute candidate types label and label"
        );
    }

    #[tokio::test]
    async fn attr_filter_preserves_streamed_ids_and_skips_fake_candidates() {
        let scratch = attr_scratch();
        attr_write(scratch.0.join("MODULE.bazel"), "module(name = \"root\")\n");
        attr_write(
            scratch.0.join("pkg/defs.bzl"),
            "def _impl(ctx):\n    return [DefaultInfo()]\nstring_probe = rule(implementation = _impl, attrs = {\"candidate\": attr.string()})\nlabel_probe = rule(implementation = _impl, attrs = {\"candidate\": attr.label()})\n",
        );
        attr_write(
            scratch.0.join("pkg/BUILD.bazel"),
            "load(\":defs.bzl\", \"label_probe\", \"string_probe\")\nconfig_setting(name = \"cfg_a\", values = {\"cpu\": \"a\"})\nconfig_setting(name = \"cfg_b\", values = {\"cpu\": \"b\"})\nfilegroup(name = \"dep\")\nstring_probe(name = \"match_first\", candidate = \"hit-first\")\nstring_probe(name = \"drop_first\", candidate = \"miss\")\nstring_probe(name = \"drop_all\", candidate = \"miss\")\nstring_probe(name = \"same\", candidate = \"hit-same\")\nstring_probe(name = \"match_last\", candidate = \"hit-last\")\nlabel_probe(name = \"bad\", candidate = select({\":cfg_a\": \":dep\"}) + select({\":cfg_b\": \":dep\"}))\n",
        );
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut transaction = attr_transaction(&dice, &scratch.0).await;
        let mut environment = LoadingQueryEnvironment::new(
            &mut transaction,
            scratch.0.clone(),
            QueryPolicy::default(),
        );
        let first_match = environment.candidates.intern(QueryCandidate::real(
            QueryLabel::parse_root("//pkg:match_first").unwrap(),
        ));
        let first_drop = environment.candidates.intern(QueryCandidate::real(
            QueryLabel::parse_root("//pkg:drop_first").unwrap(),
        ));
        let empty_drop = environment.candidates.intern(QueryCandidate::real(
            QueryLabel::parse_root("//pkg:drop_all").unwrap(),
        ));
        let fake_owner = QueryPackageIdentity::root(PackagePath::parse("consumer").unwrap());
        let fake_same = environment.candidates.intern(QueryCandidate::fake(
            QueryLabel::parse_root("//pkg:same").unwrap(),
            fake_owner.clone(),
        ));
        let real_same = environment.candidates.intern(QueryCandidate::real(
            QueryLabel::parse_root("//pkg:same").unwrap(),
        ));
        let last_match = environment.candidates.intern(QueryCandidate::real(
            QueryLabel::parse_root("//pkg:match_last").unwrap(),
        ));
        let streamed = QueryCandidateBatches::from_delivery_ids(vec![first_match, first_drop])
            .union(QueryCandidateBatches::from_delivery_ids(vec![empty_drop]))
            .union(QueryCandidateBatches::from_delivery_ids(vec![
                fake_same, real_same, last_match,
            ]));

        let filtered = environment
            .attr("candidate", &Regex::new("hit").unwrap(), &streamed)
            .await
            .unwrap();

        assert_eq!(filtered.batches().len(), 2);
        assert_eq!(filtered.batches()[0].ids(), &[first_match]);
        assert_eq!(filtered.batches()[1].ids(), &[real_same, last_match]);
        assert_eq!(
            environment
                .candidates
                .get(fake_same)
                .owner_identity()
                .unwrap(),
            fake_owner
        );
        assert_eq!(
            environment
                .candidates
                .get(real_same)
                .owner_identity()
                .unwrap()
                .package()
                .as_str(),
            "pkg"
        );

        let bad = environment.candidates.intern(QueryCandidate::real(
            QueryLabel::parse_root("//pkg:bad").unwrap(),
        ));
        let later_error = QueryCandidateBatches::from_delivery_ids(vec![first_match])
            .union(QueryCandidateBatches::from_delivery_ids(vec![bad]));
        assert_eq!(
            environment
                .attr("candidate", &Regex::new("hit").unwrap(), &later_error)
                .await
                .unwrap_err()
                .to_string(),
            "in 'candidate' of rule //pkg:bad: cannot concatenate attribute candidate types label and label"
        );
    }

    #[tokio::test]
    async fn external_restricted_visible_uses_canonical_fake_caller_without_a_second_route() {
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let mut epoch = SmallMap::new();
        let demand = |path, operation| {
            Demand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(path).unwrap(),
                operation,
            )
        };
        let lstat = |kind| {
            Observation::Lstat(OperationResult::Present(PathLstat::new(
                kind, 1, 1, 1, 1, 0o755,
            )))
        };
        for path in ["/", "/workspace", "/workspace/dep"] {
            epoch.insert(
                demand(path, Operation::Lstat),
                lstat(PathNodeKind::Directory),
            );
        }
        for path in [
            "/workspace/REPO.bazel",
            "/workspace/.bazelignore",
            "/workspace/dep/REPO.bazel",
            "/workspace/dep/.bazelignore",
        ] {
            epoch.insert(
                demand(path, Operation::Lstat),
                Observation::Lstat(OperationResult::Missing),
            );
        }
        for (path, source) in [
            ("/workspace/MODULE.bazel", &b"module(name = \"root\")\nbazel_dep(name = \"dep\", version = \"1.0.0\")\nlocal_path_override(module_name = \"dep\", path = \"dep\")\n"[..]),
            ("/workspace/dep/MODULE.bazel", &b"module(name = \"dep\", version = \"1.0.0\")\n"[..]),
            ("/workspace/dep/BUILD.bazel", &b"package_group(name = \"group\", packages = [\"//viewer\"])\nfilegroup(name = \"restricted\", visibility = [\":group\"])\n"[..]),
        ] {
            epoch.insert(
                demand(path, Operation::Lstat),
                lstat(PathNodeKind::RegularFile),
            );
            epoch.insert(
                demand(path, Operation::FileBytes),
                Observation::FileBytes(OperationResult::Present(Arc::from(source)))
            );
        }
        epoch.insert(
            demand("/workspace/dep", Operation::DirectoryEntries),
            Observation::DirectoryEntries(OperationResult::Present(DirectoryEntries::new([]))),
        );

        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        updater
            .changed_to(vec![(EpochKey, Epoch::new(epoch).unwrap())])
            .unwrap();
        bzlmod::inject_root_package_policy_inputs(
            &mut updater,
            bzlmod::RootPackagePolicyInputs::new(
                workspace.clone(),
                vec![workspace.clone()],
                &[] as &[&str],
                None,
                Some("warning"),
            )
            .unwrap(),
        )
        .unwrap();
        bzlmod::inject_root_module_request_inputs(
            &mut updater,
            workspace.as_path(),
            bzlmod::BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            bzlmod::BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            bzlmod::LockfileMode::Update,
        )
        .unwrap();
        let request = Arc::new(bzlmod::RepositoryMaterializationRequest {
            id: bzlmod::RepositoryMaterializationRequestId {
                workspace: workspace.clone(),
                canonical_repo: identity::CanonicalRepoName::new("dep+").unwrap(),
            },
            repo_spec: bzlmod::RepoSpec {
                rule_id: bzlmod::RepoRuleId {
                    bzl_file: CanonicalLabel::parse(
                        "@@bazel_tools//tools/build_defs/repo:local.bzl",
                    )
                    .unwrap(),
                    rule_name: "local_repository".into(),
                },
                attributes: Arc::new(SmallMap::from_iter([(
                    CompactString::from("path"),
                    bzlmod::OverrideAttributeValue::String("dep".into()),
                )])),
            },
            kind: bzlmod::RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/workspace/dep").unwrap(),
            },
        });
        updater
            .changed_to(vec![(
                bzlmod::RepositoryMaterializationResultEpochKey {
                    workspace: workspace.clone(),
                },
                bzlmod::RepositoryMaterializationResultEpoch::new(
                    workspace.clone(),
                    [bzlmod::RepositoryMaterializationEpochEntry {
                        request,
                        result: bzlmod::RepositoryMaterializationResult::Success(
                            bzlmod::RepositoryMaterializationSuccess::Local,
                        ),
                    }],
                )
                .unwrap(),
            )])
            .unwrap();
        let mut transaction = updater.commit().await;
        let mut environment =
            LoadingQueryEnvironment::new_root(&mut transaction, workspace, QueryPolicy::default());

        let dep = identity::CanonicalRepoName::new("dep+").unwrap();
        let apparent = identity::ApparentRepoName::new("dep").unwrap();
        let target = environment.candidates.intern(QueryCandidate::real(
            QueryLabel::from_apparent_route(
                &identity::ApparentLabel::parse("@dep//:restricted").unwrap(),
                &dep,
            )
            .unwrap(),
        ));
        let targets = QueryCandidateBatches::from_delivery_ids(vec![target]);
        let caller = |repo| {
            QueryCandidate::fake(
                QueryLabel::parse_root("//viewer:caller").unwrap(),
                QueryPackageIdentity::external(
                    identity::CanonicalRepoName::new(repo).unwrap(),
                    apparent.clone(),
                    PackagePath::parse("viewer").unwrap(),
                )
                .unwrap(),
            )
        };
        let same = environment.candidates.intern(caller("dep+"));
        let other = environment.candidates.intern(caller("other+"));

        let visible = environment
            .visible(&TargetSet::singleton(same), &targets)
            .await
            .unwrap();
        assert_eq!(visible.batches()[0].ids(), &[target]);
        assert!(
            environment
                .visible(&TargetSet::singleton(other), &targets)
                .await
                .unwrap()
                .batches()
                .is_empty()
        );

        let same_owner = environment.candidates.get(same).owner_identity().unwrap();
        let root_target = QueryLabel::parse_root("//viewer:target").unwrap();
        assert!(
            LoadingQueryEnvironment::same_package_or_java(&same_owner, &root_target)
                && same_owner.canonical_package()
                    != root_target.owner_identity().unwrap().canonical_package()
        );
        let java_owner = QueryPackageIdentity::external(
            identity::CanonicalRepoName::new("dep+").unwrap(),
            apparent,
            PackagePath::parse("javatests/lib").unwrap(),
        )
        .unwrap();
        assert!(LoadingQueryEnvironment::same_package_or_java(
            &java_owner,
            &QueryLabel::parse_root("//java/lib:target").unwrap()
        ));
        let third = environment.candidates.intern(QueryCandidate::fake(
            QueryLabel::parse_root("//loads:third.bzl").unwrap(),
            java_owner,
        ));

        let streamed = environment
            .visible(
                &TargetSet::default(),
                &QueryCandidateBatches::from_delivery_ids(vec![same, other])
                    .union(QueryCandidateBatches::from_delivery_ids(vec![third])),
            )
            .await
            .unwrap();
        assert_eq!(streamed.batches().len(), 3);
        assert_eq!(streamed.batches()[0].ids(), &[same]);
        assert_eq!(streamed.batches()[1].ids(), &[other]);
        assert_eq!(streamed.batches()[2].ids(), &[third]);

        let apparent_owner = environment.candidates.get(target).owner_identity().unwrap();
        let apparent_graph = environment
            .package_graph_for_owner(apparent_owner.route_ref())
            .await
            .unwrap();
        let apparent_key = environment
            .candidates
            .get(target)
            .printed_label()
            .owner_ref()
            .unwrap();
        assert!(apparent_key == apparent_owner.route_ref());
        assert!(Arc::ptr_eq(
            &apparent_graph,
            environment.package_memo.rows.get(&apparent_key).unwrap(),
        ));

        let canonical_owner =
            QueryPackageIdentity::external(dep, None, apparent_owner.package().clone()).unwrap();
        assert_eq!(apparent_owner, canonical_owner);
        let canonical_key = canonical_owner.route_ref();
        assert!(environment.package_memo.rows.get(&canonical_key).is_none());
        let other_alias = QueryPackageIdentity::external(
            canonical_owner.canonical_repo().unwrap().clone(),
            ApparentRepoName::new("other").unwrap(),
            canonical_owner.package().clone(),
        )
        .unwrap();
        assert!(
            environment
                .package_memo
                .rows
                .get(&other_alias.route_ref())
                .is_none()
        );
        let root = QueryPackageIdentity::root(canonical_owner.package().clone());
        assert!(
            environment
                .package_memo
                .rows
                .get(&root.route_ref())
                .is_none()
        );

        let wrong_owner = QueryPackageIdentity::external(
            identity::CanonicalRepoName::new("wrong+").unwrap(),
            apparent_owner.apparent_repo().cloned(),
            apparent_owner.package().clone(),
        )
        .unwrap();
        let error = environment
            .verified_repository_route(wrong_owner.route_ref())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("instead of retained '@@wrong+'"));
        assert!(
            environment
                .repository_memo
                .rows
                .get(&QueryRepositoryRef::from(wrong_owner.route_ref()))
                .is_none()
        );

        environment.take_observations();
        assert!(environment.repository_memo.rows.is_empty());
        assert!(environment.package_memo.rows.is_empty());
    }

    #[test]
    fn query_memo_charges_real_table_and_exact_key_boundary() {
        type Memo = QueryLookupMemo<
            QueryPackageLookupKey,
            Arc<UnconfiguredPackageGraph>,
            QUERY_PACKAGE_MEMO_BYTES,
        >;
        let mut memo = Memo::default();
        let borrowed = QueryLabel::parse_root("//pkg:node").unwrap();
        let owner = borrowed.owner_ref().unwrap();
        let names = QueryPackageLookupKey::name_bytes(owner).unwrap();
        assert!(memo.admit(Some(names)));
        assert!(memo.max_rows > 128);
        let table = SmallMap::<QueryPackageLookupKey, Arc<UnconfiguredPackageGraph>>
            ::storage_bytes_for_capacity(memo.max_rows).unwrap();
        assert_eq!(
            std::mem::size_of::<Memo>() + table + names + memo.name_bytes,
            QUERY_PACKAGE_MEMO_BYTES
        );
        let graph = Arc::new(UnconfiguredPackageGraph {
            package: "pkg".into(),
            nodes: SmallMap::new(),
        });
        memo.rows
            .insert(QueryPackageLookupKey::new(owner), graph.clone());
        let remaining = memo.name_bytes;
        assert!(!memo.admit(Some(remaining + 1)));
        assert_eq!(memo.name_bytes, remaining);
        assert!(memo.admit(Some(remaining)));
        assert!(!memo.admit(Some(1)));
        assert!(Arc::ptr_eq(memo.rows.get(&owner).unwrap(), &graph));

        let mut release = Memo::default();
        for index in 0..512 {
            let owner = QueryPackageIdentity::external(
                CanonicalRepoName::new(format!(
                    "rules_rust++crate+slug_crates__representative-{index}-1.0.0"
                ))
                .unwrap(),
                None,
                PackagePath::parse("src/library").unwrap(),
            )
            .unwrap();
            assert!(release.admit(QueryPackageLookupKey::name_bytes(owner.route_ref())));
            release
                .rows
                .insert(QueryPackageLookupKey::new(owner.route_ref()), graph.clone());
        }
        assert_eq!(release.rows.len(), 512);
    }

    #[tokio::test]
    async fn regex_filters_preserve_fake_delivery_boundaries_and_owners() {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let updater = dice.updater();
        let mut transaction = updater.commit().await;
        let mut environment = LoadingQueryEnvironment::new(
            &mut transaction,
            PathBuf::from("/workspace"),
            QueryPolicy::default(),
        );
        let owner_a = QueryPackageIdentity::root(PackagePath::parse("consumer_a").unwrap());
        let owner_b = QueryPackageIdentity::root(PackagePath::parse("consumer_b").unwrap());
        let fake = |label: &str, owner: QueryPackageIdentity| {
            QueryCandidate::fake(QueryLabel::parse_root(label).unwrap(), owner)
        };
        let first = environment
            .candidates
            .intern(fake("//loads:keep_first.bzl", owner_a.clone()));
        let second = environment
            .candidates
            .intern(fake("//loads:keep_second.bzl", owner_a.clone()));
        let first_dropped = environment
            .candidates
            .intern(fake("//loads:drop_first.bzl", owner_a.clone()));
        let emptied = environment
            .candidates
            .intern(fake("//loads:drop_all.bzl", owner_b.clone()));
        let third = environment
            .candidates
            .intern(fake("//loads:keep_third.bzl", owner_b.clone()));
        let third_dropped = environment
            .candidates
            .intern(fake("//loads:drop_third.bzl", owner_b.clone()));
        let streamed = QueryCandidateBatches::from_delivery_ids(vec![first, second, first_dropped])
            .union(QueryCandidateBatches::from_delivery_ids(vec![emptied]))
            .union(QueryCandidateBatches::from_delivery_ids(vec![
                third,
                third_dropped,
            ]));

        let filtered = environment
            .filter(&Regex::new("keep").unwrap(), &streamed)
            .await
            .unwrap();
        assert_eq!(filtered.batches().len(), 2);
        assert_eq!(filtered.batches()[0].ids(), &[first, second]);
        assert_eq!(filtered.batches()[1].ids(), &[third]);
        for (id, owner) in [(first, &owner_a), (second, &owner_a), (third, &owner_b)] {
            let QueryCandidate::Fake {
                consuming_owner, ..
            } = environment.candidates.get(id)
            else {
                panic!("regex filter must retain fake candidate provenance");
            };
            assert_eq!(consuming_owner, owner);
        }

        let kinds = environment
            .kind(&Regex::new("^source file$").unwrap(), &streamed)
            .await
            .unwrap();
        assert_eq!(kinds.batches().len(), 3);
        assert_eq!(kinds.batches()[0].ids(), &[first, second, first_dropped]);
        assert_eq!(kinds.batches()[1].ids(), &[emptied]);
        assert_eq!(kinds.batches()[2].ids(), &[third, third_dropped]);
        assert!(
            environment
                .kind(&Regex::new("^generated file$").unwrap(), &streamed)
                .await
                .unwrap()
                .batches()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn all_target_wildcards_fail_closed_before_loading() {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut transaction = dice.updater().commit().await;
        let mut environment = LoadingQueryEnvironment::new_root(
            &mut transaction,
            NormalizedAbsolutePath::new("/must-not-be-read").unwrap(),
            QueryPolicy::default(),
        );
        for (raw, expected) in [
            ("//pkg:*", "all-target package patterns are deferred"),
            (
                "//pkg:all-targets",
                "all-target package patterns are deferred",
            ),
            ("//pkg/...:*", "all-target recursive patterns are deferred"),
            (
                "//pkg/...:all-targets",
                "all-target recursive patterns are deferred",
            ),
            (
                "@dep//pkg:*",
                "external repository query patterns are deferred",
            ),
            (
                "@dep//pkg/...:all-targets",
                "external repository query patterns are deferred",
            ),
        ] {
            let error = environment.resolve_literal(raw).await.unwrap_err();
            assert_eq!(error.to_string(), format!("{expected}: {raw}"));
        }
    }
}
