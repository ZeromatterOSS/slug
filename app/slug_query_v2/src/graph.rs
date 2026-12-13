/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

//! Demand-driven unconfigured package graph ownership for loading query.

use std::cmp::Ordering;
use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use allocative::Allocative;
use async_trait::async_trait;
use compact_str::CompactString;
use dice::CancellableResult;
use dice::CancellationContext;
use dice::DiceComputations;
use dice::Key;
use dupe::Dupe;
use slug_bzlmod_v2::HostRepositorySourceRoute;
use slug_identity_v2::ApparentLabel;
use slug_identity_v2::ApparentRepoName;
use slug_identity_v2::CanonicalLabel;
use slug_identity_v2::CanonicalRepoName;
use slug_identity_v2::PackageIdentifier;
use slug_identity_v2::PackagePath;
use slug_identity_v2::ResolvedOptionLabel;
use slug_identity_v2::TargetName;
use slug_loading_v2::AliasActual;
use slug_loading_v2::AttributeKind;
use slug_loading_v2::AttributeProvenance;
use slug_loading_v2::AttributeQueryValue;
use slug_loading_v2::CoercedAttributeValue;
use slug_loading_v2::ConfiguredDependencyDefault;
use slug_loading_v2::HostCanonicalRepositoryLoadRoute;
use slug_loading_v2::HostRootRepositoryLoadRoute;
use slug_loading_v2::LoadedPackage;
use slug_loading_v2::LoadingPreparationOutcome;
use slug_loading_v2::PackageEvaluation;
use slug_loading_v2::PackageGroupContents;
use slug_loading_v2::PackageTargetKind;
use slug_loading_v2::RepositoryPackageLoadKey;
use slug_loading_v2::RepositoryPackageLoadObservationKey;
use slug_loading_v2::RootPackageLoadError;
use slug_loading_v2::RootPackageLoadKey;
use slug_loading_v2::RootPackageLoadObservationKey;
use slug_loading_v2::RuleCapability;
use slug_loading_v2::RuleVisibility;
use slug_loading_v2::TestMetadata;
use slug_loading_v2::VisibilitySource;
use slug_loading_v2::bzl_module::RepositoryQueryGraphProjector;
use slug_loading_v2::keys::PackageLoadKey;
use slug_loading_v2::keys::WorkspaceDirectoryEntryKind;
use slug_loading_v2::keys::WorkspaceDirectoryKey;
use slug_loading_v2::keys::WorkspaceDirectoryValue;
use slug_loading_v2::package::ExplicitStarlarkQueryOutputs;
use slug_loading_v2::package::NativeToolchainTarget;
use slug_loading_v2::package::StarlarkRuleImplementation;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::ObservedPathFrontierError;
use slug_workspace_v2::PathObservationEpoch;
use starlark_map::Equivalent;
use starlark_map::small_map::SmallMap;
use starlark_map::small_set::SmallSet;

use crate::provenance::QueryPackageIdentity;
use crate::provenance::QueryPackageRef;

#[derive(Debug, Clone, Allocative, Dupe)]
pub struct QueryLabel {
    canonical: Arc<CanonicalLabel>,
    repository: QueryRepository,
}

#[derive(Debug, Clone, Allocative, Dupe)]
enum QueryRepository {
    Unrouted,
    Apparent(Arc<ApparentRepoName>),
    Canonical,
}

#[derive(Clone, Copy)]
pub(crate) struct QueryLabelRef<'a> {
    pub(crate) canonical: &'a CanonicalLabel,
    repository: QueryRepositoryRef<'a>,
}

#[derive(Clone, Copy)]
enum QueryRepositoryRef<'a> {
    Unrouted,
    Apparent(&'a Arc<ApparentRepoName>),
    Canonical,
}

impl<'a> QueryLabelRef<'a> {
    pub(crate) fn from_parts(
        canonical: &'a CanonicalLabel,
        apparent: Option<&'a Arc<ApparentRepoName>>,
    ) -> Self {
        let repository = match apparent {
            Some(name) => QueryRepositoryRef::Apparent(name),
            None if canonical.package().repo().is_root() => QueryRepositoryRef::Unrouted,
            None => QueryRepositoryRef::Canonical,
        };
        Self {
            canonical,
            repository,
        }
    }

    pub(crate) fn apparent_owner(self) -> Option<&'a Arc<ApparentRepoName>> {
        match self.repository {
            QueryRepositoryRef::Apparent(name) => Some(name),
            QueryRepositoryRef::Unrouted | QueryRepositoryRef::Canonical => None,
        }
    }

    pub(crate) fn is_root_repository(self) -> bool {
        self.canonical.package().repo().is_root()
    }

    pub(crate) fn package(self) -> &'a str {
        self.canonical.package().package().as_str()
    }

    pub(crate) fn target(self) -> &'a str {
        self.canonical.target().as_str()
    }

    pub(crate) fn receipt_routing(self) -> (&'a CanonicalLabel, u32, Option<&'a str>) {
        match self.repository {
            QueryRepositoryRef::Unrouted => (self.canonical, 1, None),
            QueryRepositoryRef::Apparent(repo) => (self.canonical, 2, Some(repo.as_str())),
            QueryRepositoryRef::Canonical => (self.canonical, 3, None),
        }
    }
    pub(crate) fn owner_ref(self) -> Result<QueryPackageRef<'a>, QueryError> {
        let canonical_repo = self.canonical.package().repo();
        let package = self.canonical.package().package();
        match (canonical_repo.is_root(), self.repository) {
            (true, QueryRepositoryRef::Unrouted) => Ok(QueryPackageRef {
                canonical_repo: None,
                apparent_repo: None,
                package,
            }),
            (false, QueryRepositoryRef::Apparent(apparent_repo)) if !apparent_repo.is_root() => {
                Ok(QueryPackageRef {
                    canonical_repo: Some(canonical_repo),
                    apparent_repo: Some(apparent_repo),
                    package,
                })
            }
            (false, QueryRepositoryRef::Canonical) => Ok(QueryPackageRef {
                canonical_repo: Some(canonical_repo),
                apparent_repo: None,
                package,
            }),
            (true, _) => Err(QueryError::evaluation(format!(
                "root query label unexpectedly retained an external repository route: {self}",
            ))),
            (false, QueryRepositoryRef::Unrouted) => Err(QueryError::evaluation(format!(
                "external query label lost its repository route: {self}",
            ))),
            (false, QueryRepositoryRef::Apparent(_)) => Err(QueryError::evaluation(format!(
                "external query label retained the root apparent repository route: {self}",
            ))),
        }
    }
}

impl Hash for QueryLabelRef<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.canonical.hash(state);
    }
}

impl Equivalent<QueryLabel> for QueryLabelRef<'_> {
    fn equivalent(&self, key: &QueryLabel) -> bool {
        self.canonical == key.canonical.as_ref()
    }
}

impl PartialEq for QueryLabel {
    fn eq(&self, other: &Self) -> bool {
        self.canonical == other.canonical
    }
}

impl Eq for QueryLabel {}

impl Hash for QueryLabel {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.canonical.hash(state);
    }
}

impl Ord for QueryLabel {
    fn cmp(&self, other: &Self) -> Ordering {
        self.canonical.cmp(&other.canonical)
    }
}

impl PartialOrd for QueryLabel {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl QueryLabel {
    pub fn parse_root(value: &str) -> Result<Self, QueryError> {
        if value.starts_with('@') {
            return Err(QueryError::evaluation(format!(
                "external repository query patterns are deferred: {value}"
            )));
        }
        let canonical = format!("@@{value}");
        CanonicalLabel::parse(&canonical)
            .map(Self::from_canonical)
            .map_err(QueryError::evaluation)
    }

    pub fn from_canonical(label: CanonicalLabel) -> Self {
        Self::from_canonical_storage(Arc::new(label))
    }

    fn from_canonical_storage(canonical: Arc<CanonicalLabel>) -> Self {
        let repository = if canonical.package().repo().is_root() {
            QueryRepository::Unrouted
        } else {
            QueryRepository::Canonical
        };
        Self { canonical, repository }
    }

    fn from_canonical_for_external_owner(
        label: impl Into<Arc<CanonicalLabel>>,
        canonical_repo: &CanonicalRepoName,
        apparent_repo: Option<&ApparentRepoName>,
    ) -> Self {
        let mut label = Self::from_canonical_storage(label.into());
        let repository = label.canonical.package().repo();
        // Only another label in the same external repository may inherit an
        // apparent spelling. A foreign destination keeps its canonical route.
        if let Some(apparent) = apparent_repo
            && !repository.is_root()
            && repository == canonical_repo
        {
            label.repository = QueryRepository::Apparent(Arc::new(apparent.clone()));
        }
        label
    }

    pub(crate) fn from_apparent_route(
        label: &ApparentLabel,
        canonical_repo: &CanonicalRepoName,
    ) -> Result<Self, QueryError> {
        let canonical = CanonicalLabel::from_package_target(
            PackageIdentifier::new(canonical_repo.clone(), label.package().clone()),
            label.target().clone(),
        )
        .map_err(QueryError::evaluation)?;
        Ok(Self {
            canonical: Arc::new(canonical),
            repository: QueryRepository::Apparent(Arc::new(label.repo().clone())),
        })
    }

    pub(crate) fn in_external_package<'a>(
        canonical_repo: &CanonicalRepoName,
        apparent_repo: impl Into<Option<&'a ApparentRepoName>>,
        package: &PackagePath,
        target: &str,
    ) -> Result<Self, QueryError> {
        Self::in_typed_package(
            &PackageIdentifier::new(canonical_repo.clone(), package.clone()),
            target,
            apparent_repo.into().cloned().map(Arc::new),
        )
    }

    pub(crate) fn in_typed_package(
        package: &PackageIdentifier,
        target: &str,
        apparent_repo: Option<Arc<ApparentRepoName>>,
    ) -> Result<Self, QueryError> {
        let target = TargetName::parse(target).map_err(QueryError::evaluation)?;
        Self::from_package_target(package.clone(), target, apparent_repo)
    }

    fn from_package_target(
        package: PackageIdentifier,
        target: TargetName,
        apparent_repo: Option<Arc<ApparentRepoName>>,
    ) -> Result<Self, QueryError> {
        let canonical = CanonicalLabel::from_package_target(package, target)
            .map_err(QueryError::evaluation)?;
        let mut label = Self::from_canonical(canonical);
        if !label.is_root_repository() && let Some(apparent_repo) = apparent_repo {
            label.repository = QueryRepository::Apparent(apparent_repo);
        }
        Ok(label)
    }

    pub(crate) fn owner_identity(&self) -> Result<QueryPackageIdentity, QueryError> {
        self.owner_ref().map(QueryPackageRef::identity)
    }

    pub(crate) fn owner_ref(&self) -> Result<QueryPackageRef<'_>, QueryError> {
        self.borrowed().owner_ref()
    }

    pub(crate) fn borrowed(&self) -> QueryLabelRef<'_> {
        let repository = match &self.repository {
            QueryRepository::Unrouted => QueryRepositoryRef::Unrouted,
            QueryRepository::Apparent(name) => QueryRepositoryRef::Apparent(name),
            QueryRepository::Canonical => QueryRepositoryRef::Canonical,
        };
        QueryLabelRef {
            canonical: &self.canonical,
            repository,
        }
    }

    pub(crate) fn in_owner_package(
        owner: &QueryPackageIdentity,
        target: &str,
    ) -> Result<Self, QueryError> {
        Self::in_typed_package(
            &owner.canonical_package(),
            target,
            owner.apparent_repo().cloned().map(Arc::new),
        )
    }

    pub(crate) fn from_canonical_in_owner(
        label: &CanonicalLabel,
        owner: &QueryPackageIdentity,
    ) -> Result<Self, QueryError> {
        let owner_package = owner.canonical_package();
        if label.package() != &owner_package {
            return Err(QueryError::evaluation(format!(
                "query label package '{}' does not match consuming owner '{}'",
                label.package(),
                owner_package
            )));
        }
        Self::from_package_target(
            owner_package,
            label.target().clone(),
            owner.apparent_repo().cloned().map(Arc::new),
        )
    }

    pub(crate) fn shares_external_repository(&self, other: &Self) -> bool {
        let repository = self.canonical.package().repo();
        !repository.is_root() && repository == other.canonical.package().repo()
    }

    pub(crate) fn crosses_external_package(&self, other: &Self) -> bool {
        self.shares_external_repository(other)
            && self.canonical.package() != other.canonical.package()
    }

    pub fn package(&self) -> &str {
        self.canonical.package().package().as_str()
    }

    pub fn target(&self) -> &str {
        self.canonical.target().as_str()
    }

    pub fn is_root_repository(&self) -> bool {
        self.canonical.package().repo().is_root()
    }

    pub(crate) fn receipt_routing(&self) -> (&CanonicalLabel, u32, Option<&str>) {
        self.borrowed().receipt_routing()
    }

    pub(crate) fn output_label(&self) -> CompactString {
        Self::output_label_for(&self.canonical, self.apparent_repo())
    }

    fn apparent_repo(&self) -> Option<&ApparentRepoName> {
        match &self.repository {
            QueryRepository::Apparent(repo) => Some(repo),
            QueryRepository::Canonical | QueryRepository::Unrouted => None,
        }
    }

    pub(crate) fn output_attribute_label(&self, label: &CanonicalLabel) -> CompactString {
        let same_owner_repo = label.package().repo() == self.canonical.package().repo();
        Self::output_label_for(
            label,
            same_owner_repo.then(|| self.apparent_repo()).flatten(),
        )
    }

    fn output_label_for(
        label: &CanonicalLabel,
        apparent_repo: Option<&ApparentRepoName>,
    ) -> CompactString {
        match apparent_repo {
            Some(repo) => CompactString::new(format!(
                "@{}//{}:{}",
                repo.as_str(),
                label.package().package(),
                label.target()
            )),
            None if label.package().repo().is_root() => CompactString::new(format!(
                "//{}:{}",
                label.package().package(),
                label.target()
            )),
            None => CompactString::new(label.to_string()),
        }
    }
}

impl fmt::Display for QueryLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.borrowed(), f)
    }
}

impl fmt::Display for QueryLabelRef<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_root_repository() {
            write!(f, "//{}:{}", self.package(), self.target())
        } else {
            write!(f, "{}:{}", self.canonical.package(), self.target())
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub enum QueryNodeKind {
    BuildFile,
    SourceFile,
    GeneratedFile,
    PackageGroup,
    Rule(CompactString),
    /// An alias rule whose `actual` cannot be traversed by this graph. The
    /// typed payload prevents edge consumers from treating an empty edge list
    /// as a dependency-free alias.
    DeferredAlias(QueryDeferredAliasActual),
}

impl QueryNodeKind {
    pub fn is_rule(&self) -> bool {
        matches!(self, Self::Rule(_) | Self::DeferredAlias(_))
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub enum QueryDeferredAliasActual {
    NonVisible(Arc<ResolvedOptionLabel>),
}

impl QueryDeferredAliasActual {
    pub(crate) fn error(&self, alias: &QueryLabel) -> QueryError {
        match self {
            Self::NonVisible(actual) => QueryError::evaluation(format!(
                "in 'actual' of alias {}: repository in {} is not visible",
                alias, actual
            )),
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct QueryNode {
    pub label: QueryLabel,
    pub kind: QueryNodeKind,
    /// Loading-time rule capability retained for ordinary-query filters. This
    /// is `None` for source, BUILD, and generated-file nodes.
    pub rule_capability: Option<RuleCapability>,
    pub test_metadata: Option<TestMetadata>,
    pub build_file: Arc<str>,
    pub effective_visibility: RuleVisibility,
    pub visibility_source: VisibilitySource,
    pub package_group_contents: Option<Arc<PackageGroupContents>>,
    pub edges: Arc<[QueryEdge]>,
    pub attributes: Arc<[QueryAttribute]>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, Allocative, Dupe)]
pub enum QueryEdgeKind {
    GeneratingRule,
    VisibilityNodep,
    /// A native NONDEP_REFERENCE attribute, distinct from its late-bound edge.
    Nodep,
    Ordinary,
    Implicit,
    /// A select key retained independently of branch attribute dependencies.
    SelectorCondition,
    /// Default rule-class toolchain requirement, distinct from attributes.
    RuleToolchain,
    PackageGroupInclude,
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct QueryEdge {
    pub kind: QueryEdgeKind,
    pub target: QueryLabel,
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct QueryAttribute {
    pub name: CompactString,
    pub labels: Arc<[QueryLabel]>,
    pub explicit: bool,
    /// Loading-owned typed value used by request-time attribute matching.
    pub value: Option<AttributeQueryValue>,
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct UnconfiguredPackageGraph {
    pub package: CompactString,
    pub nodes: SmallMap<QueryLabel, QueryNode>,
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct UnconfiguredPackageGraphKey {
    pub workspace: PathBuf,
    pub package: PathBuf,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, Allocative)]
pub(crate) enum QueryGraphProjection {
    Full,
    Dependencies,
}

impl QueryGraphProjection {
    fn retains_attributes(self) -> bool {
        self == Self::Full
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub(crate) struct DependencyPackageGraphKey(pub(crate) UnconfiguredPackageGraphKey);

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub(crate) struct RootUnconfiguredPackageGraphKey {
    workspace: NormalizedAbsolutePath,
    package: PackagePath,
    projection: QueryGraphProjection,
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub(crate) struct ExternalQueryRoute {
    apparent_repo: Option<ApparentRepoName>,
    source: HostRepositorySourceRoute,
}

impl ExternalQueryRoute {
    pub(crate) fn apparent(route: &HostRootRepositoryLoadRoute) -> Self {
        Self {
            apparent_repo: Some(route.apparent_repo().clone()),
            source: route.source().clone(),
        }
    }

    pub(crate) fn canonical(route: &HostCanonicalRepositoryLoadRoute) -> Self {
        Self {
            apparent_repo: None,
            source: HostRepositorySourceRoute::canonical(route.input().clone()),
        }
    }

    pub(crate) fn source(&self) -> &HostRepositorySourceRoute {
        &self.source
    }

    pub(crate) fn memo_name_bytes(&self) -> usize {
        self.apparent_repo
            .as_ref()
            .map_or(0, ApparentRepoName::retained_capacity_bytes)
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub(crate) struct ExternalUnconfiguredPackageGraphKey {
    route: ExternalQueryRoute,
    package: PackagePath,
    projection: QueryGraphProjection,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum QueryObservationMode {
    Legacy,
    Observed,
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub(crate) struct RootUnconfiguredPackageGraphObservationKey(RootUnconfiguredPackageGraphKey);

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub(crate) struct ExternalUnconfiguredPackageGraphObservationKey(
    ExternalUnconfiguredPackageGraphKey,
);

#[derive(Debug, Clone, Eq, PartialEq, Allocative, Dupe)]
pub(crate) struct ObservedUnconfiguredPackageGraph {
    result: GraphValue,
    observations: PathObservationEpoch,
}

impl ObservedUnconfiguredPackageGraph {
    pub(crate) fn result(&self) -> &GraphValue {
        &self.result
    }

    pub(crate) fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

impl RootUnconfiguredPackageGraphKey {
    pub(crate) fn new(
        workspace: NormalizedAbsolutePath,
        package: PackagePath,
        projection: QueryGraphProjection,
    ) -> Self {
        Self {
            workspace,
            package,
            projection,
        }
    }
}

impl RootUnconfiguredPackageGraphObservationKey {
    pub(crate) fn new(
        workspace: NormalizedAbsolutePath,
        package: PackagePath,
        projection: QueryGraphProjection,
    ) -> Self {
        Self(RootUnconfiguredPackageGraphKey::new(
            workspace, package, projection,
        ))
    }
}

impl ExternalUnconfiguredPackageGraphKey {
    pub(crate) fn new(
        route: ExternalQueryRoute,
        package: PackagePath,
        projection: QueryGraphProjection,
    ) -> Self {
        Self {
            route,
            package,
            projection,
        }
    }
}

impl ExternalUnconfiguredPackageGraphObservationKey {
    pub(crate) fn new(
        route: ExternalQueryRoute,
        package: PackagePath,
        projection: QueryGraphProjection,
    ) -> Self {
        Self(ExternalUnconfiguredPackageGraphKey::new(
            route, package, projection,
        ))
    }
}

impl fmt::Display for RootUnconfiguredPackageGraphKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "root-unconfigured-package-graph://{}",
            self.package.as_str()
        )
    }
}

impl fmt::Display for ExternalUnconfiguredPackageGraphKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "external-unconfigured-package-graph:{}//{}",
            self.route.source().canonical_repo(),
            self.package
        )
    }
}

impl fmt::Display for RootUnconfiguredPackageGraphObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

impl fmt::Display for ExternalUnconfiguredPackageGraphObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

impl fmt::Display for UnconfiguredPackageGraphKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unconfigured-package-graph:{}", self.package.display())
    }
}

impl fmt::Display for DependencyPackageGraphKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "dependency-{}", self.0)
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct SubtreePackageSet {
    pub packages: Arc<[CompactString]>,
}

#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
pub struct SubtreePackageSetKey {
    pub workspace: PathBuf,
    pub prefix: PathBuf,
}

impl fmt::Display for SubtreePackageSetKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "subtree-package-set:{}:{}",
            self.workspace.display(),
            self.prefix.display()
        )
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative, Dupe)]
pub struct QueryError {
    pub message: Arc<str>,
    pub exit_code: i32,
    kind: QueryErrorKind,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative, Dupe)]
enum QueryErrorKind {
    Syntax,
    Evaluation,
    TargetMissing,
    PackageLoading,
    HostBzlLoadCycle,
    UnsupportedFeature,
    PreparationRestart,
    ObservationRestart,
}

impl QueryError {
    pub fn syntax(message: impl Into<String>) -> Self {
        Self {
            message: Arc::from(message.into()),
            exit_code: 2,
            kind: QueryErrorKind::Syntax,
        }
    }

    pub fn evaluation(message: impl Into<String>) -> Self {
        Self {
            message: Arc::from(message.into()),
            exit_code: 7,
            kind: QueryErrorKind::Evaluation,
        }
    }

    pub fn package_loading(message: impl Into<String>) -> Self {
        Self {
            message: Arc::from(message.into()),
            exit_code: 7,
            kind: QueryErrorKind::PackageLoading,
        }
    }

    fn root_package_loading(error: &RootPackageLoadError, mode: QueryObservationMode) -> Self {
        let mut query_error = Self::package_loading(error.to_string());
        if mode == QueryObservationMode::Observed && error.is_host_bzl_load_cycle() {
            query_error.kind = QueryErrorKind::HostBzlLoadCycle;
        }
        query_error
    }

    #[doc(hidden)]
    pub fn is_host_bzl_load_cycle(&self) -> bool {
        matches!(self.kind, QueryErrorKind::HostBzlLoadCycle)
    }

    pub(crate) fn unsupported_feature(message: impl Into<String>) -> Self {
        Self {
            message: Arc::from(message.into()),
            exit_code: 7,
            kind: QueryErrorKind::UnsupportedFeature,
        }
    }

    pub(crate) fn target_missing(message: impl Into<String>) -> Self {
        Self {
            message: Arc::from(message.into()),
            exit_code: 7,
            kind: QueryErrorKind::TargetMissing,
        }
    }

    pub fn needs_evaluation_context(&self) -> bool {
        matches!(
            self.kind,
            QueryErrorKind::PackageLoading | QueryErrorKind::HostBzlLoadCycle
        )
    }

    /// True only for failures raised while evaluating an already prepared
    /// query expression, rather than syntax or loading/preparation failures.
    pub fn is_evaluation_failure(&self) -> bool {
        matches!(self.kind, QueryErrorKind::Evaluation)
    }

    pub fn error_kind(&self) -> &'static str {
        match self.kind {
            QueryErrorKind::UnsupportedFeature => "unsupported_feature",
            _ => "query_error",
        }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        if self.is_internal_restart() || matches!(self.kind, QueryErrorKind::UnsupportedFeature) {
            return self;
        }
        self.message = Arc::from(message.into());
        self
    }

    pub(crate) fn preparation_restart() -> Self {
        Self {
            message: Arc::from(""),
            exit_code: i32::MIN,
            kind: QueryErrorKind::PreparationRestart,
        }
    }

    pub(crate) fn is_preparation_restart(&self) -> bool {
        matches!(self.kind, QueryErrorKind::PreparationRestart)
    }

    pub(crate) fn observation_restart() -> Self {
        Self {
            message: Arc::from(""),
            exit_code: i32::MIN,
            kind: QueryErrorKind::ObservationRestart,
        }
    }

    pub(crate) fn is_observation_restart(&self) -> bool {
        matches!(self.kind, QueryErrorKind::ObservationRestart)
    }

    fn is_internal_restart(&self) -> bool {
        self.is_preparation_restart() || self.is_observation_restart()
    }
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for QueryError {}

type GraphValue = Arc<Result<Arc<UnconfiguredPackageGraph>, QueryError>>;
type RootGraphValue = LoadingPreparationOutcome<GraphValue>;
type PackageSetValue = Arc<Result<SubtreePackageSet, QueryError>>;
type ObservedGraphValue =
    LoadingPreparationOutcome<Result<ObservedUnconfiguredPackageGraph, ObservedPathFrontierError>>;

fn project_legacy_graph(value: ObservedGraphValue) -> RootGraphValue {
    match value {
        LoadingPreparationOutcome::Need(need) => LoadingPreparationOutcome::Need(need),
        LoadingPreparationOutcome::Complete(Ok(value)) => {
            LoadingPreparationOutcome::Complete(value.result)
        }
        LoadingPreparationOutcome::Complete(Err(error)) => {
            panic!("legacy query graph produced observed outer error: {error}")
        }
    }
}

#[async_trait]
impl Key for UnconfiguredPackageGraphKey {
    type Value = GraphValue;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        Arc::new(
            compute_package_graph(
                ctx,
                &self.workspace,
                &self.package,
                QueryGraphProjection::Full,
            )
                .await
                .map(Arc::new),
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

#[async_trait]
impl Key for DependencyPackageGraphKey {
    type Value = GraphValue;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        Arc::new(
            compute_package_graph(
                ctx,
                &self.0.workspace,
                &self.0.package,
                QueryGraphProjection::Dependencies,
            )
            .await
            .map(Arc::new),
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        UnconfiguredPackageGraphKey::equality(x, y)
    }

    fn validity(value: &Self::Value) -> bool {
        UnconfiguredPackageGraphKey::validity(value)
    }
}

#[async_trait]
impl Key for RootUnconfiguredPackageGraphKey {
    type Value = RootGraphValue;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        project_legacy_graph(
            compute_root_unconfigured_package_graph(self, ctx, QueryObservationMode::Legacy).await,
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

#[async_trait]
impl Key for RootUnconfiguredPackageGraphObservationKey {
    type Value = ObservedGraphValue;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        compute_root_unconfigured_package_graph(&self.0, ctx, QueryObservationMode::Observed).await
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

async fn compute_root_unconfigured_package_graph(
    key: &RootUnconfiguredPackageGraphKey,
    ctx: &mut DiceComputations<'_>,
    mode: QueryObservationMode,
) -> ObservedGraphValue {
    let (loaded, observations) = match mode {
        QueryObservationMode::Legacy => match ctx
            .compute(&RootPackageLoadKey::new(
                key.workspace.clone(),
                key.package.clone(),
            ))
            .await
            .expect("root package loading DICE invariant")
        {
            LoadingPreparationOutcome::Need(need) => {
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(loaded) => (loaded, PathObservationEpoch::empty()),
        },
        QueryObservationMode::Observed => match ctx
            .compute(&RootPackageLoadObservationKey::new(
                key.workspace.clone(),
                key.package.clone(),
            ))
            .await
            .expect("observed root package loading DICE invariant")
        {
            LoadingPreparationOutcome::Need(need) => {
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(loaded)) => {
                (loaded.result().dupe(), loaded.observations().dupe())
            }
        },
    };
    let result = Arc::new(
        loaded
            .as_ref()
            .as_ref()
            .map_err(|error| QueryError::root_package_loading(error, mode))
            .and_then(|loaded| {
                project_package_graph_from_loaded(
                    key.workspace.as_path(),
                    Path::new(key.package.as_str()),
                    loaded,
                    key.projection,
                )
                .map(Arc::new)
            }),
    );
    LoadingPreparationOutcome::Complete(Ok(ObservedUnconfiguredPackageGraph {
        result,
        observations,
    }))
}

#[async_trait]
impl Key for ExternalUnconfiguredPackageGraphKey {
    type Value = RootGraphValue;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        project_legacy_graph(
            compute_external_unconfigured_package_graph(self, ctx, QueryObservationMode::Legacy)
                .await,
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

impl Key for ExternalUnconfiguredPackageGraphObservationKey {
    type Value = ObservedGraphValue;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let key = &self.0;
        let load = RepositoryPackageLoadObservationKey::for_unconfigured_query(
            key.route.source().clone(),
            key.package.clone(),
        );
        // The projector type is part of the optional retained graph identity.
        let apparent = key.route.apparent_repo.as_ref();
        let graph = match key.projection {
            QueryGraphProjection::Full => load
                .project_query_graph::<ExternalQueryGraphProjector<true>>(ctx, apparent)
                .await?,
            QueryGraphProjection::Dependencies => load
                .project_query_graph::<ExternalQueryGraphProjector<false>>(ctx, apparent)
                .await?,
        };
        if let Some(projection) = graph {
            return Ok(projection.map(|result| {
                result.map(|(result, observations)| ObservedUnconfiguredPackageGraph {
                    result: Arc::new(result),
                    observations,
                })
            }));
        }
        Ok(
            compute_external_unconfigured_package_graph(key, ctx, QueryObservationMode::Observed)
                .await,
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

async fn compute_external_unconfigured_package_graph(
    key: &ExternalUnconfiguredPackageGraphKey,
    ctx: &mut DiceComputations<'_>,
    mode: QueryObservationMode,
) -> ObservedGraphValue {
    let (loaded, observations) = match mode {
        QueryObservationMode::Legacy => match ctx
            .compute(&RepositoryPackageLoadKey::for_unconfigured_query(
                key.route.source().clone(),
                key.package.clone(),
            ))
            .await
            .expect("external package loading DICE invariant")
        {
            LoadingPreparationOutcome::Need(need) => {
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(loaded) => (loaded, PathObservationEpoch::empty()),
        },
        QueryObservationMode::Observed => match ctx
            .compute(
                &RepositoryPackageLoadObservationKey::for_unconfigured_query(
                    key.route.source().clone(),
                    key.package.clone(),
                ),
            )
            .await
            .expect("observed external package loading DICE invariant")
        {
            LoadingPreparationOutcome::Need(need) => {
                return LoadingPreparationOutcome::Need(need);
            }
            LoadingPreparationOutcome::Complete(Err(error)) => {
                return LoadingPreparationOutcome::Complete(Err(error));
            }
            LoadingPreparationOutcome::Complete(Ok(loaded)) => {
                (loaded.result().dupe(), loaded.observations().dupe())
            }
        },
    };
    let result = Arc::new(project_external_package_graph(
        key.route.source().canonical_repo(),
        key.route.apparent_repo.as_ref(),
        &key.package,
        loaded.as_ref().as_ref(),
        key.projection,
    ));
    LoadingPreparationOutcome::Complete(Ok(ObservedUnconfiguredPackageGraph {
        result,
        observations,
    }))
}

struct ExternalQueryGraphProjector<const RETAIN_ATTRIBUTES: bool>;

impl<const RETAIN_ATTRIBUTES: bool> RepositoryQueryGraphProjector
    for ExternalQueryGraphProjector<RETAIN_ATTRIBUTES>
{
    type Graph = UnconfiguredPackageGraph;
    type Error = QueryError;

    fn project(
        canonical_repo: &CanonicalRepoName,
        apparent: Option<&ApparentRepoName>,
        package: &PackagePath,
        loaded: Result<&LoadedPackage, &slug_loading_v2::RepositoryPackageLoadError>,
    ) -> Result<Arc<UnconfiguredPackageGraph>, QueryError> {
        let projection = if RETAIN_ATTRIBUTES {
            QueryGraphProjection::Full
        } else {
            QueryGraphProjection::Dependencies
        };
        project_external_package_graph(canonical_repo, apparent, package, loaded, projection)
    }
}

fn project_external_package_graph(
    canonical_repo: &CanonicalRepoName,
    apparent: Option<&ApparentRepoName>,
    package: &PackagePath,
    loaded: Result<&LoadedPackage, &slug_loading_v2::RepositoryPackageLoadError>,
    projection: QueryGraphProjection,
) -> Result<Arc<UnconfiguredPackageGraph>, QueryError> {
    let loaded = loaded.map_err(|error| {
        if error.is_unsupported_feature() {
            QueryError::unsupported_feature(error.to_string())
        } else {
            QueryError::package_loading(error.to_string())
        }
    })?;
    project_external_package_graph_from_targets(
        canonical_repo,
        apparent,
        package,
        &loaded.build_file,
        &loaded.default_visibility,
        &loaded.targets,
        Some(&loaded.native_attributes),
        projection,
    )
    .map(Arc::new)
}

async fn compute_package_graph(
    ctx: &mut DiceComputations<'_>,
    workspace: &Path,
    package: &Path,
    projection: QueryGraphProjection,
) -> Result<UnconfiguredPackageGraph, QueryError> {
    let package_dir = workspace.join(package);
    let loaded = ctx
        .compute(&PackageLoadKey {
            workspace: workspace.to_path_buf(),
            package: package_dir,
        })
        .await
        .map_err(|error| QueryError::package_loading(error.to_string()))?;
    let loaded = loaded
        .as_ref()
        .as_ref()
        .map_err(|error| QueryError::package_loading(error.to_string()))?;
    project_package_graph_from_loaded(workspace, package, loaded, projection)
}

#[cfg(test)]
fn package_graph_from_loaded(
    workspace: &Path,
    package: &Path,
    loaded: &PackageEvaluation,
) -> Result<UnconfiguredPackageGraph, QueryError> {
    project_package_graph_from_loaded(workspace, package, loaded, QueryGraphProjection::Full)
}

fn project_package_graph_from_loaded(
    workspace: &Path,
    package: &Path,
    loaded: &PackageEvaluation,
    projection: QueryGraphProjection,
) -> Result<UnconfiguredPackageGraph, QueryError> {
    let package_name = path_to_package(package)?;
    let package_owner = PackageIdentifier::new(
        CanonicalRepoName::root(),
        PackagePath::parse(package_name.as_str()).map_err(QueryError::evaluation)?,
    );
    let build_basename = loaded
        .build_file
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| QueryError::evaluation("loaded BUILD file has no UTF-8 basename"))?;
    let build_file = loaded
        .build_file
        .strip_prefix(workspace)
        .unwrap_or(&loaded.build_file)
        .to_string_lossy();
    let build_file: Arc<str> = Arc::from(build_file.as_ref());
    let mut nodes = SmallMap::with_capacity(loaded.targets.len() + 1);
    let empty_attributes: Arc<[QueryAttribute]> = Arc::from([]);

    for (target_index, target) in loaded.targets.iter().enumerate() {
        let native_attributes = loaded.native_attributes_at(target_index);
        // Borrow once from the loading target and retain an owned compact
        // projection in the immutable package graph. Query-time filters must
        // not classify targets or clone rule-class names repeatedly.
        let rule_capability = target.rule_capability().cloned();
        let test_metadata = target.test_metadata();
        let label = match &target.kind {
            PackageTargetKind::GeneratedFile { label, .. } => {
                QueryLabel::from_canonical(label.clone())
            }
            _ => QueryLabel::in_typed_package(&package_owner, &target.name, None)?,
        };
        let effective_visibility = effective_visibility(loaded, target)?;
        let visibility_source = target.visibility.clone();
        let package_group_contents = match &target.kind {
            PackageTargetKind::PackageGroup { contents, .. } => Some(contents.clone()),
            _ => None,
        };
        let visibility_edges = effective_visibility
            .dependency_labels()
            .iter()
            .cloned()
            .map(|label| QueryEdge {
                kind: QueryEdgeKind::VisibilityNodep,
                target: QueryLabel::from_canonical(label),
            })
            .collect::<Vec<_>>();
        let (kind, edges, mut attributes) = match &target.kind {
            PackageTargetKind::ExportedFile if target.name == build_basename => {
                (QueryNodeKind::BuildFile, visibility_edges, Vec::new())
            }
            PackageTargetKind::ExportedFile => {
                (QueryNodeKind::SourceFile, visibility_edges, Vec::new())
            }
            PackageTargetKind::Filegroup {
                srcs,
                srcs_explicit,
            } => {
                let labels = srcs
                    .iter()
                    .cloned()
                    .map(QueryLabel::from_canonical)
                    .collect::<Vec<_>>();
                let mut seen = SmallSet::new();
                let ordinary = labels
                    .iter()
                    .filter(|label| seen.insert((*label).dupe()))
                    .map(QueryLabel::dupe)
                    .collect::<Vec<_>>();
                let attributes = vec![QueryAttribute {
                    name: CompactString::new("srcs"),
                    labels: labels.into(),
                    explicit: *srcs_explicit,
                    value: None,
                }];
                let mut edges = visibility_edges;
                edges.extend(ordinary.into_iter().map(|target| QueryEdge {
                    kind: QueryEdgeKind::Ordinary,
                    target,
                }));
                edges.extend(filegroup_selector_condition_edges(native_attributes, None)?);
                (
                    QueryNodeKind::Rule(CompactString::new("filegroup rule")),
                    edges,
                    attributes,
                )
            }
            PackageTargetKind::LabelFlag(flag) => {
                let default = QueryLabel::from_canonical(flag.default().clone());
                let mut edges = visibility_edges;
                edges.extend(label_flag_edges(default));
                (
                    QueryNodeKind::Rule("label_flag rule".into()),
                    edges,
                    Vec::new(),
                )
            }
            PackageTargetKind::Alias { actual } => match actual {
                AliasActual::NonVisible(actual) => (
                    QueryNodeKind::DeferredAlias(QueryDeferredAliasActual::NonVisible(
                        actual.clone(),
                    )),
                    visibility_edges,
                    Vec::new(),
                ),
                AliasActual::Visible(actual) => {
                    let mut actual_labels = Vec::new();
                    actual.labels(&mut actual_labels);
                    let actual_labels = actual_labels
                        .into_iter()
                        .map(QueryLabel::from_canonical)
                        .collect::<Vec<_>>();
                    let condition_labels = actual
                        .selector_key_labels()
                        .into_iter()
                        .map(QueryLabel::from_canonical)
                        .collect::<Vec<_>>();
                    let mut edges = visibility_edges;
                    edges.extend(actual_labels.iter().cloned().map(|target| QueryEdge {
                        kind: QueryEdgeKind::Ordinary,
                        target,
                    }));
                    edges.extend(condition_labels.iter().cloned().map(|target| QueryEdge {
                        kind: QueryEdgeKind::Implicit,
                        target,
                    }));
                    (
                        QueryNodeKind::Rule(CompactString::new("alias rule")),
                        edges,
                        vec![
                            QueryAttribute {
                                name: CompactString::new("actual"),
                                labels: actual_labels.into(),
                                explicit: true,
                                value: Some(AttributeQueryValue {
                                    kind: AttributeKind::Label,
                                    provenance: AttributeProvenance::Explicit,
                                    value: actual.clone(),
                                }),
                            },
                            QueryAttribute {
                                name: CompactString::new("$config_dependencies"),
                                labels: condition_labels.into(),
                                explicit: false,
                                value: None,
                            },
                        ],
                    )
                }
            },
            PackageTargetKind::ConfigSetting { declaration } => {
                let mut seen = SmallSet::new();
                let ordinary = declaration
                    .semantic_references()
                    .into_iter()
                    .map(QueryLabel::from_canonical)
                    .filter(|label| seen.insert(label.dupe()))
                    .map(|target| QueryEdge {
                        kind: QueryEdgeKind::Ordinary,
                        target,
                    });
                let mut edges = visibility_edges;
                edges.extend(ordinary);
                (
                    QueryNodeKind::Rule(CompactString::new("config_setting rule")),
                    edges,
                    Vec::new(),
                )
            }
            PackageTargetKind::NativeToolchain(NativeToolchainTarget::ConstraintValue {
                constraint_setting,
            }) => {
                let mut edges = visibility_edges;
                edges.push(resolved_dependency_edge(
                    constraint_setting,
                    None,
                    QueryEdgeKind::Ordinary,
                ));
                (
                    QueryNodeKind::Rule(CompactString::new("constraint_value rule")),
                    edges,
                    Vec::new(),
                )
            }
            PackageTargetKind::NativeToolchain(native) => (
                QueryNodeKind::Rule(CompactString::new(format!("{} rule", native.rule_class()))),
                visibility_edges,
                Vec::new(),
            ),
            PackageTargetKind::JavaPluginsFlagAlias => (
                QueryNodeKind::Rule("java_plugins_flag_alias rule".into()),
                visibility_edges,
                Vec::new(),
            ),
            PackageTargetKind::Genrule(_) => {
                return Err(QueryError::unsupported_feature(
                    "native genrule query projection is unsupported",
                ));
            }
            PackageTargetKind::TestSuite { membership, .. } => {
                let tests = membership
                    .tests()
                    .iter()
                    .cloned()
                    .map(QueryLabel::from_canonical)
                    .collect::<Vec<_>>();
                let implicit_tests = membership
                    .implicit_tests()
                    .iter()
                    .cloned()
                    .map(QueryLabel::from_canonical)
                    .collect::<Vec<_>>();
                let mut seen = SmallSet::new();
                let ordinary = tests
                    .iter()
                    .chain(implicit_tests.iter())
                    .filter(|label| seen.insert((*label).dupe()))
                    .map(QueryLabel::dupe)
                    .collect::<Vec<_>>();
                let mut edges = visibility_edges;
                edges.extend(ordinary.into_iter().map(|target| QueryEdge {
                    kind: QueryEdgeKind::Ordinary,
                    target,
                }));
                (
                    QueryNodeKind::Rule(CompactString::new("test_suite rule")),
                    edges,
                    vec![
                        QueryAttribute {
                            name: CompactString::new("tests"),
                            labels: tests.into(),
                            explicit: membership.tests_explicit(),
                            value: None,
                        },
                        QueryAttribute {
                            name: CompactString::new("$implicit_tests"),
                            labels: implicit_tests.into(),
                            explicit: true,
                            value: None,
                        },
                    ],
                )
            }
            PackageTargetKind::StarlarkRule(implementation) => {
                let mut attributes = project_attributes(
                    implementation,
                    raw_visibility(&target.visibility),
                    None,
                    projection,
                )?;
                let mut edges = visibility_edges;
                append_starlark_dependency_edges(&mut edges, implementation, &attributes);
                edges.extend(starlark_nodep_edges(&attributes));
                let hidden = project_literal_hidden_attributes(implementation, None, projection)?;
                edges.extend(hidden_dependency_edges(&hidden));
                edges.extend(
                    implementation
                        .required_toolchains()
                        .iter()
                        .map(|requirement| rule_toolchain_edge(requirement.label(), None)),
                );
                attributes.extend(hidden);
                (
                    QueryNodeKind::Rule(CompactString::new("rule")),
                    edges,
                    attributes,
                )
            }
            PackageTargetKind::GeneratedFile {
                generating_rule, ..
            } => {
                let mut edges = vec![QueryEdge {
                    kind: QueryEdgeKind::GeneratingRule,
                    target: QueryLabel::in_typed_package(&package_owner, generating_rule, None)?,
                }];
                edges.extend(visibility_edges);
                (QueryNodeKind::GeneratedFile, edges, Vec::new())
            }
            PackageTargetKind::PackageGroup { includes, .. } => (
                QueryNodeKind::PackageGroup,
                includes
                    .iter()
                    .cloned()
                    .map(|label| QueryEdge {
                        kind: QueryEdgeKind::PackageGroupInclude,
                        target: QueryLabel::from_canonical(label),
                    })
                    .collect(),
                Vec::new(),
            ),
        };
        if matches!(kind, QueryNodeKind::DeferredAlias(_)) {
            attributes.push(project_visibility_attribute(target));
        } else if let Some(native_attributes) = native_attributes {
            attributes = project_native_attributes(
                native_attributes,
                target.raw_visibility_labels(),
                None,
                None,
            )?
            .to_vec();
        } else if kind.is_rule() && !matches!(target.kind, PackageTargetKind::StarlarkRule(_)) {
            attributes.push(project_visibility_attribute(target));
        }
        if target.name == build_basename && !matches!(kind, QueryNodeKind::BuildFile) {
            return Err(QueryError::evaluation(format!(
                "target '{}' collides with active BUILD file",
                label
            )));
        }
        nodes.insert(
            label.dupe(),
            QueryNode {
                label,
                kind,
                rule_capability,
                test_metadata,
                build_file: build_file.clone(),
                effective_visibility,
                visibility_source,
                package_group_contents,
                edges: edges.into(),
                attributes: if projection.retains_attributes() {
                    attributes.into()
                } else {
                    empty_attributes.dupe()
                },
            },
        );
    }

    let shared_default_edges = std::cell::OnceCell::new();
    let default_edges = || {
        shared_default_edges
            .get_or_init(|| visibility_query_edges(&loaded.default_visibility))
            .dupe()
    };
    let build_label = QueryLabel::in_typed_package(&package_owner, build_basename, None)?;
    if nodes.get(&build_label).is_none() {
        nodes.insert(
            build_label.dupe(),
            QueryNode {
                label: build_label,
                kind: QueryNodeKind::BuildFile,
                rule_capability: None,
                test_metadata: None,
                build_file: build_file.clone(),
                effective_visibility: loaded.default_visibility.clone(),
                visibility_source: VisibilitySource::PackageDefault,
                package_group_contents: None,
                edges: default_edges(),
                attributes: empty_attributes.dupe(),
            },
        );
    }

    // Attribute-created source nodes, including missing same-package select
    // conditions, belong to the package containing the attribute. Cross-package
    // labels remain edges: traversal loads their destination package graph.
    let referenced_sources = nodes
        .values()
        .flat_map(|node| node.edges.iter())
        .filter(|edge| {
            matches!(
                edge.kind,
                QueryEdgeKind::Ordinary
                    | QueryEdgeKind::Implicit
                    | QueryEdgeKind::SelectorCondition
            )
        })
        .map(|edge| &edge.target)
        .filter(|label| label.is_root_repository() && label.package() == package_name)
        .filter(|label| nodes.get(*label).is_none())
        .map(QueryLabel::dupe)
        .collect::<SmallSet<_>>();
    for label in referenced_sources {
        if nodes.get(&label).is_none() {
            nodes.insert(
                label.dupe(),
                QueryNode {
                    label,
                    kind: QueryNodeKind::SourceFile,
                    rule_capability: None,
                    test_metadata: None,
                    build_file: build_file.clone(),
                    effective_visibility: loaded.default_visibility.clone(),
                    visibility_source: VisibilitySource::PackageDefault,
                    package_group_contents: None,
                    edges: default_edges(),
                    attributes: empty_attributes.dupe(),
                },
            );
        }
    }

    Ok(UnconfiguredPackageGraph {
        package: package_name,
        nodes,
    })
}

#[cfg(test)]
fn external_package_graph_from_targets<'a>(
    canonical_repo: &CanonicalRepoName,
    apparent_repo: impl Into<Option<&'a ApparentRepoName>>,
    package: &PackagePath,
    build_path: &Path,
    default_visibility: &RuleVisibility,
    targets: &[slug_loading_v2::PackageTarget],
    native_attributes: Option<&[slug_loading_v2::NativeTargetAttributes]>,
) -> Result<UnconfiguredPackageGraph, QueryError> {
    project_external_package_graph_from_targets(
        canonical_repo,
        apparent_repo,
        package,
        build_path,
        default_visibility,
        targets,
        native_attributes,
        QueryGraphProjection::Full,
    )
}

fn project_external_package_graph_from_targets<'a>(
    canonical_repo: &CanonicalRepoName,
    apparent_repo: impl Into<Option<&'a ApparentRepoName>>,
    package: &PackagePath,
    build_path: &Path,
    default_visibility: &RuleVisibility,
    targets: &[slug_loading_v2::PackageTarget],
    native_attributes: Option<&[slug_loading_v2::NativeTargetAttributes]>,
    projection: QueryGraphProjection,
) -> Result<UnconfiguredPackageGraph, QueryError> {
    let apparent_repo = apparent_repo.into();
    let package_owner = PackageIdentifier::new(canonical_repo.clone(), package.clone());
    let apparent_owner = apparent_repo.cloned().map(Arc::new);
    let build_basename = build_path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            QueryError::evaluation("loaded external BUILD file has no UTF-8 basename")
        })?;
    let build_file: Arc<str> = Arc::from(build_path.to_string_lossy().as_ref());
    let empty_edges: Arc<[QueryEdge]> = Arc::from([]);
    let empty_attributes: Arc<[QueryAttribute]> = Arc::from([]);
    let mut nodes = SmallMap::with_capacity(targets.len() + 1);

    validate_external_starlark_rule(default_visibility, targets)?;
    // Validate native test-suite membership before the generic same-package
    // source synthesis below. A test_suite may name only another loaded native
    // test_suite in this external slice, so it never causes a source node to
    // appear or admits an unsupported `Other` member to `tests()`.
    validate_external_test_suite_memberships(canonical_repo, package, targets)?;
    // Package-group includes are the only retained external group traversal.
    // Validate them before generic source synthesis so an include can neither
    // discover a source nor take a permissive edge fallback.
    validate_external_package_group_includes(canonical_repo, package, targets)?;
    validate_external_restricted_visibility(canonical_repo, package, default_visibility, targets)?;

    let explicit_outputs = ExplicitStarlarkQueryOutputs::new(targets);
    for (target_index, target) in targets.iter().enumerate() {
        let generator = if matches!(&target.kind, PackageTargetKind::GeneratedFile { .. }) {
            Some(
                explicit_outputs
                    .as_ref()
                    .and_then(|outputs| outputs.producer(target, canonical_repo, package))
                    .ok_or_else(|| {
                        QueryError::evaluation(format!(
                            "external repository rule graph is deferred: {}//{}:{}",
                            canonical_repo, package, target.name
                        ))
                    })?,
            )
        } else {
            None
        };
        let native_attributes = native_attributes.and_then(|attributes| {
            let target_index = u32::try_from(target_index).ok()?;
            attributes
                .binary_search_by_key(&target_index, |entry| entry.target_index)
                .ok()
                .map(|index| &attributes[index].attributes)
        });
        let inherited_visibility =
            generator.map_or(&target.visibility, |producer| &producer.visibility);
        let target_effective_visibility = match inherited_visibility {
            VisibilitySource::Declared(visibility) => visibility.clone(),
            VisibilitySource::PackageDefault => default_visibility.clone(),
            VisibilitySource::AlwaysPublic => RuleVisibility::Public,
            VisibilitySource::GeneratingRule => {
                return Err(QueryError::evaluation(format!(
                    "target '{}' has invalid visibility provenance",
                    target.name
                )));
            }
        };
        let (effective_visibility, visibility_source) = match &target.kind {
            PackageTargetKind::PackageGroup { .. } => {
                (RuleVisibility::Public, VisibilitySource::AlwaysPublic)
            }
            PackageTargetKind::StarlarkRule(_) | PackageTargetKind::GeneratedFile { .. } => {
                // External Starlark Loading resolves relative and apparent labels
                // using its canonical package and repository mapping. Keep each
                // direct predicate's exact repository, including explicit @@//.
                (target_effective_visibility, target.visibility.clone())
            }
            _ => match &target.visibility {
                VisibilitySource::Declared(_) => {
                    let effective_visibility = target_effective_visibility
                        .in_repository_context(canonical_repo)
                        .map_err(|error| QueryError::evaluation(error.to_string()))?;
                    let visibility_source = VisibilitySource::Declared(effective_visibility.clone());
                    (effective_visibility, visibility_source)
                }
                // The host recorder resolved package defaults using the loaded
                // repository's mapping. Preserve explicit main and foreign
                // predicates instead of rebinding their canonical repositories.
                source => (target_effective_visibility, source.clone()),
            },
        };
        let label = match &target.kind {
            PackageTargetKind::GeneratedFile { label, .. } => {
                QueryLabel::from_canonical_for_external_owner(
                    label.clone(),
                    canonical_repo,
                    apparent_repo,
                )
            }
            _ => QueryLabel::in_typed_package(
                &package_owner,
                &target.name,
                apparent_owner.clone(),
            )?,
        };
        let rule_capability = target.rule_capability().cloned();
        let test_metadata = target.test_metadata();
        let (kind, edges, attributes) = match &target.kind {
            PackageTargetKind::ExportedFile if target.name == build_basename => (
                QueryNodeKind::BuildFile,
                empty_edges.dupe(),
                empty_attributes.dupe(),
            ),
            PackageTargetKind::ExportedFile => (
                QueryNodeKind::SourceFile,
                empty_edges.dupe(),
                empty_attributes.dupe(),
            ),
            PackageTargetKind::Filegroup {
                srcs,
                srcs_explicit,
            } => {
                let labels = srcs
                    .iter()
                    .map(|source| {
                        external_filegroup_source_label(canonical_repo, apparent_repo, source)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut seen = SmallSet::new();
                let ordinary = labels
                    .iter()
                    .filter(|label| seen.insert((*label).dupe()))
                    .map(QueryLabel::dupe)
                    .map(|target| QueryEdge {
                        kind: QueryEdgeKind::Ordinary,
                        target,
                    })
                    .collect::<Vec<_>>();
                let visibility_labels = effective_visibility
                    .dependency_labels()
                    .iter()
                    .map(|label| {
                        QueryLabel::in_external_package(
                            canonical_repo,
                            apparent_repo,
                            package,
                            label.target().as_str(),
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut edges = visibility_labels
                    .iter()
                    .cloned()
                    .map(|target| QueryEdge {
                        kind: QueryEdgeKind::VisibilityNodep,
                        target,
                    })
                    .collect::<Vec<_>>();
                edges.extend(ordinary);
                edges.extend(filegroup_selector_condition_edges(
                    native_attributes,
                    Some((canonical_repo, apparent_repo)),
                )?);
                let mut attributes = vec![QueryAttribute {
                    name: CompactString::new("srcs"),
                    labels: labels.into(),
                    explicit: *srcs_explicit,
                    value: None,
                }];
                if matches!(
                    &visibility_source,
                    VisibilitySource::Declared(RuleVisibility::Restricted(_))
                ) {
                    attributes.push(QueryAttribute {
                        name: CompactString::new("visibility"),
                        labels: raw_visibility(&visibility_source)
                            .iter()
                            .cloned()
                            .map(|label| {
                                QueryLabel::from_canonical_for_external_owner(
                                    label,
                                    canonical_repo,
                                    apparent_repo,
                                )
                            })
                            .collect::<Vec<_>>()
                            .into(),
                        explicit: true,
                        value: None,
                    });
                }
                (
                    QueryNodeKind::Rule(CompactString::new("filegroup rule")),
                    edges.into(),
                    attributes.into(),
                )
            }
            PackageTargetKind::LabelFlag(flag) => {
                let default = QueryLabel::from_canonical_for_external_owner(
                    flag.default().clone(),
                    canonical_repo,
                    apparent_repo,
                );
                let mut edges = visibility_query_edges(&effective_visibility).to_vec();
                edges.extend(label_flag_edges(default));
                (
                    QueryNodeKind::Rule("label_flag rule".into()),
                    edges.into(),
                    empty_attributes.dupe(),
                )
            }
            PackageTargetKind::Alias { actual } => match actual {
                AliasActual::NonVisible(actual) => (
                    QueryNodeKind::DeferredAlias(QueryDeferredAliasActual::NonVisible(
                        actual.clone(),
                    )),
                    empty_edges.dupe(),
                    empty_attributes.dupe(),
                ),
                AliasActual::Visible(actual) => {
                    let actual_value = actual
                        .rebind_provisional_root_labels(canonical_repo)
                        .map_err(QueryError::evaluation)?;
                    let mut actual_labels = Vec::new();
                    actual_value.labels(&mut actual_labels);
                    let selector_keys = actual_value.selector_key_labels();
                    let actual_labels = actual_labels
                        .iter()
                        .map(|actual| {
                            if matches!(&actual_value, CoercedAttributeValue::Label(_))
                                && actual.package().repo() != canonical_repo
                            {
                                Ok(QueryLabel::from_canonical(actual.clone()))
                            } else {
                                external_alias_actual_label(
                                    canonical_repo,
                                    apparent_repo,
                                    actual,
                                )
                            }
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    let condition_labels = selector_keys
                        .iter()
                        .map(|condition| {
                            external_alias_actual_label(canonical_repo, apparent_repo, condition)
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    (
                        QueryNodeKind::Rule(CompactString::new("alias rule")),
                        actual_labels
                            .iter()
                            .cloned()
                            .map(|target| QueryEdge {
                                kind: QueryEdgeKind::Ordinary,
                                target,
                            })
                            .chain(condition_labels.iter().cloned().map(|target| QueryEdge {
                                kind: QueryEdgeKind::SelectorCondition,
                                target,
                            }))
                            .collect::<Vec<_>>()
                            .into(),
                        vec![
                            QueryAttribute {
                                name: CompactString::new("actual"),
                                labels: actual_labels.into(),
                                explicit: true,
                                value: Some(AttributeQueryValue {
                                    kind: AttributeKind::Label,
                                    provenance: AttributeProvenance::Explicit,
                                    value: actual_value,
                                }),
                            },
                            QueryAttribute {
                                name: CompactString::new("$config_dependencies"),
                                labels: condition_labels.into(),
                                explicit: false,
                                value: None,
                            },
                        ]
                        .into(),
                    )
                }
            },
            PackageTargetKind::ConfigSetting { declaration } => {
                let mut seen = SmallSet::new();
                let edges = declaration
                    .semantic_references()
                    .into_iter()
                    // The repository package recorder has already resolved
                    // native config_setting label attributes in their owner.
                    .map(|label| {
                        resolved_dependency_label(label, Some((canonical_repo, apparent_repo)))
                    })
                    .filter(|label| seen.insert(label.dupe()))
                    .map(|target| QueryEdge {
                        kind: QueryEdgeKind::Ordinary,
                        target,
                    })
                    .collect::<Vec<_>>();
                (
                    QueryNodeKind::Rule(CompactString::new("config_setting rule")),
                    edges.into(),
                    empty_attributes.dupe(),
                )
            }
            PackageTargetKind::NativeToolchain(NativeToolchainTarget::ConstraintValue {
                constraint_setting,
            }) => (
                QueryNodeKind::Rule(CompactString::new("constraint_value rule")),
                Arc::from([resolved_dependency_edge(
                    constraint_setting,
                    Some((canonical_repo, apparent_repo)),
                    QueryEdgeKind::Ordinary,
                )]),
                empty_attributes.dupe(),
            ),
            PackageTargetKind::NativeToolchain(native) => (
                QueryNodeKind::Rule(CompactString::new(format!("{} rule", native.rule_class()))),
                empty_edges.dupe(),
                empty_attributes.dupe(),
            ),
            PackageTargetKind::JavaPluginsFlagAlias => (
                QueryNodeKind::Rule("java_plugins_flag_alias rule".into()),
                visibility_query_edges(&effective_visibility),
                empty_attributes.dupe(),
            ),
            PackageTargetKind::Genrule(_) => {
                return Err(QueryError::unsupported_feature(
                    "native genrule query projection is unsupported",
                ));
            }
            PackageTargetKind::TestSuite { membership, .. } => {
                let tests = membership
                    .tests()
                    .iter()
                    .map(|member| {
                        external_test_suite_member_label(
                            canonical_repo,
                            apparent_repo,
                            package,
                            member,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let implicit_tests = membership
                    .implicit_tests()
                    .iter()
                    .map(|member| {
                        external_test_suite_member_label(
                            canonical_repo,
                            apparent_repo,
                            package,
                            member,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let mut seen = SmallSet::new();
                let ordinary = tests
                    .iter()
                    .chain(implicit_tests.iter())
                    .filter(|label| seen.insert((*label).dupe()))
                    .map(QueryLabel::dupe)
                    .map(|target| QueryEdge {
                        kind: QueryEdgeKind::Ordinary,
                        target,
                    })
                    .collect::<Vec<_>>();
                (
                    QueryNodeKind::Rule(CompactString::new("test_suite rule")),
                    ordinary.into(),
                    vec![
                        QueryAttribute {
                            name: CompactString::new("tests"),
                            labels: tests.into(),
                            explicit: membership.tests_explicit(),
                            value: None,
                        },
                        QueryAttribute {
                            name: CompactString::new("$implicit_tests"),
                            labels: implicit_tests.into(),
                            explicit: true,
                            value: None,
                        },
                    ]
                    .into(),
                )
            }
            PackageTargetKind::PackageGroup { includes, .. } => {
                let includes = includes
                    .iter()
                    .map(|include| {
                        external_package_group_include_label(
                            canonical_repo,
                            apparent_repo,
                            package,
                            include,
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                (
                    QueryNodeKind::PackageGroup,
                    includes
                        .into_iter()
                        .map(|target| QueryEdge {
                            kind: QueryEdgeKind::PackageGroupInclude,
                            target,
                        })
                        .collect::<Vec<_>>()
                        .into(),
                    empty_attributes.dupe(),
                )
            }
            PackageTargetKind::GeneratedFile {
                generating_rule, ..
            } => {
                let mut edges = vec![QueryEdge {
                    kind: QueryEdgeKind::GeneratingRule,
                    target: QueryLabel::in_external_package(
                        canonical_repo,
                        apparent_repo,
                        package,
                        generating_rule,
                    )?,
                }];
                edges.extend(
                    visibility_query_edges(&effective_visibility)
                        .iter()
                        .cloned(),
                );
                (
                    QueryNodeKind::GeneratedFile,
                    edges.into(),
                    empty_attributes.dupe(),
                )
            }
            PackageTargetKind::StarlarkRule(implementation) => {
                let mut attributes = project_attributes(
                    implementation,
                    raw_visibility(&visibility_source),
                    Some((canonical_repo, apparent_repo)),
                    projection,
                )?;
                let hidden = project_literal_hidden_attributes(
                    implementation,
                    Some((canonical_repo, apparent_repo)),
                    projection,
                )?;
                let mut edges = visibility_query_edges(&effective_visibility).to_vec();
                append_starlark_dependency_edges(&mut edges, implementation, &attributes);
                edges.extend(starlark_nodep_edges(&attributes));
                edges.extend(hidden_dependency_edges(&hidden));
                edges.extend(
                    implementation
                        .required_toolchains()
                        .iter()
                        .map(|requirement| {
                            rule_toolchain_edge(
                                requirement.label(),
                                Some((canonical_repo, apparent_repo)),
                            )
                        }),
                );
                attributes.extend(hidden);
                (
                    QueryNodeKind::Rule(CompactString::new("rule")),
                    edges.into(),
                    attributes.into(),
                )
            }
            _ => {
                return Err(QueryError::evaluation(format!(
                    "external repository rule graph is deferred: {}//{}:{}",
                    canonical_repo, package, target.name
                )));
            }
        };
        let attributes = if matches!(kind, QueryNodeKind::DeferredAlias(_)) {
            attributes
        } else if let Some(native) = native_attributes {
            let raw_visibility = match &visibility_source {
                VisibilitySource::Declared(visibility) => visibility.raw_declared_labels(),
                _ => &[],
            };
            project_native_attributes(
                native,
                raw_visibility,
                Some((canonical_repo, apparent_repo)),
                matches!(&target.kind, PackageTargetKind::Alias { .. })
                    .then_some(Arc::<[QueryAttribute]>::as_ref(&attributes)),
            )?
        } else {
            attributes
        };
        if target.name == build_basename && !matches!(kind, QueryNodeKind::BuildFile) {
            return Err(QueryError::evaluation(format!(
                "target '{}' collides with active BUILD file",
                label
            )));
        };
        nodes.insert(
            label.dupe(),
            QueryNode {
                label,
                kind,
                rule_capability,
                test_metadata,
                build_file: build_file.clone(),
                effective_visibility,
                visibility_source,
                package_group_contents: match &target.kind {
                    PackageTargetKind::PackageGroup { contents, .. } => Some(Arc::new(
                        contents
                            .in_repository_context(canonical_repo)
                            .map_err(|error| QueryError::evaluation(error.to_string()))?,
                    )),
                    _ => None,
                },
                edges,
                attributes: if projection.retains_attributes() {
                    attributes
                } else {
                    empty_attributes.dupe()
                },
            },
        );
    }

    let build_label =
        QueryLabel::in_typed_package(&package_owner, build_basename, apparent_owner)?;
    if nodes.get(&build_label).is_none() {
        nodes.insert(
            build_label.dupe(),
            QueryNode {
                label: build_label,
                kind: QueryNodeKind::BuildFile,
                rule_capability: None,
                test_metadata: None,
                build_file: build_file.clone(),
                effective_visibility: default_visibility.clone(),
                visibility_source: VisibilitySource::PackageDefault,
                package_group_contents: None,
                edges: empty_edges.dupe(),
                attributes: empty_attributes.dupe(),
            },
        );
    }

    // Native labels and missing same-package selector conditions create source
    // targets during loading. Retain them without observing the source path.
    let referenced_sources = nodes
        .values()
        .flat_map(|node| {
            node.edges.iter().filter(move |edge| {
                edge.kind == QueryEdgeKind::Ordinary
                    || (edge.kind == QueryEdgeKind::SelectorCondition
                        && !matches!(&node.kind, QueryNodeKind::Rule(rule) if rule == "alias rule"))
                    || (matches!(&node.kind, QueryNodeKind::Rule(rule) if rule == "label_flag rule" || rule == "rule")
                        && edge.kind == QueryEdgeKind::Implicit)
            })
        })
        .map(|edge| &edge.target)
        .filter(|label| {
            external_package_deferred_kind(label.canonical.package(), canonical_repo, package)
                .is_none()
        })
        .filter(|label| nodes.get(*label).is_none())
        .map(QueryLabel::dupe)
        .collect::<SmallSet<_>>();
    for label in referenced_sources {
        nodes.insert(
            label.dupe(),
            QueryNode {
                label,
                kind: QueryNodeKind::SourceFile,
                rule_capability: None,
                test_metadata: None,
                build_file: build_file.clone(),
                effective_visibility: default_visibility.clone(),
                visibility_source: VisibilitySource::PackageDefault,
                package_group_contents: None,
                edges: empty_edges.dupe(),
                attributes: empty_attributes.dupe(),
            },
        );
    }

    Ok(UnconfiguredPackageGraph {
        package: CompactString::new(package.as_str()),
        nodes,
    })
}

pub(crate) fn validate_external_alias_actual(
    alias: &QueryNode,
    destination: &QueryNode,
) -> Result<(), QueryError> {
    match &destination.kind {
        QueryNodeKind::SourceFile => Ok(()),
        QueryNodeKind::Rule(rule)
            if matches!(
                rule.as_str(),
                "filegroup rule" | "constraint_value rule" | "toolchain_type rule" | "rule"
            ) =>
        {
            Ok(())
        }
        QueryNodeKind::Rule(rule) if rule == "alias rule" => Err(QueryError::evaluation(format!(
            "external repository alias chains are deferred: {}",
            alias.label
        ))),
        _ => Err(QueryError::evaluation(format!(
            "external repository alias actual destination is deferred: {}",
            alias.label
        ))),
    }
}

fn validate_external_starlark_rule(
    default_visibility: &RuleVisibility,
    targets: &[slug_loading_v2::PackageTarget],
) -> Result<(), QueryError> {
    for target in targets {
        let PackageTargetKind::StarlarkRule(implementation) = &target.kind else {
            continue;
        };
        let fail = |reason| {
            QueryError::evaluation(format!(
                "external Starlark rule graph is deferred for '{}': {reason}",
                target.name
            ))
        };
        if !target
            .visibility
            .supports_external_starlark_query_rule(default_visibility)
        {
            return Err(fail(
                "visibility requires an unsupported external package predicate",
            ));
        }
        if implementation.schema().len() != implementation.values().len()
            || implementation
                .schema()
                .iter()
                .zip(implementation.values())
                .any(|(schema, value)| schema.declaration_name() != value.declaration_name)
        {
            return Err(fail("schema/value relationship is malformed"));
        }
        for (schema, value) in implementation.schema().iter().zip(implementation.values()) {
            if !schema.dependency_reachable() || value.explicit_output_labels(schema).is_some() {
                continue;
            }
            let mut labels = Vec::new();
            value.value.labels(&mut labels);
            if labels.is_empty() {
                continue;
            }
            if !schema.ordinary_dependency()
                && !(schema.is_builtin()
                    && matches!(schema.query_name(), "visibility" | "transitive_configs"))
            {
                return Err(fail("nonordinary label attribute is deferred"));
            }
        }
        for attribute in implementation.configured_dependency_attributes() {
            if !attribute.is_hidden() {
                continue;
            }
            if matches!(
                attribute.default(),
                ConfiguredDependencyDefault::ConfigurationField(_)
            ) {
                return Err(fail("configuration-dependent hidden attribute is deferred"));
            }
        }
    }
    Ok(())
}

fn external_package_deferred_kind(
    candidate: &PackageIdentifier,
    canonical_repo: &CanonicalRepoName,
    package: &PackagePath,
) -> Option<&'static str> {
    if candidate.repo() != canonical_repo {
        Some("named-repository")
    } else if candidate.package() != package {
        Some("cross-package")
    } else {
        None
    }
}

fn validate_external_package_group_includes(
    canonical_repo: &CanonicalRepoName,
    package: &PackagePath,
    targets: &[slug_loading_v2::PackageTarget],
) -> Result<(), QueryError> {
    for target in targets {
        let PackageTargetKind::PackageGroup { includes, .. } = &target.kind else {
            continue;
        };
        for include in includes.iter() {
            let include_package = include.package();
            if let Some(deferred) =
                external_package_deferred_kind(include_package, canonical_repo, package)
            {
                return Err(QueryError::evaluation(format!(
                    "external repository package_group {deferred} include is deferred: {include}"
                )));
            }
            let Some(include_target) = targets
                .iter()
                .find(|candidate| candidate.name == include.target().as_str())
            else {
                return Err(QueryError::evaluation(format!(
                    "external repository package_group missing include is deferred: {include}"
                )));
            };
            match &include_target.kind {
                PackageTargetKind::PackageGroup { .. } => {}
                PackageTargetKind::Alias { .. } => {
                    return Err(QueryError::evaluation(format!(
                        "external repository package_group alias include is deferred: {include}"
                    )));
                }
                _ => {
                    return Err(QueryError::evaluation(format!(
                        "external repository package_group non-package-group include is deferred: {include}"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn validate_external_restricted_visibility(
    canonical_repo: &CanonicalRepoName,
    package: &PackagePath,
    default_visibility: &RuleVisibility,
    targets: &[slug_loading_v2::PackageTarget],
) -> Result<(), QueryError> {
    if !default_visibility.dependency_labels().is_empty() {
        return Err(QueryError::evaluation(
            "external repository Restricted package default visibility is deferred",
        ));
    }
    let mut protected = None;
    for target in targets {
        if matches!(target.kind, PackageTargetKind::StarlarkRule(_)) {
            // The Starlark validator already checked local typed predicates.
            continue;
        }
        let VisibilitySource::Declared(RuleVisibility::Restricted(visibility)) = &target.visibility
        else {
            continue;
        };
        if matches!(
            target.kind,
            PackageTargetKind::Filegroup { .. } | PackageTargetKind::ExportedFile
        ) && visibility.consists_of_local_package_predicates(canonical_repo)
        {
            // Direct package predicates add neither visibility dependencies
            // nor a package-group lookup in visible().
            continue;
        }
        if protected.replace(target.name.as_str()).is_some() {
            return Err(QueryError::evaluation(
                "a second external repository Restricted target is deferred",
            ));
        }
        if !matches!(target.kind, PackageTargetKind::Filegroup { .. }) {
            return Err(QueryError::evaluation(format!(
                "external repository Restricted visibility is deferred for non-filegroup '{}'",
                target.name
            )));
        }
        if visibility.declared_labels().len() != visibility.package_groups().len() {
            return Err(QueryError::evaluation(format!(
                "external repository direct package visibility is deferred: {}",
                target.name
            )));
        }
        for group in visibility.package_groups() {
            let group_package = group.package();
            if let Some(deferred) =
                external_package_deferred_kind(group_package, canonical_repo, package)
            {
                return Err(QueryError::evaluation(format!(
                    "external repository visibility {deferred} group is deferred: {group}"
                )));
            }
            let Some(group_target) = targets
                .iter()
                .find(|candidate| candidate.name == group.target().as_str())
            else {
                return Err(QueryError::evaluation(format!(
                    "external repository visibility missing group is deferred: {group}"
                )));
            };
            match &group_target.kind {
                PackageTargetKind::PackageGroup { .. } => {}
                PackageTargetKind::Alias { .. } => {
                    return Err(QueryError::evaluation(format!(
                        "external repository visibility alias group is deferred: {group}"
                    )));
                }
                _ => {
                    return Err(QueryError::evaluation(format!(
                        "external repository visibility wrong-kind group is deferred: {group}"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn external_package_group_include_label(
    canonical_repo: &CanonicalRepoName,
    apparent_repo: Option<&ApparentRepoName>,
    package: &PackagePath,
    include: &CanonicalLabel,
) -> Result<QueryLabel, QueryError> {
    let include_package = include.package();
    if external_package_deferred_kind(include_package, canonical_repo, package).is_none() {
        return QueryLabel::in_external_package(
            canonical_repo,
            apparent_repo,
            package,
            include.target().as_str(),
        );
    }
    Err(QueryError::evaluation(format!(
        "external repository package_group include is deferred: {include}"
    )))
}

fn validate_external_test_suite_memberships(
    canonical_repo: &CanonicalRepoName,
    package: &PackagePath,
    targets: &[slug_loading_v2::PackageTarget],
) -> Result<(), QueryError> {
    for target in targets {
        let PackageTargetKind::TestSuite { membership, .. } = &target.kind else {
            continue;
        };
        if !membership.implicit_tests().is_empty() {
            return Err(QueryError::evaluation(format!(
                "external repository test_suite implicit tests are deferred: {}",
                target.name
            )));
        }
        for member in membership.tests() {
            let member_package = member.package();
            if let Some(deferred) =
                external_package_deferred_kind(member_package, canonical_repo, package)
            {
                return Err(QueryError::evaluation(format!(
                    "external repository test_suite {deferred} member is deferred: {member}"
                )));
            }
            let Some(member_target) = targets
                .iter()
                .find(|candidate| candidate.name == member.target().as_str())
            else {
                return Err(QueryError::evaluation(format!(
                    "external repository test_suite unresolved member is deferred: {member}"
                )));
            };
            if !matches!(member_target.kind, PackageTargetKind::TestSuite { .. }) {
                return Err(QueryError::evaluation(format!(
                    "external repository test_suite non-suite member is deferred: {member}"
                )));
            }
        }
    }
    Ok(())
}

fn external_test_suite_member_label(
    canonical_repo: &CanonicalRepoName,
    apparent_repo: Option<&ApparentRepoName>,
    package: &PackagePath,
    member: &CanonicalLabel,
) -> Result<QueryLabel, QueryError> {
    let member_package = member.package();
    if external_package_deferred_kind(member_package, canonical_repo, package).is_none() {
        return QueryLabel::in_external_package(
            canonical_repo,
            apparent_repo,
            package,
            member.target().as_str(),
        );
    }
    Err(QueryError::evaluation(format!(
        "external repository test_suite member is deferred: {member}"
    )))
}

fn external_filegroup_source_label(
    canonical_repo: &CanonicalRepoName,
    apparent_repo: Option<&ApparentRepoName>,
    source: &CanonicalLabel,
) -> Result<QueryLabel, QueryError> {
    if source.package().repo() == canonical_repo {
        return Ok(QueryLabel::from_canonical_for_external_owner(
            source.clone(),
            canonical_repo,
            apparent_repo,
        ));
    }
    Err(QueryError::evaluation(format!(
        "external repository filegroup named-repository srcs are deferred: {source}"
    )))
}

fn external_alias_actual_label(
    canonical_repo: &CanonicalRepoName,
    apparent_repo: Option<&ApparentRepoName>,
    actual: &CanonicalLabel,
) -> Result<QueryLabel, QueryError> {
    let destination = actual.package();
    if destination.repo() != canonical_repo {
        return Err(QueryError::evaluation(format!(
            "external repository alias named-repository actual is deferred: {actual}"
        )));
    }
    QueryLabel::in_external_package(
        canonical_repo,
        apparent_repo,
        destination.package(),
        actual.target().as_str(),
    )
}

fn effective_visibility(
    loaded: &PackageEvaluation,
    target: &slug_loading_v2::PackageTarget,
) -> Result<RuleVisibility, QueryError> {
    loaded.effective_visibility(target).ok_or_else(|| {
        QueryError::evaluation(format!(
            "target '{}' has invalid visibility provenance",
            target.name
        ))
    })
}

fn visibility_query_edges(visibility: &RuleVisibility) -> Arc<[QueryEdge]> {
    visibility
        .dependency_labels()
        .iter()
        .cloned()
        .map(|label| QueryEdge {
            kind: QueryEdgeKind::VisibilityNodep,
            target: QueryLabel::from_canonical(label),
        })
        .collect::<Vec<_>>()
        .into()
}

fn label_flag_edges(default: QueryLabel) -> [QueryEdge; 2] {
    // LabelBuildSettings.java58–99 / AggregatingAttributeMapper.java153–165:
    // loading resolves :alias to its rule-based default. The separately stored
    // mandatory default is NODEP, not a second ordinary dependency. Retain both
    // rows, in schema order, even though unfiltered traversal sees one target.
    [
        QueryEdge {
            kind: QueryEdgeKind::Implicit,
            target: default.clone(),
        },
        QueryEdge {
            kind: QueryEdgeKind::Nodep,
            target: default,
        },
    ]
}

fn project_visibility_attribute(target: &slug_loading_v2::PackageTarget) -> QueryAttribute {
    let (labels, explicit) = match &target.visibility {
        VisibilitySource::Declared(visibility) => (
            visibility
                .raw_declared_labels()
                .iter()
                .cloned()
                .map(QueryLabel::from_canonical)
                .collect::<Vec<_>>(),
            true,
        ),
        VisibilitySource::PackageDefault
        | VisibilitySource::GeneratingRule
        | VisibilitySource::AlwaysPublic => (Vec::new(), false),
    };
    QueryAttribute {
        name: CompactString::new("visibility"),
        labels: labels.into(),
        explicit,
        value: None,
    }
}

fn raw_visibility(source: &VisibilitySource) -> &[CanonicalLabel] {
    match source {
        VisibilitySource::Declared(visibility) => visibility.raw_declared_labels(),
        VisibilitySource::PackageDefault
        | VisibilitySource::GeneratingRule
        | VisibilitySource::AlwaysPublic => &[],
    }
}

fn project_attributes(
    implementation: &StarlarkRuleImplementation,
    raw_visibility: &[CanonicalLabel],
    external_route: Option<(&CanonicalRepoName, Option<&ApparentRepoName>)>,
    projection: QueryGraphProjection,
) -> Result<Vec<QueryAttribute>, QueryError> {
    implementation
        .schema()
        .iter()
        .zip(implementation.values())
        .map(|(schema, value)| {
            // Loading has already resolved labels against the owning package.
            // In particular, an explicit @@// label is main-repository while
            // :sibling is the external owner; rebinding root labels loses that
            // distinction in both attr() values and dependency edges.
            debug_assert_eq!(value.declaration_name, schema.declaration_name());
            let visibility = schema.is_builtin() && schema.query_name() == "visibility";
            let labels = route_attribute_labels(
                &value.value,
                visibility.then_some(raw_visibility),
                |label| match external_route {
                    Some((canonical_repo, apparent_repo))
                        if !visibility && !schema.ordinary_dependency() =>
                    {
                        external_starlark_label(label.clone(), canonical_repo, apparent_repo)
                    }
                    owner => Ok(resolved_dependency_label(label.clone(), owner)),
                },
            )?;
            Ok(QueryAttribute {
                name: CompactString::new(schema.query_name()),
                labels: labels.into(),
                explicit: value.provenance == AttributeProvenance::Explicit,
                value: projection.retains_attributes().then(|| AttributeQueryValue {
                    kind: schema.kind(),
                    provenance: value.provenance,
                    value: (*value.value).clone(),
                }),
            })
        })
        .collect()
}

fn route_attribute_labels(
    value: &CoercedAttributeValue,
    raw_visibility: Option<&[CanonicalLabel]>,
    mut route: impl FnMut(&CanonicalLabel) -> Result<QueryLabel, QueryError>,
) -> Result<Vec<QueryLabel>, QueryError> {
    let mut labels = Vec::new();
    let mut failure = Ok(());
    let mut visit = |label: &CanonicalLabel| {
        if failure.is_ok() {
            failure = route(label).map(|label| labels.push(label));
        }
    };
    if let Some(raw_visibility) = raw_visibility {
        raw_visibility.iter().for_each(visit);
    } else {
        value.visit_labels(&mut visit);
    }
    failure?;
    Ok(labels)
}

fn project_literal_hidden_attributes(
    implementation: &StarlarkRuleImplementation,
    external_route: Option<(&CanonicalRepoName, Option<&ApparentRepoName>)>,
    projection: QueryGraphProjection,
) -> Result<Vec<QueryAttribute>, QueryError> {
    let mut projected = Vec::new();
    for attribute in implementation
        .configured_dependency_attributes()
        .filter(|attribute| attribute.is_hidden())
    {
        let ConfiguredDependencyDefault::Literal(value) = attribute.default() else {
            continue;
        };
        let labels = route_attribute_labels(value, None, |label| match external_route {
            Some((canonical_repo, apparent_repo)) => {
                external_starlark_label(label.clone(), canonical_repo, apparent_repo)
            }
            None => Ok(QueryLabel::from_canonical(label.clone())),
        })?;
        projected.push(QueryAttribute {
            name: attribute.name().into(),
            labels: labels.into(),
            explicit: false,
            value: projection.retains_attributes().then(|| AttributeQueryValue {
                kind: attribute.kind(),
                provenance: AttributeProvenance::Implicit,
                value: value.clone(),
            }),
        });
    }
    Ok(projected)
}

fn hidden_dependency_edges(hidden: &[QueryAttribute]) -> impl Iterator<Item = QueryEdge> + '_ {
    hidden.iter().flat_map(|attribute| {
        attribute.labels.iter().cloned().map(|target| QueryEdge {
            kind: QueryEdgeKind::Implicit,
            target,
        })
    })
}

fn append_starlark_dependency_edges(
    edges: &mut Vec<QueryEdge>,
    implementation: &StarlarkRuleImplementation,
    attributes: &[QueryAttribute],
) {
    // Bazel 9.2 AggregatingAttributeMapper.visitLabelsInSelect visits each
    // selector key separately from branch attribute labels. Loading retains key
    // order in $config_dependencies, including keys of scalar selects.
    let mut ordinary = SmallSet::new();
    let mut selectors = SmallSet::new();
    for (schema, attribute) in implementation.schema().iter().zip(attributes) {
        if !schema.dependency_reachable() || !schema.ordinary_dependency() {
            continue;
        }
        let (kind, seen) =
            if schema.is_builtin() && schema.declaration_name() == "$config_dependencies" {
                (QueryEdgeKind::SelectorCondition, &mut selectors)
            } else {
                (QueryEdgeKind::Ordinary, &mut ordinary)
            };
        for label in attribute.labels.iter() {
            if seen.insert(label) {
                edges.push(QueryEdge {
                    kind,
                    target: label.dupe(),
                });
            }
        }
    }
}

fn starlark_nodep_edges(attributes: &[QueryAttribute]) -> impl Iterator<Item = QueryEdge> + '_ {
    attributes
        .iter()
        .filter(|attribute| attribute.name == "transitive_configs")
        .flat_map(|attribute| {
            attribute.labels.iter().cloned().map(|target| QueryEdge {
                kind: QueryEdgeKind::Nodep,
                target,
            })
        })
}

fn external_starlark_label(
    label: CanonicalLabel,
    canonical_repo: &CanonicalRepoName,
    apparent_repo: Option<&ApparentRepoName>,
) -> Result<QueryLabel, QueryError> {
    let repo = label.package().repo();
    if !repo.is_root() && repo != canonical_repo {
        return Err(QueryError::evaluation(format!(
            "external Starlark label '{label}' has no observed apparent repository mapping"
        )));
    }
    Ok(QueryLabel::from_canonical_for_external_owner(
        label,
        canonical_repo,
        apparent_repo,
    ))
}

fn rule_toolchain_edge(
    label: &CanonicalLabel,
    owner: Option<(&CanonicalRepoName, Option<&ApparentRepoName>)>,
) -> QueryEdge {
    resolved_dependency_edge(label, owner, QueryEdgeKind::RuleToolchain)
}

fn resolved_dependency_edge(
    label: &CanonicalLabel,
    owner: Option<(&CanonicalRepoName, Option<&ApparentRepoName>)>,
    kind: QueryEdgeKind,
) -> QueryEdge {
    QueryEdge {
        kind,
        target: resolved_dependency_label(label.clone(), owner),
    }
}

fn resolved_dependency_label(
    label: CanonicalLabel,
    owner: Option<(&CanonicalRepoName, Option<&ApparentRepoName>)>,
) -> QueryLabel {
    match owner {
        Some((repo, apparent)) => QueryLabel::from_canonical_for_external_owner(label, repo, apparent),
        None => QueryLabel::from_canonical(label),
    }
}

fn filegroup_selector_condition_edges(
    attributes: Option<&slug_loading_v2::NativeRuleAttributes>,
    external_route: Option<(&CanonicalRepoName, Option<&ApparentRepoName>)>,
) -> Result<Vec<QueryEdge>, QueryError> {
    let Some((_, attribute)) = attributes.and_then(|value| value.get("$config_dependencies"))
    else {
        return Ok(Vec::new());
    };
    let CoercedAttributeValue::LabelList(conditions) = &attribute.value else {
        return Err(QueryError::evaluation(
            "native filegroup selector conditions are not a label list",
        ));
    };
    let mut seen = SmallSet::new();
    let mut edges = Vec::with_capacity(conditions.len());
    for condition in conditions.iter() {
        let target = match external_route {
            Some((canonical_repo, apparent_repo)) => {
                if condition.package().repo() != canonical_repo {
                    return Err(QueryError::unsupported_feature(format!(
                        "external filegroup foreign repository selector condition is deferred: {condition}"
                    )));
                }
                QueryLabel::from_canonical_for_external_owner(
                    condition.clone(),
                    canonical_repo,
                    apparent_repo,
                )
            }
            None => {
                if !condition.package().repo().is_root() {
                    return Err(QueryError::unsupported_feature(format!(
                        "root filegroup foreign repository selector condition is deferred: {condition}"
                    )));
                }
                QueryLabel::from_canonical_storage(condition.clone())
            }
        };
        if seen.insert(target.dupe()) {
            edges.push(QueryEdge {
                kind: QueryEdgeKind::SelectorCondition,
                target,
            });
        }
    }
    Ok(edges)
}

fn project_native_attributes(
    attributes: &slug_loading_v2::NativeRuleAttributes,
    raw_visibility: &[CanonicalLabel],
    external_route: Option<(&CanonicalRepoName, Option<&ApparentRepoName>)>,
    external_alias_attributes: Option<&[QueryAttribute]>,
) -> Result<Arc<[QueryAttribute]>, QueryError> {
    let projected = attributes
        .iter()
        .map(|(schema, attribute)| {
            let value = match external_route {
                Some((canonical_repo, _))
                    if !matches!(
                        attributes.class,
                        slug_loading_v2::attrs::NativeRuleClass::LabelFlag
                            | slug_loading_v2::attrs::NativeRuleClass::ConfigSetting
                    ) =>
                {
                    attribute
                        .value
                        .rebind_provisional_root_labels(canonical_repo)
                        .map_err(QueryError::evaluation)?
                }
                // These native labels are canonical at declaration time,
                // including explicit main-repository labels in external rules.
                _ => attribute.value.clone(),
            };
            let routed_alias_attribute = external_alias_attributes
                .and_then(|attributes| attributes.iter().find(|attr| attr.name == schema.query_name()));
            let labels = if let Some(projected) = routed_alias_attribute {
                projected.labels.dupe()
            } else {
                let mut labels = Vec::new();
                if schema.query_name() == "visibility" {
                    labels.extend_from_slice(raw_visibility);
                } else {
                    value.labels(&mut labels);
                }
                labels
                    .into_iter()
                    .map(|label| match external_route {
                        Some((canonical_repo, apparent_repo)) => {
                            QueryLabel::from_canonical_for_external_owner(
                                label, canonical_repo, apparent_repo,
                            )
                        }
                        None => QueryLabel::from_canonical(label),
                    })
                    .collect::<Vec<_>>()
                    .into()
            };
            Ok(QueryAttribute {
                name: CompactString::new(schema.query_name()),
                labels,
                explicit: attribute.provenance == AttributeProvenance::Explicit,
                value: Some(AttributeQueryValue {
                    kind: schema.kind(),
                    provenance: attribute.provenance,
                    value,
                }),
            })
        })
        .collect::<Result<Vec<_>, QueryError>>()?;
    Ok(projected.into())
}

#[async_trait]
impl Key for SubtreePackageSetKey {
    type Value = PackageSetValue;

    async fn compute(
        &self,
        ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        Arc::new(compute_subtree_packages(ctx, &self.workspace, &self.prefix).await)
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x == y
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

async fn compute_subtree_packages(
    ctx: &mut DiceComputations<'_>,
    workspace: &Path,
    prefix: &Path,
) -> Result<SubtreePackageSet, QueryError> {
    let mut pending = vec![workspace.join(prefix)];
    let mut packages = Vec::new();
    while let Some(directory) = pending.pop() {
        let value = ctx
            .compute(&WorkspaceDirectoryKey {
                workspace: workspace.to_path_buf(),
                directory: directory.clone(),
            })
            .await
            .map_err(|error| QueryError::evaluation(error.to_string()))?;
        match value {
            WorkspaceDirectoryValue::Present(entries) => {
                let is_package = entries.iter().any(|entry| {
                    entry.kind == WorkspaceDirectoryEntryKind::RegularFile
                        && matches!(entry.name.as_str(), "BUILD.bazel" | "BUILD")
                });
                if is_package {
                    packages.push(path_to_package(
                        directory.strip_prefix(workspace).unwrap_or(&directory),
                    )?);
                }
                for entry in entries.iter().rev() {
                    if entry.kind == WorkspaceDirectoryEntryKind::Directory {
                        pending.push(directory.join(entry.name.as_str()));
                    }
                }
            }
            WorkspaceDirectoryValue::Absent => {}
            WorkspaceDirectoryValue::ReadError(error) => {
                return Err(QueryError::evaluation(format!(
                    "reading workspace directory {}: {error}",
                    directory.display()
                )));
            }
        }
    }
    packages.sort_unstable();
    packages.dedup();
    Ok(SubtreePackageSet {
        packages: packages.into(),
    })
}

fn path_to_package(path: &Path) -> Result<CompactString, QueryError> {
    let Some(value) = path.to_str() else {
        return Err(QueryError::evaluation(format!(
            "package path is not UTF-8: {}",
            path.display()
        )));
    };
    Ok(CompactString::new(value.replace('\\', "/")))
}

#[cfg(test)]
#[path = "graph/query_attribute_label_memory_tests.rs"]
mod query_attribute_label_memory_tests;

#[cfg(test)]
mod graph_tests {
    use std::collections::hash_map::DefaultHasher;
    use std::fs;
    use std::hash::Hash;
    use std::hash::Hasher;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering;
    use std::time::SystemTime;

    use dice::DetectCycles;
    use dice::Dice;
    use slug_bzlmod_v2::BzlmodCommandPolicyKey;
    use slug_bzlmod_v2::BzlmodEnvironmentPolicyKey;
    use slug_bzlmod_v2::LockfileMode;
    use slug_bzlmod_v2::inject_root_module_request_inputs;
    use slug_identity_v2::ApparentLabel;
    use slug_identity_v2::ApparentRepoName;
    use slug_identity_v2::CanonicalLabel;
    use slug_identity_v2::CanonicalRepoName;
    use slug_identity_v2::PackageIdentifier;
    use slug_identity_v2::PackagePath;
    use slug_identity_v2::ResolvedOptionLabel;
    use slug_loading_v2::AliasActual;
    use slug_loading_v2::AttributeKind;
    use slug_loading_v2::AttributeProvenance;
    use slug_loading_v2::AttributeQueryValue;
    use slug_loading_v2::BzlModuleEvaluator;
    use slug_loading_v2::CoercedAttributeValue;
    use slug_loading_v2::NativeAttributeValue;
    use slug_loading_v2::NativeRuleAttributes;
    use slug_loading_v2::NativeTargetAttributes;
    use slug_loading_v2::PackageTarget;
    use slug_loading_v2::PackageTargetKind;
    use slug_loading_v2::RuleVisibility;
    use slug_loading_v2::TestRuleKind;
    use slug_loading_v2::TestSuiteMembership;
    use slug_loading_v2::VisibilitySource;
    use slug_loading_v2::keys::WorkspaceDirectoryEntry;
    use slug_loading_v2::keys::WorkspaceDirectoryEntryKind;
    use slug_loading_v2::keys::WorkspaceDirectoryValue;
    use slug_workspace_v2::WorkspaceDirectorySnapshot;
    use slug_workspace_v2::WorkspaceDirectorySnapshotKey;
    use slug_workspace_v2::WorkspaceFileValue;
    use slug_workspace_v2::WorkspaceRawFileValue;
    use slug_workspace_v2::WorkspaceRawSnapshot;
    use slug_workspace_v2::WorkspaceRawSnapshotKey;
    use slug_workspace_v2::WorkspaceSnapshot;
    use slug_workspace_v2::WorkspaceSnapshotKey;

    use super::QueryDeferredAliasActual;
    use super::QueryEdgeKind;
    use super::QueryError;
    use super::QueryLabel;
    use super::QueryNodeKind;
    use super::QueryRepository;
    use super::UnconfiguredPackageGraph;
    use super::external_package_graph_from_targets;
    use super::validate_external_alias_actual;

    const GENRULE_QUERY_ERROR: &str = "native genrule query projection is unsupported";

    fn genrule_kind(output: &str) -> PackageTargetKind {
        PackageTargetKind::Genrule(slug_loading_v2::package::GenruleDeclaration {
            srcs: None,
            toolchains: None,
            cmd: "true".into(),
            outs: Arc::from([CanonicalLabel::parse(output).unwrap()]),
            testonly: Some(false),
            tags: None,
            generator: None,
        })
    }

    #[test]
    fn unsupported_feature_message_survives_composed_external_label_context() {
        let message = "Slug does not support MODULE.bazel include cycles in direct local_path_override repository '@dep'";
        let error = QueryError::unsupported_feature(message).with_message(format!(
            "couldn't expand 'tests' attribute of test_suite //bridge:bridge: {message}"
        ));

        assert_eq!(error.to_string(), message);
        assert_eq!(error.error_kind(), "unsupported_feature");
        assert!(!error.needs_evaluation_context());
    }

    #[test]
    fn invalid_external_query_route_names_the_retained_destination() {
        let label = QueryLabel {
            canonical: Arc::new(CanonicalLabel::parse("@@dep+//p:leaf").unwrap()),
            repository: QueryRepository::Unrouted,
        };
        assert_eq!(
            label.owner_identity().unwrap_err().to_string(),
            "external query label lost its repository route: @@dep+//p:leaf",
        );
    }

    #[test]
    fn external_label_identity_is_canonical_while_output_is_apparent() {
        let canonical = CanonicalRepoName::new("dep+").unwrap();
        let dep = QueryLabel::from_apparent_route(
            &ApparentLabel::parse("@dep//pkg:target").unwrap(),
            &canonical,
        )
        .unwrap();
        let alias = QueryLabel::from_apparent_route(
            &ApparentLabel::parse("@alias//pkg:target").unwrap(),
            &canonical,
        )
        .unwrap();
        let hash = |label: &QueryLabel| {
            let mut state = DefaultHasher::new();
            label.hash(&mut state);
            state.finish()
        };

        assert_eq!(dep, alias);
        assert_eq!(dep.cmp(&alias), std::cmp::Ordering::Equal);
        assert_eq!(hash(&dep), hash(&alias));
        assert_eq!(dep.to_string(), "@@dep+//pkg:target");
        assert_eq!(alias.to_string(), "@@dep+//pkg:target");
        assert_eq!(dep.output_label(), "@dep//pkg:target");
        assert_eq!(alias.output_label(), "@alias//pkg:target");
    }

    #[test]
    fn external_starlark_projection_keeps_explicit_main_and_classifies_hidden_edges() {
        let canonical = CanonicalRepoName::new("dep+").unwrap();
        let apparent = ApparentRepoName::new("dep").unwrap();
        let sibling = super::external_starlark_label(
            CanonicalLabel::parse("@@dep+//pkg:sibling").unwrap(),
            &canonical,
            Some(&apparent),
        )
        .unwrap();
        let main = super::external_starlark_label(
            CanonicalLabel::parse("@@//main:target").unwrap(),
            &canonical,
            Some(&apparent),
        )
        .unwrap();
        assert_eq!(sibling.output_label(), "@dep//pkg:sibling");
        assert_eq!(main.output_label(), "//main:target");
        let nodep = super::QueryAttribute {
            name: "transitive_configs".into(),
            labels: Arc::from([sibling.clone(), main]),
            explicit: true,
            value: None,
        };
        let nodep_edges = super::starlark_nodep_edges(&[nodep]).collect::<Vec<_>>();
        assert_eq!(
            nodep_edges
                .iter()
                .map(|edge| (edge.kind, edge.target.output_label()))
                .collect::<Vec<_>>(),
            [
                (QueryEdgeKind::Nodep, "@dep//pkg:sibling".into()),
                (QueryEdgeKind::Nodep, "//main:target".into()),
            ]
        );
        let hidden = super::QueryAttribute {
            name: "$hidden".into(),
            labels: Arc::from([sibling]),
            explicit: false,
            value: None,
        };
        let edges = super::hidden_dependency_edges(&[hidden]).collect::<Vec<_>>();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].kind, QueryEdgeKind::Implicit);
        assert_eq!(edges[0].target.output_label(), "@dep//pkg:sibling");
        let unmapped = super::external_starlark_label(
            CanonicalLabel::parse("@@other+//pkg:target").unwrap(),
            &canonical,
            Some(&apparent),
        )
        .unwrap_err();
        assert!(
            unmapped
                .to_string()
                .contains("no observed apparent repository mapping")
        );
    }

    #[test]
    fn explicit_public_visibility_projects_an_explicit_empty_attribute() {
        let attribute = super::project_visibility_attribute(&PackageTarget {
            name: "probe".to_owned(),
            kind: PackageTargetKind::Filegroup {
                srcs: Arc::from([]),
                srcs_explicit: false,
            },
            visibility: VisibilitySource::Declared(RuleVisibility::Public),
        });
        assert_eq!(attribute.name, "visibility");
        assert!(attribute.explicit);
        assert!(attribute.labels.is_empty());
        assert!(attribute.value.is_none());
    }

    #[test]
    fn query_attribute_retains_the_typed_loading_candidate_without_a_string_cache() {
        let label = CanonicalLabel::parse("@@//pkg:dep").unwrap();
        let retained = CoercedAttributeValue::StringKeyedLabelDict(Arc::from([(
            "first".into(),
            label.clone(),
        )]));
        let attribute = super::QueryAttribute {
            name: "mapping".into(),
            labels: Arc::from([QueryLabel::from_canonical(label)]),
            explicit: true,
            value: Some(AttributeQueryValue {
                kind: AttributeKind::StringKeyedLabelDict,
                provenance: AttributeProvenance::Explicit,
                value: retained.clone(),
            }),
        };

        assert_eq!(
            attribute
                .labels
                .iter()
                .map(QueryLabel::output_label)
                .collect::<Vec<_>>(),
            ["//pkg:dep"]
        );
        let candidate = attribute.value.as_ref().unwrap();
        assert_eq!(candidate.kind, AttributeKind::StringKeyedLabelDict);
        assert_eq!(candidate.provenance, AttributeProvenance::Explicit);
        assert!(matches!(
            &candidate.value,
            CoercedAttributeValue::StringKeyedLabelDict(values)
                if values.as_ref() == [("first".into(), CanonicalLabel::parse("@@//pkg:dep").unwrap())]
        ));
    }

    #[tokio::test]
    async fn root_subrule_literals_project_implicit_attributes_edges_and_sources() {
        static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let workspace = std::env::temp_dir().join(format!("slug-subrule-query-{nanos}-{serial}"));
        fs::create_dir_all(&workspace).unwrap();
        let module = workspace.join("MODULE.bazel");
        let build = workspace.join("BUILD.bazel");
        let defs = workspace.join("defs.bzl");
        let module_source = "module(name = 'root')\n";
        let build_source = r#"
load(":defs.bzl", "subject")
subject(name = "subject")
config_setting(name = "chosen", values = {"compilation_mode": "dbg"})
config_setting(name = "shared", values = {"compilation_mode": "opt"})
subject(
    name = "selected_edges",
    srcs = [":tool.txt", ":shared"],
    extra = ":tool.txt",
    enabled = select({":chosen": True, ":shared": False, "//conditions:default": False}),
)
"#;
        let defs_source = r#"
def _sub(ctx, **kwargs): pass
probe = subrule(
    implementation = _sub,
    attrs = {
        "_literal": attr.label(default = ":implicit.txt", allow_files = True),
        "_list": attr.label_list(default = [":one.txt", ":two.txt"], allow_files = True),
        "_late": attr.label(default = configuration_field(fragment = "cpp", name = "fdo_profile")),
    },
)
subject = rule(
    implementation = lambda ctx: [],
    subrules = [probe],
    toolchains = [":missing_toolchain"],
    attrs = {
        "srcs": attr.label_list(allow_files = True),
        "extra": attr.label(allow_files = True),
        "enabled": attr.bool(),
    },
)
"#;
        fs::write(&module, module_source).unwrap();
        fs::write(&build, build_source).unwrap();
        fs::write(&defs, defs_source).unwrap();
        let files = [
            (module.clone(), module_source),
            (build.clone(), build_source),
            (defs.clone(), defs_source),
        ];
        let text = Arc::new(WorkspaceSnapshot {
            files: Arc::new(
                files
                    .iter()
                    .map(|(path, source)| {
                        (
                            path.clone(),
                            WorkspaceFileValue::Present(Arc::new((*source).to_owned())),
                        )
                    })
                    .collect(),
            ),
        });
        let raw = Arc::new(WorkspaceRawSnapshot {
            files: Arc::new(
                files
                    .iter()
                    .map(|(path, source)| {
                        (
                            path.clone(),
                            WorkspaceRawFileValue::Present(Arc::from(source.as_bytes())),
                        )
                    })
                    .collect(),
            ),
        });
        let directories = Arc::new(WorkspaceDirectorySnapshot {
            directories: Arc::new(
                [(
                    workspace.clone(),
                    WorkspaceDirectoryValue::present(
                        ["MODULE.bazel", "BUILD.bazel", "defs.bzl"]
                            .into_iter()
                            .map(|name| WorkspaceDirectoryEntry {
                                name: name.into(),
                                kind: WorkspaceDirectoryEntryKind::RegularFile,
                            })
                            .collect(),
                    ),
                )]
                .into_iter()
                .collect(),
            ),
        });
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let mut updater = dice.updater();
        updater
            .changed_to(vec![(
                WorkspaceSnapshotKey {
                    workspace: workspace.clone(),
                },
                text,
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceRawSnapshotKey {
                    workspace: workspace.clone(),
                },
                raw,
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceDirectorySnapshotKey {
                    workspace: workspace.clone(),
                },
                directories,
            )])
            .unwrap();
        inject_root_module_request_inputs(
            &mut updater,
            &workspace,
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
        )
        .unwrap();
        let mut transaction = updater.commit().await;
        let loaded = BzlModuleEvaluator::new(&workspace)
            .unwrap()
            .evaluate_package(&mut transaction, &workspace)
            .await
            .unwrap();
        let graph = super::package_graph_from_loaded(&workspace, Path::new(""), &loaded).unwrap();
        let subject = graph
            .nodes
            .get(&QueryLabel::parse_root("//:subject").unwrap())
            .unwrap();
        assert_eq!(
            subject
                .edges
                .last()
                .map(|edge| (edge.kind, edge.target.output_label())),
            Some((QueryEdgeKind::RuleToolchain, "//:missing_toolchain".into()))
        );
        assert!(
            graph
                .nodes
                .get(&QueryLabel::parse_root("//:missing_toolchain").unwrap())
                .is_none(),
            "rule-class toolchain requirement must not synthesize a source node"
        );
        let implicit = subject
            .edges
            .iter()
            .filter(|edge| edge.kind == QueryEdgeKind::Implicit)
            .map(|edge| edge.target.output_label())
            .collect::<Vec<_>>();
        assert_eq!(implicit, ["//:implicit.txt", "//:one.txt", "//:two.txt"]);
        let hidden = subject
            .attributes
            .iter()
            .filter(|attribute| attribute.name.contains("%probe%"))
            .collect::<Vec<_>>();
        assert_eq!(hidden.len(), 2);
        assert!(hidden.iter().all(|attribute| !attribute.explicit));
        assert!(hidden.iter().all(|attribute| {
            attribute
                .value
                .as_ref()
                .is_some_and(|value| value.provenance == AttributeProvenance::Implicit)
        }));
        assert!(
            subject
                .attributes
                .iter()
                .all(|attribute| !attribute.name.ends_with("_late"))
        );
        for source in ["implicit.txt", "one.txt", "two.txt"] {
            assert_eq!(
                graph
                    .nodes
                    .get(&QueryLabel::parse_root(&format!("//:{source}")).unwrap())
                    .unwrap()
                    .kind,
                QueryNodeKind::SourceFile
            );
        }
        let selected = graph
            .nodes
            .get(&QueryLabel::parse_root("//:selected_edges").unwrap())
            .unwrap();
        use QueryEdgeKind::{Ordinary, SelectorCondition};
        let edges = selected
            .edges
            .iter()
            .filter(|edge| matches!(edge.kind, Ordinary | SelectorCondition))
            .map(|edge| (edge.kind, edge.target.target()))
            .collect::<Vec<_>>();
        assert_eq!(
            edges,
            [
                (SelectorCondition, "chosen"),
                (SelectorCondition, "shared"),
                (Ordinary, "tool.txt"),
                (Ordinary, "shared"),
            ]
        );
        let mut genrule_loaded = (*loaded).clone();
        genrule_loaded.targets[0].kind = genrule_kind("@@//:generated.out");
        let error = super::package_graph_from_loaded(&workspace, Path::new(""), &genrule_loaded)
            .unwrap_err();
        assert_eq!(error.to_string(), GENRULE_QUERY_ERROR);
        fs::remove_dir_all(&workspace).unwrap();
    }

    #[test]
    fn rule_class_toolchain_routes_preserve_the_resolved_repository() {
        let root = CanonicalLabel::parse("@@//pkg:toolchain_type").unwrap();
        let same_owner = CanonicalLabel::parse("@@dep+//pkg:toolchain_type").unwrap();
        let foreign = CanonicalLabel::parse("@@foreign+//pkg:toolchain_type").unwrap();
        let repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent = ApparentRepoName::new("dep").unwrap();
        let owner = Some((&repo, Some(&apparent)));
        for (label, owner, expected) in [
            (&root, None, "//pkg:toolchain_type"),
            (&root, owner, "//pkg:toolchain_type"),
            (&same_owner, owner, "@dep//pkg:toolchain_type"),
            (&foreign, None, "@@foreign+//pkg:toolchain_type"),
            (&foreign, owner, "@@foreign+//pkg:toolchain_type"),
        ] {
            let edge = super::rule_toolchain_edge(label, owner);
            assert_eq!(edge.kind, QueryEdgeKind::RuleToolchain);
            assert_eq!(edge.target.output_label(), expected);
            assert!(edge.target.owner_identity().is_ok());
        }
    }

    #[test]
    fn external_filegroup_projection_retains_srcs_and_synthesizes_sources() {
        let canonical_repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent_repo = ApparentRepoName::new("dep").unwrap();
        let package = PackagePath::parse("").unwrap();
        let source = |target| CanonicalLabel::parse(&format!("@@dep+//:{target}")).unwrap();
        let cross_package = CanonicalLabel::parse("@@dep+//other:cross.txt").unwrap();
        let targets = vec![
            PackageTarget {
                name: "existing.txt".to_owned(),
                kind: PackageTargetKind::ExportedFile,
                visibility: VisibilitySource::AlwaysPublic,
            },
            PackageTarget {
                name: "files".to_owned(),
                kind: PackageTargetKind::Filegroup {
                    srcs: Arc::from([
                        source("z.txt"),
                        source("existing.txt"),
                        source("absent.txt"),
                        cross_package.clone(),
                    ]),
                    srcs_explicit: true,
                },
                visibility: VisibilitySource::PackageDefault,
            },
            PackageTarget {
                name: "omitted".to_owned(),
                kind: PackageTargetKind::Filegroup {
                    srcs: Arc::from([]),
                    srcs_explicit: false,
                },
                visibility: VisibilitySource::PackageDefault,
            },
            PackageTarget {
                name: "files_alias".to_owned(),
                kind: PackageTargetKind::Alias {
                    actual: AliasActual::Visible(CoercedAttributeValue::label(source("files"))),
                },
                visibility: VisibilitySource::PackageDefault,
            },
        ];
        let project = || {
            external_package_graph_from_targets(
                &canonical_repo,
                &apparent_repo,
                &package,
                Path::new("/external/dep+/BUILD.bazel"),
                &RuleVisibility::Private,
                &targets,
                None,
            )
            .unwrap()
        };
        let graph = project();
        let label = |target| {
            QueryLabel::in_external_package(&canonical_repo, &apparent_repo, &package, target)
                .unwrap()
        };

        let files = graph.nodes.get(&label("files")).unwrap();
        assert_eq!(files.kind, QueryNodeKind::Rule("filegroup rule".into()));
        assert_eq!(files.attributes.len(), 1);
        assert_eq!(files.attributes[0].name, "srcs");
        assert!(files.attributes[0].explicit);
        assert_eq!(
            files.attributes[0]
                .labels
                .iter()
                .map(QueryLabel::output_label)
                .collect::<Vec<_>>(),
            [
                "@dep//:z.txt",
                "@dep//:existing.txt",
                "@dep//:absent.txt",
                "@dep//other:cross.txt",
            ]
        );
        assert_eq!(
            files
                .edges
                .iter()
                .map(|edge| (edge.kind, edge.target.output_label()))
                .collect::<Vec<_>>(),
            [
                (QueryEdgeKind::Ordinary, "@dep//:z.txt".into()),
                (QueryEdgeKind::Ordinary, "@dep//:existing.txt".into()),
                (QueryEdgeKind::Ordinary, "@dep//:absent.txt".into()),
                (QueryEdgeKind::Ordinary, "@dep//other:cross.txt".into()),
            ]
        );
        let cross_label = QueryLabel::from_canonical_for_external_owner(
            cross_package,
            &canonical_repo,
            Some(&apparent_repo),
        );
        assert!(graph.nodes.get(&cross_label).is_none());
        assert!(
            files
                .attributes
                .iter()
                .all(|attribute| attribute.name != "visibility")
        );

        let omitted = graph.nodes.get(&label("omitted")).unwrap();
        assert_eq!(omitted.attributes.len(), 1);
        assert!(omitted.attributes[0].labels.is_empty());
        assert!(!omitted.attributes[0].explicit);

        let alias = graph.nodes.get(&label("files_alias")).unwrap();
        assert_eq!(alias.kind, QueryNodeKind::Rule("alias rule".into()));
        assert_eq!(
            alias
                .rule_capability
                .as_ref()
                .map(|capability| capability.rule_class.as_str()),
            Some("alias")
        );
        assert_eq!(alias.attributes.len(), 2);
        assert_eq!(alias.attributes[0].name, "actual");
        assert!(alias.attributes[0].explicit);
        assert_eq!(
            alias.attributes[0]
                .labels
                .iter()
                .map(QueryLabel::output_label)
                .collect::<Vec<_>>(),
            ["@dep//:files"]
        );
        assert_eq!(alias.attributes[1].name, "$config_dependencies");
        assert!(alias.attributes[1].labels.is_empty());
        assert_eq!(
            alias
                .edges
                .iter()
                .map(|edge| (edge.kind, edge.target.output_label()))
                .collect::<Vec<_>>(),
            [(QueryEdgeKind::Ordinary, "@dep//:files".into())]
        );
        assert_eq!(alias.label.to_string(), "@@dep+//:files_alias");
        assert_eq!(alias.label.output_label(), "@dep//:files_alias");
        assert!(
            alias
                .attributes
                .iter()
                .all(|attribute| attribute.name != "visibility")
        );

        let existing = graph.nodes.get(&label("existing.txt")).unwrap();
        assert_eq!(existing.kind, QueryNodeKind::SourceFile);
        assert_eq!(existing.effective_visibility, RuleVisibility::Public);
        assert_eq!(existing.visibility_source, VisibilitySource::AlwaysPublic);

        // This pure projection receives only loaded target metadata. The
        // undeclared source exists because `srcs` names it, with no source-path
        // observation or filesystem discovery.
        let absent = graph.nodes.get(&label("absent.txt")).unwrap();
        assert_eq!(absent.kind, QueryNodeKind::SourceFile);
        assert_eq!(absent.effective_visibility, RuleVisibility::Private);
        assert_eq!(absent.visibility_source, VisibilitySource::PackageDefault);
        assert!(absent.edges.is_empty());
        assert!(absent.attributes.is_empty());

        let build = graph.nodes.get(&label("BUILD.bazel")).unwrap();
        assert_eq!(build.build_file.as_ref(), "/external/dep+/BUILD.bazel");
        assert!(
            graph
                .nodes
                .values()
                .all(|node| Arc::ptr_eq(&build.build_file, &node.build_file))
        );
        assert!(Arc::ptr_eq(&build.edges, &existing.edges));
        assert!(Arc::ptr_eq(&build.edges, &absent.edges));
        assert!(Arc::ptr_eq(&build.attributes, &existing.attributes));
        assert!(Arc::ptr_eq(&build.attributes, &absent.attributes));
        assert_eq!(
            graph
                .nodes
                .keys()
                .map(|label| label.target())
                .collect::<Vec<_>>(),
            [
                "existing.txt",
                "files",
                "omitted",
                "files_alias",
                "BUILD.bazel",
                "z.txt",
                "absent.txt"
            ],
        );

        // Compare the same value with independently allocated copies of the
        // exact common fields. The memo's meter can then see the shared backing.
        let mut independent = project();
        let empty_node = independent.nodes.get(&label("BUILD.bazel")).unwrap();
        let empty_edges = empty_node.edges.clone();
        let empty_attributes = empty_node.attributes.clone();
        for node in independent.nodes.values_mut() {
            node.build_file = Arc::from(node.build_file.as_ref());
            if Arc::ptr_eq(&node.edges, &empty_edges) {
                node.edges = Arc::from([]);
            }
            if Arc::ptr_eq(&node.attributes, &empty_attributes) {
                node.attributes = Arc::from([]);
            }
        }
        assert_eq!(graph, independent);
        let quote = |graph: &UnconfiguredPackageGraph| {
            allocative::size_of_reachable_up_to(
                graph,
                1 << 20,
                1 << 15,
                &mut [std::ptr::null(); 256],
            )
            .unwrap()
        };
        assert!(
            quote(&independent) >= quote(&graph) + (graph.nodes.len() - 1) * build.build_file.len()
        );
    }

    #[tokio::test]
    async fn native_filegroup_selector_conditions_project_in_root_and_external_graphs() {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
        let workspace =
            std::env::temp_dir().join(format!("slug-query-filegroup-select-{nanos}-{serial}"));
        fs::create_dir_all(&workspace).unwrap();
        let module = workspace.join("MODULE.bazel");
        let build = workspace.join("BUILD.bazel");
        let module_source = "module(name = 'root')\n";
        let build_source = concat!(
            "config_setting(name = 'present', values = {'cpu': 'k8'})\n",
            "filegroup(name = 'selected', srcs = ['shared.txt', '//child:cross.txt'] + select({",
            "':present': ['first.txt', 'shared.txt'], ",
            "':missing': ['second.txt'], ",
            "'//child:cross_condition': [], ",
            "'//conditions:default': ['default.txt']}) + ",
            "select({':present': ['last.txt'], '//conditions:default': []}))\n",
            "filegroup(name = 'literal', srcs = ['literal.txt'])\n",
        );
        fs::write(&module, module_source).unwrap();
        fs::write(&build, build_source).unwrap();
        let files = [
            (module.clone(), module_source),
            (build.clone(), build_source),
        ];
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let mut updater = dice.updater();
        updater
            .changed_to(vec![(
                WorkspaceSnapshotKey {
                    workspace: workspace.clone(),
                },
                Arc::new(WorkspaceSnapshot {
                    files: Arc::new(
                        files
                            .iter()
                            .map(|(path, source)| {
                                (
                                    path.clone(),
                                    WorkspaceFileValue::Present(Arc::new((*source).to_owned())),
                                )
                            })
                            .collect(),
                    ),
                }),
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceRawSnapshotKey {
                    workspace: workspace.clone(),
                },
                Arc::new(WorkspaceRawSnapshot {
                    files: Arc::new(
                        files
                            .iter()
                            .map(|(path, source)| {
                                (
                                    path.clone(),
                                    WorkspaceRawFileValue::Present(Arc::from(source.as_bytes())),
                                )
                            })
                            .collect(),
                    ),
                }),
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceDirectorySnapshotKey {
                    workspace: workspace.clone(),
                },
                Arc::new(WorkspaceDirectorySnapshot {
                    directories: Arc::new(
                        [(
                            workspace.clone(),
                            WorkspaceDirectoryValue::present(
                                ["MODULE.bazel", "BUILD.bazel"]
                                    .into_iter()
                                    .map(|name| WorkspaceDirectoryEntry {
                                        name: name.into(),
                                        kind: WorkspaceDirectoryEntryKind::RegularFile,
                                    })
                                    .collect(),
                            ),
                        )]
                        .into_iter()
                        .collect(),
                    ),
                }),
            )])
            .unwrap();
        inject_root_module_request_inputs(
            &mut updater,
            &workspace,
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
        )
        .unwrap();
        let mut transaction = updater.commit().await;
        let loaded = BzlModuleEvaluator::new(&workspace)
            .unwrap()
            .evaluate_package(&mut transaction, &workspace)
            .await
            .unwrap();
        let root = super::package_graph_from_loaded(&workspace, Path::new(""), &loaded).unwrap();
        let canonical_repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent_repo = ApparentRepoName::new("dep").unwrap();
        let package = PackagePath::parse("").unwrap();
        let mut external_targets = loaded.targets.clone();
        for target in &mut external_targets {
            if let PackageTargetKind::Filegroup { srcs, .. } = &mut target.kind {
                *srcs = srcs
                    .iter()
                    .map(|source| {
                        source
                            .rebind_provisional_root_repository(&canonical_repo)
                            .unwrap()
                    })
                    .collect::<Vec<_>>()
                    .into();
            }
        }
        // This root-loaded fixture is reused under an external graph owner.
        // Supply the canonical native rows that real external Loading produces.
        let external_native_attributes = loaded
            .native_attributes
            .iter()
            .map(|entry| NativeTargetAttributes {
                target_index: entry.target_index,
                attributes: NativeRuleAttributes::new(
                    entry.attributes.class,
                    entry
                        .attributes
                        .iter()
                        .map(|(_, attribute)| NativeAttributeValue {
                            provenance: attribute.provenance,
                            value: attribute
                                .value
                                .rebind_provisional_root_labels(&canonical_repo)
                                .unwrap(),
                        })
                        .collect(),
                ),
            })
            .collect::<Vec<_>>();
        let external = external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            &loaded.build_file,
            &loaded.default_visibility,
            &external_targets,
            Some(&external_native_attributes),
        )
        .unwrap();

        let dependencies = super::project_external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            &loaded.build_file,
            &loaded.default_visibility,
            &external_targets,
            Some(&external_native_attributes),
            super::QueryGraphProjection::Dependencies,
        )
        .unwrap();
        assert!(external.nodes.values().any(|node| !node.attributes.is_empty()));
        assert_eq!(external.nodes.len(), dependencies.nodes.len());
        for ((full_label, full), (label, node)) in
            external.nodes.iter().zip(dependencies.nodes.iter())
        {
            assert!(node.attributes.is_empty());
            assert_eq!(full_label.receipt_routing(), label.receipt_routing());
            assert_eq!(full.build_file, node.build_file);
            assert_eq!(full.kind, node.kind);
            assert_eq!(full.rule_capability, node.rule_capability);
            assert!(full
                .edges
                .iter()
                .map(|edge| (edge.kind, edge.target.receipt_routing()))
                .eq(node.edges.iter().map(|edge| (edge.kind, edge.target.receipt_routing()))));
        }

        for (graph, label, prefix) in [
            (&root, QueryLabel::parse_root("//:selected").unwrap(), "//"),
            (
                &external,
                QueryLabel::in_external_package(
                    &canonical_repo,
                    &apparent_repo,
                    &package,
                    "selected",
                )
                .unwrap(),
                "@dep//",
            ),
        ] {
            let selected = graph.nodes.get(&label).unwrap();
            let edge_rows = selected
                .edges
                .iter()
                .map(|edge| (edge.kind, edge.target.output_label().to_string()))
                .collect::<Vec<_>>();
            assert_eq!(
                edge_rows,
                [
                    (QueryEdgeKind::Ordinary, format!("{prefix}:shared.txt")),
                    (QueryEdgeKind::Ordinary, format!("{prefix}child:cross.txt")),
                    (QueryEdgeKind::Ordinary, format!("{prefix}:first.txt")),
                    (QueryEdgeKind::Ordinary, format!("{prefix}:second.txt")),
                    (QueryEdgeKind::Ordinary, format!("{prefix}:default.txt")),
                    (QueryEdgeKind::Ordinary, format!("{prefix}:last.txt")),
                    (
                        QueryEdgeKind::SelectorCondition,
                        format!("{prefix}:present")
                    ),
                    (
                        QueryEdgeKind::SelectorCondition,
                        format!("{prefix}:missing")
                    ),
                    (
                        QueryEdgeKind::SelectorCondition,
                        format!("{prefix}child:cross_condition"),
                    ),
                ]
            );
            let srcs = selected
                .attributes
                .iter()
                .find(|attribute| attribute.name == "srcs")
                .unwrap();
            assert!(srcs.explicit);
            assert_eq!(
                srcs.labels
                    .iter()
                    .map(|source| source.output_label().to_string())
                    .collect::<Vec<_>>(),
                [
                    format!("{prefix}:shared.txt"),
                    format!("{prefix}child:cross.txt"),
                    format!("{prefix}:first.txt"),
                    format!("{prefix}:shared.txt"),
                    format!("{prefix}:second.txt"),
                    format!("{prefix}:default.txt"),
                    format!("{prefix}:last.txt"),
                ]
            );
            assert!(matches!(
                srcs.value.as_ref().map(|value| &value.value),
                Some(CoercedAttributeValue::Concatenation(_, _))
            ));
            assert_eq!(
                graph
                    .nodes
                    .get(
                        &QueryLabel::in_owner_package(&label.owner_identity().unwrap(), "missing")
                            .unwrap()
                    )
                    .unwrap()
                    .kind,
                QueryNodeKind::SourceFile
            );
            assert!(
                graph
                    .nodes
                    .get(&selected.edges.last().unwrap().target)
                    .is_none()
            );
            let literal = graph
                .nodes
                .values()
                .find(|node| node.label.target() == "literal")
                .unwrap();
            assert!(
                literal
                    .edges
                    .iter()
                    .all(|edge| edge.kind == QueryEdgeKind::Ordinary)
            );
        }

        let selected_index = external_targets
            .iter()
            .position(|target| target.name == "selected")
            .unwrap() as u32;
        let foreign_native_attributes = external_native_attributes
            .iter()
            .cloned()
            .map(|mut entry| {
                if entry.target_index == selected_index {
                    entry.attributes = NativeRuleAttributes::new(
                        entry.attributes.class,
                        entry
                            .attributes
                            .iter()
                            .map(|(schema, attribute)| {
                                if schema.query_name() == "$config_dependencies" {
                                    NativeAttributeValue {
                                        provenance: AttributeProvenance::Explicit,
                                        value: CoercedAttributeValue::label_list([
                                            CanonicalLabel::parse("@@//main:condition").unwrap(),
                                        ]),
                                    }
                                } else {
                                    attribute.clone()
                                }
                            })
                            .collect(),
                    );
                }
                entry
            })
            .collect::<Vec<_>>();
        let error = external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            &loaded.build_file,
            &loaded.default_visibility,
            &external_targets,
            Some(&foreign_native_attributes),
        )
        .unwrap_err();
        assert_eq!(error.error_kind(), "unsupported_feature");
        assert!(
            error
                .to_string()
                .contains("foreign repository selector condition is deferred")
        );
        assert!(error.to_string().contains("@@//main:condition"));
    }

    #[test]
    fn external_aliases_keep_resolved_routes_and_nonvisible_actuals() {
        let canonical_repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent_repo = ApparentRepoName::new("dep").unwrap();
        let package = PackagePath::parse("").unwrap();
        let owner = PackageIdentifier::new(canonical_repo.clone(), package.clone());
        let missing =
            ResolvedOptionLabel::parse_with_package_context("@missing//:toolchain", &owner, &[])
                .unwrap();
        assert!(missing.canonical().is_none());
        let foreign = CanonicalLabel::parse("@@foreign+//:real").unwrap();
        let targets = [
            PackageTarget {
                name: "independent".to_owned(),
                kind: PackageTargetKind::Filegroup {
                    srcs: Arc::from([]),
                    srcs_explicit: false,
                },
                visibility: VisibilitySource::PackageDefault,
            },
            PackageTarget {
                name: "latent".to_owned(),
                kind: PackageTargetKind::Alias {
                    actual: AliasActual::NonVisible(Arc::new(missing.clone())),
                },
                visibility: VisibilitySource::PackageDefault,
            },
            PackageTarget {
                name: "foreign".to_owned(),
                kind: PackageTargetKind::Alias {
                    actual: AliasActual::Visible(CoercedAttributeValue::label(foreign.clone())),
                },
                visibility: VisibilitySource::PackageDefault,
            },
        ];
        let graph = external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            Path::new("/external/dep+/BUILD.bazel"),
            &RuleVisibility::Private,
            &targets,
            None,
        )
        .unwrap();
        let label = |name| {
            QueryLabel::in_external_package(&canonical_repo, &apparent_repo, &package, name)
                .unwrap()
        };
        let independent = graph.nodes.get(&label("independent")).unwrap();
        assert_eq!(
            independent.kind,
            QueryNodeKind::Rule("filegroup rule".into())
        );

        let latent = graph.nodes.get(&label("latent")).unwrap();
        assert_eq!(
            latent.kind,
            QueryNodeKind::DeferredAlias(QueryDeferredAliasActual::NonVisible(Arc::new(missing)))
        );
        assert!(latent.kind.is_rule());
        assert!(latent.edges.is_empty());
        assert!(latent.attributes.is_empty());
        assert_eq!(latent.rule_capability.as_ref().unwrap().rule_class, "alias");
        assert!(
            match &latent.kind {
                QueryNodeKind::DeferredAlias(actual) => actual.error(&latent.label).to_string(),
                _ => unreachable!(),
            }
            .contains("unknown repo 'missing' requested from @@dep+")
        );

        let foreign_alias = graph.nodes.get(&label("foreign")).unwrap();
        assert_eq!(foreign_alias.kind, QueryNodeKind::Rule("alias rule".into()));
        let [edge] = foreign_alias.edges.as_ref() else {
            panic!("expected one alias edge: {:?}", foreign_alias.edges);
        };
        assert_eq!(edge.kind, QueryEdgeKind::Ordinary);
        assert_eq!(edge.target.output_label(), foreign.to_string());
        let owner = edge.target.owner_identity().unwrap();
        assert_eq!(owner.canonical_repo(), Some(foreign.package().repo()));
        assert!(owner.apparent_repo().is_none());
        assert_eq!(graph.nodes.len(), 4);
    }

    #[test]
    fn external_test_suite_projection_retains_membership_metadata_and_cycles() {
        let canonical_repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent_repo = ApparentRepoName::new("dep").unwrap();
        let package = PackagePath::parse("").unwrap();
        let source = |target| CanonicalLabel::parse(&format!("@@dep+//:{target}")).unwrap();
        let suite = |name: &str, membership, tags: &[&str], visibility| PackageTarget {
            name: name.to_owned(),
            kind: PackageTargetKind::TestSuite {
                membership,
                tags: tags
                    .iter()
                    .map(|tag| (*tag).into())
                    .collect::<Vec<_>>()
                    .into(),
            },
            visibility,
        };
        let targets = vec![
            suite(
                "omitted",
                TestSuiteMembership::Implicit {
                    members: Arc::from([]),
                    tests_explicit: false,
                },
                &[],
                VisibilitySource::PackageDefault,
            ),
            suite(
                "empty",
                TestSuiteMembership::Implicit {
                    members: Arc::from([]),
                    tests_explicit: true,
                },
                &["a", "manual"],
                VisibilitySource::AlwaysPublic,
            ),
            suite(
                "parent",
                TestSuiteMembership::Explicit {
                    tests: Arc::from([source("empty")]),
                },
                &[],
                VisibilitySource::PackageDefault,
            ),
            suite(
                "cycle_a",
                TestSuiteMembership::Explicit {
                    tests: Arc::from([source("cycle_b")]),
                },
                &[],
                VisibilitySource::PackageDefault,
            ),
            suite(
                "cycle_b",
                TestSuiteMembership::Explicit {
                    tests: Arc::from([source("cycle_a")]),
                },
                &[],
                VisibilitySource::PackageDefault,
            ),
        ];
        let graph = external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            Path::new("/external/dep+/BUILD.bazel"),
            &RuleVisibility::Private,
            &targets,
            None,
        )
        .unwrap();
        let label = |target| {
            QueryLabel::in_external_package(&canonical_repo, &apparent_repo, &package, target)
                .unwrap()
        };
        let omitted = graph.nodes.get(&label("omitted")).unwrap();
        let empty = graph.nodes.get(&label("empty")).unwrap();
        assert_eq!(
            graph.nodes.len(),
            6,
            "only BUILD plus declared suites exist"
        );
        assert_eq!(omitted.kind, QueryNodeKind::Rule("test_suite rule".into()));
        assert_eq!(omitted.label.to_string(), "@@dep+//:omitted");
        assert_eq!(omitted.label.output_label(), "@dep//:omitted");
        assert_eq!(
            omitted.rule_capability.as_ref().map(|capability| (
                &capability.rule_class,
                capability.executable,
                capability.test_kind
            )),
            Some((&"test_suite".into(), false, Some(TestRuleKind::Suite)))
        );
        assert_eq!(omitted.attributes.len(), 2);
        assert_eq!(omitted.attributes[0].name, "tests");
        assert!(!omitted.attributes[0].explicit);
        assert!(omitted.attributes[0].labels.is_empty());
        assert_eq!(omitted.attributes[1].name, "$implicit_tests");
        assert!(omitted.attributes[1].explicit);
        assert!(omitted.attributes[1].labels.is_empty());
        assert!(omitted.edges.is_empty());
        assert!(
            omitted
                .attributes
                .iter()
                .all(|attribute| attribute.name != "visibility")
        );

        assert!(empty.attributes[0].explicit);
        assert!(empty.attributes[1].explicit);
        assert_eq!(empty.effective_visibility, RuleVisibility::Public);
        assert_eq!(
            empty.test_metadata.as_ref().unwrap().tags.as_ref(),
            ["a", "manual"]
        );
        assert!(empty.test_metadata.as_ref().unwrap().manual);
        assert!(empty.test_metadata.as_ref().unwrap().size.is_none());

        for (suite_name, member) in [
            ("parent", "empty"),
            ("cycle_a", "cycle_b"),
            ("cycle_b", "cycle_a"),
        ] {
            let node = graph.nodes.get(&label(suite_name)).unwrap();
            assert_eq!(
                node.attributes[0]
                    .labels
                    .iter()
                    .map(|label| label.output_label().to_string())
                    .collect::<Vec<_>>(),
                [format!("@dep//:{member}")]
            );
            assert_eq!(
                node.edges
                    .iter()
                    .map(|edge| (edge.kind, edge.target.output_label().to_string()))
                    .collect::<Vec<_>>(),
                [(QueryEdgeKind::Ordinary, format!("@dep//:{member}"))]
            );
        }
    }

    #[test]
    fn external_test_suite_projection_rejects_unsupported_members_before_source_synthesis() {
        let canonical_repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent_repo = ApparentRepoName::new("dep").unwrap();
        let package = PackagePath::parse("").unwrap();
        let source = |label| CanonicalLabel::parse(label).unwrap();
        let project = |member: CanonicalLabel, other: PackageTargetKind| {
            external_package_graph_from_targets(
                &canonical_repo,
                &apparent_repo,
                &package,
                Path::new("/external/dep+/BUILD.bazel"),
                &RuleVisibility::Private,
                &[
                    PackageTarget {
                        name: "suite".to_owned(),
                        kind: PackageTargetKind::TestSuite {
                            membership: TestSuiteMembership::Explicit {
                                tests: Arc::from([member]),
                            },
                            tags: Arc::from([]),
                        },
                        visibility: VisibilitySource::PackageDefault,
                    },
                    PackageTarget {
                        name: "member".to_owned(),
                        kind: other,
                        visibility: VisibilitySource::PackageDefault,
                    },
                ],
                None,
            )
        };
        let non_suite =
            project(source("@@dep+//:member"), PackageTargetKind::ExportedFile).unwrap_err();
        assert!(
            non_suite
                .to_string()
                .contains("test_suite non-suite member is deferred")
        );
        let unresolved =
            project(source("@@dep+//:missing"), PackageTargetKind::ExportedFile).unwrap_err();
        assert!(
            unresolved
                .to_string()
                .contains("test_suite unresolved member is deferred")
        );
        let cross_package = project(
            source("@@dep+//other:member"),
            PackageTargetKind::ExportedFile,
        )
        .unwrap_err();
        assert!(
            cross_package
                .to_string()
                .contains("test_suite cross-package member is deferred")
        );
        let named_repository =
            project(source("@@other+//:member"), PackageTargetKind::ExportedFile).unwrap_err();
        assert!(
            named_repository
                .to_string()
                .contains("test_suite named-repository member is deferred")
        );
        let nonempty_implicit = external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            Path::new("/external/dep+/BUILD.bazel"),
            &RuleVisibility::Private,
            &[PackageTarget {
                name: "implicit".to_owned(),
                kind: PackageTargetKind::TestSuite {
                    membership: TestSuiteMembership::Implicit {
                        members: Arc::from([source("@@dep+//:member")]),
                        tests_explicit: false,
                    },
                    tags: Arc::from([]),
                },
                visibility: VisibilitySource::PackageDefault,
            }],
            None,
        )
        .unwrap_err();
        assert!(
            nonempty_implicit
                .to_string()
                .contains("test_suite implicit tests are deferred")
        );
    }

    #[test]
    fn external_package_group_projection_retains_opaque_contents_and_include_cycles() {
        let canonical_repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent_repo = ApparentRepoName::new("dep").unwrap();
        let package = PackagePath::parse("").unwrap();
        let source = |target| CanonicalLabel::parse(&format!("@@dep+//:{target}")).unwrap();
        let contents = Arc::new(slug_loading_v2::PackageGroupContents::default());
        let group = |name: &str, includes: Vec<CanonicalLabel>| PackageTarget {
            name: name.to_owned(),
            kind: PackageTargetKind::PackageGroup {
                contents: contents.clone(),
                includes: includes.into(),
            },
            // Package groups are always public in loaded Bazel metadata. Use
            // package default here to prove the external projection preserves
            // their native public-node convention rather than default rules.
            visibility: VisibilitySource::PackageDefault,
        };
        let graph = external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            Path::new("/external/dep+/BUILD.bazel"),
            &RuleVisibility::Private,
            &[
                group("empty", vec![]),
                group("leaf", vec![]),
                group("parent", vec![source("leaf"), source("leaf")]),
                group("cycle_a", vec![source("cycle_b")]),
                group("cycle_b", vec![source("cycle_a")]),
            ],
            None,
        )
        .unwrap();
        let label = |target| {
            QueryLabel::in_external_package(&canonical_repo, &apparent_repo, &package, target)
                .unwrap()
        };
        let empty = graph.nodes.get(&label("empty")).unwrap();
        assert_eq!(
            graph.nodes.len(),
            6,
            "only BUILD plus declared groups exist"
        );
        assert_eq!(empty.kind, QueryNodeKind::PackageGroup);
        assert_eq!(empty.label.to_string(), "@@dep+//:empty");
        assert_eq!(empty.label.output_label(), "@dep//:empty");
        assert!(empty.rule_capability.is_none());
        assert!(empty.test_metadata.is_none());
        assert!(empty.attributes.is_empty());
        assert!(empty.edges.is_empty());
        assert_eq!(empty.effective_visibility, RuleVisibility::Public);
        assert_eq!(empty.visibility_source, VisibilitySource::AlwaysPublic);
        assert_eq!(
            empty.package_group_contents.as_ref().unwrap().as_ref(),
            contents.as_ref()
        );

        let parent = graph.nodes.get(&label("parent")).unwrap();
        assert_eq!(
            parent.package_group_contents.as_ref().unwrap().as_ref(),
            contents.as_ref()
        );
        assert_eq!(
            parent
                .edges
                .iter()
                .map(|edge| (edge.kind, edge.target.output_label().to_string()))
                .collect::<Vec<_>>(),
            [
                (QueryEdgeKind::PackageGroupInclude, "@dep//:leaf".to_owned()),
                (QueryEdgeKind::PackageGroupInclude, "@dep//:leaf".to_owned()),
            ]
        );
        for (group_name, include) in [("cycle_a", "cycle_b"), ("cycle_b", "cycle_a")] {
            let node = graph.nodes.get(&label(group_name)).unwrap();
            assert_eq!(
                node.edges
                    .iter()
                    .map(|edge| (edge.kind, edge.target.output_label().to_string()))
                    .collect::<Vec<_>>(),
                [(
                    QueryEdgeKind::PackageGroupInclude,
                    format!("@dep//:{include}"),
                )]
            );
        }
    }

    #[test]
    fn external_package_group_projection_rejects_unsupported_includes_before_source_synthesis() {
        let canonical_repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent_repo = ApparentRepoName::new("dep").unwrap();
        let package = PackagePath::parse("").unwrap();
        let source = |label| CanonicalLabel::parse(label).unwrap();
        let contents = Arc::new(slug_loading_v2::PackageGroupContents::default());
        let project = |include: CanonicalLabel, other: PackageTargetKind| {
            external_package_graph_from_targets(
                &canonical_repo,
                &apparent_repo,
                &package,
                Path::new("/external/dep+/BUILD.bazel"),
                &RuleVisibility::Private,
                &[
                    PackageTarget {
                        name: "group".to_owned(),
                        kind: PackageTargetKind::PackageGroup {
                            contents: contents.clone(),
                            includes: Arc::from([include]),
                        },
                        visibility: VisibilitySource::AlwaysPublic,
                    },
                    PackageTarget {
                        name: "member".to_owned(),
                        kind: other,
                        visibility: VisibilitySource::PackageDefault,
                    },
                ],
                None,
            )
        };
        let missing =
            project(source("@@dep+//:missing"), PackageTargetKind::ExportedFile).unwrap_err();
        assert!(
            missing
                .to_string()
                .contains("package_group missing include is deferred")
        );
        let non_group =
            project(source("@@dep+//:member"), PackageTargetKind::ExportedFile).unwrap_err();
        assert!(
            non_group
                .to_string()
                .contains("package_group non-package-group include is deferred")
        );
        let alias = project(
            source("@@dep+//:member"),
            PackageTargetKind::Alias {
                actual: AliasActual::Visible(CoercedAttributeValue::label(source(
                    "@@dep+//:source.txt",
                ))),
            },
        )
        .unwrap_err();
        assert!(
            alias
                .to_string()
                .contains("package_group alias include is deferred")
        );
        let cross_package = project(
            source("@@dep+//other:member"),
            PackageTargetKind::ExportedFile,
        )
        .unwrap_err();
        assert!(
            cross_package
                .to_string()
                .contains("package_group cross-package include is deferred")
        );
        let named_repository =
            project(source("@@other+//:member"), PackageTargetKind::ExportedFile).unwrap_err();
        assert!(
            named_repository
                .to_string()
                .contains("package_group named-repository include is deferred")
        );
        let unsupported = external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            Path::new("/external/dep+/BUILD.bazel"),
            &RuleVisibility::Private,
            &[PackageTarget {
                name: "generated.txt".to_owned(),
                kind: PackageTargetKind::GeneratedFile {
                    label: source("@@dep+//:generated.txt"),
                    generating_rule: "producer".into(),
                },
                visibility: VisibilitySource::PackageDefault,
            }],
            None,
        )
        .unwrap_err();
        assert!(
            unsupported
                .to_string()
                .contains("external repository rule graph is deferred")
        );
        let genrule = external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            Path::new("/external/dep+/BUILD.bazel"),
            &RuleVisibility::Private,
            &[PackageTarget {
                name: "generated".to_owned(),
                kind: genrule_kind("@@dep+//:generated.out"),
                visibility: VisibilitySource::PackageDefault,
            }],
            None,
        )
        .unwrap_err();
        assert_eq!(genrule.to_string(), GENRULE_QUERY_ERROR);
    }

    #[tokio::test]
    async fn external_package_group_projection_retains_loaded_nonempty_contents_opaquely() {
        static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let serial = NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed);
        let workspace =
            std::env::temp_dir().join(format!("slug-external-package-group-{nanos}-{serial}",));
        fs::create_dir_all(&workspace).unwrap();
        let module = workspace.join("MODULE.bazel");
        let build = workspace.join("BUILD.bazel");
        let module_source = "module(name = \"dep\")\n";
        let build_source = "package_group(name = \"pg_empty\")\npackage_group(name = \"pg_nonempty\", packages = [\"//pkg\", \"//tree/...\", \"-//blocked\", \"-//blocked_tree/...\", \"public\", \"private\"])\n";
        fs::write(&module, module_source).unwrap();
        fs::write(&build, build_source).unwrap();

        let files = WorkspaceSnapshot {
            files: Arc::new(
                [
                    (
                        module.clone(),
                        WorkspaceFileValue::Present(Arc::new(module_source.to_owned())),
                    ),
                    (
                        build.clone(),
                        WorkspaceFileValue::Present(Arc::new(build_source.to_owned())),
                    ),
                ]
                .into_iter()
                .collect(),
            ),
        };
        let raw_files = Arc::new(WorkspaceRawSnapshot {
            files: Arc::new(
                [
                    (
                        module.clone(),
                        WorkspaceRawFileValue::Present(Arc::from(module_source.as_bytes())),
                    ),
                    (
                        build.clone(),
                        WorkspaceRawFileValue::Present(Arc::from(build_source.as_bytes())),
                    ),
                ]
                .into_iter()
                .collect(),
            ),
        });
        let directories = WorkspaceDirectorySnapshot {
            directories: Arc::new(
                [(
                    workspace.clone(),
                    WorkspaceDirectoryValue::present(vec![
                        WorkspaceDirectoryEntry {
                            name: "MODULE.bazel".into(),
                            kind: WorkspaceDirectoryEntryKind::RegularFile,
                        },
                        WorkspaceDirectoryEntry {
                            name: "BUILD.bazel".into(),
                            kind: WorkspaceDirectoryEntryKind::RegularFile,
                        },
                    ]),
                )]
                .into_iter()
                .collect(),
            ),
        };
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let mut updater = dice.updater();
        updater
            .changed_to(vec![(
                WorkspaceSnapshotKey {
                    workspace: workspace.clone(),
                },
                Arc::new(files),
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceRawSnapshotKey {
                    workspace: workspace.clone(),
                },
                raw_files,
            )])
            .unwrap();
        updater
            .changed_to(vec![(
                WorkspaceDirectorySnapshotKey {
                    workspace: workspace.clone(),
                },
                Arc::new(directories),
            )])
            .unwrap();
        inject_root_module_request_inputs(
            &mut updater,
            &workspace,
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
        )
        .unwrap();
        let mut transaction = updater.commit().await;
        let loaded = BzlModuleEvaluator::new(&workspace)
            .unwrap()
            .evaluate_package(&mut transaction, &workspace)
            .await
            .unwrap();
        let canonical_repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent_repo = ApparentRepoName::new("dep").unwrap();
        let package = PackagePath::parse("").unwrap();
        let graph = external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            &loaded.build_file,
            &loaded.default_visibility,
            &loaded.targets,
            Some(&loaded.native_attributes),
        )
        .unwrap();
        let label = |target| {
            QueryLabel::in_external_package(&canonical_repo, &apparent_repo, &package, target)
                .unwrap()
        };
        let empty = graph
            .nodes
            .get(&label("pg_empty"))
            .unwrap()
            .package_group_contents
            .as_ref()
            .unwrap();
        assert!(empty.exact_positive().is_empty());
        assert!(empty.subtree_positive().is_empty());
        assert!(!empty.positive_all());
        assert!(empty.exact_negative().is_empty());
        assert!(empty.subtree_negative().is_empty());
        assert!(!empty.has_private());

        // Inspect only the retained representation; do not call
        // `contains_package` or otherwise evaluate package-group contents in
        // an external repository identity context.
        let nonempty = graph
            .nodes
            .get(&label("pg_nonempty"))
            .unwrap()
            .package_group_contents
            .as_ref()
            .unwrap();
        assert_eq!(nonempty.exact_positive().len(), 1);
        assert_eq!(nonempty.subtree_positive().len(), 1);
        assert!(nonempty.positive_all());
        assert_eq!(nonempty.exact_negative().len(), 1);
        assert_eq!(nonempty.subtree_negative().len(), 1);
        assert!(nonempty.has_private());
        fs::remove_dir_all(&workspace).unwrap();
    }

    #[test]
    fn external_alias_actual_validation_rejects_chains_and_build_destinations() {
        let canonical_repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent_repo = ApparentRepoName::new("dep").unwrap();
        let package = PackagePath::parse("").unwrap();
        let source = |target| CanonicalLabel::parse(&format!("@@dep+//:{target}")).unwrap();
        let project = |targets: Vec<PackageTarget>| {
            external_package_graph_from_targets(
                &canonical_repo,
                &apparent_repo,
                &package,
                Path::new("/external/dep+/BUILD.bazel"),
                &RuleVisibility::Private,
                &targets,
                None,
            )
        };

        let label = |target| {
            QueryLabel::in_external_package(&canonical_repo, &apparent_repo, &package, target)
                .unwrap()
        };
        let validate = |graph: &UnconfiguredPackageGraph, alias, actual| {
            validate_external_alias_actual(
                graph.nodes.get(&label(alias)).unwrap(),
                graph.nodes.get(&label(actual)).unwrap(),
            )
        };
        let chain = project(vec![
            PackageTarget {
                name: "first".to_owned(),
                kind: PackageTargetKind::Alias {
                    actual: AliasActual::Visible(CoercedAttributeValue::label(source("second"))),
                },
                visibility: VisibilitySource::PackageDefault,
            },
            PackageTarget {
                name: "second".to_owned(),
                kind: PackageTargetKind::Alias {
                    actual: AliasActual::Visible(CoercedAttributeValue::label(source(
                        "source.txt",
                    ))),
                },
                visibility: VisibilitySource::PackageDefault,
            },
        ])
        .unwrap();
        let chain = validate(&chain, "first", "second").unwrap_err();
        assert!(
            chain
                .to_string()
                .contains("external repository alias chains are deferred"),
            "{chain}"
        );

        let build_destination = project(vec![PackageTarget {
            name: "to_build".to_owned(),
            kind: PackageTargetKind::Alias {
                actual: AliasActual::Visible(CoercedAttributeValue::Selector {
                    no_match_error: None,
                    branches: Arc::from([(
                        source("condition"),
                        Arc::new(CoercedAttributeValue::label(source("valid.txt"))),
                    )]),
                    default: Some(Arc::new(CoercedAttributeValue::label(source(
                        "BUILD.bazel",
                    )))),
                }),
            },
            visibility: VisibilitySource::PackageDefault,
        }])
        .unwrap();
        let build_destination =
            validate(&build_destination, "to_build", "BUILD.bazel").unwrap_err();
        assert!(
            build_destination
                .to_string()
                .contains("external repository alias actual destination is deferred"),
            "{build_destination}"
        );
    }

    #[test]
    fn external_configurable_alias_restores_same_owner_route() {
        let canonical_repo = CanonicalRepoName::new("dep+").unwrap();
        let apparent_repo = ApparentRepoName::new("dep").unwrap();
        let package = PackagePath::parse("").unwrap();
        let provisional = |target| CanonicalLabel::parse(&format!("@@//:{target}")).unwrap();
        let mut targets = ["condition", "left", "right"]
            .into_iter()
            .map(|name| PackageTarget {
                name: name.to_owned(),
                kind: PackageTargetKind::ExportedFile,
                visibility: VisibilitySource::AlwaysPublic,
            })
            .collect::<Vec<_>>();
        targets.push(PackageTarget {
            name: "selected".to_owned(),
            kind: PackageTargetKind::Alias {
                actual: AliasActual::Visible(CoercedAttributeValue::Selector {
                    no_match_error: None,
                    branches: Arc::from([(
                        provisional("condition"),
                        Arc::new(CoercedAttributeValue::label(provisional("left"))),
                    )]),
                    default: Some(Arc::new(CoercedAttributeValue::label(provisional("right")))),
                }),
            },
            visibility: VisibilitySource::AlwaysPublic,
        });
        let graph = external_package_graph_from_targets(
            &canonical_repo,
            &apparent_repo,
            &package,
            Path::new("/external/dep+/BUILD.bazel"),
            &RuleVisibility::Private,
            &targets,
            None,
        )
        .unwrap();
        let alias = graph
            .nodes
            .values()
            .find(|node| node.label.output_label().to_string() == "@dep//:selected")
            .unwrap();
        assert_eq!(
            alias
                .edges
                .iter()
                .map(|edge| (edge.kind, edge.target.output_label().to_string()))
                .collect::<Vec<_>>(),
            [
                (QueryEdgeKind::Ordinary, "@dep//:left".to_owned()),
                (QueryEdgeKind::Ordinary, "@dep//:right".to_owned()),
                (QueryEdgeKind::SelectorCondition, "@dep//:condition".to_owned()),
            ]
        );
        assert!(matches!(
            alias.attributes[0].value.as_ref().map(|value| &value.value),
            Some(CoercedAttributeValue::Selector { .. })
        ));
    }
}
