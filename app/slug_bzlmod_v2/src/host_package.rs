/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory or the Apache License, Version 2.0
 * found in the LICENSE-APACHE file in the root directory. You may select,
 * at your option, one of the above-listed licenses.
 */

#![allow(dead_code)] // Dormant until the later Host root-module packets.

use std::ffi::OsStr;
#[cfg(unix)]
use std::ffi::OsString;
use std::fmt;
use std::hash::Hash;
use std::hash::Hasher;
use std::ops::ControlFlow;
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::Arc;

use allocative::Allocative;
use compact_str::CompactString;
use dice::CancellableResult;
use dice::DiceComputations;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;
use slug_identity_v2::CanonicalRepoName;
use slug_identity_v2::PackageIdentifier;
use slug_identity_v2::PackagePath;
use slug_identity_v2::TargetName;
use slug_workspace_v2::NeedPathObservations;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::ObservedPathFrontierError;
use slug_workspace_v2::PathDirectoryEntries;
use slug_workspace_v2::PathDirectoryEntryKind;
use slug_workspace_v2::PathDirectoryListing;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathOutcome;
use slug_workspace_v2::PathResolutionError;
use slug_workspace_v2::ResolvedPathKey;
use slug_workspace_v2::ResolvedPathObservationKey;
use slug_workspace_v2::ResolvedPathState;

use crate::RootPackageLookupInputsProjectionKey;
use crate::RootPackagePolicyProjectionError;
use crate::RootRepositoryRoute;
use crate::RootRepositorySource;
use crate::host_file::HostFileBytes;
use crate::host_file::HostFileBytesKey;
use crate::host_file::HostFileBytesObservationKey;
use crate::host_file::HostFileError;
use crate::package_policy::CanonicalDeletedPackagesProjectionKey;
use crate::repo_file::HostRepoFileKey;
use crate::repo_file::HostRepoFileObservationKey;
use crate::repo_file::HostRouteRepoFileKey;
use crate::repo_file::HostRouteRepoFileObservationKey;
use crate::repository_ignore::HostRepositoryIgnoreError;
use crate::repository_ignore::HostRepositoryIgnoreKey;
use crate::repository_ignore::HostRepositoryIgnoreObservationKey;
use crate::repository_ignore::HostRouteRepositoryIgnoreKey;
use crate::repository_ignore::HostRouteRepositoryIgnoreObservationKey;
use crate::source_preparation::DirectLocalModuleSupport;
use crate::source_preparation::DirectLocalModuleSupportError;
use crate::source_preparation::DirectLocalUnsupportedCycle;
use crate::source_preparation::HostCanonicalRepositorySourceInput;
use crate::source_preparation::HostRepositoryDirectoryListingError;
use crate::source_preparation::HostRepositoryDirectoryListingKey;
use crate::source_preparation::HostRepositoryDirectoryListingObservationKey;
use crate::source_preparation::HostRepositoryPathKey;
use crate::source_preparation::HostRepositoryPathObservationKey;
use crate::source_preparation::HostRepositorySourceFileKey;
use crate::source_preparation::HostRepositorySourceFileObservationKey;
use crate::source_preparation::HostRepositorySourceFileValue;
use crate::source_preparation::HostRepositorySourceObservation;
use crate::source_preparation::HostRepositorySourceObservationError;
use crate::source_preparation::HostRepositorySourceRoute;
use crate::source_preparation::RepositorySourceFileError;
use crate::source_preparation::SourcePreparationNeeds;
use crate::source_preparation::SourcePreparationOutcome;
use crate::source_preparation::direct_local_module_support;
use crate::source_preparation::direct_local_module_support_observed;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative, Dupe)]
pub(crate) enum HostBuildFileName {
    BuildDotBazel,
    Build,
}

impl HostBuildFileName {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::BuildDotBazel => "BUILD.bazel",
            Self::Build => "BUILD",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) struct HostPackage {
    /// The selected package-path entry. Consumers append package and target.
    package_root: NormalizedAbsolutePath,
    build_file_name: HostBuildFileName,
}

impl HostPackage {
    pub(crate) fn package_root(&self) -> &NormalizedAbsolutePath {
        &self.package_root
    }

    pub(crate) fn build_file_name(&self) -> HostBuildFileName {
        self.build_file_name
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) enum HostRootPackageLookup {
    Package(HostPackage),
    NoBuildFile,
    Deleted,
    InvalidPackageName { message: Arc<str> },
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum HostRootPackageLookupError {
    PolicyInput(RootPackagePolicyProjectionError),
    RepositoryIgnore(HostRepositoryIgnoreError),
    Resolution {
        logical_path: NormalizedAbsolutePath,
        error: PathResolutionError,
    },
}

impl fmt::Display for HostRootPackageLookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PolicyInput(error) => error.fmt(f),
            Self::RepositoryIgnore(error) => error.fmt(f),
            Self::Resolution {
                logical_path,
                error,
            } => write!(
                f,
                "failed to resolve package marker {}: {error:?}",
                logical_path.as_path().display()
            ),
        }
    }
}

impl std::error::Error for HostRootPackageLookupError {}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct HostRootPackageLookupKey {
    workspace: NormalizedAbsolutePath,
    package: PackagePath,
}

impl HostRootPackageLookupKey {
    pub(crate) fn new(workspace: NormalizedAbsolutePath, package: PackagePath) -> Self {
        Self { workspace, package }
    }
}

impl fmt::Display for HostRootPackageLookupKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "host-root-package-lookup:{}//{}",
            self.workspace, self.package
        )
    }
}

pub(crate) fn invalid_package_name(package: &PackagePath) -> Option<Arc<str>> {
    let value = package.as_str();
    if !value
        .bytes()
        .all(|byte| (b' '..=b'~').contains(&byte) && !matches!(byte, b':' | b'\\'))
    {
        let reason = r##"package names may contain A-Z, a-z, 0-9, or any of ' !"#$%&'()*+,-./;<=>?[]^_`{|}~' (any ASCII character except 0-31, 127, ':', or '\')"##;
        return Some(Arc::from(format!(
            "Invalid package name '{value}': {reason}"
        )));
    }
    if value
        .split('/')
        .any(|component| !component.is_empty() && component.bytes().all(|byte| byte == b'.'))
    {
        return Some(Arc::from(format!(
            "Invalid package name '{value}': package name component contains only '.' characters"
        )));
    }
    None
}

impl Key for HostRootPackageLookupKey {
    type Value = PathOutcome<Arc<Result<HostRootPackageLookup, HostRootPackageLookupError>>>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let inputs = match ctx
            .compute_cancellable(&RootPackageLookupInputsProjectionKey::new(
                self.workspace.dupe(),
            ))
            .await?
        {
            Ok(inputs) => inputs,
            Err(error) => {
                return Ok(PathOutcome::Complete(Arc::new(Err(
                    HostRootPackageLookupError::PolicyInput(error),
                ))));
            }
        };

        if let Some(message) = invalid_package_name(&self.package) {
            return Ok(PathOutcome::Complete(Arc::new(Ok(
                HostRootPackageLookup::InvalidPackageName { message },
            ))));
        }

        let package_id = PackageIdentifier::new(CanonicalRepoName::root(), self.package.clone());
        if inputs.deleted_packages().contains(&package_id) {
            return Ok(PathOutcome::Complete(Arc::new(Ok(
                HostRootPackageLookup::Deleted,
            ))));
        }
        if self.package.as_str() == "external" {
            return Ok(PathOutcome::Complete(Arc::new(Ok(
                HostRootPackageLookup::NoBuildFile,
            ))));
        }

        let repository_ignore = match ctx
            .compute_cancellable(&HostRepositoryIgnoreKey::new(self.workspace.dupe()))
            .await?
        {
            PathOutcome::Need(need) => return Ok(PathOutcome::Need(need)),
            PathOutcome::Complete(value) => match value.as_ref() {
                Ok(value) => value.dupe(),
                Err(error) => {
                    return Ok(PathOutcome::Complete(Arc::new(Err(
                        HostRootPackageLookupError::RepositoryIgnore(error.clone()),
                    ))));
                }
            },
        };
        if repository_ignore.matching_entry(&self.package).is_some() {
            return Ok(PathOutcome::Complete(Arc::new(Ok(
                HostRootPackageLookup::Deleted,
            ))));
        }

        for root in inputs.package_roots() {
            for build_file_name in [HostBuildFileName::BuildDotBazel, HostBuildFileName::Build] {
                let logical_path = NormalizedAbsolutePath::new(
                    root.as_path()
                        .join(self.package.as_str())
                        .join(build_file_name.as_str()),
                )
                .expect("joining package and marker to a normalized root remains absolute");
                let resolved = match ctx
                    .compute_cancellable(&ResolvedPathKey::new(
                        PathObservationNamespace::Host,
                        logical_path.dupe(),
                    ))
                    .await?
                {
                    PathOutcome::Need(need) => return Ok(PathOutcome::Need(need)),
                    PathOutcome::Complete(Ok(resolved)) => resolved,
                    PathOutcome::Complete(Err(error)) => {
                        return Ok(PathOutcome::Complete(Arc::new(Err(
                            HostRootPackageLookupError::Resolution {
                                logical_path,
                                error,
                            },
                        ))));
                    }
                };
                match resolved.state() {
                    ResolvedPathState::Present(lstat)
                        if matches!(
                            lstat.kind(),
                            PathNodeKind::RegularFile | PathNodeKind::SpecialFile
                        ) =>
                    {
                        return Ok(PathOutcome::Complete(Arc::new(Ok(
                            HostRootPackageLookup::Package(HostPackage {
                                package_root: root.dupe(),
                                build_file_name,
                            }),
                        ))));
                    }
                    ResolvedPathState::Present(lstat) if lstat.kind() == PathNodeKind::Symlink => {
                        unreachable!("ResolvedPathKey returns the terminal symlink kind")
                    }
                    ResolvedPathState::Present(_) | ResolvedPathState::Missing => {}
                }
            }
        }

        Ok(PathOutcome::Complete(Arc::new(Ok(
            HostRootPackageLookup::NoBuildFile,
        ))))
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) struct ObservedHostRootPackageLookup {
    result: Arc<Result<HostRootPackageLookup, HostRootPackageLookupError>>,
    observations: PathObservationEpoch,
}

impl ObservedHostRootPackageLookup {
    pub(crate) fn result(&self) -> &Result<HostRootPackageLookup, HostRootPackageLookupError> {
        &self.result
    }

    pub(crate) fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct HostRootPackageLookupObservationKey {
    workspace: NormalizedAbsolutePath,
    package: PackagePath,
    source_continuation: bool,
}

impl HostRootPackageLookupObservationKey {
    pub(crate) fn new(workspace: NormalizedAbsolutePath, package: PackagePath) -> Self {
        Self {
            workspace,
            package,
            source_continuation: false,
        }
    }

    fn for_source_read(mut self) -> Self {
        self.source_continuation = true;
        self
    }
}

impl fmt::Display for HostRootPackageLookupObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "bzlmod-observed-host-root-package-lookup:{}//{}",
            self.workspace, self.package
        )
    }
}

fn complete_observed_lookup(
    result: Result<HostRootPackageLookup, HostRootPackageLookupError>,
    observations: PathObservationEpoch,
) -> PathOutcome<Result<ObservedHostRootPackageLookup, ObservedPathFrontierError>> {
    PathOutcome::Complete(Ok(ObservedHostRootPackageLookup {
        result: Arc::new(result),
        observations,
    }))
}

fn union_observations(
    left: &PathObservationEpoch,
    right: &PathObservationEpoch,
) -> Result<PathObservationEpoch, ObservedPathFrontierError> {
    left.try_union(right).map_err(Into::into)
}

impl Key for HostRootPackageLookupObservationKey {
    type Value = PathOutcome<Result<ObservedHostRootPackageLookup, ObservedPathFrontierError>>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let inputs = match ctx
            .compute_cancellable(&RootPackageLookupInputsProjectionKey::new(
                self.workspace.dupe(),
            ))
            .await?
        {
            Ok(inputs) => inputs,
            Err(error) => {
                return Ok(complete_observed_lookup(
                    Err(HostRootPackageLookupError::PolicyInput(error)),
                    PathObservationEpoch::empty(),
                ));
            }
        };

        if let Some(message) = invalid_package_name(&self.package) {
            return Ok(complete_observed_lookup(
                Ok(HostRootPackageLookup::InvalidPackageName { message }),
                PathObservationEpoch::empty(),
            ));
        }

        let package_id = PackageIdentifier::new(CanonicalRepoName::root(), self.package.clone());
        if inputs.deleted_packages().contains(&package_id) {
            return Ok(complete_observed_lookup(
                Ok(HostRootPackageLookup::Deleted),
                PathObservationEpoch::empty(),
            ));
        }
        if self.package.as_str() == "external" {
            return Ok(complete_observed_lookup(
                Ok(HostRootPackageLookup::NoBuildFile),
                PathObservationEpoch::empty(),
            ));
        }

        let repository_ignore = match ctx
            .compute_cancellable(&HostRepositoryIgnoreObservationKey::new(
                self.workspace.dupe(),
            ))
            .await?
        {
            PathOutcome::Need(need) => return Ok(PathOutcome::Need(need)),
            PathOutcome::Complete(Err(error)) => return Ok(PathOutcome::Complete(Err(error))),
            PathOutcome::Complete(Ok(value)) => value,
        };
        let mut observations = repository_ignore.observations().dupe();
        let repository_ignore = match repository_ignore.result() {
            Ok(value) => value,
            Err(error) => {
                return Ok(complete_observed_lookup(
                    Err(HostRootPackageLookupError::RepositoryIgnore(error.clone())),
                    observations,
                ));
            }
        };
        if repository_ignore.matching_entry(&self.package).is_some() {
            return Ok(complete_observed_lookup(
                Ok(HostRootPackageLookup::Deleted),
                observations,
            ));
        }

        for root in inputs.package_roots() {
            for build_file_name in [HostBuildFileName::BuildDotBazel, HostBuildFileName::Build] {
                let logical_path = NormalizedAbsolutePath::new(
                    root.as_path()
                        .join(self.package.as_str())
                        .join(build_file_name.as_str()),
                )
                .expect("joining package and marker to a normalized root remains absolute");
                let resolved = match ctx
                    .compute_cancellable(&ResolvedPathObservationKey::new(
                        PathObservationNamespace::Host,
                        logical_path.dupe(),
                    ))
                    .await?
                {
                    PathOutcome::Need(need) => {
                        // The ignore producer already settled this checkout's REPO
                        // policy. Only the current candidate can supply BUILD bytes.
                        let need = if self.source_continuation && root == &self.workspace {
                            need.with_checkout_file_read(&self.workspace, &logical_path)
                        } else {
                            need
                        };
                        return Ok(PathOutcome::Need(need));
                    }
                    PathOutcome::Complete(Err(error)) => {
                        return Ok(PathOutcome::Complete(Err(error)));
                    }
                    PathOutcome::Complete(Ok(value)) => value,
                };
                observations = match union_observations(&observations, resolved.observations()) {
                    Ok(observations) => observations,
                    Err(error) => return Ok(PathOutcome::Complete(Err(error))),
                };
                let resolved = match resolved.result() {
                    Ok(resolved) => resolved,
                    Err(error) => {
                        return Ok(complete_observed_lookup(
                            Err(HostRootPackageLookupError::Resolution {
                                logical_path,
                                error: error.clone(),
                            }),
                            observations,
                        ));
                    }
                };
                match resolved.state() {
                    ResolvedPathState::Present(lstat)
                        if matches!(
                            lstat.kind(),
                            PathNodeKind::RegularFile | PathNodeKind::SpecialFile
                        ) =>
                    {
                        return Ok(complete_observed_lookup(
                            Ok(HostRootPackageLookup::Package(HostPackage {
                                package_root: root.dupe(),
                                build_file_name,
                            })),
                            observations,
                        ));
                    }
                    ResolvedPathState::Present(lstat) if lstat.kind() == PathNodeKind::Symlink => {
                        unreachable!("ResolvedPathObservationKey returns the terminal symlink kind")
                    }
                    ResolvedPathState::Present(_) | ResolvedPathState::Missing => {}
                }
            }
        }

        Ok(complete_observed_lookup(
            Ok(HostRootPackageLookup::NoBuildFile),
            observations,
        ))
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) enum ExternalRepositoryPackageLookup {
    Package(HostBuildFileName),
    NoBuildFile,
    Deleted,
    IgnoredDirectory,
    InvalidPackageName { message: Arc<str> },
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) enum ExternalRepositoryPackageLookupError {
    PolicyInput(RootPackagePolicyProjectionError),
    RepositoryIgnore(HostRepositoryIgnoreError),
    RepositoryListing(HostRepositoryDirectoryListingError),
    Path(RepositorySourceFileError),
}

impl fmt::Display for ExternalRepositoryPackageLookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PolicyInput(error) => error.fmt(f),
            Self::RepositoryIgnore(error) => error.fmt(f),
            Self::RepositoryListing(error) => error.fmt(f),
            Self::Path(error) => write!(f, "failed to inspect routed package marker: {error:?}"),
        }
    }
}

impl std::error::Error for ExternalRepositoryPackageLookupError {}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) struct ExternalRepositoryPackageLookupKey {
    route: HostRepositorySourceRoute,
    package: PackageIdentifier,
    source_continuation: bool,
}

impl ExternalRepositoryPackageLookupKey {
    pub(crate) fn new(route: RootRepositoryRoute, package: PackageIdentifier) -> Option<Self> {
        Self::from_source_route(HostRepositorySourceRoute::root(route), package)
    }

    pub(crate) fn new_canonical(
        input: HostCanonicalRepositorySourceInput,
        package: PackageIdentifier,
    ) -> Option<Self> {
        Self::from_source_route(HostRepositorySourceRoute::canonical(input), package)
    }

    pub(crate) fn from_source_route(
        route: HostRepositorySourceRoute,
        package: PackageIdentifier,
    ) -> Option<Self> {
        (package.repo() == route.canonical_repo()).then_some(Self {
            route,
            package,
            source_continuation: false,
        })
    }
}

impl Hash for ExternalRepositoryPackageLookupKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.route.hash(state);
        self.package.hash(state);
        self.source_continuation.hash(state);
    }
}

impl fmt::Display for ExternalRepositoryPackageLookupKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "external-repository-package-lookup:{:?}", self.package)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(crate) struct ExternalRepositoryPackageLookupObservationKey(ExternalRepositoryPackageLookupKey);

impl ExternalRepositoryPackageLookupObservationKey {
    pub(crate) fn for_source_read(mut key: ExternalRepositoryPackageLookupKey) -> Self {
        key.source_continuation = true;
        Self(key)
    }

    pub(crate) fn new(route: RootRepositoryRoute, package: PackageIdentifier) -> Option<Self> {
        ExternalRepositoryPackageLookupKey::new(route, package).map(Self)
    }

    pub(crate) fn new_canonical(
        input: HostCanonicalRepositorySourceInput,
        package: PackageIdentifier,
    ) -> Option<Self> {
        ExternalRepositoryPackageLookupKey::new_canonical(input, package).map(Self)
    }

    pub(crate) fn from_source_route(
        route: HostRepositorySourceRoute,
        package: PackageIdentifier,
    ) -> Option<Self> {
        ExternalRepositoryPackageLookupKey::from_source_route(route, package).map(Self)
    }
}

impl fmt::Display for ExternalRepositoryPackageLookupObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) struct ObservedExternalRepositoryPackageLookup {
    result: Arc<Result<ExternalRepositoryPackageLookup, ExternalRepositoryPackageLookupError>>,
    observations: PathObservationEpoch,
}

impl ObservedExternalRepositoryPackageLookup {
    pub(crate) fn result(
        &self,
    ) -> &Arc<Result<ExternalRepositoryPackageLookup, ExternalRepositoryPackageLookupError>> {
        &self.result
    }

    pub(crate) fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        result: Result<ExternalRepositoryPackageLookup, ExternalRepositoryPackageLookupError>,
        observations: PathObservationEpoch,
    ) -> Self {
        Self {
            result: Arc::new(result),
            observations,
        }
    }
}

#[derive(Clone, Copy)]
enum ExternalRepositoryPackageLookupMode {
    Legacy,
    Observed,
}

type ExternalRepositoryPackageLookupCarrier =
    Arc<Result<ExternalRepositoryPackageLookup, ExternalRepositoryPackageLookupError>>;
type ExternalRepositoryPackageLookupDriverOutcome = SourcePreparationOutcome<
    Result<
        (ExternalRepositoryPackageLookupCarrier, PathObservationEpoch),
        ObservedPathFrontierError,
    >,
>;

fn external_lookup_complete(
    result: Result<ExternalRepositoryPackageLookup, ExternalRepositoryPackageLookupError>,
    observations: PathObservationEpoch,
) -> ExternalRepositoryPackageLookupDriverOutcome {
    SourcePreparationOutcome::Complete(Ok((Arc::new(result), observations)))
}

fn builtin_build_file(entries: &PathDirectoryEntries) -> Option<HostBuildFileName> {
    [HostBuildFileName::BuildDotBazel, HostBuildFileName::Build]
        .into_iter()
        .find(|build_file_name| {
            entries.entries().iter().any(|entry| {
                entry.name().as_os_str() == OsStr::new(build_file_name.as_str())
                    && entry.kind() == PathDirectoryEntryKind::File
            })
        })
}

async fn drive_builtin_external_repository_package_lookup(
    ctx: &mut DiceComputations<'_>,
    key: &ExternalRepositoryPackageLookupKey,
    mode: ExternalRepositoryPackageLookupMode,
    mut observations: PathObservationEpoch,
) -> CancellableResult<ExternalRepositoryPackageLookupDriverOutcome> {
    let (listing, listing_observations) = match mode {
        ExternalRepositoryPackageLookupMode::Legacy => match ctx
            .compute_cancellable(&HostRepositoryDirectoryListingKey::from_source_route(
                key.route.clone(),
                key.package.package().clone(),
            ))
            .await?
        {
            SourcePreparationOutcome::Need(need) => {
                return Ok(SourcePreparationOutcome::Need(need));
            }
            SourcePreparationOutcome::Complete(listing) => (listing, PathObservationEpoch::empty()),
        },
        ExternalRepositoryPackageLookupMode::Observed => {
            let observed = match ctx
                .compute_cancellable(
                    &HostRepositoryDirectoryListingObservationKey::from_source_route(
                        key.route.clone(),
                        key.package.package().clone(),
                    ),
                )
                .await?
            {
                SourcePreparationOutcome::Need(need) => {
                    return Ok(SourcePreparationOutcome::Need(need));
                }
                SourcePreparationOutcome::Complete(Err(error)) => {
                    return Ok(SourcePreparationOutcome::Complete(Err(error)));
                }
                SourcePreparationOutcome::Complete(Ok(observed)) => observed,
            };
            (
                observed.result().as_ref().clone(),
                observed.observations().dupe(),
            )
        }
    };
    observations = match union_observations(&observations, &listing_observations) {
        Ok(observations) => observations,
        Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
    };
    Ok(match listing {
        Ok(PathDirectoryListing::Present(entries)) => external_lookup_complete(
            Ok(builtin_build_file(&entries).map_or(
                ExternalRepositoryPackageLookup::NoBuildFile,
                ExternalRepositoryPackageLookup::Package,
            )),
            observations,
        ),
        Ok(PathDirectoryListing::Missing) => external_lookup_complete(
            Ok(ExternalRepositoryPackageLookup::NoBuildFile),
            observations,
        ),
        Err(error) => external_lookup_complete(
            Err(ExternalRepositoryPackageLookupError::RepositoryListing(
                error,
            )),
            observations,
        ),
    })
}

async fn drive_external_repository_package_marker_lookup(
    ctx: &mut DiceComputations<'_>,
    key: &ExternalRepositoryPackageLookupKey,
    mode: ExternalRepositoryPackageLookupMode,
    mut observations: PathObservationEpoch,
) -> CancellableResult<ExternalRepositoryPackageLookupDriverOutcome> {
    for build_file_name in [HostBuildFileName::BuildDotBazel, HostBuildFileName::Build] {
        let marker = PathBuf::from(key.package.package().as_str()).join(build_file_name.as_str());
        let path = match mode {
            ExternalRepositoryPackageLookupMode::Legacy => match ctx
                .compute_cancellable(&HostRepositoryPathKey::from_source_route(
                    key.route.clone(),
                    marker,
                ))
                .await?
            {
                SourcePreparationOutcome::Need(need) => {
                    return Ok(SourcePreparationOutcome::Need(need));
                }
                SourcePreparationOutcome::Complete(result) => result,
            },
            ExternalRepositoryPackageLookupMode::Observed => {
                // Follow only the currently decisive candidate after package
                // policy and ignore. Boundary-only callers need metadata.
                let path = if key.source_continuation {
                    HostRepositoryPathObservationKey::for_file_read(key.route.clone(), marker)
                } else {
                    HostRepositoryPathObservationKey::from_source_route(key.route.clone(), marker)
                };
                match ctx.compute_cancellable(&path).await? {
                    SourcePreparationOutcome::Need(need) => {
                        return Ok(SourcePreparationOutcome::Need(need));
                    }
                    SourcePreparationOutcome::Complete(Err(error)) => {
                        return Ok(SourcePreparationOutcome::Complete(Err(error)));
                    }
                    SourcePreparationOutcome::Complete(Ok(value)) => {
                        observations = match union_observations(&observations, &value.observations)
                        {
                            Ok(observations) => observations,
                            Err(error) => {
                                return Ok(SourcePreparationOutcome::Complete(Err(error)));
                            }
                        };
                        value.result.as_ref().clone()
                    }
                }
            }
        };
        let path = match path {
            Ok(path) => path,
            Err(error) => {
                return Ok(external_lookup_complete(
                    Err(ExternalRepositoryPackageLookupError::Path(error)),
                    observations,
                ));
            }
        };
        match path.resolved().state() {
            ResolvedPathState::Present(lstat)
                if matches!(
                    lstat.kind(),
                    PathNodeKind::RegularFile | PathNodeKind::SpecialFile
                ) =>
            {
                return Ok(external_lookup_complete(
                    Ok(ExternalRepositoryPackageLookup::Package(build_file_name)),
                    observations,
                ));
            }
            ResolvedPathState::Missing | ResolvedPathState::Present(_) => {}
        }
    }
    Ok(external_lookup_complete(
        Ok(ExternalRepositoryPackageLookup::NoBuildFile),
        observations,
    ))
}

async fn drive_external_repository_package_lookup(
    ctx: &mut DiceComputations<'_>,
    key: &ExternalRepositoryPackageLookupKey,
    mode: ExternalRepositoryPackageLookupMode,
) -> CancellableResult<ExternalRepositoryPackageLookupDriverOutcome> {
    if let Some(message) = invalid_package_name(key.package.package()) {
        return Ok(external_lookup_complete(
            Ok(ExternalRepositoryPackageLookup::InvalidPackageName { message }),
            PathObservationEpoch::empty(),
        ));
    }
    let deleted = match ctx
        .compute_cancellable(&CanonicalDeletedPackagesProjectionKey::new(
            key.route.workspace().dupe(),
        ))
        .await?
    {
        Ok(deleted) => deleted,
        Err(error) => {
            return Ok(external_lookup_complete(
                Err(ExternalRepositoryPackageLookupError::PolicyInput(error)),
                PathObservationEpoch::empty(),
            ));
        }
    };
    if deleted.contains(&key.package) {
        return Ok(external_lookup_complete(
            Ok(ExternalRepositoryPackageLookup::Deleted),
            PathObservationEpoch::empty(),
        ));
    }

    let (repository_ignore, observations) = match mode {
        ExternalRepositoryPackageLookupMode::Legacy => match ctx
            .compute_cancellable(&HostRouteRepositoryIgnoreKey::from_source_route(
                key.route.clone(),
            ))
            .await?
        {
            SourcePreparationOutcome::Need(need) => {
                return Ok(SourcePreparationOutcome::Need(need));
            }
            SourcePreparationOutcome::Complete(value) => (value, PathObservationEpoch::empty()),
        },
        ExternalRepositoryPackageLookupMode::Observed => match ctx
            .compute_cancellable(&HostRouteRepositoryIgnoreObservationKey(
                HostRouteRepositoryIgnoreKey::from_source_route(key.route.clone()),
            ))
            .await?
        {
            SourcePreparationOutcome::Need(need) => {
                return Ok(SourcePreparationOutcome::Need(need));
            }
            SourcePreparationOutcome::Complete(Err(error)) => {
                return Ok(SourcePreparationOutcome::Complete(Err(error)));
            }
            SourcePreparationOutcome::Complete(Ok(value)) => {
                (value.result().clone(), value.observations().dupe())
            }
        },
    };
    let repository_ignore = match repository_ignore.as_ref() {
        Ok(value) => value,
        Err(error) => {
            return Ok(external_lookup_complete(
                Err(ExternalRepositoryPackageLookupError::RepositoryIgnore(
                    error.clone(),
                )),
                observations,
            ));
        }
    };
    if repository_ignore
        .matching_entry(key.package.package())
        .is_some()
    {
        return Ok(external_lookup_complete(
            Ok(ExternalRepositoryPackageLookup::IgnoredDirectory),
            observations,
        ));
    }

    if key.route.is_builtin_bazel_tools() {
        drive_builtin_external_repository_package_lookup(ctx, key, mode, observations).await
    } else {
        drive_external_repository_package_marker_lookup(ctx, key, mode, observations).await
    }
}

impl Key for ExternalRepositoryPackageLookupKey {
    type Value = SourcePreparationOutcome<
        Arc<Result<ExternalRepositoryPackageLookup, ExternalRepositoryPackageLookupError>>,
    >;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        Ok(
            match drive_external_repository_package_lookup(
                ctx,
                self,
                ExternalRepositoryPackageLookupMode::Legacy,
            )
            .await?
            {
                SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
                SourcePreparationOutcome::Complete(Ok((result, _))) => {
                    SourcePreparationOutcome::Complete(result)
                }
                SourcePreparationOutcome::Complete(Err(error)) => {
                    panic!("legacy external package lookup produced observed outer error: {error}")
                }
            },
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

impl Key for ExternalRepositoryPackageLookupObservationKey {
    type Value = SourcePreparationOutcome<
        Result<ObservedExternalRepositoryPackageLookup, ObservedPathFrontierError>,
    >;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        Ok(
            match drive_external_repository_package_lookup(
                ctx,
                &self.0,
                ExternalRepositoryPackageLookupMode::Observed,
            )
            .await?
            {
                SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
                SourcePreparationOutcome::Complete(Err(error)) => {
                    SourcePreparationOutcome::Complete(Err(error))
                }
                SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                    SourcePreparationOutcome::Complete(Ok(
                        ObservedExternalRepositoryPackageLookup {
                            result,
                            observations,
                        },
                    ))
                }
            },
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

/// DICE identity for the selected BUILD source of one routed external package.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct RepositoryPackageSourceKey {
    route: HostRepositorySourceRoute,
    package: PackageIdentifier,
}

impl RepositoryPackageSourceKey {
    pub fn new(route: RootRepositoryRoute, package: PackageIdentifier) -> Option<Self> {
        Self::from_source_route(HostRepositorySourceRoute::root(route), package)
    }

    pub fn new_canonical(
        input: HostCanonicalRepositorySourceInput,
        package: PackageIdentifier,
    ) -> Option<Self> {
        Self::from_source_route(HostRepositorySourceRoute::canonical(input), package)
    }

    fn from_source_route(
        route: HostRepositorySourceRoute,
        package: PackageIdentifier,
    ) -> Option<Self> {
        (package.repo() == route.canonical_repo()).then_some(Self { route, package })
    }
}

impl Hash for RepositoryPackageSourceKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.route.hash(state);
        self.package.hash(state);
    }
}

impl fmt::Display for RepositoryPackageSourceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "repository-package-source:{}", self.package)
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct RepositoryPackageSourceObservationKey(RepositoryPackageSourceKey);

impl RepositoryPackageSourceObservationKey {
    pub fn new(route: RootRepositoryRoute, package: PackageIdentifier) -> Option<Self> {
        RepositoryPackageSourceKey::new(route, package).map(Self)
    }

    pub fn new_canonical(
        input: HostCanonicalRepositorySourceInput,
        package: PackageIdentifier,
    ) -> Option<Self> {
        RepositoryPackageSourceKey::new_canonical(input, package).map(Self)
    }
}

impl Hash for RepositoryPackageSourceObservationKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl fmt::Display for RepositoryPackageSourceObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

/// The selected BUILD identity and bytes required by external package loading.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub enum RepositoryPackageSourceAddress {
    Host(NormalizedAbsolutePath),
    BuiltinCatalog(Arc<PathBuf>),
}

/// The selected BUILD identity and bytes required by external package loading.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct RepositoryPackageSource {
    address: RepositoryPackageSourceAddress,
    build_file_name: HostBuildFileName,
    bytes: Arc<[u8]>,
    repository_features: Arc<[CompactString]>,
}

impl RepositoryPackageSource {
    pub fn repository_features(&self) -> &Arc<[CompactString]> {
        &self.repository_features
    }
    pub fn address(&self) -> &RepositoryPackageSourceAddress {
        &self.address
    }

    pub fn build_file_name(&self) -> &'static str {
        self.build_file_name.as_str()
    }

    pub fn bytes(&self) -> &Arc<[u8]> {
        &self.bytes
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ObservedRepositoryPackageSource {
    result: Arc<Result<RepositoryPackageSource, RepositoryPackageSourceError>>,
    observations: PathObservationEpoch,
}

impl ObservedRepositoryPackageSource {
    pub fn result(&self) -> &Arc<Result<RepositoryPackageSource, RepositoryPackageSourceError>> {
        &self.result
    }

    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
enum RepositoryPackageSourceErrorInner {
    ModuleEvaluation {
        error: DirectLocalModuleSupportError,
    },
    Unsupported {
        cycle: DirectLocalUnsupportedCycle,
    },
    InvalidPackageName {
        package: PackageIdentifier,
        message: Arc<str>,
    },
    Deleted {
        package: PackageIdentifier,
    },
    NoBuildFile {
        package: PackageIdentifier,
    },
    Lookup {
        package: PackageIdentifier,
        error: ExternalRepositoryPackageLookupError,
    },
    Source {
        logical_path: Arc<PathBuf>,
        error: RepositorySourceFileError,
    },
    SourceObservation {
        logical_path: Arc<PathBuf>,
        error: HostRepositorySourceObservationError,
    },
    SelectedSourceAbsent {
        logical_path: Arc<PathBuf>,
    },
}

/// Opaque typed failure while selecting or reading an external BUILD source.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct RepositoryPackageSourceError {
    inner: RepositoryPackageSourceErrorInner,
}

#[path = "host_package_registration_diagnostic.rs"]
mod registration_diagnostic;

impl RepositoryPackageSourceError {
    fn new(inner: RepositoryPackageSourceErrorInner) -> Self {
        Self { inner }
    }

    pub fn is_unsupported_feature(&self) -> bool {
        matches!(
            self.inner,
            RepositoryPackageSourceErrorInner::Unsupported { .. }
        )
    }
}

impl fmt::Display for RepositoryPackageSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.inner {
            RepositoryPackageSourceErrorInner::ModuleEvaluation { error } => error.fmt(f),
            RepositoryPackageSourceErrorInner::Unsupported { cycle } => cycle.fmt(f),
            RepositoryPackageSourceErrorInner::InvalidPackageName { package, message } => {
                write!(f, "invalid external package {package}: {message}")
            }
            RepositoryPackageSourceErrorInner::Deleted { package } => {
                write!(f, "external package {package} is deleted")
            }
            RepositoryPackageSourceErrorInner::NoBuildFile { package } => write!(
                f,
                "no such package '{package}': BUILD file not found in directory '{}' of external repository {}. Add a BUILD file to a directory to mark it as a package.",
                package.package(),
                package.repo()
            ),
            RepositoryPackageSourceErrorInner::Lookup { package, error } => {
                write!(f, "selecting BUILD source for {package}: {error}")
            }
            RepositoryPackageSourceErrorInner::Source {
                logical_path,
                error,
            } => write!(
                f,
                "reading selected BUILD source {}: {error:?}",
                logical_path.display()
            ),
            RepositoryPackageSourceErrorInner::SourceObservation {
                logical_path,
                error,
            } => write!(
                f,
                "reading selected canonical BUILD source {}: {error:?}",
                logical_path.display()
            ),
            RepositoryPackageSourceErrorInner::SelectedSourceAbsent { logical_path } => write!(
                f,
                "selected BUILD source {} became absent",
                logical_path.display()
            ),
        }
    }
}

impl std::error::Error for RepositoryPackageSourceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.inner {
            RepositoryPackageSourceErrorInner::ModuleEvaluation { error } => Some(error),
            RepositoryPackageSourceErrorInner::Lookup { error, .. } => Some(error),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum RepositoryPackageSourceMode {
    Legacy,
    Observed,
}

type RepositoryPackageSourceDriverOutcome =
    SourcePreparationOutcome<Result<ObservedRepositoryPackageSource, ObservedPathFrontierError>>;

fn repository_package_source_driver_complete(
    value: Result<RepositoryPackageSource, RepositoryPackageSourceError>,
    observations: PathObservationEpoch,
) -> RepositoryPackageSourceDriverOutcome {
    SourcePreparationOutcome::Complete(Ok(ObservedRepositoryPackageSource {
        result: Arc::new(value),
        observations,
    }))
}

fn repository_package_source_error_complete(
    inner: RepositoryPackageSourceErrorInner,
    observations: PathObservationEpoch,
) -> RepositoryPackageSourceDriverOutcome {
    repository_package_source_driver_complete(
        Err(RepositoryPackageSourceError::new(inner)),
        observations,
    )
}

fn repository_package_source_observed_child<T>(
    outcome: SourcePreparationOutcome<Result<T, ObservedPathFrontierError>>,
) -> ControlFlow<RepositoryPackageSourceDriverOutcome, T> {
    match outcome {
        SourcePreparationOutcome::Need(need) => {
            ControlFlow::Break(SourcePreparationOutcome::Need(need))
        }
        SourcePreparationOutcome::Complete(Err(error)) => {
            ControlFlow::Break(SourcePreparationOutcome::Complete(Err(error)))
        }
        SourcePreparationOutcome::Complete(Ok(value)) => ControlFlow::Continue(value),
    }
}

fn finish_repository_package_source_support(
    support: &Result<DirectLocalModuleSupport, DirectLocalModuleSupportError>,
    observations: PathObservationEpoch,
) -> ControlFlow<RepositoryPackageSourceDriverOutcome, PathObservationEpoch> {
    match support {
        Ok(DirectLocalModuleSupport::Supported) => ControlFlow::Continue(observations),
        Ok(DirectLocalModuleSupport::Unsupported(cycle)) => {
            ControlFlow::Break(repository_package_source_error_complete(
                RepositoryPackageSourceErrorInner::Unsupported {
                    cycle: cycle.clone(),
                },
                observations,
            ))
        }
        Err(error) => ControlFlow::Break(repository_package_source_error_complete(
            RepositoryPackageSourceErrorInner::ModuleEvaluation {
                error: error.clone(),
            },
            observations,
        )),
    }
}

fn direct_local_module_support_route(
    route: &HostRepositorySourceRoute,
) -> Option<&RootRepositoryRoute> {
    let route = route.root_route()?;
    requires_direct_local_module_support(route).then_some(route)
}

fn requires_direct_local_module_support(route: &RootRepositoryRoute) -> bool {
    match route.source() {
        RootRepositorySource::Generated { .. }
        | RootRepositorySource::SelectedRegistry(_)
        | RootRepositorySource::SelectedLocal(_) => false,
        RootRepositorySource::DirectLocal(_) | RootRepositorySource::BuiltinBazelTools(_) => true,
    }
}

async fn drive_repository_package_source_support(
    route: &HostRepositorySourceRoute,
    ctx: &mut DiceComputations<'_>,
    mode: RepositoryPackageSourceMode,
) -> ControlFlow<RepositoryPackageSourceDriverOutcome, PathObservationEpoch> {
    let Some(root_route) = direct_local_module_support_route(route) else {
        return ControlFlow::Continue(PathObservationEpoch::empty());
    };
    let (support, observations) = match mode {
        RepositoryPackageSourceMode::Legacy => {
            match direct_local_module_support(ctx, root_route).await {
                SourcePreparationOutcome::Need(need) => {
                    return ControlFlow::Break(SourcePreparationOutcome::Need(need));
                }
                SourcePreparationOutcome::Complete(result) => {
                    (result, PathObservationEpoch::empty())
                }
            }
        }
        RepositoryPackageSourceMode::Observed => {
            match repository_package_source_observed_child(
                direct_local_module_support_observed(ctx, root_route).await,
            ) {
                ControlFlow::Break(outcome) => return ControlFlow::Break(outcome),
                ControlFlow::Continue(observed) => {
                    (observed.result().dupe(), observed.observations().dupe())
                }
            }
        }
    };
    finish_repository_package_source_support(support.as_ref(), observations)
}

async fn drive_repository_package_source(
    key: &RepositoryPackageSourceKey,
    ctx: &mut DiceComputations<'_>,
    mode: RepositoryPackageSourceMode,
) -> CancellableResult<RepositoryPackageSourceDriverOutcome> {
    let mut observations =
        match drive_repository_package_source_support(&key.route, ctx, mode).await {
            ControlFlow::Break(outcome) => return Ok(outcome),
            ControlFlow::Continue(observations) => observations,
        };

    let lookup_key = ExternalRepositoryPackageLookupKey::from_source_route(
        key.route.clone(),
        key.package.clone(),
    )
    .expect("public source key enforces route/package identity");
    let lookup = match mode {
        RepositoryPackageSourceMode::Legacy => match ctx.compute_cancellable(&lookup_key).await? {
            SourcePreparationOutcome::Need(need) => {
                return Ok(SourcePreparationOutcome::Need(need));
            }
            SourcePreparationOutcome::Complete(result) => result,
        },
        RepositoryPackageSourceMode::Observed => {
            let outcome = ctx
                .compute_cancellable(
                    &ExternalRepositoryPackageLookupObservationKey::for_source_read(lookup_key),
                )
                .await?;
            match repository_package_source_observed_child(outcome) {
                ControlFlow::Break(outcome) => return Ok(outcome),
                ControlFlow::Continue(observed) => {
                    observations = match union_observations(&observations, observed.observations())
                    {
                        Ok(observations) => observations,
                        Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
                    };
                    observed.result().dupe()
                }
            }
        }
    };
    let build_file_name = match lookup.as_ref() {
        Ok(ExternalRepositoryPackageLookup::Package(name)) => *name,
        Ok(ExternalRepositoryPackageLookup::InvalidPackageName { message }) => {
            return Ok(repository_package_source_error_complete(
                RepositoryPackageSourceErrorInner::InvalidPackageName {
                    package: key.package.clone(),
                    message: message.clone(),
                },
                observations,
            ));
        }
        Ok(
            ExternalRepositoryPackageLookup::Deleted
            | ExternalRepositoryPackageLookup::IgnoredDirectory,
        ) => {
            return Ok(repository_package_source_error_complete(
                RepositoryPackageSourceErrorInner::Deleted {
                    package: key.package.clone(),
                },
                observations,
            ));
        }
        Ok(ExternalRepositoryPackageLookup::NoBuildFile) => {
            return Ok(repository_package_source_error_complete(
                RepositoryPackageSourceErrorInner::NoBuildFile {
                    package: key.package.clone(),
                },
                observations,
            ));
        }
        Err(error) => {
            return Ok(repository_package_source_error_complete(
                RepositoryPackageSourceErrorInner::Lookup {
                    package: key.package.clone(),
                    error: error.clone(),
                },
                observations,
            ));
        }
    };
    finish_repository_package_source(key, ctx, mode, build_file_name, observations).await
}

async fn finish_repository_package_source(
    key: &RepositoryPackageSourceKey,
    ctx: &mut DiceComputations<'_>,
    mode: RepositoryPackageSourceMode,
    build_file_name: HostBuildFileName,
    mut observations: PathObservationEpoch,
) -> CancellableResult<RepositoryPackageSourceDriverOutcome> {
    // Package lookup already validates this REPO producer through ignore policy.
    // Keep a direct dependency here: feature-only edits must not be cut off by
    // the intentionally narrower IgnoreMatcher equality projection.
    let repo_key = HostRouteRepoFileKey::from_source_route(key.route.clone());
    let repo = match mode {
        RepositoryPackageSourceMode::Legacy => match ctx.compute_cancellable(&repo_key).await? {
            SourcePreparationOutcome::Need(need) => {
                return Ok(SourcePreparationOutcome::Need(need));
            }
            SourcePreparationOutcome::Complete(value) => value,
        },
        RepositoryPackageSourceMode::Observed => {
            match repository_package_source_observed_child(
                ctx.compute_cancellable(&HostRouteRepoFileObservationKey(repo_key))
                    .await?,
            ) {
                ControlFlow::Break(outcome) => return Ok(outcome),
                ControlFlow::Continue(value) => {
                    observations = match union_observations(&observations, value.observations()) {
                        Ok(value) => value,
                        Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
                    };
                    value.result().dupe()
                }
            }
        }
    };
    let features = match repo.as_ref() {
        Ok(value) => value.features().dupe(),
        Err(error) => {
            return Ok(repository_package_source_error_complete(
                RepositoryPackageSourceErrorInner::Lookup {
                    package: key.package.clone(),
                    error: ExternalRepositoryPackageLookupError::RepositoryIgnore(
                        HostRepositoryIgnoreError::RouteRepoFile(error.clone()),
                    ),
                },
                observations,
            ));
        }
    };
    let outcome = match key.route.root_route() {
        Some(route) => {
            finish_root_repository_package_source(
                key,
                route,
                ctx,
                mode,
                build_file_name,
                observations,
            )
            .await
        }
        None => {
            finish_canonical_repository_package_source(
                key,
                ctx,
                mode,
                build_file_name,
                observations,
            )
            .await
        }
    }?;
    Ok(outcome.map(|result| {
        result.map(|mut observed| {
            if let Ok(source) = Arc::make_mut(&mut observed.result) {
                source.repository_features = features;
            }
            observed
        })
    }))
}

async fn finish_root_repository_package_source(
    key: &RepositoryPackageSourceKey,
    route: &RootRepositoryRoute,
    ctx: &mut DiceComputations<'_>,
    mode: RepositoryPackageSourceMode,
    build_file_name: HostBuildFileName,
    mut observations: PathObservationEpoch,
) -> CancellableResult<RepositoryPackageSourceDriverOutcome> {
    let logical_path =
        Arc::new(PathBuf::from(key.package.package().as_str()).join(build_file_name.as_str()));
    let source = match mode {
        RepositoryPackageSourceMode::Legacy => match ctx
            .compute_cancellable(&HostRepositorySourceFileKey::new(
                route.clone(),
                logical_path.as_ref().clone(),
            ))
            .await?
        {
            SourcePreparationOutcome::Need(need) => {
                return Ok(SourcePreparationOutcome::Need(need));
            }
            SourcePreparationOutcome::Complete(result) => result,
        },
        RepositoryPackageSourceMode::Observed => {
            let outcome = ctx
                .compute_cancellable(&HostRepositorySourceFileObservationKey::new(
                    route.clone(),
                    logical_path.as_ref().clone(),
                ))
                .await?;
            match repository_package_source_observed_child(outcome) {
                ControlFlow::Break(outcome) => return Ok(outcome),
                ControlFlow::Continue(observed) => {
                    observations = match union_observations(&observations, observed.observations())
                    {
                        Ok(observations) => observations,
                        Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
                    };
                    observed.result().as_ref().clone()
                }
            }
        }
    };
    Ok(finish_repository_package_source_value(
        build_file_name,
        logical_path,
        &source,
        observations,
    ))
}

async fn finish_canonical_repository_package_source(
    key: &RepositoryPackageSourceKey,
    ctx: &mut DiceComputations<'_>,
    mode: RepositoryPackageSourceMode,
    build_file_name: HostBuildFileName,
    mut observations: PathObservationEpoch,
) -> CancellableResult<RepositoryPackageSourceDriverOutcome> {
    let logical_path =
        Arc::new(PathBuf::from(key.package.package().as_str()).join(build_file_name.as_str()));
    let relative = crate::host_repository_relative_path(logical_path.as_ref().clone())
        .expect("validated package and BUILD names form a repository-relative path");
    let result = match mode {
        RepositoryPackageSourceMode::Legacy => {
            match ctx
                .compute_cancellable(&key.route.source_observation_key(relative.clone()))
                .await?
            {
                SourcePreparationOutcome::Need(need) => {
                    return Ok(SourcePreparationOutcome::Need(need));
                }
                SourcePreparationOutcome::Complete(result) => result,
            }
        }
        RepositoryPackageSourceMode::Observed => {
            let outcome = ctx
                .compute_cancellable(&key.route.source_observation_epoch_key(relative.clone()))
                .await?;
            match repository_package_source_observed_child(outcome) {
                ControlFlow::Break(outcome) => return Ok(outcome),
                ControlFlow::Continue(observed) => {
                    observations = match union_observations(&observations, observed.observations())
                    {
                        Ok(observations) => observations,
                        Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
                    };
                    observed.result().dupe()
                }
            }
        }
    };
    Ok(match result.as_ref() {
        Ok(HostRepositorySourceObservation::Request(value)) => {
            finish_repository_package_source_value(
                build_file_name,
                logical_path,
                &Ok(value.clone()),
                observations,
            )
        }
        Ok(HostRepositorySourceObservation::Builtin(value)) => {
            repository_package_source_driver_complete(
                Ok(RepositoryPackageSource {
                    address: RepositoryPackageSourceAddress::BuiltinCatalog(
                        relative.path_arc().dupe(),
                    ),
                    build_file_name,
                    bytes: value.bytes_arc().dupe(),
                    repository_features: Arc::from([]),
                }),
                observations,
            )
        }
        Err(error) => repository_package_source_error_complete(
            match error.request_error() {
                Some(error) => RepositoryPackageSourceErrorInner::Source {
                    logical_path,
                    error: error.clone(),
                },
                None => RepositoryPackageSourceErrorInner::SourceObservation {
                    logical_path,
                    error: error.clone(),
                },
            },
            observations,
        ),
    })
}

fn finish_repository_package_source_value(
    build_file_name: HostBuildFileName,
    logical_path: Arc<PathBuf>,
    source: &Result<HostRepositorySourceFileValue, RepositorySourceFileError>,
    observations: PathObservationEpoch,
) -> RepositoryPackageSourceDriverOutcome {
    match source {
        Ok(HostRepositorySourceFileValue::Present {
            bytes,
            logical_path,
        }) => repository_package_source_driver_complete(
            Ok(RepositoryPackageSource {
                address: RepositoryPackageSourceAddress::Host(logical_path.dupe()),
                build_file_name,
                bytes: bytes.dupe(),
                repository_features: Arc::from([]),
            }),
            observations,
        ),
        Ok(HostRepositorySourceFileValue::Absent) => repository_package_source_error_complete(
            RepositoryPackageSourceErrorInner::SelectedSourceAbsent { logical_path },
            observations,
        ),
        Err(error) => repository_package_source_error_complete(
            RepositoryPackageSourceErrorInner::Source {
                logical_path,
                error: error.clone(),
            },
            observations,
        ),
    }
}

fn project_legacy_repository_package_source(
    outcome: RepositoryPackageSourceDriverOutcome,
) -> SourcePreparationOutcome<Arc<Result<RepositoryPackageSource, RepositoryPackageSourceError>>> {
    outcome.map(|observed| {
        observed
            .expect("legacy repository package source cannot produce an observed outer error")
            .result
    })
}

impl Key for RepositoryPackageSourceKey {
    type Value = SourcePreparationOutcome<
        Arc<Result<RepositoryPackageSource, RepositoryPackageSourceError>>,
    >;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        Ok(project_legacy_repository_package_source(
            drive_repository_package_source(self, ctx, RepositoryPackageSourceMode::Legacy).await?,
        ))
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

impl Key for RepositoryPackageSourceObservationKey {
    type Value = RepositoryPackageSourceDriverOutcome;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        drive_repository_package_source(&self.0, ctx, RepositoryPackageSourceMode::Observed).await
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}
/// A validated root-repository `.bzl` target in Bazel's internal byte shape.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Allocative, Dupe)]
pub struct RootPackageBzlTarget {
    raw: Arc<[u8]>,
}

impl RootPackageBzlTarget {
    pub fn parse(value: &str) -> Result<Self, RootPackageBzlTargetError> {
        let target = TargetName::parse(value).map_err(|message| {
            RootPackageBzlTargetError::InvalidTarget {
                target: Arc::from(value),
                message: Arc::from(message),
            }
        })?;
        if target.as_str() != value {
            return Err(RootPackageBzlTargetError::InvalidTarget {
                target: Arc::from(value),
                message: Arc::from("target path must use its canonical spelling"),
            });
        }
        if !value.ends_with(".bzl") {
            return Err(RootPackageBzlTargetError::InvalidTarget {
                target: Arc::from(value),
                message: Arc::from("load target must end with `.bzl`"),
            });
        }
        let mut raw = Vec::with_capacity(value.len());
        for scalar in value.chars() {
            let byte = u8::try_from(u32::from(scalar)).map_err(|_| {
                RootPackageBzlTargetError::NonLatin1Scalar {
                    target: Arc::from(value),
                    scalar: u32::from(scalar),
                }
            })?;
            raw.push(byte);
        }
        if raw.is_empty()
            || raw.first() == Some(&b'/')
            || raw.last() == Some(&b'/')
            || raw
                .split(|byte| *byte == b'/')
                .any(|component| component.is_empty() || matches!(component, b"." | b".."))
            || raw
                .iter()
                .any(|byte| *byte < b' ' || *byte == b'\x7f' || matches!(byte, b':' | b'\\'))
        {
            return Err(RootPackageBzlTargetError::InvalidTarget {
                target: Arc::from(value),
                message: Arc::from("target is not a normalized relative `.bzl` path"),
            });
        }
        Ok(Self { raw: raw.into() })
    }

    pub fn raw_bytes(&self) -> &[u8] {
        &self.raw
    }

    fn internal_string(&self) -> String {
        self.raw.iter().copied().map(char::from).collect()
    }
}

impl fmt::Display for RootPackageBzlTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.internal_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub enum RootPackageBzlTargetError {
    InvalidTarget { target: Arc<str>, message: Arc<str> },
    NonLatin1Scalar { target: Arc<str>, scalar: u32 },
}

impl fmt::Display for RootPackageBzlTargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTarget { target, message } => {
                write!(f, "invalid root .bzl target `{target}`: {message}")
            }
            Self::NonLatin1Scalar { target, scalar } => write!(
                f,
                "root .bzl target `{target}` contains non-Latin-1 scalar U+{:04X}",
                scalar
            ),
        }
    }
}

impl std::error::Error for RootPackageBzlTargetError {}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
enum RootPackageSourceRequest {
    Build(PackagePath),
    Bzl {
        package: PackagePath,
        target: RootPackageBzlTarget,
    },
}

impl RootPackageSourceRequest {
    fn package(&self) -> &PackagePath {
        match self {
            Self::Build(package) | Self::Bzl { package, .. } => package,
        }
    }
}

/// Selects and reads one root-package BUILD or `.bzl` source through Host DICE
/// owners, including Bazel package-boundary and special-file behavior.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RootPackageSourceKey {
    workspace: NormalizedAbsolutePath,
    request: RootPackageSourceRequest,
}

impl RootPackageSourceKey {
    pub fn for_build(workspace: NormalizedAbsolutePath, package: PackagePath) -> Self {
        Self {
            workspace,
            request: RootPackageSourceRequest::Build(package),
        }
    }

    pub fn for_bzl(
        workspace: NormalizedAbsolutePath,
        package: PackagePath,
        target: RootPackageBzlTarget,
    ) -> Self {
        Self {
            workspace,
            request: RootPackageSourceRequest::Bzl { package, target },
        }
    }
}

impl fmt::Display for RootPackageSourceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.request {
            RootPackageSourceRequest::Build(package) => {
                write!(
                    f,
                    "root-package-source:{}//{}:<BUILD>",
                    self.workspace, package
                )
            }
            RootPackageSourceRequest::Bzl { package, target } => write!(
                f,
                "root-package-source:{}//{}:{}",
                self.workspace, package, target
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct RootPackageSource {
    package_root: NormalizedAbsolutePath,
    logical_path: NormalizedAbsolutePath,
    relative_path: Arc<[u8]>,
    bytes: Arc<[u8]>,
    repository_features: Arc<[CompactString]>,
}

impl RootPackageSource {
    pub fn repository_features(&self) -> &Arc<[CompactString]> {
        &self.repository_features
    }
    pub fn package_root(&self) -> &NormalizedAbsolutePath {
        &self.package_root
    }

    pub fn logical_path(&self) -> &NormalizedAbsolutePath {
        &self.logical_path
    }

    pub fn relative_path(&self) -> &Arc<[u8]> {
        &self.relative_path
    }

    pub fn bytes(&self) -> &Arc<[u8]> {
        &self.bytes
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
enum RootPackageSourceErrorInner {
    PackageLookup {
        package: PackagePath,
        error: HostRootPackageLookupError,
    },
    NoBuildFile {
        package: PackagePath,
    },
    DeletedPackage {
        package: PackagePath,
    },
    InvalidPackageName {
        package: PackagePath,
        message: Arc<str>,
    },
    LabelCrossesPackageBoundary {
        package: PackagePath,
        containing_package: PackagePath,
    },
    Source {
        logical_path: NormalizedAbsolutePath,
        error: HostFileError,
    },
    Missing {
        logical_path: NormalizedAbsolutePath,
    },
    UnsupportedPlatformPath {
        target: RootPackageBzlTarget,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub struct RootPackageSourceError {
    inner: RootPackageSourceErrorInner,
}

impl RootPackageSourceError {
    fn new(inner: RootPackageSourceErrorInner) -> Self {
        Self { inner }
    }

    /// Whether the requested source was semantically absent.
    pub fn is_missing(&self) -> bool {
        matches!(&self.inner, RootPackageSourceErrorInner::Missing { .. })
    }
}

impl fmt::Display for RootPackageSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.inner {
            RootPackageSourceErrorInner::PackageLookup { package, error } => {
                write!(f, "looking up root package //{package}: {error}")
            }
            RootPackageSourceErrorInner::NoBuildFile { package } => {
                write!(f, "no BUILD.bazel or BUILD file in package //{package}")
            }
            RootPackageSourceErrorInner::DeletedPackage { package } => {
                write!(f, "package //{package} is deleted or ignored")
            }
            RootPackageSourceErrorInner::InvalidPackageName { message, .. } => f.write_str(message),
            RootPackageSourceErrorInner::LabelCrossesPackageBoundary {
                package,
                containing_package,
            } => write!(
                f,
                "label in package //{package} crosses boundary of subpackage //{containing_package}"
            ),
            RootPackageSourceErrorInner::Source {
                logical_path,
                error,
            } => write!(
                f,
                "reading root package source {}: {error:?}",
                logical_path.as_path().display()
            ),
            RootPackageSourceErrorInner::Missing { logical_path } => write!(
                f,
                "root package source is missing: {}",
                logical_path.as_path().display()
            ),
            RootPackageSourceErrorInner::UnsupportedPlatformPath { target } => write!(
                f,
                "root .bzl target cannot be represented on this platform: {target}"
            ),
        }
    }
}

impl std::error::Error for RootPackageSourceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.inner {
            RootPackageSourceErrorInner::PackageLookup { error, .. } => Some(error),
            RootPackageSourceErrorInner::NoBuildFile { .. }
            | RootPackageSourceErrorInner::DeletedPackage { .. }
            | RootPackageSourceErrorInner::InvalidPackageName { .. }
            | RootPackageSourceErrorInner::LabelCrossesPackageBoundary { .. }
            | RootPackageSourceErrorInner::Source { .. }
            | RootPackageSourceErrorInner::Missing { .. }
            | RootPackageSourceErrorInner::UnsupportedPlatformPath { .. } => None,
        }
    }
}

fn containing_package_candidates(
    package: &PackagePath,
    target: &RootPackageBzlTarget,
) -> Vec<PackagePath> {
    let raw = target.raw_bytes();
    let parent = raw
        .iter()
        .rposition(|byte| *byte == b'/')
        .map_or(&[][..], |index| &raw[..index]);
    let parent: String = parent.iter().copied().map(char::from).collect();
    let mut candidate = if parent.is_empty() {
        package.as_str().to_owned()
    } else if package.as_str().is_empty() {
        parent
    } else {
        format!("{}/{parent}", package.as_str())
    };
    let mut candidates = Vec::new();
    loop {
        let parsed = PackagePath::parse(&candidate)
            .expect("validated target parents remain normalized package paths");
        let is_declared = &parsed == package;
        candidates.push(parsed);
        if is_declared {
            break;
        }
        candidate.truncate(
            candidate
                .rfind('/')
                .expect("a target parent below its declared package has a slash"),
        );
    }
    candidates
}

fn append_bzl_target(
    mut package_dir: PathBuf,
    target: &RootPackageBzlTarget,
) -> Result<PathBuf, RootPackageSourceError> {
    for component in target.raw_bytes().split(|byte| *byte == b'/') {
        #[cfg(unix)]
        package_dir.push(OsString::from_vec(component.to_vec()));
        #[cfg(not(unix))]
        {
            let component = std::str::from_utf8(component).map_err(|_| {
                RootPackageSourceError::new(RootPackageSourceErrorInner::UnsupportedPlatformPath {
                    target: target.dupe(),
                })
            })?;
            package_dir.push(component);
        }
    }
    Ok(package_dir)
}

type RootPackageSourceCarrier = Arc<Result<RootPackageSource, RootPackageSourceError>>;
type RootPackageSourceProjection = (RootPackageSourceCarrier, PathObservationEpoch);
type RootPackageSourceDriverOutcome =
    SourcePreparationOutcome<Result<RootPackageSourceProjection, ObservedPathFrontierError>>;

#[derive(Clone, Copy)]
enum RootPackageSourceMode {
    Legacy,
    Observed,
}

fn source_complete(
    result: Result<RootPackageSource, RootPackageSourceError>,
    observations: PathObservationEpoch,
) -> RootPackageSourceDriverOutcome {
    SourcePreparationOutcome::Complete(Ok((Arc::new(result), observations)))
}

fn source_error(
    inner: RootPackageSourceErrorInner,
    observations: PathObservationEpoch,
) -> RootPackageSourceDriverOutcome {
    source_complete(Err(RootPackageSourceError::new(inner)), observations)
}

fn source_need(need: NeedPathObservations) -> RootPackageSourceDriverOutcome {
    SourcePreparationOutcome::Need(SourcePreparationNeeds::path(need))
}

fn merge_source_epoch(
    mode: RootPackageSourceMode,
    observations: PathObservationEpoch,
    next: &PathObservationEpoch,
) -> Result<PathObservationEpoch, ObservedPathFrontierError> {
    match mode {
        RootPackageSourceMode::Legacy => {
            debug_assert!(next.observations().is_empty());
            Ok(observations)
        }
        RootPackageSourceMode::Observed => union_observations(&observations, next),
    }
}

async fn source_lookup(
    ctx: &mut DiceComputations<'_>,
    workspace: NormalizedAbsolutePath,
    package: PackagePath,
    mode: RootPackageSourceMode,
    source_continuation: bool,
) -> CancellableResult<
    PathOutcome<
        Result<
            (
                Arc<Result<HostRootPackageLookup, HostRootPackageLookupError>>,
                PathObservationEpoch,
            ),
            ObservedPathFrontierError,
        >,
    >,
> {
    Ok(match mode {
        RootPackageSourceMode::Legacy => ctx
            .compute_cancellable(&HostRootPackageLookupKey::new(workspace, package))
            .await?
            .map(|result| Ok((result, PathObservationEpoch::empty()))),
        RootPackageSourceMode::Observed => {
            let lookup = HostRootPackageLookupObservationKey::new(workspace, package);
            let lookup = if source_continuation {
                lookup.for_source_read()
            } else {
                lookup
            };
            match ctx.compute_cancellable(&lookup).await? {
                PathOutcome::Need(need) => PathOutcome::Need(need),
                PathOutcome::Complete(Err(error)) => PathOutcome::Complete(Err(error)),
                PathOutcome::Complete(Ok(value)) => {
                    PathOutcome::Complete(Ok((value.result.clone(), value.observations().dupe())))
                }
            }
        }
    })
}

async fn source_file(
    ctx: &mut DiceComputations<'_>,
    logical_path: NormalizedAbsolutePath,
    mode: RootPackageSourceMode,
) -> CancellableResult<
    PathOutcome<
        Result<
            (Result<HostFileBytes, HostFileError>, PathObservationEpoch),
            ObservedPathFrontierError,
        >,
    >,
> {
    Ok(match mode {
        RootPackageSourceMode::Legacy => ctx
            .compute_cancellable(&HostFileBytesKey::new(logical_path))
            .await?
            .map(|result| Ok((result, PathObservationEpoch::empty()))),
        RootPackageSourceMode::Observed => match ctx
            .compute_cancellable(&HostFileBytesObservationKey::new(logical_path))
            .await?
        {
            PathOutcome::Need(need) => PathOutcome::Need(need),
            PathOutcome::Complete(Err(error)) => PathOutcome::Complete(Err(error)),
            PathOutcome::Complete(Ok(value)) => {
                PathOutcome::Complete(Ok((value.result().clone(), value.observations().dupe())))
            }
        },
    })
}

async fn compute_root_package_source(
    ctx: &mut DiceComputations<'_>,
    workspace: &NormalizedAbsolutePath,
    request: &RootPackageSourceRequest,
    mode: RootPackageSourceMode,
) -> CancellableResult<RootPackageSourceDriverOutcome> {
    let declared_package = request.package();
    let candidates = match request {
        RootPackageSourceRequest::Build(package) => vec![package.clone()],
        RootPackageSourceRequest::Bzl { package, target } => {
            containing_package_candidates(package, target)
        }
    };
    let mut observations = PathObservationEpoch::empty();
    let mut selected = None;
    let reads_build = matches!(request, RootPackageSourceRequest::Build(_));
    for candidate in candidates {
        let (lookup, next) =
            match source_lookup(ctx, workspace.dupe(), candidate.clone(), mode, reads_build).await?
            {
                PathOutcome::Need(need) => return Ok(source_need(need)),
                PathOutcome::Complete(Err(error)) => {
                    return Ok(SourcePreparationOutcome::Complete(Err(error)));
                }
                PathOutcome::Complete(Ok(value)) => value,
            };
        observations = match merge_source_epoch(mode, observations, &next) {
            Ok(observations) => observations,
            Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
        };
        match lookup.as_ref() {
            Err(error) => {
                return Ok(source_error(
                    RootPackageSourceErrorInner::PackageLookup {
                        package: candidate,
                        error: error.clone(),
                    },
                    observations,
                ));
            }
            Ok(HostRootPackageLookup::Package(package)) => {
                if &candidate != declared_package {
                    return Ok(source_error(
                        RootPackageSourceErrorInner::LabelCrossesPackageBoundary {
                            package: declared_package.clone(),
                            containing_package: candidate,
                        },
                        observations,
                    ));
                }
                selected = Some(package.dupe());
                break;
            }
            Ok(HostRootPackageLookup::NoBuildFile) if &candidate == declared_package => {
                return Ok(source_error(
                    RootPackageSourceErrorInner::NoBuildFile { package: candidate },
                    observations,
                ));
            }
            Ok(HostRootPackageLookup::Deleted) if &candidate == declared_package => {
                return Ok(source_error(
                    RootPackageSourceErrorInner::DeletedPackage { package: candidate },
                    observations,
                ));
            }
            Ok(HostRootPackageLookup::InvalidPackageName { message })
                if &candidate == declared_package =>
            {
                return Ok(source_error(
                    RootPackageSourceErrorInner::InvalidPackageName {
                        package: candidate,
                        message: message.clone(),
                    },
                    observations,
                ));
            }
            Ok(HostRootPackageLookup::NoBuildFile)
            | Ok(HostRootPackageLookup::Deleted)
            | Ok(HostRootPackageLookup::InvalidPackageName { .. }) => {}
        }
    }
    let selected = selected.expect("declared package candidate returns or selects a package");
    let repository_features = if reads_build {
        let (repo, incoming) = match mode {
            RootPackageSourceMode::Legacy => {
                match ctx
                    .compute_cancellable(&HostRepoFileKey::new(workspace.dupe()))
                    .await?
                {
                    PathOutcome::Need(need) => return Ok(source_need(need)),
                    PathOutcome::Complete(value) => {
                        (value.as_ref().clone(), PathObservationEpoch::empty())
                    }
                }
            }
            RootPackageSourceMode::Observed => match ctx
                .compute_cancellable(&HostRepoFileObservationKey::new(workspace.dupe()))
                .await?
            {
                PathOutcome::Need(need) => return Ok(source_need(need)),
                PathOutcome::Complete(Err(error)) => {
                    return Ok(SourcePreparationOutcome::Complete(Err(error)));
                }
                PathOutcome::Complete(Ok(value)) => {
                    (value.result().clone(), value.observations().dupe())
                }
            },
        };
        observations = match merge_source_epoch(mode, observations, &incoming) {
            Ok(value) => value,
            Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
        };
        match repo {
            Ok(value) => value.features().dupe(),
            Err(error) => {
                return Ok(source_error(
                    RootPackageSourceErrorInner::PackageLookup {
                        package: declared_package.clone(),
                        error: HostRootPackageLookupError::RepositoryIgnore(
                            HostRepositoryIgnoreError::RepoFile(error),
                        ),
                    },
                    observations,
                ));
            }
        }
    } else {
        // A .bzl source does not consume package defaults.
        Arc::from([])
    };
    let package_dir = selected
        .package_root()
        .as_path()
        .join(declared_package.as_str());
    let (logical_path, relative_path): (PathBuf, Arc<[u8]>) = match request {
        RootPackageSourceRequest::Build(_) => {
            let name = selected.build_file_name().as_str();
            (package_dir.join(name), Arc::from(name.as_bytes()))
        }
        RootPackageSourceRequest::Bzl { target, .. } => (
            match append_bzl_target(package_dir, target) {
                Ok(path) => path,
                Err(error) => return Ok(source_complete(Err(error), observations)),
            },
            target.raw.clone(),
        ),
    };
    let logical_path = NormalizedAbsolutePath::new(logical_path)
        .expect("selected package roots and validated target remain normalized absolute");
    let (source, next) = match source_file(ctx, logical_path.dupe(), mode).await? {
        PathOutcome::Need(need) => {
            let need = if matches!(mode, RootPackageSourceMode::Observed)
                && matches!(request, RootPackageSourceRequest::Bzl { .. })
                && selected.package_root() == workspace
            {
                need.with_checkout_file_read(workspace, &logical_path)
            } else {
                need
            };
            return Ok(source_need(need));
        }
        PathOutcome::Complete(Err(error)) => {
            return Ok(SourcePreparationOutcome::Complete(Err(error)));
        }
        PathOutcome::Complete(Ok(value)) => value,
    };
    observations = match merge_source_epoch(mode, observations, &next) {
        Ok(observations) => observations,
        Err(error) => return Ok(SourcePreparationOutcome::Complete(Err(error))),
    };
    Ok(match source {
        Err(error) => source_error(
            RootPackageSourceErrorInner::Source {
                logical_path,
                error,
            },
            observations,
        ),
        Ok(HostFileBytes::Missing) => source_error(
            RootPackageSourceErrorInner::Missing { logical_path },
            observations,
        ),
        Ok(HostFileBytes::Present(bytes)) => source_complete(
            Ok(RootPackageSource {
                package_root: selected.package_root().dupe(),
                logical_path,
                relative_path,
                bytes,
                repository_features,
            }),
            observations,
        ),
    })
}

impl Key for RootPackageSourceKey {
    type Value = SourcePreparationOutcome<Arc<Result<RootPackageSource, RootPackageSourceError>>>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        Ok(
            match compute_root_package_source(
                ctx,
                &self.workspace,
                &self.request,
                RootPackageSourceMode::Legacy,
            )
            .await?
            {
                SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
                SourcePreparationOutcome::Complete(Ok((result, _))) => {
                    SourcePreparationOutcome::Complete(result)
                }
                SourcePreparationOutcome::Complete(Err(error)) => {
                    panic!("legacy root package source produced frontier error: {error}")
                }
            },
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ObservedRootPackageSource {
    result: RootPackageSourceCarrier,
    observations: PathObservationEpoch,
}

#[doc(hidden)]
impl ObservedRootPackageSource {
    pub fn result(&self) -> &Result<RootPackageSource, RootPackageSourceError> {
        &self.result
    }

    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub struct RootPackageSourceObservationKey {
    workspace: NormalizedAbsolutePath,
    request: RootPackageSourceRequest,
}

#[doc(hidden)]
impl RootPackageSourceObservationKey {
    pub fn for_build(workspace: NormalizedAbsolutePath, package: PackagePath) -> Self {
        Self {
            workspace,
            request: RootPackageSourceRequest::Build(package),
        }
    }

    pub fn for_bzl(
        workspace: NormalizedAbsolutePath,
        package: PackagePath,
        target: RootPackageBzlTarget,
    ) -> Self {
        Self {
            workspace,
            request: RootPackageSourceRequest::Bzl { package, target },
        }
    }
}

impl fmt::Display for RootPackageSourceObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-")?;
        RootPackageSourceKey {
            workspace: self.workspace.dupe(),
            request: self.request.clone(),
        }
        .fmt(f)
    }
}

impl Key for RootPackageSourceObservationKey {
    type Value =
        SourcePreparationOutcome<Result<ObservedRootPackageSource, ObservedPathFrontierError>>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        Ok(
            match compute_root_package_source(
                ctx,
                &self.workspace,
                &self.request,
                RootPackageSourceMode::Observed,
            )
            .await?
            {
                SourcePreparationOutcome::Need(need) => SourcePreparationOutcome::Need(need),
                SourcePreparationOutcome::Complete(Ok((result, observations))) => {
                    SourcePreparationOutcome::Complete(Ok(ObservedRootPackageSource {
                        result,
                        observations,
                    }))
                }
                SourcePreparationOutcome::Complete(Err(error)) => {
                    SourcePreparationOutcome::Complete(Err(error))
                }
            },
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::fmt;
    #[cfg(unix)]
    use std::hash::Hash;
    #[cfg(unix)]
    use std::hash::Hasher;
    #[cfg(unix)]
    use std::path::PathBuf;
    #[cfg(unix)]
    use std::sync::Arc;
    #[cfg(unix)]
    use std::sync::Mutex;
    #[cfg(unix)]
    use std::sync::atomic::AtomicUsize;
    #[cfg(unix)]
    use std::sync::atomic::Ordering;

    #[cfg(unix)]
    use allocative::Allocative;
    #[cfg(unix)]
    use async_trait::async_trait;
    #[cfg(unix)]
    use compact_str::CompactString;
    #[cfg(unix)]
    use dice::ActivationData;
    #[cfg(unix)]
    use dice::ActivationKind;
    #[cfg(unix)]
    use dice::ActivationTracker;
    #[cfg(unix)]
    use dice::DetectCycles;
    #[cfg(unix)]
    use dice::Dice;
    #[cfg(unix)]
    use dice::DiceComputations;
    #[cfg(unix)]
    use dice::DiceTransaction;
    #[cfg(unix)]
    use dice::DynKey;
    #[cfg(unix)]
    use dice::Key;
    #[cfg(unix)]
    use dice::RichActivation;
    #[cfg(unix)]
    use dice::UserComputationData;
    #[cfg(unix)]
    use dice_futures::cancellation::CancellationContext;
    #[cfg(unix)]
    use dupe::Dupe;
    #[cfg(unix)]
    use slug_events_v2::CaptureEvaluationEvents;
    #[cfg(unix)]
    use slug_events_v2::EvaluationEvent;
    #[cfg(unix)]
    use slug_events_v2::EventBatch;
    #[cfg(unix)]
    use slug_identity_v2::ApparentRepoName;
    #[cfg(unix)]
    use slug_identity_v2::CanonicalLabel;
    #[cfg(unix)]
    use slug_identity_v2::CanonicalRepoName;
    #[cfg(unix)]
    use slug_identity_v2::PackageIdentifier;
    #[cfg(unix)]
    use slug_identity_v2::PackagePath;
    #[cfg(unix)]
    use slug_workspace_v2::NormalizedAbsolutePath;
    #[cfg(unix)]
    use slug_workspace_v2::ObservedPathFrontierError;
    #[cfg(unix)]
    use slug_workspace_v2::PathDirectoryEntries;
    #[cfg(unix)]
    use slug_workspace_v2::PathDirectoryEntry;
    #[cfg(unix)]
    use slug_workspace_v2::PathDirectoryEntryKind;
    #[cfg(unix)]
    use slug_workspace_v2::PathDirectoryName;
    #[cfg(unix)]
    use slug_workspace_v2::PathIoErrorKind;
    #[cfg(unix)]
    use slug_workspace_v2::PathLstat;
    #[cfg(unix)]
    use slug_workspace_v2::PathNodeKind;
    #[cfg(unix)]
    use slug_workspace_v2::PathObservationDemand;
    #[cfg(unix)]
    use slug_workspace_v2::PathObservationEpoch;
    #[cfg(unix)]
    use slug_workspace_v2::PathObservationEpochKey;
    #[cfg(unix)]
    use slug_workspace_v2::PathObservationError;
    #[cfg(unix)]
    use slug_workspace_v2::PathObservationNamespace;
    #[cfg(unix)]
    use slug_workspace_v2::PathObservationOperation;
    #[cfg(unix)]
    use slug_workspace_v2::PathObservationResult;
    #[cfg(unix)]
    use slug_workspace_v2::PathOperationResult;
    #[cfg(unix)]
    use slug_workspace_v2::PathOutcome;
    #[cfg(unix)]
    use slug_workspace_v2::ResolvedPathKey;
    #[cfg(unix)]
    use slug_workspace_v2::ResolvedPathObservationKey;
    #[cfg(unix)]
    use starlark_map::small_map::SmallMap;

    #[cfg(unix)]
    use super::ExternalRepositoryPackageLookup;
    #[cfg(unix)]
    use super::ExternalRepositoryPackageLookupError;
    #[cfg(unix)]
    use super::ExternalRepositoryPackageLookupKey;
    #[cfg(unix)]
    use super::ExternalRepositoryPackageLookupObservationKey;
    #[cfg(unix)]
    use super::HostBuildFileName;
    #[cfg(unix)]
    use super::HostRootPackageLookup;
    #[cfg(unix)]
    use super::HostRootPackageLookupError;
    #[cfg(unix)]
    use super::HostRootPackageLookupKey;
    #[cfg(unix)]
    use super::HostRootPackageLookupObservationKey;
    #[cfg(unix)]
    use super::ObservedHostRootPackageLookup;
    #[cfg(unix)]
    use super::ObservedRootPackageSource;
    #[cfg(unix)]
    use super::RepositoryPackageSourceAddress;
    #[cfg(unix)]
    use super::RepositoryPackageSourceError;
    #[cfg(unix)]
    use super::RepositoryPackageSourceErrorInner;
    #[cfg(unix)]
    use super::RepositoryPackageSourceKey;
    #[cfg(unix)]
    use super::RootPackageBzlTarget;
    #[cfg(unix)]
    use super::RootPackageSource;
    #[cfg(unix)]
    use super::RootPackageSourceError;
    #[cfg(unix)]
    use super::RootPackageSourceErrorInner;
    #[cfg(unix)]
    use super::RootPackageSourceKey;
    #[cfg(unix)]
    use super::RootPackageSourceObservationKey;
    #[cfg(unix)]
    use super::builtin_build_file;
    #[cfg(unix)]
    use super::requires_direct_local_module_support;
    #[cfg(unix)]
    use crate::BzlmodCommandPolicyKey;
    #[cfg(unix)]
    use crate::BzlmodEnvironmentPolicyKey;
    #[cfg(unix)]
    use crate::GeneratedRepositoryFileEffectPlan;
    #[cfg(unix)]
    use crate::HostRepositoryLocalPathPolicy;
    #[cfg(unix)]
    use crate::LockfileMode;
    #[cfg(unix)]
    use crate::OverrideAttributeValue;
    #[cfg(unix)]
    use crate::RepoSpec;
    #[cfg(unix)]
    use crate::RepositorySourceFileError;
    #[cfg(unix)]
    use crate::RootPackagePolicyInputs;
    #[cfg(unix)]
    use crate::RootRepositoryRoute;
    #[cfg(unix)]
    use crate::inject_root_module_request_inputs;
    #[cfg(unix)]
    use crate::inject_root_package_policy_inputs;
    #[cfg(unix)]
    use crate::repo_file::HostRouteRepoFileKey;
    #[cfg(unix)]
    use crate::repo_file::HostRouteRepoFileObservationKey;
    #[cfg(unix)]
    use crate::repository_ignore::HostRepositoryIgnoreKey;
    #[cfg(unix)]
    use crate::repository_ignore::HostRepositoryIgnoreObservationKey;
    #[cfg(unix)]
    use crate::repository_ignore::HostRouteRepositoryIgnoreKey;
    #[cfg(unix)]
    use crate::repository_ignore::HostRouteRepositoryIgnoreObservationKey;
    #[cfg(unix)]
    use crate::source_preparation::RepositoryMaterializationEpochEntry;
    #[cfg(unix)]
    use crate::source_preparation::RepositoryMaterializationKind;
    #[cfg(unix)]
    use crate::source_preparation::RepositoryMaterializationRequest;
    #[cfg(unix)]
    use crate::source_preparation::RepositoryMaterializationRequestId;
    #[cfg(unix)]
    use crate::source_preparation::RepositoryMaterializationResult;
    #[cfg(unix)]
    use crate::source_preparation::RepositoryMaterializationResultEpoch;
    #[cfg(unix)]
    use crate::source_preparation::RepositoryMaterializationResultEpochKey;
    #[cfg(unix)]
    use crate::source_preparation::RepositoryMaterializationSuccess;
    #[cfg(unix)]
    use crate::source_preparation::SourcePreparationOutcome;

    #[cfg(unix)]
    type ScriptEntry = (PathObservationDemand, PathObservationResult);

    #[cfg(unix)]
    fn path(value: &str) -> NormalizedAbsolutePath {
        NormalizedAbsolutePath::new(value).unwrap()
    }

    #[cfg(unix)]
    fn lstat(kind: PathNodeKind, variant: i64) -> PathLstat {
        PathLstat::new(kind, variant, variant, variant, variant, 0o755)
    }

    #[cfg(unix)]
    fn demand(value: &str, operation: PathObservationOperation) -> PathObservationDemand {
        PathObservationDemand::new(PathObservationNamespace::Host, path(value), operation)
    }

    #[cfg(unix)]
    fn observed_lstat(value: &str, result: PathOperationResult<PathLstat>) -> ScriptEntry {
        (
            demand(value, PathObservationOperation::Lstat),
            PathObservationResult::Lstat(result),
        )
    }

    #[cfg(unix)]
    fn present(value: &str, kind: PathNodeKind, variant: i64) -> ScriptEntry {
        observed_lstat(value, PathOperationResult::Present(lstat(kind, variant)))
    }

    #[cfg(unix)]
    fn missing(value: &str) -> ScriptEntry {
        observed_lstat(value, PathOperationResult::Missing)
    }

    #[cfg(unix)]
    fn lstat_error(value: &str) -> ScriptEntry {
        observed_lstat(
            value,
            PathOperationResult::Error(PathObservationError::Io {
                kind: PathIoErrorKind::PermissionDenied,
                raw_os_error: Some(13),
            }),
        )
    }

    #[cfg(unix)]
    fn bytes(value: &str, contents: &'static [u8]) -> ScriptEntry {
        (
            demand(value, PathObservationOperation::FileBytes),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(contents))),
        )
    }

    #[cfg(unix)]
    fn missing_bytes(value: &str) -> ScriptEntry {
        (
            demand(value, PathObservationOperation::FileBytes),
            PathObservationResult::FileBytes(PathOperationResult::Missing),
        )
    }

    #[cfg(unix)]
    fn read_link(value: &str, target: &str) -> ScriptEntry {
        (
            demand(value, PathObservationOperation::ReadLink),
            PathObservationResult::ReadLink(PathOperationResult::Present(Arc::new(PathBuf::from(
                target,
            )))),
        )
    }

    #[cfg(unix)]
    fn missing_read_link(value: &str) -> ScriptEntry {
        (
            demand(value, PathObservationOperation::ReadLink),
            PathObservationResult::ReadLink(PathOperationResult::Missing),
        )
    }

    #[cfg(unix)]
    fn inputs(roots: &[&str], deleted: &[&str], vendor: Option<&str>) -> RootPackagePolicyInputs {
        RootPackagePolicyInputs::new(
            path("/workspace"),
            roots.iter().map(|root| path(root)).collect::<Vec<_>>(),
            deleted,
            vendor.map(path),
            Some("warning"),
        )
        .unwrap()
    }

    #[cfg(unix)]
    fn local_route(root: &str) -> RootRepositoryRoute {
        RootRepositoryRoute::for_test(
            path("/workspace"),
            ApparentRepoName::new("dep").unwrap(),
            "dep".into(),
            CanonicalRepoName::new("dep+").unwrap(),
            RepoSpec {
                rule_id: crate::RepoRuleId {
                    bzl_file: CanonicalLabel::parse(
                        "@@bazel_tools//tools/build_defs/repo:local.bzl",
                    )
                    .unwrap(),
                    rule_name: "local_repository".into(),
                },
                attributes: Arc::new(SmallMap::from_iter([(
                    CompactString::new("path"),
                    OverrideAttributeValue::String(root.into()),
                )])),
            },
        )
    }

    #[cfg(unix)]
    fn builtin_external_key(package: &str) -> ExternalRepositoryPackageLookupKey {
        let route = RootRepositoryRoute::builtin_for_test(path("/workspace"));
        ExternalRepositoryPackageLookupKey::new(
            route.clone(),
            PackageIdentifier::new(
                route.canonical_repo().clone(),
                PackagePath::parse(package).unwrap(),
            ),
        )
        .unwrap()
    }

    #[cfg(unix)]
    async fn builtin_policy_transaction(dice: &Arc<Dice>, inject_policy: bool) -> DiceTransaction {
        let mut updater = dice.updater();
        if inject_policy {
            inject_root_package_policy_inputs(&mut updater, inputs(&[], &[], None)).unwrap();
        }
        updater
            .changed_to(vec![(
                PathObservationEpochKey,
                PathObservationEpoch::empty(),
            )])
            .unwrap();
        updater.commit().await
    }

    #[cfg(unix)]
    #[test]
    fn builtin_marker_selection_prefers_file_build_dot_bazel_then_file_build() {
        let entry =
            |name, kind| PathDirectoryEntry::new(PathDirectoryName::new(name).unwrap(), kind);
        let both_files = PathDirectoryEntries::new([
            entry("BUILD", PathDirectoryEntryKind::File),
            entry("BUILD.bazel", PathDirectoryEntryKind::File),
        ]);
        assert_eq!(
            builtin_build_file(&both_files),
            Some(HostBuildFileName::BuildDotBazel)
        );

        let ineligible_dot_bazel = PathDirectoryEntries::new([
            entry("BUILD", PathDirectoryEntryKind::File),
            entry("BUILD.bazel", PathDirectoryEntryKind::Directory),
        ]);
        assert_eq!(
            builtin_build_file(&ineligible_dot_bazel),
            Some(HostBuildFileName::Build)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn builtin_optional_metadata_and_package_markers_use_catalog_listings() {
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let route = RootRepositoryRoute::builtin_for_test(path("/workspace"));
        let mut no_policy = builtin_policy_transaction(&dice, false).await;

        let SourcePreparationOutcome::Complete(repo) = no_policy
            .compute(&HostRouteRepoFileKey::new(route.clone()))
            .await
            .unwrap()
        else {
            panic!("built-in REPO absence must be complete");
        };
        assert!(
            repo.as_ref()
                .as_ref()
                .unwrap()
                .ignored_directories()
                .is_empty()
        );

        let SourcePreparationOutcome::Complete(Ok(observed_repo)) = no_policy
            .compute(&HostRouteRepoFileObservationKey(HostRouteRepoFileKey::new(
                route.clone(),
            )))
            .await
            .unwrap()
        else {
            panic!("observed built-in REPO absence must be complete");
        };
        assert!(observed_repo.result().as_ref().is_ok());
        assert!(observed_repo.observations().observations().is_empty());

        let mut transaction = builtin_policy_transaction(&dice, true).await;

        let SourcePreparationOutcome::Complete(ignore) = transaction
            .compute(&HostRouteRepositoryIgnoreKey::new(route.clone()))
            .await
            .unwrap()
        else {
            panic!("built-in .bazelignore absence must be complete");
        };
        assert!(
            ignore
                .as_ref()
                .as_ref()
                .unwrap()
                .matching_entry(&PackagePath::parse("tools/test").unwrap())
                .is_none()
        );

        for (package, expected) in [
            ("", ExternalRepositoryPackageLookup::NoBuildFile),
            (
                "src/conditions",
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::Build),
            ),
            (
                "tools/test",
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::Build),
            ),
            (
                "tools/cpp",
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::Build),
            ),
            (
                "tools/cpp/modules_tools",
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::Build),
            ),
            (
                "tools/python",
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::Build),
            ),
            (
                "tools/python/private",
                ExternalRepositoryPackageLookup::NoBuildFile,
            ),
            (
                "tools/python/runfiles",
                ExternalRepositoryPackageLookup::NoBuildFile,
            ),
            (
                "missing/package",
                ExternalRepositoryPackageLookup::NoBuildFile,
            ),
        ] {
            let outcome = transaction
                .compute(&builtin_external_key(package))
                .await
                .unwrap();
            assert_eq!(external_value(outcome), expected, "package {package:?}");
        }

        let SourcePreparationOutcome::Complete(wrong_kind) = transaction
            .compute(&builtin_external_key("MODULE.bazel"))
            .await
            .unwrap()
        else {
            panic!("wrong-kind built-in package directory must be complete");
        };
        assert!(matches!(
            wrong_kind.as_ref(),
            Err(ExternalRepositoryPackageLookupError::RepositoryListing(_))
        ));

        let SourcePreparationOutcome::Complete(Ok(observed_ignore)) = transaction
            .compute(&HostRouteRepositoryIgnoreObservationKey(
                HostRouteRepositoryIgnoreKey::new(route.clone()),
            ))
            .await
            .unwrap()
        else {
            panic!("observed built-in ignore absence must be complete");
        };
        assert!(observed_ignore.result().as_ref().is_ok());
        assert!(observed_ignore.observations().observations().is_empty());

        for package in [
            "tools/test",
            "tools/cpp",
            "tools/cpp/modules_tools",
            "tools/python",
        ] {
            let SourcePreparationOutcome::Complete(Ok(observed_package)) = transaction
                .compute(&ExternalRepositoryPackageLookupObservationKey(
                    builtin_external_key(package),
                ))
                .await
                .unwrap()
            else {
                panic!("observed built-in package marker must be complete for {package}");
            };
            assert!(matches!(
                observed_package.result().as_ref(),
                Ok(ExternalRepositoryPackageLookup::Package(
                    HostBuildFileName::Build
                ))
            ));
            assert!(
                observed_package.observations().observations().is_empty(),
                "package {package:?}"
            );
        }
        for package in ["tools/python/private", "tools/python/runfiles"] {
            let SourcePreparationOutcome::Complete(Ok(observed_package)) = transaction
                .compute(&ExternalRepositoryPackageLookupObservationKey(
                    builtin_external_key(package),
                ))
                .await
                .unwrap()
            else {
                panic!("observed built-in nonpackage must complete for {package}");
            };
            assert!(
                matches!(
                    observed_package.result().as_ref(),
                    Ok(ExternalRepositoryPackageLookup::NoBuildFile)
                ),
                "package {package:?}"
            );
            assert!(observed_package.observations().observations().is_empty());
        }
    }

    #[cfg(unix)]
    #[test]
    fn builtin_optional_input_keys_retain_route_identity_a_b_a() {
        fn key_hash(value: &impl Hash) -> u64 {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            value.hash(&mut hasher);
            hasher.finish()
        }
        let route_a = RootRepositoryRoute::builtin_for_test(path("/workspace-a"));
        let route_b = RootRepositoryRoute::builtin_for_test(path("/workspace-b"));
        let route_restored = RootRepositoryRoute::builtin_for_test(path("/workspace-a"));
        let package_key = |route: RootRepositoryRoute| {
            ExternalRepositoryPackageLookupKey::new(
                route.clone(),
                PackageIdentifier::new(
                    route.canonical_repo().clone(),
                    PackagePath::parse("tools/test").unwrap(),
                ),
            )
            .unwrap()
        };
        for hashes in [
            [
                key_hash(&HostRouteRepoFileKey::new(route_a.clone())),
                key_hash(&HostRouteRepoFileKey::new(route_b.clone())),
                key_hash(&HostRouteRepoFileKey::new(route_restored.clone())),
            ],
            [
                key_hash(&HostRouteRepositoryIgnoreKey::new(route_a.clone())),
                key_hash(&HostRouteRepositoryIgnoreKey::new(route_b.clone())),
                key_hash(&HostRouteRepositoryIgnoreKey::new(route_restored.clone())),
            ],
            [
                key_hash(&package_key(route_a)),
                key_hash(&package_key(route_b)),
                key_hash(&package_key(route_restored)),
            ],
        ] {
            assert_eq!(hashes[0], hashes[2]);
            assert_ne!(hashes[0], hashes[1]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn builtin_optional_input_branches_preserve_natural_dependency_order() {
        let repo_source = include_str!("repo_file.rs");
        let repo_driver = &repo_source[repo_source
            .find("async fn drive_host_route_repo_file")
            .unwrap()..];
        assert!(
            repo_driver.find("is_builtin_bazel_tools").unwrap()
                < repo_driver
                    .find("RootRepoFileSemanticsProjectionKey")
                    .unwrap()
        );
        let ignore_source = include_str!("repository_ignore.rs");
        let ignore_driver = &ignore_source[ignore_source
            .find("async fn drive_host_route_repository_ignore")
            .unwrap()..];
        assert!(
            ignore_driver.find("is_builtin_bazel_tools").unwrap()
                < ignore_driver.find("drive_route_ignore_source").unwrap()
        );
        let package_driver = &include_str!("host_package.rs")[include_str!("host_package.rs")
            .find("async fn drive_external_repository_package_lookup")
            .unwrap()..];
        assert!(
            package_driver.find("is_builtin_bazel_tools").unwrap()
                < package_driver
                    .find("HostRepositoryPathKey::from_source_route")
                    .unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn repository_package_source_preflight_follows_route_source_polarity() {
        let direct = local_route("dep");
        let generated = RootRepositoryRoute::for_generated_repo_spec(
            path("/workspace"),
            ApparentRepoName::new("generated").unwrap(),
            CanonicalRepoName::new("+ext+generated").unwrap(),
            direct.repo_spec().clone(),
            HostRepositoryLocalPathPolicy::LocalUnsupported,
            GeneratedRepositoryFileEffectPlan::build(std::iter::empty::<(
                CompactString,
                Arc<[u8]>,
                bool,
            )>())
            .unwrap(),
        )
        .unwrap();
        let builtin = RootRepositoryRoute::builtin_for_test(path("/workspace"));

        assert!(requires_direct_local_module_support(&direct));
        assert!(!requires_direct_local_module_support(&generated));
        assert!(requires_direct_local_module_support(&builtin));
    }

    #[cfg(unix)]
    fn route_materialization(root: &str) -> RepositoryMaterializationResultEpoch {
        let route = local_route(root);
        RepositoryMaterializationResultEpoch::new(
            path("/workspace"),
            [RepositoryMaterializationEpochEntry {
                request: Arc::new(RepositoryMaterializationRequest {
                    id: RepositoryMaterializationRequestId {
                        workspace: path("/workspace"),
                        canonical_repo: route.canonical_repo().clone(),
                    },
                    repo_spec: route.repo_spec().clone(),
                    kind: RepositoryMaterializationKind::Local {
                        logical_root: path(&format!("/workspace/{root}")),
                    },
                }),
                result: RepositoryMaterializationResult::Success(
                    RepositoryMaterializationSuccess::Local,
                ),
            }],
        )
        .unwrap()
    }

    #[cfg(unix)]
    fn route_prelude(
        root: &str,
        repo: Option<&'static [u8]>,
        ignore: Option<&'static [u8]>,
        variant: i64,
    ) -> Vec<ScriptEntry> {
        let root = format!("/workspace/{root}");
        let mut entries = vec![
            present("/", PathNodeKind::Directory, variant),
            present("/workspace", PathNodeKind::Directory, variant),
            present(&root, PathNodeKind::Directory, variant),
        ];
        entries.extend([
            present(
                "/workspace/MODULE.bazel",
                PathNodeKind::RegularFile,
                variant,
            ),
            bytes(
                "/workspace/MODULE.bazel",
                Box::leak(
                    format!(
                        "module(name = \"root\")\nbazel_dep(name = \"dep\", version = \"1.0.0\")\nlocal_path_override(module_name = \"dep\", path = \"{}\")\n",
                        root.strip_prefix("/workspace/").unwrap()
                    )
                    .into_bytes()
                    .into_boxed_slice(),
                ),
            ),
            present(
                &format!("{root}/MODULE.bazel"),
                PathNodeKind::RegularFile,
                variant,
            ),
            bytes(
                &format!("{root}/MODULE.bazel"),
                b"module(name = \"dep\", version = \"1.0.0\")\n",
            ),
        ]);
        for (name, source) in [("REPO.bazel", repo), (".bazelignore", ignore)] {
            let logical = format!("{root}/{name}");
            match source {
                Some(source) => {
                    entries.push(present(&logical, PathNodeKind::RegularFile, variant));
                    entries.push(bytes(&logical, source));
                }
                None => entries.push(missing(&logical)),
            }
        }
        entries
    }

    #[cfg(unix)]
    fn external_key(root: &str, package: &str) -> ExternalRepositoryPackageLookupKey {
        let route = local_route(root);
        ExternalRepositoryPackageLookupKey::new(
            route.clone(),
            PackageIdentifier::new(
                route.canonical_repo().clone(),
                PackagePath::parse(package).unwrap(),
            ),
        )
        .unwrap()
    }

    #[cfg(unix)]
    fn external_source_key(root: &str, package: &str) -> RepositoryPackageSourceKey {
        let route = local_route(root);
        RepositoryPackageSourceKey::new(
            route.clone(),
            PackageIdentifier::new(
                route.canonical_repo().clone(),
                PackagePath::parse(package).unwrap(),
            ),
        )
        .unwrap()
    }

    #[cfg(unix)]
    async fn external_transaction(
        dice: &Arc<Dice>,
        root: &str,
        deleted: &[&str],
        entries: Vec<ScriptEntry>,
        tracker: Option<Arc<RouteRepoEventTracker>>,
    ) -> DiceTransaction {
        let mut data = UserComputationData {
            activation_tracker: tracker.map(|tracker| tracker as Arc<dyn ActivationTracker>),
            ..Default::default()
        };
        data.data.set(CaptureEvaluationEvents);
        let mut updater = dice.updater_with_data(data);
        inject_root_package_policy_inputs(&mut updater, inputs(&[], deleted, None)).unwrap();
        inject_root_module_request_inputs(
            &mut updater,
            std::path::Path::new("/workspace"),
            BzlmodCommandPolicyKey::from_flags(None, false).unwrap(),
            BzlmodEnvironmentPolicyKey::from_bzlmod_allow_yanked_versions(None).unwrap(),
            LockfileMode::Update,
        )
        .unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, epoch(&entries))])
            .unwrap();
        updater
            .changed_to(vec![(
                RepositoryMaterializationResultEpochKey {
                    workspace: path("/workspace"),
                },
                route_materialization(root),
            )])
            .unwrap();
        updater.commit().await
    }

    #[cfg(unix)]
    async fn route_repo_value(
        dice: &Arc<Dice>,
        entries: Vec<ScriptEntry>,
        materialized: bool,
        capture: bool,
        tracker: Arc<RouteRepoEventTracker>,
    ) -> <HostRouteRepoFileKey as Key>::Value {
        let mut data = UserComputationData {
            activation_tracker: Some(tracker as Arc<dyn ActivationTracker>),
            ..Default::default()
        };
        if capture {
            data.data.set(CaptureEvaluationEvents);
        }
        let mut updater = dice.updater_with_data(data);
        inject_root_package_policy_inputs(&mut updater, inputs(&[], &[], None)).unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, epoch(&entries))])
            .unwrap();
        let materialization = if materialized {
            route_materialization("dep")
        } else {
            RepositoryMaterializationResultEpoch::new(path("/workspace"), []).unwrap()
        };
        updater
            .changed_to(vec![(
                RepositoryMaterializationResultEpochKey {
                    workspace: path("/workspace"),
                },
                materialization,
            )])
            .unwrap();
        updater
            .commit()
            .await
            .compute(&HostRouteRepoFileKey::new(local_route("dep")))
            .await
            .unwrap()
    }

    #[cfg(unix)]
    fn external_value(
        outcome: SourcePreparationOutcome<
            Arc<
                Result<
                    ExternalRepositoryPackageLookup,
                    super::ExternalRepositoryPackageLookupError,
                >,
            >,
        >,
    ) -> ExternalRepositoryPackageLookup {
        let SourcePreparationOutcome::Complete(value) = outcome else {
            panic!("external lookup returned Need");
        };
        value.as_ref().as_ref().unwrap().dupe()
    }

    #[cfg(unix)]
    #[derive(Debug, Clone, PartialEq, Eq)]
    struct RouteRepoActivation {
        kind: ActivationKind,
        batch: Option<EventBatch>,
    }

    #[cfg(unix)]
    #[derive(Default)]
    struct RouteRepoEventTracker(Mutex<Vec<RouteRepoActivation>>);

    #[cfg(unix)]
    impl RouteRepoEventTracker {
        fn take(&self) -> Vec<RouteRepoActivation> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    #[cfg(unix)]
    impl ActivationTracker for RouteRepoEventTracker {
        fn key_activated(
            &self,
            _: &DynKey,
            _: &mut dyn Iterator<Item = &DynKey>,
            _: ActivationData,
        ) {
        }

        fn tracks_rich_activations(&self) -> bool {
            true
        }

        fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
            if key.downcast_ref::<HostRouteRepoFileKey>().is_some() {
                self.0.lock().unwrap().push(RouteRepoActivation {
                    kind: activation.kind(),
                    batch: activation
                        .evaluation_data()
                        .and_then(|data| data.downcast_ref::<EventBatch>())
                        .map(Dupe::dupe),
                });
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn route_repo_event_lifecycle_is_exact() {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let tracker = Arc::new(RouteRepoEventTracker::default());
        let source = Some(b"print('captured')\n".as_slice());

        let value = route_repo_value(
            &dice,
            route_prelude("dep", source, None, 50),
            true,
            true,
            tracker.clone(),
        )
        .await;
        assert!(matches!(value, SourcePreparationOutcome::Complete(value) if value.is_ok()));
        let activations = tracker.take();
        assert!(matches!(
            activations.as_slice(),
            [RouteRepoActivation {
                kind: ActivationKind::Evaluated,
                batch: Some(batch),
            }] if matches!(
                batch.events(),
                [EvaluationEvent::StarlarkPrint { text, .. }] if text == "captured"
            )
        ));

        route_repo_value(
            &dice,
            route_prelude("dep", source, None, 50),
            true,
            true,
            tracker.clone(),
        )
        .await;
        assert_eq!(
            tracker.take(),
            [RouteRepoActivation {
                kind: ActivationKind::Reused,
                batch: None,
            }]
        );

        let absent = route_repo_value(
            &dice,
            route_prelude("dep", None, None, 51),
            true,
            true,
            tracker.clone(),
        )
        .await;
        assert!(matches!(absent, SourcePreparationOutcome::Complete(value) if value.is_ok()));
        let activations = tracker.take();
        assert!(matches!(
            activations.as_slice(),
            [RouteRepoActivation {
                kind: ActivationKind::Evaluated,
                batch: Some(batch),
            }] if batch.events().is_empty()
        ));

        let repo_path = path("/workspace/dep/REPO.bazel");
        let mut entries = route_prelude("dep", None, None, 52);
        entries.retain(|(demand, _)| demand.path() != &repo_path);
        entries.push(present(
            "/workspace/dep/REPO.bazel",
            PathNodeKind::Directory,
            52,
        ));
        let failed = route_repo_value(&dice, entries, true, true, tracker.clone()).await;
        assert!(matches!(
            failed,
            SourcePreparationOutcome::Complete(value)
                if matches!(value.as_ref(), Err(crate::repo_file::HostRouteRepoFileError::Source(_)))
        ));
        let activations = tracker.take();
        assert!(matches!(
            activations.as_slice(),
            [RouteRepoActivation {
                kind: ActivationKind::Evaluated,
                batch: Some(batch),
            }] if batch.events().is_empty()
        ));

        let need = route_repo_value(&dice, Vec::new(), false, true, tracker.clone()).await;
        assert!(matches!(need, SourcePreparationOutcome::Need(_)));
        assert_eq!(
            tracker.take(),
            [RouteRepoActivation {
                kind: ActivationKind::Evaluated,
                batch: None,
            }]
        );

        let uncaptured = route_repo_value(
            &dice,
            route_prelude("dep", Some(b"print('DIRECT')\n"), None, 53),
            true,
            false,
            tracker.clone(),
        )
        .await;
        assert!(matches!(uncaptured, SourcePreparationOutcome::Complete(value) if value.is_ok()));
        assert_eq!(
            tracker.take(),
            [RouteRepoActivation {
                kind: ActivationKind::Evaluated,
                batch: None,
            }]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_lookup_validates_and_canonically_deletes_without_route_or_event() {
        let route = local_route("dep");
        assert!(
            ExternalRepositoryPackageLookupKey::new(
                route.clone(),
                PackageIdentifier::new(
                    CanonicalRepoName::new("other+").unwrap(),
                    PackagePath::parse("pkg").unwrap(),
                ),
            )
            .is_none()
        );

        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut transaction = dice.updater().commit().await;
        let invalid = external_key("dep", "bad:name");
        assert!(matches!(
            external_value(transaction.compute(&invalid).await.unwrap()),
            ExternalRepositoryPackageLookup::InvalidPackageName { .. }
        ));

        let tracker = Arc::new(RouteRepoEventTracker::default());
        let mut data = UserComputationData {
            activation_tracker: Some(tracker.clone() as Arc<dyn ActivationTracker>),
            ..Default::default()
        };
        data.data.set(CaptureEvaluationEvents);
        let mut updater = dice.updater_with_data(data);
        inject_root_package_policy_inputs(&mut updater, inputs(&[], &["@dep+//pkg"], None))
            .unwrap();
        let mut transaction = updater.commit().await;
        assert_eq!(
            external_value(
                transaction
                    .compute(&external_key("dep", "pkg"))
                    .await
                    .unwrap()
            ),
            ExternalRepositoryPackageLookup::Deleted
        );
        assert!(tracker.take().is_empty());

        let mut updater = transaction.into_updater();
        inject_root_package_policy_inputs(&mut updater, inputs(&[], &["@dep//pkg"], None)).unwrap();
        updater
            .changed_to(vec![(
                RepositoryMaterializationResultEpochKey {
                    workspace: path("/workspace"),
                },
                RepositoryMaterializationResultEpoch::new(path("/workspace"), []).unwrap(),
            )])
            .unwrap();
        let mut transaction = updater.commit().await;
        let outcome = transaction
            .compute(&external_key("dep", "pkg"))
            .await
            .unwrap();
        assert!(matches!(outcome, SourcePreparationOutcome::Need(_)));
        assert!(!ExternalRepositoryPackageLookupKey::validity(&outcome));
        assert!(!ExternalRepositoryPackageLookupKey::equality(
            &outcome, &outcome
        ));
        assert_eq!(
            tracker.take(),
            [RouteRepoActivation {
                kind: ActivationKind::Evaluated,
                batch: None,
            }]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_lookup_reacts_to_repo_and_bazelignore_edits_with_child_events() {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let tracker = Arc::new(RouteRepoEventTracker::default());
        let mut entries = route_prelude(
            "dep",
            Some(b"print('one')\nignore_directories(['repo_deleted'])\n"),
            Some(b"file_deleted\n"),
            1,
        );
        let mut transaction = external_transaction(
            &dice,
            "dep",
            &[],
            std::mem::take(&mut entries),
            Some(tracker.clone()),
        )
        .await;
        for package in ["repo_deleted", "file_deleted"] {
            assert_eq!(
                external_value(
                    transaction
                        .compute(&external_key("dep", package))
                        .await
                        .unwrap()
                ),
                ExternalRepositoryPackageLookup::IgnoredDirectory
            );
        }
        let activations = tracker.take();
        assert!(matches!(
            activations.as_slice(),
            [RouteRepoActivation {
                kind: ActivationKind::Evaluated,
                batch: Some(batch),
            }] if matches!(
                batch.events(),
                [EvaluationEvent::StarlarkPrint { text, .. }] if text == "one"
            )
        ));

        let mut entries = route_prelude(
            "dep",
            Some(b"print('two')\nignore_directories(['other'])\n"),
            Some(b"also_other\n"),
            2,
        );
        for package in ["repo_deleted", "file_deleted"] {
            entries.extend([
                present(
                    &format!("/workspace/dep/{package}"),
                    PathNodeKind::Directory,
                    2,
                ),
                present(
                    &format!("/workspace/dep/{package}/BUILD.bazel"),
                    PathNodeKind::RegularFile,
                    2,
                ),
            ]);
        }
        let mut transaction =
            external_transaction(&dice, "dep", &[], entries, Some(tracker.clone())).await;
        for package in ["repo_deleted", "file_deleted"] {
            assert_eq!(
                external_value(
                    transaction
                        .compute(&external_key("dep", package))
                        .await
                        .unwrap()
                ),
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::BuildDotBazel)
            );
        }
        let activations = tracker.take();
        assert!(
            matches!(
                activations.as_slice(),
            [RouteRepoActivation {
                kind: ActivationKind::Evaluated,
                batch: Some(batch),
            }, RouteRepoActivation {
                kind: ActivationKind::Reused,
                batch: None,
            }] if matches!(
                batch.events(),
                [EvaluationEvent::StarlarkPrint { text, .. }] if text == "two"
            )
            ),
            "{activations:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_lookup_build_priority_kinds_symlink_errors_and_lifecycle() {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let key = external_key("dep", "pkg");
        let cases = [
            (
                Some(PathNodeKind::RegularFile),
                Some(PathNodeKind::RegularFile),
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::BuildDotBazel),
            ),
            (
                Some(PathNodeKind::Directory),
                Some(PathNodeKind::SpecialFile),
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::Build),
            ),
            (
                None,
                Some(PathNodeKind::RegularFile),
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::Build),
            ),
            (None, None, ExternalRepositoryPackageLookup::NoBuildFile),
            (
                Some(PathNodeKind::RegularFile),
                None,
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::BuildDotBazel),
            ),
        ];
        let mut observed = Vec::new();
        for (variant, (primary, fallback, expected)) in cases.into_iter().enumerate() {
            let variant = variant as i64 + 10;
            let mut entries = route_prelude("dep", None, None, variant);
            entries.push(present(
                "/workspace/dep/pkg",
                PathNodeKind::Directory,
                variant,
            ));
            for (name, kind) in [("BUILD.bazel", primary), ("BUILD", fallback)] {
                let marker = format!("/workspace/dep/pkg/{name}");
                entries.push(match kind {
                    Some(kind) => present(&marker, kind, variant),
                    None => missing(&marker),
                });
            }
            let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
            let value = external_value(transaction.compute(&key).await.unwrap());
            assert_eq!(value, expected);
            observed.push(value);
        }
        assert_eq!(observed[0], observed[4]);

        let mut entries = route_prelude("dep", None, None, 20);
        entries.extend([
            present("/workspace/dep/pkg", PathNodeKind::Directory, 20),
            present("/workspace/dep/pkg/BUILD.bazel", PathNodeKind::Symlink, 20),
            read_link("/workspace/dep/pkg/BUILD.bazel", "/physical/selected"),
            present("/physical", PathNodeKind::Directory, 20),
            present("/physical/selected", PathNodeKind::RegularFile, 20),
        ]);
        let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
        assert_eq!(
            external_value(transaction.compute(&key).await.unwrap()),
            ExternalRepositoryPackageLookup::Package(HostBuildFileName::BuildDotBazel)
        );

        let mut entries = route_prelude("dep", None, None, 21);
        entries.extend([
            present("/workspace/dep/pkg", PathNodeKind::Directory, 21),
            lstat_error("/workspace/dep/pkg/BUILD.bazel"),
            present("/workspace/dep/pkg/BUILD", PathNodeKind::RegularFile, 21),
        ]);
        let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
        assert!(matches!(
            transaction.compute(&key).await.unwrap(),
            SourcePreparationOutcome::Complete(value)
                if matches!(value.as_ref(), Err(super::ExternalRepositoryPackageLookupError::Path(_)))
        ));

        let mut entries = route_prelude("dep", None, None, 22);
        entries.extend([
            present("/workspace/dep/pkg", PathNodeKind::Directory, 22),
            present("/workspace/dep/pkg/BUILD", PathNodeKind::RegularFile, 22),
        ]);
        let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
        let SourcePreparationOutcome::Need(needs) = transaction.compute(&key).await.unwrap() else {
            panic!("missing primary observation must stop before fallback");
        };
        let demands = needs.path_observations().unwrap().demands();
        assert!(
            demands
                .iter()
                .any(|demand| demand.path() == &path("/workspace/dep/pkg/BUILD.bazel"))
        );
        assert!(
            demands
                .iter()
                .all(|demand| demand.path() != &path("/workspace/dep/pkg/BUILD"))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_lookup_retains_typed_repo_and_ignore_errors() {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let key = external_key("dep", "pkg");
        let tracker = Arc::new(RouteRepoEventTracker::default());
        let entries = route_prelude("dep", Some(b"x =\n"), None, 40);
        let mut transaction =
            external_transaction(&dice, "dep", &[], entries, Some(tracker.clone())).await;
        assert!(matches!(
            transaction.compute(&key).await.unwrap(),
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(super::ExternalRepositoryPackageLookupError::RepositoryIgnore(
                        crate::repository_ignore::HostRepositoryIgnoreError::RouteRepoFile(
                            crate::repo_file::HostRouteRepoFileError::Evaluation(
                                crate::repo_file::HostRepoFileError::Syntax { .. }
                            )
                        )
                    ))
                )
        ));
        let activations = tracker.take();
        assert!(matches!(
            activations.as_slice(),
            [RouteRepoActivation {
                kind: ActivationKind::Evaluated,
                batch: Some(batch),
            }] if matches!(batch.events(), [EvaluationEvent::Diagnostic { .. }])
        ));

        let entries = route_prelude("dep", None, Some(b"/absolute\n"), 41);
        let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
        assert!(matches!(
            transaction.compute(&key).await.unwrap(),
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(super::ExternalRepositoryPackageLookupError::RepositoryIgnore(
                        crate::repository_ignore::HostRepositoryIgnoreError::InvalidAbsolute { .. }
                    ))
                )
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn external_lookup_route_identity_is_a_to_b_to_a() {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut seen = Vec::new();
        for root in ["dep-a", "dep-b", "dep-a"] {
            let key = external_key(root, "pkg");
            let mut entries = route_prelude(root, None, None, 30);
            entries.extend([
                present(
                    &format!("/workspace/{root}/pkg"),
                    PathNodeKind::Directory,
                    30,
                ),
                present(
                    &format!("/workspace/{root}/pkg/BUILD.bazel"),
                    PathNodeKind::RegularFile,
                    30,
                ),
            ]);
            let mut transaction = external_transaction(&dice, root, &[], entries, None).await;
            let outcome = transaction.compute(&key).await.unwrap();
            assert_eq!(
                external_value(outcome.clone()),
                ExternalRepositoryPackageLookup::Package(HostBuildFileName::BuildDotBazel)
            );
            seen.push((key, outcome));
        }
        assert_ne!(seen[0].0, seen[1].0);
        assert_eq!(seen[0].0, seen[2].0);
        assert!(ExternalRepositoryPackageLookupKey::equality(
            &seen[0].1, &seen[2].1
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn repository_package_source_selects_one_marker_and_replays_its_lifecycle() {
        let route = local_route("dep");
        assert!(
            RepositoryPackageSourceKey::new(
                route,
                PackageIdentifier::new(
                    CanonicalRepoName::new("other+").unwrap(),
                    PackagePath::parse("pkg").unwrap(),
                ),
            )
            .is_none()
        );

        let dice = Dice::builder().build(DetectCycles::Enabled);
        let key = external_source_key("dep", "pkg");
        for (variant, primary, fallback, expected_name, expected_bytes) in [
            (
                60,
                Some(b"primary".as_slice()),
                Some(b"fallback".as_slice()),
                "BUILD.bazel",
                b"primary".as_slice(),
            ),
            (
                61,
                Some(b"edited".as_slice()),
                Some(b"fallback".as_slice()),
                "BUILD.bazel",
                b"edited".as_slice(),
            ),
            (
                62,
                None,
                Some(b"fallback".as_slice()),
                "BUILD",
                b"fallback".as_slice(),
            ),
            (
                63,
                Some(b"restored".as_slice()),
                None,
                "BUILD.bazel",
                b"restored".as_slice(),
            ),
        ] {
            let mut entries = route_prelude("dep", None, None, variant);
            entries.push(present(
                "/workspace/dep/pkg",
                PathNodeKind::Directory,
                variant,
            ));
            for (name, source) in [("BUILD.bazel", primary), ("BUILD", fallback)] {
                let marker = format!("/workspace/dep/pkg/{name}");
                if let Some(source) = source {
                    entries.push(present(&marker, PathNodeKind::RegularFile, variant));
                    entries.push(bytes(&marker, source));
                } else {
                    entries.push(missing(&marker));
                }
            }
            let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
            let outcome = transaction.compute(&key).await.unwrap();
            let SourcePreparationOutcome::Complete(value) = &outcome else {
                panic!("complete selected source epoch returned Need");
            };
            let source = value.as_ref().as_ref().unwrap();
            assert_eq!(source.build_file_name(), expected_name);
            assert_eq!(source.bytes().as_ref(), expected_bytes);
            assert_eq!(
                source.address(),
                &RepositoryPackageSourceAddress::Host(path(&format!(
                    "/workspace/dep/pkg/{expected_name}"
                )))
            );
            assert!(RepositoryPackageSourceKey::validity(&outcome));
            assert!(RepositoryPackageSourceKey::equality(&outcome, &outcome));
        }

        let mut entries = route_prelude("dep", None, None, 64);
        entries.extend([
            present("/workspace/dep/pkg", PathNodeKind::Directory, 64),
            present(
                "/workspace/dep/pkg/BUILD.bazel",
                PathNodeKind::RegularFile,
                64,
            ),
        ]);
        let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
        let need = transaction.compute(&key).await.unwrap();
        assert!(matches!(need, SourcePreparationOutcome::Need(_)));
        assert!(!RepositoryPackageSourceKey::validity(&need));
        assert!(!RepositoryPackageSourceKey::equality(&need, &need));

        let mut entries = route_prelude("dep", None, None, 65);
        entries.extend([
            present("/workspace/dep/pkg", PathNodeKind::Directory, 65),
            present(
                "/workspace/dep/pkg/BUILD.bazel",
                PathNodeKind::RegularFile,
                65,
            ),
            missing_bytes("/workspace/dep/pkg/BUILD.bazel"),
        ]);
        let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
        let absent = transaction.compute(&key).await.unwrap();
        assert!(matches!(
            &absent,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    &value.as_ref().as_ref().unwrap_err().inner,
                    RepositoryPackageSourceErrorInner::Source {
                        logical_path,
                        error: RepositorySourceFileError::InconsistentState { .. },
                    } if logical_path.as_path() == PathBuf::from("pkg/BUILD.bazel")
                )
        ));

        let mut entries = route_prelude("dep", None, None, 66);
        entries.extend([
            present("/workspace/dep/pkg", PathNodeKind::Directory, 66),
            missing("/workspace/dep/pkg/BUILD.bazel"),
            missing("/workspace/dep/pkg/BUILD"),
        ]);
        let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
        let deleted = transaction.compute(&key).await.unwrap();
        assert!(matches!(
            deleted,
            SourcePreparationOutcome::Complete(value)
                if matches!(
                    &value.as_ref().as_ref().unwrap_err().inner,
                    RepositoryPackageSourceErrorInner::NoBuildFile { .. }
                )
        ));

        let mut entries = route_prelude("dep", None, None, 67);
        entries.extend([
            present("/workspace/dep/pkg", PathNodeKind::Directory, 67),
            present(
                "/workspace/dep/pkg/BUILD.bazel",
                PathNodeKind::RegularFile,
                67,
            ),
            bytes("/workspace/dep/pkg/BUILD.bazel", b"recreated"),
        ]);
        let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
        let recreated = transaction.compute(&key).await.unwrap();
        assert!(matches!(
            recreated,
            SourcePreparationOutcome::Complete(value)
                if value.as_ref().as_ref().unwrap().bytes().as_ref() == b"recreated"
        ));

        let tracker = Arc::new(RouteRepoEventTracker::default());
        let mut transaction = external_transaction(
            &dice,
            "dep",
            &["@dep+//pkg"],
            route_prelude("dep", None, None, 68),
            Some(tracker.clone()),
        )
        .await;
        let deleted = transaction.compute(&key).await.unwrap();
        assert!(matches!(
            deleted,
            SourcePreparationOutcome::Complete(value)
                if value.as_ref().as_ref().unwrap_err().to_string().contains("is deleted")
        ));
        assert!(tracker.take().is_empty());

        let mut routed = Vec::new();
        for (variant, root) in [(68, "dep-a"), (69, "dep-b"), (68, "dep-a")] {
            let key = external_source_key(root, "pkg");
            let marker = format!("/workspace/{root}/pkg/BUILD.bazel");
            let mut entries = route_prelude(root, None, None, variant);
            entries.extend([
                present(
                    &format!("/workspace/{root}/pkg"),
                    PathNodeKind::Directory,
                    variant,
                ),
                present(&marker, PathNodeKind::RegularFile, variant),
                bytes(&marker, b"same"),
            ]);
            let mut transaction = external_transaction(&dice, root, &[], entries, None).await;
            routed.push((key.clone(), transaction.compute(&key).await.unwrap()));
        }
        assert_ne!(routed[0].0, routed[1].0);
        assert_eq!(routed[0].0, routed[2].0);
        assert!(!RepositoryPackageSourceKey::equality(
            &routed[0].1,
            &routed[1].1
        ));
        assert!(RepositoryPackageSourceKey::equality(
            &routed[0].1,
            &routed[2].1
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn repository_package_source_retains_complete_module_evaluation_error_chain() {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let key = external_source_key("dep", "pkg");
        let mut entries = route_prelude("dep", None, None, 72);
        let module_bytes = demand(
            "/workspace/dep/MODULE.bazel",
            PathObservationOperation::FileBytes,
        );
        entries.retain(|(incoming, _)| incoming != &module_bytes);
        entries.push(bytes(
            "/workspace/dep/MODULE.bazel",
            b"module(name = 'dep', version = '1.0.0')\nfail('ordinary-module-error')\n",
        ));
        let mut transaction = external_transaction(&dice, "dep", &[], entries, None).await;
        let SourcePreparationOutcome::Complete(value) = transaction.compute(&key).await.unwrap()
        else {
            panic!("ordinary module failure must be Complete")
        };
        let error = value.as_ref().as_ref().unwrap_err();
        assert!(!error.is_unsupported_feature());
        assert!(error.to_string().contains("ordinary-module-error"));
        let support = std::error::Error::source(error).expect("source retains support error");
        assert!(support.to_string().contains("ordinary-module-error"));
        let evaluation = support.source().expect("support retains evaluation owner");
        assert!(evaluation.to_string().contains("ordinary-module-error"));
        assert!(
            evaluation.source().is_some(),
            "evaluation owner retains the interpreter error"
        );
    }

    #[cfg(unix)]
    #[test]
    fn repository_package_source_errors_preserve_structural_classes_and_chain() {
        let package = PackageIdentifier::new(
            CanonicalRepoName::new("dep+").unwrap(),
            PackagePath::parse("pkg").unwrap(),
        );
        let marker = Arc::new(PathBuf::from("pkg/BUILD.bazel"));
        let lookup = RepositoryPackageSourceError::new(RepositoryPackageSourceErrorInner::Lookup {
            package: package.clone(),
            error: ExternalRepositoryPackageLookupError::Path(
                RepositorySourceFileError::InvalidRepoRelativePath {
                    requested_path: marker.clone(),
                },
            ),
        });
        assert_eq!(lookup, lookup.clone());
        assert!(lookup.to_string().contains("selecting BUILD source"));
        assert!(std::error::Error::source(&lookup).is_some());

        let errors = [
            RepositoryPackageSourceError::new(
                RepositoryPackageSourceErrorInner::InvalidPackageName {
                    package: package.clone(),
                    message: Arc::from("bad name"),
                },
            ),
            RepositoryPackageSourceError::new(RepositoryPackageSourceErrorInner::Deleted {
                package: package.clone(),
            }),
            RepositoryPackageSourceError::new(RepositoryPackageSourceErrorInner::NoBuildFile {
                package: package.clone(),
            }),
            RepositoryPackageSourceError::new(RepositoryPackageSourceErrorInner::Source {
                logical_path: marker.clone(),
                error: RepositorySourceFileError::InvalidRepoRelativePath {
                    requested_path: marker.clone(),
                },
            }),
            RepositoryPackageSourceError::new(
                RepositoryPackageSourceErrorInner::SelectedSourceAbsent {
                    logical_path: marker,
                },
            ),
        ];
        for error in errors {
            assert_eq!(error, error.clone());
            assert!(!error.to_string().is_empty());
            assert!(std::error::Error::source(&error).is_none());
        }
    }

    #[cfg(unix)]
    fn repository_prelude(roots: &[&str], variant: i64) -> Vec<ScriptEntry> {
        let mut entries = vec![
            present("/", PathNodeKind::Directory, variant),
            present("/workspace", PathNodeKind::Directory, variant),
            missing("/workspace/REPO.bazel"),
        ];
        for root in roots {
            entries.push(present(root, PathNodeKind::Directory, variant));
            entries.push(missing(&format!("{root}/.bazelignore")));
        }
        entries
    }

    #[cfg(unix)]
    fn epoch(entries: &[ScriptEntry]) -> PathObservationEpoch {
        PathObservationEpoch::new(
            entries
                .iter()
                .map(|(demand, result)| (demand.dupe(), result.dupe())),
        )
        .unwrap()
    }

    #[cfg(unix)]
    async fn lookup(
        policy: RootPackagePolicyInputs,
        entries: Vec<ScriptEntry>,
        package: &str,
    ) -> PathOutcome<Arc<Result<HostRootPackageLookup, super::HostRootPackageLookupError>>> {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        inject_root_package_policy_inputs(&mut updater, policy).unwrap();
        updater
            .changed_to(vec![(
                PathObservationEpochKey,
                PathObservationEpoch::new(entries).unwrap(),
            )])
            .unwrap();
        let mut transaction = updater.commit().await;
        transaction
            .compute(&HostRootPackageLookupKey::new(
                path("/workspace"),
                PackagePath::parse(package).unwrap(),
            ))
            .await
            .unwrap()
    }

    #[cfg(unix)]
    async fn lookup_without_observations(
        policy: Option<RootPackagePolicyInputs>,
        package: &str,
    ) -> PathOutcome<Arc<Result<HostRootPackageLookup, super::HostRootPackageLookupError>>> {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        if let Some(policy) = policy {
            inject_root_package_policy_inputs(&mut updater, policy).unwrap();
        }
        let mut transaction = updater.commit().await;
        transaction
            .compute(&HostRootPackageLookupKey::new(
                path("/workspace"),
                PackagePath::parse(package).unwrap(),
            ))
            .await
            .unwrap()
    }

    #[cfg(unix)]
    #[derive(Default)]
    struct ObservedLookupTracker {
        legacy_source: AtomicUsize,
        legacy_lookup: AtomicUsize,
        legacy_file: AtomicUsize,
        legacy_ignore: AtomicUsize,
        legacy_resolution: AtomicUsize,
        observed_source: AtomicUsize,
        observed_lookup: AtomicUsize,
        observed_file: AtomicUsize,
        observed_ignore: AtomicUsize,
        observed_resolution: AtomicUsize,
        parent_event_data: Mutex<Vec<bool>>,
    }

    #[cfg(unix)]
    impl ObservedLookupTracker {
        fn assert_no_legacy_activation(&self) {
            assert_eq!(self.legacy_source.load(Ordering::SeqCst), 0);
            assert_eq!(self.legacy_lookup.load(Ordering::SeqCst), 0);
            assert_eq!(self.legacy_file.load(Ordering::SeqCst), 0);
            assert_eq!(self.legacy_ignore.load(Ordering::SeqCst), 0);
            assert_eq!(self.legacy_resolution.load(Ordering::SeqCst), 0);
        }

        fn assert_no_parent_event_data(&self) {
            let has_data = self
                .parent_event_data
                .lock()
                .unwrap()
                .iter()
                .any(|value| *value);
            assert!(!has_data);
        }
    }

    #[cfg(unix)]
    impl ActivationTracker for ObservedLookupTracker {
        fn key_activated(
            &self,
            _key: &DynKey,
            _deps: &mut dyn Iterator<Item = &DynKey>,
            _activation: ActivationData,
        ) {
        }

        fn tracks_rich_activations(&self) -> bool {
            true
        }

        fn key_activated_rich(&self, key: &DynKey, activation: RichActivation<'_>) {
            if key
                .downcast_ref::<RootPackageSourceObservationKey>()
                .is_some()
            {
                self.observed_source.fetch_add(1, Ordering::SeqCst);
                self.parent_event_data
                    .lock()
                    .unwrap()
                    .push(activation.evaluation_data().is_some());
            } else if key.downcast_ref::<RootPackageSourceKey>().is_some() {
                self.legacy_source.fetch_add(1, Ordering::SeqCst);
            } else if key
                .downcast_ref::<HostRootPackageLookupObservationKey>()
                .is_some()
            {
                self.observed_lookup.fetch_add(1, Ordering::SeqCst);
                self.parent_event_data
                    .lock()
                    .unwrap()
                    .push(activation.evaluation_data().is_some());
            } else if key.downcast_ref::<HostRootPackageLookupKey>().is_some() {
                self.legacy_lookup.fetch_add(1, Ordering::SeqCst);
            } else if key
                .downcast_ref::<crate::host_file::HostFileBytesObservationKey>()
                .is_some()
            {
                self.observed_file.fetch_add(1, Ordering::SeqCst);
            } else if key
                .downcast_ref::<crate::host_file::HostFileBytesKey>()
                .is_some()
            {
                self.legacy_file.fetch_add(1, Ordering::SeqCst);
            } else if key.downcast_ref::<HostRepositoryIgnoreKey>().is_some() {
                self.legacy_ignore.fetch_add(1, Ordering::SeqCst);
            } else if key.downcast_ref::<ResolvedPathKey>().is_some() {
                self.legacy_resolution.fetch_add(1, Ordering::SeqCst);
            } else if key
                .downcast_ref::<HostRepositoryIgnoreObservationKey>()
                .is_some()
            {
                self.observed_ignore.fetch_add(1, Ordering::SeqCst);
            } else if key.downcast_ref::<ResolvedPathObservationKey>().is_some() {
                self.observed_resolution.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    #[cfg(unix)]
    async fn observed_lookup(
        dice: &Arc<Dice>,
        tracker: Arc<ObservedLookupTracker>,
        policy: Option<RootPackagePolicyInputs>,
        observations: PathObservationEpoch,
        package: &str,
    ) -> <HostRootPackageLookupObservationKey as Key>::Value {
        let mut user_data = UserComputationData {
            activation_tracker: Some(tracker),
            ..Default::default()
        };
        user_data.data.set(CaptureEvaluationEvents);
        let mut updater = dice.updater_with_data(user_data);
        if let Some(policy) = policy {
            inject_root_package_policy_inputs(&mut updater, policy).unwrap();
        }
        updater
            .changed_to(vec![(PathObservationEpochKey, observations)])
            .unwrap();
        updater
            .commit()
            .await
            .compute(&HostRootPackageLookupObservationKey::new(
                path("/workspace"),
                PackagePath::parse(package).unwrap(),
            ))
            .await
            .unwrap()
    }

    #[cfg(unix)]
    fn observed_complete(
        outcome: &<HostRootPackageLookupObservationKey as Key>::Value,
    ) -> &ObservedHostRootPackageLookup {
        let PathOutcome::Complete(Ok(value)) = outcome else {
            panic!("observed package lookup did not complete: {outcome:?}");
        };
        value
    }

    #[cfg(unix)]
    fn assert_shared_epoch(expected: &PathObservationEpoch, actual: &PathObservationEpoch) {
        for (demand, result) in expected.observations() {
            assert!(Arc::ptr_eq(result, actual.get(demand).unwrap()));
        }
    }

    #[cfg(unix)]
    async fn source(
        policy: RootPackagePolicyInputs,
        entries: Vec<ScriptEntry>,
        key: RootPackageSourceKey,
    ) -> SourcePreparationOutcome<Arc<Result<RootPackageSource, RootPackageSourceError>>> {
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        inject_root_package_policy_inputs(&mut updater, policy).unwrap();
        updater
            .changed_to(vec![(
                PathObservationEpochKey,
                PathObservationEpoch::new(entries).unwrap(),
            )])
            .unwrap();
        updater.commit().await.compute(&key).await.unwrap()
    }

    #[cfg(unix)]
    async fn observed_source(
        dice: &Arc<Dice>,
        tracker: Arc<ObservedLookupTracker>,
        policy: RootPackagePolicyInputs,
        observations: PathObservationEpoch,
        key: RootPackageSourceObservationKey,
    ) -> <RootPackageSourceObservationKey as Key>::Value {
        let mut user_data = UserComputationData {
            activation_tracker: Some(tracker),
            ..Default::default()
        };
        user_data.data.set(CaptureEvaluationEvents);
        let mut updater = dice.updater_with_data(user_data);
        inject_root_package_policy_inputs(&mut updater, policy).unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, observations)])
            .unwrap();
        updater.commit().await.compute(&key).await.unwrap()
    }

    #[cfg(unix)]
    fn observed_source_complete(
        outcome: &<RootPackageSourceObservationKey as Key>::Value,
    ) -> &ObservedRootPackageSource {
        let SourcePreparationOutcome::Complete(Ok(value)) = outcome else {
            panic!("observed root package source did not complete: {outcome:?}");
        };
        value
    }

    #[cfg(unix)]
    fn assert_retained_observation_arc(
        input: &PathObservationEpoch,
        retained: &PathObservationEpoch,
        path: &str,
        operation: PathObservationOperation,
    ) {
        let demand = demand(path, operation);
        assert!(Arc::ptr_eq(
            input.get(&demand).expect("input observation"),
            retained.get(&demand).expect("retained observation"),
        ));
    }

    #[cfg(unix)]
    fn package(
        outcome: &PathOutcome<
            Arc<Result<HostRootPackageLookup, super::HostRootPackageLookupError>>,
        >,
    ) -> &super::HostPackage {
        let PathOutcome::Complete(value) = outcome else {
            panic!("complete script returned an observation Need");
        };
        let Ok(HostRootPackageLookup::Package(package)) = value.as_ref() else {
            panic!("expected package, got {value:?}");
        };
        package
    }

    #[cfg(unix)]
    #[derive(Debug, Clone, Allocative)]
    struct LookupCounterKey {
        lookup: HostRootPackageLookupKey,
        #[allocative(skip)]
        counter: Arc<AtomicUsize>,
    }

    #[cfg(unix)]
    impl PartialEq for LookupCounterKey {
        fn eq(&self, other: &Self) -> bool {
            self.lookup == other.lookup && Arc::ptr_eq(&self.counter, &other.counter)
        }
    }

    #[cfg(unix)]
    impl Eq for LookupCounterKey {}

    #[cfg(unix)]
    impl Hash for LookupCounterKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.lookup.hash(state);
            Arc::as_ptr(&self.counter).hash(state);
        }
    }

    #[cfg(unix)]
    impl fmt::Display for LookupCounterKey {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "host-package-lookup-counter:{}:{:p}",
                self.lookup,
                Arc::as_ptr(&self.counter)
            )
        }
    }

    #[cfg(unix)]
    #[async_trait]
    impl Key for LookupCounterKey {
        type Value = PathOutcome<usize>;

        async fn compute(
            &self,
            ctx: &mut DiceComputations,
            _cancellations: &CancellationContext,
        ) -> Self::Value {
            ctx.compute(&self.lookup)
                .await
                .unwrap()
                .map(|_| self.counter.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn equality(x: &Self::Value, y: &Self::Value) -> bool {
            x.complete_eq(y)
        }

        fn validity(value: &Self::Value) -> bool {
            value.is_complete()
        }
    }

    #[cfg(unix)]
    async fn update_epoch(
        transaction: DiceTransaction,
        entries: &[ScriptEntry],
    ) -> DiceTransaction {
        let mut updater = transaction.into_updater();
        updater
            .changed_to(vec![(PathObservationEpochKey, epoch(entries))])
            .unwrap();
        updater.commit().await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ordered_roots_are_outer_to_build_file_name_priority() {
        let roots = ["/root-a", "/root-b"];
        let mut entries = repository_prelude(&roots, 1);
        entries.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 1),
            missing("/root-a/pkg/BUILD.bazel"),
            present("/root-a/pkg/BUILD", PathNodeKind::RegularFile, 1),
            present("/root-b/pkg", PathNodeKind::Directory, 1),
            present("/root-b/pkg/BUILD.bazel", PathNodeKind::RegularFile, 1),
        ]);
        let outcome = lookup(inputs(&roots, &[], None), entries, "pkg").await;
        let selected = package(&outcome);
        assert_eq!(selected.package_root(), &path("/root-a"));
        assert_eq!(selected.build_file_name(), HostBuildFileName::Build);

        let roots = ["/root-a"];
        let mut entries = repository_prelude(&roots, 2);
        entries.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 2),
            present("/root-a/pkg/BUILD.bazel", PathNodeKind::RegularFile, 2),
            present("/root-a/pkg/BUILD", PathNodeKind::RegularFile, 2),
        ]);
        let outcome = lookup(inputs(&roots, &[], None), entries, "pkg").await;
        assert_eq!(
            package(&outcome).build_file_name(),
            HostBuildFileName::BuildDotBazel
        );

        let roots = ["/root-a", "/root-b"];
        let mut entries = repository_prelude(&roots, 3);
        entries.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 3),
            present("/root-a/pkg/BUILD.bazel", PathNodeKind::Directory, 3),
            missing("/root-a/pkg/BUILD"),
            present("/root-b/pkg", PathNodeKind::Directory, 3),
            present("/root-b/pkg/BUILD.bazel", PathNodeKind::RegularFile, 3),
        ]);
        let outcome = lookup(inputs(&roots, &[], None), entries, "pkg").await;
        let selected = package(&outcome);
        assert_eq!(selected.package_root(), &path("/root-b"));
        assert_eq!(selected.build_file_name(), HostBuildFileName::BuildDotBazel);
    }

    #[cfg(unix)]
    #[test]
    fn root_bzl_target_is_validated_before_key_identity() {
        let target = RootPackageBzlTarget::parse("defs/\u{e9}.bzl").unwrap();
        assert_eq!(target.raw_bytes(), b"defs/\xe9.bzl");
        assert_eq!(target.to_string(), "defs/\u{e9}.bzl");

        for invalid in [
            "",
            "/x.bzl",
            "../x.bzl",
            "./x.bzl",
            "a/../x.bzl",
            "a/./x.bzl",
            "a//x.bzl",
            "a\\x.bzl",
            "a:x.bzl",
            "a/\u{1}x.bzl",
            "a/x.bzl/",
            "a/x.scl",
            "\u{100}.bzl",
        ] {
            assert!(
                RootPackageBzlTarget::parse(invalid).is_err(),
                "{invalid:?} entered source-key identity"
            );
        }

        let package = PackagePath::parse("pkg").unwrap();
        let key = RootPackageSourceKey::for_bzl(
            path("/workspace"),
            package.clone(),
            RootPackageBzlTarget::parse("defs/a.bzl").unwrap(),
        );
        assert_ne!(
            key,
            RootPackageSourceKey::for_bzl(
                path("/workspace"),
                package.clone(),
                RootPackageBzlTarget::parse("defs/b.bzl").unwrap(),
            )
        );
        assert_ne!(
            key,
            RootPackageSourceKey::for_build(path("/workspace"), package.clone())
        );
        assert_ne!(
            key,
            RootPackageSourceKey::for_bzl(
                path("/other"),
                package,
                RootPackageBzlTarget::parse("defs/a.bzl").unwrap(),
            )
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn source_projection_selects_special_build_and_nested_bzl_bytes() {
        let build_roots = ["/root-a", "/root-b"];
        let mut build_entries = repository_prelude(&build_roots, 31);
        build_entries.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 31),
            missing("/root-a/pkg/BUILD.bazel"),
            present("/root-a/pkg/BUILD", PathNodeKind::SpecialFile, 31),
            bytes("/root-a/pkg/BUILD", b"build-source"),
            present("/root-b/pkg", PathNodeKind::Directory, 31),
            present("/root-b/pkg/BUILD.bazel", PathNodeKind::RegularFile, 31),
        ]);
        let build = source(
            inputs(&build_roots, &[], None),
            build_entries,
            RootPackageSourceKey::for_build(path("/workspace"), PackagePath::parse("pkg").unwrap()),
        )
        .await;
        let SourcePreparationOutcome::Complete(build) = &build else {
            panic!("complete BUILD observations returned Need");
        };
        let build = build.as_ref().as_ref().unwrap();
        assert_eq!(build.package_root(), &path("/root-a"));
        assert_eq!(build.logical_path(), &path("/root-a/pkg/BUILD"));
        assert_eq!(build.relative_path().as_ref(), b"BUILD");
        assert_eq!(build.bytes().as_ref(), b"build-source");
        assert!(RootPackageSourceKey::validity(
            &SourcePreparationOutcome::Complete(Arc::new(Ok(build.dupe())))
        ));

        let bzl_roots = ["/root"];
        let mut bzl_entries = repository_prelude(&bzl_roots, 32);
        bzl_entries.extend([
            present("/root/pkg", PathNodeKind::Directory, 32),
            present("/root/pkg/defs", PathNodeKind::Directory, 32),
            missing("/root/pkg/defs/BUILD.bazel"),
            missing("/root/pkg/defs/BUILD"),
            present("/root/pkg/BUILD.bazel", PathNodeKind::RegularFile, 32),
            present("/root/pkg/defs/lib.bzl", PathNodeKind::SpecialFile, 32),
            bytes("/root/pkg/defs/lib.bzl", b"bzl-source"),
        ]);
        let bzl = source(
            inputs(&bzl_roots, &[], None),
            bzl_entries,
            RootPackageSourceKey::for_bzl(
                path("/workspace"),
                PackagePath::parse("pkg").unwrap(),
                RootPackageBzlTarget::parse("defs/lib.bzl").unwrap(),
            ),
        )
        .await;
        let SourcePreparationOutcome::Complete(bzl) = bzl else {
            panic!("complete .bzl observations returned Need");
        };
        let bzl = bzl.as_ref().as_ref().unwrap();
        assert_eq!(bzl.logical_path(), &path("/root/pkg/defs/lib.bzl"));
        assert_eq!(bzl.relative_path().as_ref(), b"defs/lib.bzl");
        assert_eq!(bzl.bytes().as_ref(), b"bzl-source");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn source_projection_preserves_package_policy_and_missing_source_errors() {
        let roots = ["/root"];
        let key =
            RootPackageSourceKey::for_build(path("/workspace"), PackagePath::parse("pkg").unwrap());
        let deleted = source(inputs(&roots, &["//pkg"], None), Vec::new(), key).await;
        let SourcePreparationOutcome::Complete(deleted) = deleted else {
            panic!("deleted package requested observations");
        };
        assert_eq!(
            deleted.as_ref().as_ref().unwrap_err().to_string(),
            "package //pkg is deleted or ignored"
        );

        let invalid = source(
            inputs(&roots, &[], None),
            Vec::new(),
            RootPackageSourceKey::for_build(
                path("/workspace"),
                PackagePath::parse("bad:name").unwrap(),
            ),
        )
        .await;
        let SourcePreparationOutcome::Complete(invalid) = invalid else {
            panic!("invalid package requested observations");
        };
        assert!(
            invalid
                .as_ref()
                .as_ref()
                .unwrap_err()
                .to_string()
                .starts_with("Invalid package name 'bad:name':")
        );

        let mut missing_entries = repository_prelude(&roots, 33);
        missing_entries.extend([
            present("/root/pkg", PathNodeKind::Directory, 33),
            present("/root/pkg/BUILD.bazel", PathNodeKind::RegularFile, 33),
            missing("/root/pkg/missing.bzl"),
        ]);
        let missing = source(
            inputs(&roots, &[], None),
            missing_entries,
            RootPackageSourceKey::for_bzl(
                path("/workspace"),
                PackagePath::parse("pkg").unwrap(),
                RootPackageBzlTarget::parse("missing.bzl").unwrap(),
            ),
        )
        .await;
        let SourcePreparationOutcome::Complete(missing) = missing else {
            panic!("complete missing-source observations returned Need");
        };
        assert_eq!(
            missing.as_ref().as_ref().unwrap_err().to_string(),
            "root package source is missing: /root/pkg/missing.bzl"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn source_projection_rejects_nested_package_and_keeps_need_transient() {
        let roots = ["/root"];
        let mut entries = repository_prelude(&roots, 41);
        entries.extend([
            present("/root/pkg", PathNodeKind::Directory, 41),
            present("/root/pkg/sub", PathNodeKind::Directory, 41),
            present("/root/pkg/sub/BUILD.bazel", PathNodeKind::RegularFile, 41),
        ]);
        let key = RootPackageSourceKey::for_bzl(
            path("/workspace"),
            PackagePath::parse("pkg").unwrap(),
            RootPackageBzlTarget::parse("sub/lib.bzl").unwrap(),
        );
        let crossing = source(inputs(&roots, &[], None), entries, key.clone()).await;
        let SourcePreparationOutcome::Complete(crossing) = crossing else {
            panic!("subpackage marker observations returned Need");
        };
        let error = crossing.as_ref().as_ref().unwrap_err();
        assert_eq!(
            error.to_string(),
            "label in package //pkg crosses boundary of subpackage //pkg/sub"
        );

        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        inject_root_package_policy_inputs(&mut updater, inputs(&roots, &[], None)).unwrap();
        let need = updater.commit().await.compute(&key).await.unwrap();
        assert!(!RootPackageSourceKey::validity(&need));
        assert!(!RootPackageSourceKey::equality(&need, &need));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_package_lookup_retries_in_the_same_transaction() {
        use std::any::Any;
        use std::future::Future;
        use std::future::poll_fn;
        use std::panic::AssertUnwindSafe;
        use std::panic::catch_unwind;
        use std::pin::Pin;
        use std::task::Poll;

        use dice_futures::spawner::Spawner;
        use tokio::task::JoinHandle;

        type TaskResult = Box<dyn Any + Send>;

        #[derive(Default)]
        struct DropLookupDependency {
            spawns: AtomicUsize,
            panics: Arc<AtomicUsize>,
        }

        impl Spawner<UserComputationData> for DropLookupDependency {
            fn spawn(
                &self,
                _: &UserComputationData,
                mut task: Pin<Box<dyn Future<Output = TaskResult> + Send>>,
            ) -> JoinHandle<TaskResult> {
                // On the cold transaction, the source starts its lookup,
                // which starts the policy projection as the third worker.
                let drop_dependency = self.spawns.fetch_add(1, Ordering::Relaxed) == 2;
                let panics = self.panics.dupe();
                tokio::spawn(async move {
                    if drop_dependency {
                        drop(task);
                        return Box::new(()) as TaskResult;
                    }
                    poll_fn(
                        |cx| match catch_unwind(AssertUnwindSafe(|| task.as_mut().poll(cx))) {
                            Ok(polled) => polled,
                            Err(_) => {
                                panics.fetch_add(1, Ordering::Relaxed);
                                Poll::Ready(Box::new(()) as TaskResult)
                            }
                        },
                    )
                    .await
                })
            }
        }

        let roots = ["/root-a"];
        let mut entries = repository_prelude(&roots, 1);
        entries.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 1),
            present("/root-a/pkg/BUILD.bazel", PathNodeKind::RegularFile, 1),
            bytes("/root-a/pkg/BUILD.bazel", b"recovered-build"),
        ]);
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let spawner = Arc::new(DropLookupDependency::default());
        let mut updater = dice.updater_with_data(UserComputationData {
            spawner: spawner.dupe(),
            ..UserComputationData::default()
        });
        inject_root_package_policy_inputs(&mut updater, inputs(&roots, &[], None)).unwrap();
        updater
            .changed_to([(PathObservationEpochKey, epoch(&entries))])
            .unwrap();
        let mut transaction = updater.commit().await;
        let key = RootPackageSourceObservationKey::for_build(
            path("/workspace"),
            PackagePath::parse("pkg").unwrap(),
        );

        let error = transaction.compute(&key).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "The evaluation of this key was cancelled: HandleDropped"
        );
        assert_eq!(spawner.panics.load(Ordering::Relaxed), 0);

        let recovered = transaction.compute(&key).await.unwrap();
        let source = observed_source_complete(&recovered);
        assert_eq!(
            source.result().as_ref().unwrap().bytes().as_ref(),
            b"recovered-build"
        );
        let reused = transaction.compute(&key).await.unwrap();
        assert!(RootPackageSourceObservationKey::equality(
            &recovered, &reused
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observed_root_build_marks_only_the_current_checkout_candidate() {
        let workspace = path("/workspace");
        let package = PackagePath::parse("pkg").unwrap();
        let key = RootPackageSourceObservationKey::for_build(workspace.dupe(), package.clone());
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let setup = |root: &str| {
            let mut rows = repository_prelude(&[], 51);
            if root != "/workspace" {
                rows.push(present(root, PathNodeKind::Directory, 51));
            }
            rows.extend([
                missing(&format!("{root}/.bazelignore")),
                present(&format!("{root}/pkg"), PathNodeKind::Directory, 51),
            ]);
            rows
        };
        let required = |outcome: &<RootPackageSourceObservationKey as Key>::Value,
                        name: &str,
                        checkout: bool| {
            let SourcePreparationOutcome::Need(need) = outcome else {
                panic!("expected exact pending marker");
            };
            let paths = need.only_path_observations().unwrap();
            let expected = demand(name, PathObservationOperation::Lstat);
            assert_eq!(paths.demands(), std::slice::from_ref(&expected));
            if checkout {
                let request = paths.file_read().unwrap();
                assert_eq!(request.first_missing(), &expected);
                assert_eq!(request.logical_path(), expected.path());
                assert_eq!(request.checkout_file_root(), Some(&workspace));
                assert_eq!(
                    request.terminal_operation(),
                    Some(PathObservationOperation::FileBytes)
                );
            } else {
                assert!(paths.file_read().is_none());
            }
        };

        let mut updater = dice.updater();
        inject_root_package_policy_inputs(&mut updater, inputs(&["/workspace"], &[], None))
            .unwrap();
        updater
            .changed_to([(PathObservationEpochKey, epoch(&setup("/workspace")))])
            .unwrap();
        let mut tx = updater.commit().await;
        required(
            &tx.compute(&key).await.unwrap(),
            "/workspace/pkg/BUILD.bazel",
            true,
        );
        let PathOutcome::Need(boundary) = tx
            .compute(&HostRootPackageLookupObservationKey::new(
                workspace.dupe(),
                package,
            ))
            .await
            .unwrap()
        else {
            panic!("boundary lookup also needs the preferred marker");
        };
        assert!(boundary.file_read().is_none());

        let preferred = "/workspace/pkg/BUILD.bazel";
        for result in [
            missing(preferred),
            present(preferred, PathNodeKind::Directory, 51),
        ] {
            let mut rows = setup("/workspace");
            rows.push(result);
            let outcome = observed_source(
                &dice,
                Arc::new(ObservedLookupTracker::default()),
                inputs(&["/workspace"], &[], None),
                epoch(&rows),
                key.clone(),
            )
            .await;
            required(&outcome, "/workspace/pkg/BUILD", true);
        }

        let mut rows = setup("/workspace");
        rows.push(lstat_error(preferred));
        let outcome = observed_source(
            &dice,
            Arc::new(ObservedLookupTracker::default()),
            inputs(&["/workspace"], &[], None),
            epoch(&rows),
            key.clone(),
        )
        .await;
        let observed = observed_source_complete(&outcome);
        assert!(matches!(
            &observed.result().as_ref().unwrap_err().inner,
            RootPackageSourceErrorInner::PackageLookup {
                error: HostRootPackageLookupError::Resolution { logical_path, .. },
                ..
            } if logical_path == &path(preferred)
        ));
        for operation in [
            PathObservationOperation::Lstat,
            PathObservationOperation::FileBytes,
        ] {
            assert!(
                observed
                    .observations()
                    .get(&demand("/workspace/pkg/BUILD", operation))
                    .is_none()
            );
        }

        let foreign = observed_source(
            &dice,
            Arc::new(ObservedLookupTracker::default()),
            inputs(&["/other"], &[], None),
            epoch(&setup("/other")),
            key,
        )
        .await;
        required(&foreign, "/other/pkg/BUILD.bazel", false);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observed_source_retains_decisive_build_and_bzl_frontiers() {
        let build_roots = ["/root-a", "/root-b"];
        let mut build_entries = repository_prelude(&build_roots, 51);
        build_entries.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 51),
            missing("/root-a/pkg/BUILD.bazel"),
            present("/root-a/pkg/BUILD", PathNodeKind::SpecialFile, 51),
            bytes("/root-a/pkg/BUILD", b"observed-build"),
            present("/root-b/pkg", PathNodeKind::Directory, 51),
            present("/root-b/pkg/BUILD.bazel", PathNodeKind::RegularFile, 51),
        ]);
        let build_epoch = epoch(&build_entries);
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let tracker = Arc::new(ObservedLookupTracker::default());
        let build = observed_source(
            &dice,
            tracker.dupe(),
            inputs(&build_roots, &[], None),
            build_epoch.dupe(),
            RootPackageSourceObservationKey::for_build(
                path("/workspace"),
                PackagePath::parse("pkg").unwrap(),
            ),
        )
        .await;
        assert!(RootPackageSourceObservationKey::validity(&build));
        assert!(RootPackageSourceObservationKey::equality(&build, &build));
        let build = observed_source_complete(&build);
        let build_source = build.result().as_ref().unwrap();
        assert_eq!(build_source.logical_path(), &path("/root-a/pkg/BUILD"));
        assert_eq!(build_source.bytes().as_ref(), b"observed-build");
        assert_retained_observation_arc(
            &build_epoch,
            build.observations(),
            "/root-a/pkg/BUILD.bazel",
            PathObservationOperation::Lstat,
        );
        assert_retained_observation_arc(
            &build_epoch,
            build.observations(),
            "/root-a/pkg/BUILD",
            PathObservationOperation::FileBytes,
        );
        assert!(
            build
                .observations()
                .get(&demand(
                    "/root-b/pkg/BUILD.bazel",
                    PathObservationOperation::Lstat,
                ))
                .is_none(),
            "later package-root probes must not enter the decisive prefix",
        );
        let build_result = build.result.dupe();
        assert!(Arc::ptr_eq(&build_result, &build.result));

        let bzl_roots = ["/root"];
        let mut bzl_entries = repository_prelude(&bzl_roots, 52);
        bzl_entries.extend([
            present("/root/pkg", PathNodeKind::Directory, 52),
            present("/root/pkg/defs", PathNodeKind::Directory, 52),
            missing("/root/pkg/defs/BUILD.bazel"),
            missing("/root/pkg/defs/BUILD"),
            present("/root/pkg/BUILD.bazel", PathNodeKind::RegularFile, 52),
            present("/root/pkg/defs/lib.bzl", PathNodeKind::SpecialFile, 52),
            bytes("/root/pkg/defs/lib.bzl", b"observed-bzl"),
        ]);
        let bzl_epoch = epoch(&bzl_entries);
        let bzl = observed_source(
            &dice,
            tracker.dupe(),
            inputs(&bzl_roots, &[], None),
            bzl_epoch.dupe(),
            RootPackageSourceObservationKey::for_bzl(
                path("/workspace"),
                PackagePath::parse("pkg").unwrap(),
                RootPackageBzlTarget::parse("defs/lib.bzl").unwrap(),
            ),
        )
        .await;
        let bzl = observed_source_complete(&bzl);
        let bzl_source = bzl.result().as_ref().unwrap();
        assert_eq!(bzl_source.logical_path(), &path("/root/pkg/defs/lib.bzl"));
        assert_eq!(bzl_source.bytes().as_ref(), b"observed-bzl");
        assert_retained_observation_arc(
            &bzl_epoch,
            bzl.observations(),
            "/root/pkg/defs/BUILD",
            PathObservationOperation::Lstat,
        );
        assert_retained_observation_arc(
            &bzl_epoch,
            bzl.observations(),
            "/root/pkg/defs/lib.bzl",
            PathObservationOperation::FileBytes,
        );
        let bzl_result = bzl.result.dupe();
        assert!(Arc::ptr_eq(&bzl_result, &bzl.result));
        tracker.assert_no_legacy_activation();
        tracker.assert_no_parent_event_data();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observed_source_retains_missing_and_host_error_prefixes() {
        let roots = ["/root"];

        let mut missing_entries = repository_prelude(&roots, 53);
        missing_entries.extend([
            present("/root/pkg", PathNodeKind::Directory, 53),
            present("/root/pkg/BUILD.bazel", PathNodeKind::RegularFile, 53),
            missing("/root/pkg/missing.bzl"),
        ]);
        let missing_epoch = epoch(&missing_entries);
        let missing_tracker = Arc::new(ObservedLookupTracker::default());
        let missing = observed_source(
            &Dice::builder().build(DetectCycles::Enabled),
            missing_tracker.dupe(),
            inputs(&roots, &[], None),
            missing_epoch.dupe(),
            RootPackageSourceObservationKey::for_bzl(
                path("/workspace"),
                PackagePath::parse("pkg").unwrap(),
                RootPackageBzlTarget::parse("missing.bzl").unwrap(),
            ),
        )
        .await;
        let missing = observed_source_complete(&missing);
        assert!(missing.result().as_ref().unwrap_err().is_missing());
        assert_retained_observation_arc(
            &missing_epoch,
            missing.observations(),
            "/root/pkg/missing.bzl",
            PathObservationOperation::Lstat,
        );
        missing_tracker.assert_no_legacy_activation();
        missing_tracker.assert_no_parent_event_data();

        let mut error_entries = repository_prelude(&roots, 54);
        error_entries.extend([
            present("/root/pkg", PathNodeKind::Directory, 54),
            present("/root/pkg/BUILD.bazel", PathNodeKind::RegularFile, 54),
            lstat_error("/root/pkg/error.bzl"),
        ]);
        let error_epoch = epoch(&error_entries);
        let error_tracker = Arc::new(ObservedLookupTracker::default());
        let error = observed_source(
            &Dice::builder().build(DetectCycles::Enabled),
            error_tracker.dupe(),
            inputs(&roots, &[], None),
            error_epoch.dupe(),
            RootPackageSourceObservationKey::for_bzl(
                path("/workspace"),
                PackagePath::parse("pkg").unwrap(),
                RootPackageBzlTarget::parse("error.bzl").unwrap(),
            ),
        )
        .await;
        let error = observed_source_complete(&error);
        assert!(
            error
                .result()
                .as_ref()
                .unwrap_err()
                .to_string()
                .starts_with("reading root package source"),
        );
        assert_retained_observation_arc(
            &error_epoch,
            error.observations(),
            "/root/pkg/error.bzl",
            PathObservationOperation::Lstat,
        );
        error_tracker.assert_no_legacy_activation();
        error_tracker.assert_no_parent_event_data();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observed_source_preserves_need_semantic_and_a_b_a_equality() {
        let roots = ["/root"];
        let key = RootPackageSourceObservationKey::for_build(
            path("/workspace"),
            PackagePath::parse("pkg").unwrap(),
        );
        let need_tracker = Arc::new(ObservedLookupTracker::default());
        let need = observed_source(
            &Dice::builder().build(DetectCycles::Enabled),
            need_tracker.dupe(),
            inputs(&roots, &[], None),
            PathObservationEpoch::empty(),
            key.clone(),
        )
        .await;
        assert!(matches!(need, SourcePreparationOutcome::Need(_)));
        assert!(!RootPackageSourceObservationKey::validity(&need));
        assert!(!RootPackageSourceObservationKey::equality(&need, &need));
        need_tracker.assert_no_legacy_activation();

        let deleted = observed_source(
            &Dice::builder().build(DetectCycles::Enabled),
            Arc::new(ObservedLookupTracker::default()),
            inputs(&roots, &["//pkg"], None),
            PathObservationEpoch::empty(),
            key.clone(),
        )
        .await;
        let deleted = observed_source_complete(&deleted);
        assert_eq!(
            deleted.result().as_ref().unwrap_err().to_string(),
            "package //pkg is deleted or ignored"
        );
        assert!(deleted.observations().observations().is_empty());

        fn script(variant: i64) -> PathObservationEpoch {
            let roots = ["/root"];
            let mut entries = repository_prelude(&roots, variant);
            entries.extend([
                present("/root/pkg", PathNodeKind::Directory, variant),
                present("/root/pkg/BUILD.bazel", PathNodeKind::RegularFile, variant),
                bytes(
                    "/root/pkg/BUILD.bazel",
                    if variant == 61 { b"first" } else { b"second" },
                ),
            ]);
            epoch(&entries)
        }
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let tracker = Arc::new(ObservedLookupTracker::default());
        let policy = inputs(&roots, &[], None);
        let first = observed_source(
            &dice,
            tracker.dupe(),
            policy.clone(),
            script(61),
            key.clone(),
        )
        .await;
        let warm = observed_source(
            &dice,
            tracker.dupe(),
            policy.clone(),
            script(61),
            key.clone(),
        )
        .await;
        let changed = observed_source(
            &dice,
            tracker.dupe(),
            policy.clone(),
            script(62),
            key.clone(),
        )
        .await;
        let restored = observed_source(&dice, tracker.dupe(), policy, script(61), key).await;
        assert!(RootPackageSourceObservationKey::equality(&first, &warm));
        assert!(!RootPackageSourceObservationKey::equality(&first, &changed));
        assert!(RootPackageSourceObservationKey::equality(&first, &restored));
        tracker.assert_no_legacy_activation();
        tracker.assert_no_parent_event_data();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn empty_roots_and_missing_markers_are_no_build_file() {
        let outcome = lookup(inputs(&[], &[], None), repository_prelude(&[], 1), "pkg").await;
        assert!(matches!(
            outcome,
            PathOutcome::Complete(value)
                if matches!(value.as_ref(), Ok(HostRootPackageLookup::NoBuildFile))
        ));

        let roots = ["/root-a"];
        let mut entries = repository_prelude(&roots, 2);
        entries.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 2),
            missing("/root-a/pkg/BUILD.bazel"),
            missing("/root-a/pkg/BUILD"),
        ]);
        let outcome = lookup(inputs(&roots, &[], None), entries, "pkg").await;
        assert!(matches!(
            outcome,
            PathOutcome::Complete(value)
                if matches!(value.as_ref(), Ok(HostRootPackageLookup::NoBuildFile))
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn deletion_and_external_precede_every_observation() {
        let deleted =
            lookup_without_observations(Some(inputs(&["/root-a"], &["//pkg"], None)), "pkg").await;
        assert!(matches!(
            deleted,
            PathOutcome::Complete(value)
                if matches!(value.as_ref(), Ok(HostRootPackageLookup::Deleted))
        ));

        let external =
            lookup_without_observations(Some(inputs(&["/root-a"], &[], None)), "external").await;
        assert!(matches!(
            external,
            PathOutcome::Complete(value)
                if matches!(value.as_ref(), Ok(HostRootPackageLookup::NoBuildFile))
        ));

        let deleted_external = lookup_without_observations(
            Some(inputs(&["/root-a"], &["//external"], None)),
            "external",
        )
        .await;
        assert!(matches!(
            deleted_external,
            PathOutcome::Complete(value)
                if matches!(value.as_ref(), Ok(HostRootPackageLookup::Deleted))
        ));

        let nonmain_only = lookup(
            inputs(&[], &["@other//pkg"], None),
            repository_prelude(&[], 1),
            "pkg",
        )
        .await;
        assert!(matches!(
            nonmain_only,
            PathOutcome::Complete(value)
                if matches!(value.as_ref(), Ok(HostRootPackageLookup::NoBuildFile))
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn invalid_package_name_precedes_every_observation() {
        for (package, expected) in [
            (
                "bad:name",
                r##"Invalid package name 'bad:name': package names may contain A-Z, a-z, 0-9, or any of ' !"#$%&'()*+,-./;<=>?[]^_`{|}~' (any ASCII character except 0-31, 127, ':', or '\')"##,
            ),
            (
                "...",
                "Invalid package name '...': package name component contains only '.' characters",
            ),
            (
                ".../bad:name",
                r##"Invalid package name '.../bad:name': package names may contain A-Z, a-z, 0-9, or any of ' !"#$%&'()*+,-./;<=>?[]^_`{|}~' (any ASCII character except 0-31, 127, ':', or '\')"##,
            ),
        ] {
            let invalid =
                lookup_without_observations(Some(inputs(&["/root-a"], &[], None)), package).await;
            let PathOutcome::Complete(value) = invalid else {
                panic!("invalid package name must not request observations");
            };
            let Ok(HostRootPackageLookup::InvalidPackageName { message }) = value.as_ref() else {
                panic!("expected invalid package name, got {value:?}");
            };
            assert_eq!(message.as_ref(), expected);
            assert!(HostRootPackageLookupKey::equality(
                &PathOutcome::Complete(value.dupe()),
                &PathOutcome::Complete(value)
            ));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn repo_bazelignore_and_contained_vendor_all_delete_packages() {
        let roots = ["/root-a"];

        let repo = vec![
            present("/", PathNodeKind::Directory, 1),
            present("/workspace", PathNodeKind::Directory, 1),
            present("/workspace/REPO.bazel", PathNodeKind::RegularFile, 1),
            bytes(
                "/workspace/REPO.bazel",
                b"ignore_directories(['repo/**'])\n",
            ),
            present("/root-a", PathNodeKind::Directory, 1),
            missing("/root-a/.bazelignore"),
        ];
        let outcome = lookup(inputs(&roots, &[], None), repo, "repo/child").await;
        assert!(matches!(
            outcome,
            PathOutcome::Complete(value)
                if matches!(value.as_ref(), Ok(HostRootPackageLookup::Deleted))
        ));

        let bazelignore = vec![
            present("/", PathNodeKind::Directory, 2),
            present("/workspace", PathNodeKind::Directory, 2),
            missing("/workspace/REPO.bazel"),
            present("/root-a", PathNodeKind::Directory, 2),
            present("/root-a/.bazelignore", PathNodeKind::RegularFile, 2),
            bytes("/root-a/.bazelignore", b"ignored\n"),
        ];
        let outcome = lookup(inputs(&roots, &[], None), bazelignore, "ignored/child").await;
        assert!(matches!(
            outcome,
            PathOutcome::Complete(value)
                if matches!(value.as_ref(), Ok(HostRootPackageLookup::Deleted))
        ));

        let vendor = repository_prelude(&roots, 3);
        let outcome = lookup(
            inputs(&roots, &[], Some("/root-a/vendor")),
            vendor,
            "vendor/child",
        )
        .await;
        assert!(matches!(
            outcome,
            PathOutcome::Complete(value)
                if matches!(value.as_ref(), Ok(HostRootPackageLookup::Deleted))
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn special_and_symlink_terminal_markers_are_files() {
        let roots = ["/root-a"];
        let mut special = repository_prelude(&roots, 1);
        special.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 1),
            present("/root-a/pkg/BUILD.bazel", PathNodeKind::SpecialFile, 1),
        ]);
        let outcome = lookup(inputs(&roots, &[], None), special, "pkg").await;
        assert_eq!(
            package(&outcome).build_file_name(),
            HostBuildFileName::BuildDotBazel
        );

        let mut symlink = repository_prelude(&roots, 2);
        symlink.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 2),
            present("/root-a/pkg/BUILD.bazel", PathNodeKind::Symlink, 2),
            read_link("/root-a/pkg/BUILD.bazel", "/outside/marker"),
            present("/outside", PathNodeKind::Directory, 2),
            present("/outside/marker", PathNodeKind::SpecialFile, 2),
        ]);
        let outcome = lookup(inputs(&roots, &[], None), symlink, "pkg").await;
        assert_eq!(
            package(&outcome).build_file_name(),
            HostBuildFileName::BuildDotBazel
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn marker_metadata_is_pruned_from_successful_equality() {
        async fn with_variant(
            variant: i64,
        ) -> PathOutcome<Arc<Result<HostRootPackageLookup, super::HostRootPackageLookupError>>>
        {
            let roots = ["/root-a"];
            let mut entries = repository_prelude(&roots, variant);
            entries.extend([
                present("/root-a/pkg", PathNodeKind::Directory, variant),
                present(
                    "/root-a/pkg/BUILD.bazel",
                    PathNodeKind::RegularFile,
                    variant,
                ),
            ]);
            lookup(inputs(&roots, &[], None), entries, "pkg").await
        }

        let first = with_variant(1).await;
        let changed_metadata = with_variant(99).await;
        assert!(HostRootPackageLookupKey::equality(
            &first,
            &changed_metadata
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn retained_lifecycle_prunes_metadata_and_replays_create_delete_restore() {
        fn script(marker: Option<i64>, variant: i64) -> Vec<ScriptEntry> {
            let roots = ["/root-a"];
            let mut entries = repository_prelude(&roots, variant);
            entries.push(present("/root-a/pkg", PathNodeKind::Directory, variant));
            match marker {
                Some(marker_variant) => entries.push(present(
                    "/root-a/pkg/BUILD.bazel",
                    PathNodeKind::RegularFile,
                    marker_variant,
                )),
                None => {
                    entries.push(missing("/root-a/pkg/BUILD.bazel"));
                    entries.push(missing("/root-a/pkg/BUILD"));
                }
            }
            entries
        }

        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        inject_root_package_policy_inputs(&mut updater, inputs(&["/root-a"], &[], None)).unwrap();
        let mut transaction = updater.commit().await;
        let lookup =
            HostRootPackageLookupKey::new(path("/workspace"), PackagePath::parse("pkg").unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let counter = LookupCounterKey {
            lookup: lookup.clone(),
            counter: count.dupe(),
        };

        transaction = update_epoch(transaction, &script(None, 1)).await;
        let missing_value = transaction.compute(&lookup).await.unwrap();
        assert!(matches!(
            &missing_value,
            PathOutcome::Complete(value)
                if matches!(value.as_ref(), Ok(HostRootPackageLookup::NoBuildFile))
        ));
        assert!(matches!(
            transaction.compute(&counter).await.unwrap(),
            PathOutcome::Complete(1)
        ));

        transaction = update_epoch(transaction, &script(Some(2), 2)).await;
        let created = transaction.compute(&lookup).await.unwrap();
        assert_eq!(package(&created).package_root(), &path("/root-a"));
        assert!(matches!(
            transaction.compute(&counter).await.unwrap(),
            PathOutcome::Complete(2)
        ));

        transaction = update_epoch(transaction, &script(Some(99), 99)).await;
        let metadata_changed = transaction.compute(&lookup).await.unwrap();
        assert!(HostRootPackageLookupKey::equality(
            &created,
            &metadata_changed
        ));
        assert!(matches!(
            transaction.compute(&counter).await.unwrap(),
            PathOutcome::Complete(2)
        ));
        assert_eq!(count.load(Ordering::SeqCst), 2);

        transaction = update_epoch(transaction, &script(None, 3)).await;
        let deleted = transaction.compute(&lookup).await.unwrap();
        assert!(HostRootPackageLookupKey::equality(&missing_value, &deleted));
        assert!(matches!(
            transaction.compute(&counter).await.unwrap(),
            PathOutcome::Complete(3)
        ));

        transaction = update_epoch(transaction, &script(Some(4), 4)).await;
        let restored = transaction.compute(&lookup).await.unwrap();
        assert!(HostRootPackageLookupKey::equality(&created, &restored));
        assert!(matches!(
            transaction.compute(&counter).await.unwrap(),
            PathOutcome::Complete(4)
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn policy_ignore_and_resolution_failures_remain_typed() {
        let missing_input = lookup_without_observations(None, "pkg").await;
        assert!(matches!(
            missing_input,
            PathOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(super::HostRootPackageLookupError::PolicyInput(_))
                )
        ));

        let roots = ["/root-a"];
        let ignore_failure = vec![
            present("/", PathNodeKind::Directory, 1),
            present("/workspace", PathNodeKind::Directory, 1),
            lstat_error("/workspace/REPO.bazel"),
        ];
        let outcome = lookup(inputs(&roots, &[], None), ignore_failure, "pkg").await;
        assert!(matches!(
            outcome,
            PathOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(super::HostRootPackageLookupError::RepositoryIgnore(_))
                )
        ));

        let mut resolution_failure = repository_prelude(&roots, 2);
        resolution_failure.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 2),
            lstat_error("/root-a/pkg/BUILD.bazel"),
        ]);
        let outcome = lookup(inputs(&roots, &[], None), resolution_failure, "pkg").await;
        assert!(matches!(
            outcome,
            PathOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(super::HostRootPackageLookupError::Resolution {
                        error: slug_workspace_v2::PathResolutionError::Observation { .. },
                        ..
                    })
                )
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cycle_and_infinite_expansion_failures_remain_discriminating() {
        let roots = ["/root-a"];
        let mut inconsistent = repository_prelude(&roots, 0);
        inconsistent.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 0),
            present("/root-a/pkg/BUILD.bazel", PathNodeKind::Symlink, 0),
            missing_read_link("/root-a/pkg/BUILD.bazel"),
        ]);
        let outcome = lookup(inputs(&roots, &[], None), inconsistent, "pkg").await;
        assert!(matches!(
            outcome,
            PathOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(super::HostRootPackageLookupError::Resolution {
                        error: slug_workspace_v2::PathResolutionError::InconsistentState { .. },
                        ..
                    })
                )
        ));

        let mut cycle = repository_prelude(&roots, 1);
        cycle.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 1),
            present("/root-a/pkg/BUILD.bazel", PathNodeKind::Symlink, 1),
            read_link("/root-a/pkg/BUILD.bazel", "BUILD.bazel"),
        ]);
        let outcome = lookup(inputs(&roots, &[], None), cycle, "pkg").await;
        assert!(matches!(
            outcome,
            PathOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(super::HostRootPackageLookupError::Resolution {
                        error: slug_workspace_v2::PathResolutionError::Cycle { .. },
                        ..
                    })
                )
        ));

        let mut expansion = repository_prelude(&roots, 2);
        expansion.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 2),
            present("/root-a/pkg/BUILD.bazel", PathNodeKind::Symlink, 2),
            read_link("/root-a/pkg/BUILD.bazel", "/a"),
            present("/a", PathNodeKind::Symlink, 2),
            read_link("/a", "/a/child"),
        ]);
        let outcome = lookup(inputs(&roots, &[], None), expansion, "pkg").await;
        assert!(matches!(
            outcome,
            PathOutcome::Complete(value)
                if matches!(
                    value.as_ref(),
                    Err(super::HostRootPackageLookupError::Resolution {
                        error: slug_workspace_v2::PathResolutionError::InfiniteExpansion { .. },
                        ..
                    })
                )
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn incomplete_observation_is_transient_invalid_and_self_unequal() {
        let outcome =
            lookup_without_observations(Some(inputs(&["/root-a"], &[], None)), "pkg").await;
        assert!(matches!(outcome, PathOutcome::Need(_)));
        assert!(!HostRootPackageLookupKey::validity(&outcome));
        assert!(!HostRootPackageLookupKey::equality(&outcome, &outcome));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observed_lookup_early_terminals_have_empty_frontiers() {
        let tracker = Arc::new(ObservedLookupTracker::default());
        for (case, policy, package) in [
            (0, None, "missing-policy"),
            (1, Some(inputs(&["/root-a"], &[], None)), "bad:name"),
            (
                2,
                Some(inputs(&["/root-a"], &["//deleted"], None)),
                "deleted",
            ),
            (3, Some(inputs(&["/root-a"], &[], None)), "external"),
        ] {
            let outcome = observed_lookup(
                &Dice::builder().build(DetectCycles::Enabled),
                tracker.dupe(),
                policy,
                PathObservationEpoch::empty(),
                package,
            )
            .await;
            let observed = observed_complete(&outcome);
            assert!(matches!(
                (case, observed.result()),
                (0, Err(super::HostRootPackageLookupError::PolicyInput(_)))
                    | (1, Ok(HostRootPackageLookup::InvalidPackageName { .. }))
                    | (2, Ok(HostRootPackageLookup::Deleted))
                    | (3, Ok(HostRootPackageLookup::NoBuildFile))
            ));
            assert!(observed.observations().observations().is_empty());
        }
        assert_eq!(tracker.observed_ignore.load(Ordering::SeqCst), 0);
        assert_eq!(tracker.observed_resolution.load(Ordering::SeqCst), 0);
        tracker.assert_no_legacy_activation();
        tracker.assert_no_parent_event_data();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observed_lookup_retains_ordered_negative_and_selected_arcs() {
        let roots = ["/root-a", "/root-b"];
        let mut entries = repository_prelude(&roots, 1);
        entries.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 1),
            present("/root-a/pkg/BUILD.bazel", PathNodeKind::Directory, 1),
            missing("/root-a/pkg/BUILD"),
            present("/root-b/pkg", PathNodeKind::Directory, 1),
            present("/root-b/pkg/BUILD.bazel", PathNodeKind::RegularFile, 1),
        ]);
        let injected = epoch(&entries);
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let tracker = Arc::new(ObservedLookupTracker::default());
        let outcome = observed_lookup(
            &dice,
            tracker.dupe(),
            Some(inputs(&roots, &[], None)),
            injected.dupe(),
            "pkg",
        )
        .await;
        assert!(HostRootPackageLookupObservationKey::validity(&outcome));
        assert!(HostRootPackageLookupObservationKey::equality(
            &outcome, &outcome
        ));
        let observed = observed_complete(&outcome);
        let Ok(HostRootPackageLookup::Package(package)) = observed.result() else {
            panic!("expected selected package, got {:?}", observed.result());
        };
        assert_eq!(package.package_root(), &path("/root-b"));
        assert_eq!(package.build_file_name(), HostBuildFileName::BuildDotBazel);
        assert_shared_epoch(&injected, observed.observations());
        let result = observed.result.dupe();
        assert!(Arc::ptr_eq(&result, &observed.result));
        assert_eq!(tracker.observed_ignore.load(Ordering::SeqCst), 1);
        assert_eq!(tracker.observed_resolution.load(Ordering::SeqCst), 6);
        tracker.assert_no_legacy_activation();
        tracker.assert_no_parent_event_data();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observed_lookup_need_ignore_and_resolution_errors_keep_polarity() {
        let roots = ["/root-a"];
        let need_tracker = Arc::new(ObservedLookupTracker::default());
        let need = observed_lookup(
            &Dice::builder().build(DetectCycles::Enabled),
            need_tracker.dupe(),
            Some(inputs(&roots, &[], None)),
            PathObservationEpoch::empty(),
            "pkg",
        )
        .await;
        assert!(matches!(need, PathOutcome::Need(_)));
        assert!(!HostRootPackageLookupObservationKey::validity(&need));
        assert!(!HostRootPackageLookupObservationKey::equality(&need, &need));
        need_tracker.assert_no_legacy_activation();
        let ignore_entries = vec![
            present("/", PathNodeKind::Directory, 2),
            present("/workspace", PathNodeKind::Directory, 2),
            lstat_error("/workspace/REPO.bazel"),
        ];
        let ignore_epoch = epoch(&ignore_entries);
        let ignore_tracker = Arc::new(ObservedLookupTracker::default());
        let ignore = observed_lookup(
            &Dice::builder().build(DetectCycles::Enabled),
            ignore_tracker.dupe(),
            Some(inputs(&roots, &[], None)),
            ignore_epoch.dupe(),
            "pkg",
        )
        .await;
        let ignore = observed_complete(&ignore);
        assert!(matches!(
            ignore.result(),
            Err(super::HostRootPackageLookupError::RepositoryIgnore(_))
        ));
        assert_shared_epoch(&ignore_epoch, ignore.observations());
        assert_eq!(ignore_tracker.observed_resolution.load(Ordering::SeqCst), 1);
        ignore_tracker.assert_no_legacy_activation();
        let mut resolution_entries = repository_prelude(&roots, 3);
        resolution_entries.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 3),
            lstat_error("/root-a/pkg/BUILD.bazel"),
        ]);
        let resolution_epoch = epoch(&resolution_entries);
        let resolution_tracker = Arc::new(ObservedLookupTracker::default());
        let resolution = observed_lookup(
            &Dice::builder().build(DetectCycles::Enabled),
            resolution_tracker.dupe(),
            Some(inputs(&roots, &[], None)),
            resolution_epoch.dupe(),
            "pkg",
        )
        .await;
        let resolution = observed_complete(&resolution);
        assert!(matches!(
            resolution.result(),
            Err(super::HostRootPackageLookupError::Resolution { .. })
        ));
        assert_shared_epoch(&resolution_epoch, resolution.observations());
        resolution_tracker.assert_no_legacy_activation();
        resolution_tracker.assert_no_parent_event_data();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observed_lookup_ignore_and_all_negative_terminals_are_complete() {
        let roots = ["/root-a"];
        let ignored_entries = vec![
            present("/", PathNodeKind::Directory, 1),
            present("/workspace", PathNodeKind::Directory, 1),
            present("/workspace/REPO.bazel", PathNodeKind::RegularFile, 1),
            bytes(
                "/workspace/REPO.bazel",
                b"ignore_directories(['ignored/**'])\n",
            ),
            present("/root-a", PathNodeKind::Directory, 1),
            missing("/root-a/.bazelignore"),
        ];
        let ignored_tracker = Arc::new(ObservedLookupTracker::default());
        let ignored = observed_lookup(
            &Dice::builder().build(DetectCycles::Enabled),
            ignored_tracker.dupe(),
            Some(inputs(&roots, &[], None)),
            epoch(&ignored_entries),
            "ignored/child",
        )
        .await;
        assert!(matches!(
            observed_complete(&ignored).result(),
            Ok(HostRootPackageLookup::Deleted)
        ));
        assert_eq!(
            ignored_tracker.observed_resolution.load(Ordering::SeqCst),
            2
        );
        let mut missing_entries = repository_prelude(&roots, 2);
        missing_entries.extend([
            present("/root-a/pkg", PathNodeKind::Directory, 2),
            missing("/root-a/pkg/BUILD.bazel"),
            missing("/root-a/pkg/BUILD"),
        ]);
        let missing_epoch = epoch(&missing_entries);
        let missing_tracker = Arc::new(ObservedLookupTracker::default());
        let missing = observed_lookup(
            &Dice::builder().build(DetectCycles::Enabled),
            missing_tracker.dupe(),
            Some(inputs(&roots, &[], None)),
            missing_epoch.dupe(),
            "pkg",
        )
        .await;
        let missing = observed_complete(&missing);
        assert!(matches!(
            missing.result(),
            Ok(HostRootPackageLookup::NoBuildFile)
        ));
        assert_shared_epoch(&missing_epoch, missing.observations());
        ignored_tracker.assert_no_legacy_activation();
        missing_tracker.assert_no_legacy_activation();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn observed_lookup_warm_and_a_b_a_identity_is_structural() {
        fn script(variant: i64) -> PathObservationEpoch {
            let roots = ["/root-a"];
            let mut entries = repository_prelude(&roots, variant);
            entries.extend([
                present("/root-a/pkg", PathNodeKind::Directory, variant),
                present(
                    "/root-a/pkg/BUILD.bazel",
                    PathNodeKind::SpecialFile,
                    variant,
                ),
            ]);
            epoch(&entries)
        }
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let tracker = Arc::new(ObservedLookupTracker::default());
        let policy = inputs(&["/root-a"], &[], None);
        let first = observed_lookup(
            &dice,
            tracker.dupe(),
            Some(policy.clone()),
            script(10),
            "pkg",
        )
        .await;
        let warm = observed_lookup(
            &dice,
            tracker.dupe(),
            Some(policy.clone()),
            script(10),
            "pkg",
        )
        .await;
        let changed = observed_lookup(
            &dice,
            tracker.dupe(),
            Some(policy.clone()),
            script(11),
            "pkg",
        )
        .await;
        let restored =
            observed_lookup(&dice, tracker.dupe(), Some(policy), script(10), "pkg").await;

        assert!(HostRootPackageLookupObservationKey::equality(&first, &warm));
        assert!(!HostRootPackageLookupObservationKey::equality(
            &first, &changed
        ));
        assert!(HostRootPackageLookupObservationKey::equality(
            &first, &restored
        ));
        tracker.assert_no_legacy_activation();
        tracker.assert_no_parent_event_data();
    }

    #[cfg(unix)]
    #[test]
    fn observed_lookup_union_keeps_first_arc_and_rejects_bad_pairs() {
        let marker = demand("/root-a/pkg/BUILD.bazel", PathObservationOperation::Lstat);
        let first = Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing));
        let equal = Arc::new(PathObservationResult::Lstat(PathOperationResult::Missing));
        let left = PathObservationEpoch::from_shared([(marker.dupe(), first.dupe())]).unwrap();
        let right = PathObservationEpoch::from_shared([(marker.dupe(), equal)]).unwrap();
        let union = super::union_observations(&left, &right).unwrap();
        assert!(Arc::ptr_eq(union.get(&marker).unwrap(), &first));

        let changed = PathObservationEpoch::new([(
            marker.dupe(),
            PathObservationResult::Lstat(PathOperationResult::Present(lstat(
                PathNodeKind::RegularFile,
                1,
            ))),
        )])
        .unwrap();
        assert!(matches!(
            super::union_observations(&left, &changed),
            Err(ObservedPathFrontierError::Epoch(
                slug_workspace_v2::PathObservationEpochError::ConflictingDemand(_)
            ))
        ));

        assert!(matches!(
            PathObservationEpoch::from_shared([(
                marker,
                Arc::new(PathObservationResult::FileBytes(
                    PathOperationResult::Missing
                )),
            )]),
            Err(slug_workspace_v2::PathObservationEpochError::OperationMismatch { .. })
        ));
    }

    #[cfg(unix)]
    mod observation_tests {
        use super::*;

        include!("host_package_observation_tests.rs");
    }
}
