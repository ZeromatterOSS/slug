/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory or the Apache License, Version 2.0
 * found in the LICENSE-APACHE file in the root directory. You may select,
 * at your option, one of the above-listed licenses.
 */

use std::sync::Arc;

use allocative::Allocative;
use dice::CancellableResult;
use dice::DiceComputations;
use dupe::Dupe;
use slug_bzlmod_v2::SourcePreparationOutcome;
use slug_identity_v2::PackagePath;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::ObservedPathFrontierError;
use slug_workspace_v2::PathObservationEpoch;

use super::traversal::HostGlobBoundaryScope;
use super::traversal::HostGlobTraversalError;
use super::traversal::HostGlobTraversalKey;
use super::traversal::HostGlobTraversalKeyError;
use super::traversal::HostGlobTraversalObservationKey;
use super::traversal::HostGlobTraversalOperation;
use super::traversal::HostGlobTraversalOutcome;
use crate::bzl_module::event_origin::EventOriginWriter;
use crate::glob::GlobPattern;
use crate::glob::GlobPatternError;

/// Callable-facing operation retained in one prepared-request identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
pub(crate) enum HostGlobLoadingOperation {
    Files,
    FilesAndDirs,
}

/// Exact raw pattern and operation requested by one BUILD `glob()` attempt.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub(crate) struct HostGlobLoadingRequest {
    pattern: GlobPattern,
    operation: HostGlobLoadingOperation,
}

impl HostGlobLoadingRequest {
    pub(crate) fn new(pattern: GlobPattern, operation: HostGlobLoadingOperation) -> Self {
        Self { pattern, operation }
    }

    /// Limit the copied pattern and its parsed fragment allocation independently.
    pub(crate) fn fits_checkpoint(&self) -> bool {
        self.pattern.raw().len() <= 512 && self.pattern.len() <= 32
    }

    /// The checked fragments are derived from these immutable input facts.
    pub(crate) fn write_event_origin(&self, writer: &mut EventOriginWriter) {
        writer.text(self.pattern.raw());
        writer.tag(match self.operation {
            HostGlobLoadingOperation::Files => 0,
            HostGlobLoadingOperation::FilesAndDirs => 1,
        });
    }
}

/// Input rejected before the adapter creates or computes a traversal key.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(super) enum HostGlobLoadingInputError {
    Pattern(GlobPatternError),
    Key(HostGlobTraversalKeyError),
}

/// Ordered package-relative raw paths prepared for a future loading consumer.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(super) struct HostGlobLoadingMatches {
    paths: Arc<[Arc<[u8]>]>,
}

impl HostGlobLoadingMatches {
    pub(super) fn paths(&self) -> &[Arc<[u8]>] {
        &self.paths
    }
}

pub(super) type HostGlobLoadingOutcome =
    SourcePreparationOutcome<Arc<Result<HostGlobLoadingMatches, HostGlobTraversalError>>>;

/// Opaque crate-local preservation of request-construction diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) struct HostGlobRequestInputError(HostGlobLoadingInputError);

impl HostGlobRequestInputError {
    pub(crate) fn write_event_origin(&self, writer: &mut EventOriginWriter) {
        match &self.0 {
            HostGlobLoadingInputError::Pattern(error) => {
                writer.tag(0);
                let (pattern, reason) = error.pattern_and_reason();
                writer.text(pattern);
                writer.text(reason);
            }
            HostGlobLoadingInputError::Key(
                HostGlobTraversalKeyError::NonLatin1PackagePathScalar { scalar },
            ) => {
                writer.tag(1);
                writer.count(*scalar as usize);
            }
        }
    }
}

/// Opaque crate-local preservation of a complete traversal diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Allocative)]
pub(crate) struct HostGlobRequestTraversalError(HostGlobTraversalError);

/// Raw, sorted package-relative matches prepared for one request.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub(crate) struct HostGlobRequestMatches(HostGlobLoadingMatches);

impl HostGlobRequestMatches {
    pub(crate) fn paths(&self) -> &[Arc<[u8]>] {
        self.0.paths()
    }
}

pub(crate) type HostGlobPrepared =
    Arc<Result<HostGlobRequestMatches, HostGlobRequestTraversalError>>;
pub(crate) type HostGlobRequestOutcome = SourcePreparationOutcome<
    Result<(HostGlobPrepared, PathObservationEpoch), ObservedPathFrontierError>,
>;

#[derive(Clone, Copy)]
enum HostGlobRequestMode {
    Legacy,
    Observed,
}

#[cfg(test)]
pub(super) struct ForceHostGlobRequestOuter(pub(super) ObservedPathFrontierError);

fn project_traversal_matches(
    traversal: &super::traversal::HostGlobTraversal,
) -> HostGlobLoadingMatches {
    HostGlobLoadingMatches {
        paths: traversal
            .matches()
            .iter()
            .map(|entry| entry.relative_path.dupe())
            .collect::<Vec<_>>()
            .into(),
    }
}

fn project_traversal_outcome(outcome: HostGlobTraversalOutcome) -> HostGlobLoadingOutcome {
    outcome.map(|value| {
        Arc::new(match value.as_ref() {
            Ok(traversal) => Ok(project_traversal_matches(traversal)),
            Err(error) => Err(error.clone()),
        })
    })
}

/// Compute one checked Host glob through the caller-owned DICE transaction.
///
/// This is deliberately below callable semantics: it has one pattern, one
/// operation, and no include/exclude or `allow_empty` policy.
pub(super) async fn compute_host_glob_for_loading(
    ctx: &mut DiceComputations<'_>,
    workspace: NormalizedAbsolutePath,
    logical_package_root: NormalizedAbsolutePath,
    package: PackagePath,
    pattern: Arc<str>,
    operation: HostGlobTraversalOperation,
) -> CancellableResult<Result<HostGlobLoadingOutcome, HostGlobLoadingInputError>> {
    let pattern = match GlobPattern::include(&pattern) {
        Ok(pattern) => pattern,
        Err(error) => return Ok(Err(HostGlobLoadingInputError::Pattern(error))),
    };
    let key = match HostGlobTraversalKey::new(
        workspace,
        HostGlobBoundaryScope::Root,
        logical_package_root,
        package,
        pattern,
        operation,
    ) {
        Ok(key) => key,
        Err(error) => return Ok(Err(HostGlobLoadingInputError::Key(error))),
    };
    Ok(Ok(project_traversal_outcome(
        ctx.compute_cancellable(&key).await?,
    )))
}

/// Compute one shared callable request through the caller's DICE transaction.
pub(crate) async fn compute_host_glob_request(
    ctx: &mut DiceComputations<'_>,
    workspace: NormalizedAbsolutePath,
    boundary_scope: HostGlobBoundaryScope,
    logical_package_root: NormalizedAbsolutePath,
    package: PackagePath,
    request: HostGlobLoadingRequest,
    observed: bool,
) -> CancellableResult<Result<HostGlobRequestOutcome, HostGlobRequestInputError>> {
    compute_host_glob_request_driver(
        ctx,
        workspace,
        boundary_scope,
        logical_package_root,
        package,
        request,
        if observed {
            HostGlobRequestMode::Observed
        } else {
            HostGlobRequestMode::Legacy
        },
    )
    .await
}

async fn compute_host_glob_request_driver(
    ctx: &mut DiceComputations<'_>,
    workspace: NormalizedAbsolutePath,
    boundary_scope: HostGlobBoundaryScope,
    logical_package_root: NormalizedAbsolutePath,
    package: PackagePath,
    request: HostGlobLoadingRequest,
    mode: HostGlobRequestMode,
) -> CancellableResult<Result<HostGlobRequestOutcome, HostGlobRequestInputError>> {
    let operation = match request.operation {
        HostGlobLoadingOperation::Files => HostGlobTraversalOperation::Files,
        HostGlobLoadingOperation::FilesAndDirs => HostGlobTraversalOperation::FilesAndDirs,
    };
    let key = match HostGlobTraversalKey::new(
        workspace,
        boundary_scope,
        logical_package_root,
        package,
        request.pattern,
        operation,
    ) {
        Ok(key) => key,
        Err(error) => {
            return Ok(Err(HostGlobRequestInputError(
                HostGlobLoadingInputError::Key(error),
            )));
        }
    };
    let outcome = match mode {
        HostGlobRequestMode::Legacy => ctx.compute_cancellable(&key).await?.map(|result| {
            Ok(ObservedHostGlobTraversalProjection {
                result,
                observations: PathObservationEpoch::empty(),
            })
        }),
        HostGlobRequestMode::Observed => ctx
            .compute_cancellable(&HostGlobTraversalObservationKey(key))
            .await?
            .map(|value| {
                value.map(|observed| ObservedHostGlobTraversalProjection {
                    result: observed.result().dupe(),
                    observations: observed.observations().dupe(),
                })
            }),
    };
    #[cfg(test)]
    if matches!(mode, HostGlobRequestMode::Observed) {
        if let Ok(forced) = ctx
            .per_transaction_data()
            .data
            .get::<ForceHostGlobRequestOuter>()
        {
            return Ok(Ok(SourcePreparationOutcome::Complete(Err(forced
                .0
                .clone()))));
        }
    }
    Ok(Ok(outcome.map(|value| {
        value.map(|observed| {
            let prepared = Arc::new(match observed.result.as_ref() {
                Ok(traversal) => Ok(HostGlobRequestMatches(project_traversal_matches(traversal))),
                Err(error) => Err(HostGlobRequestTraversalError(error.clone())),
            });
            (prepared, observed.observations)
        })
    })))
}

struct ObservedHostGlobTraversalProjection {
    result: Arc<Result<super::traversal::HostGlobTraversal, HostGlobTraversalError>>,
    observations: PathObservationEpoch,
}

#[cfg(all(test, unix))]
#[path = "adapter_tests.rs"]
mod adapter_tests;
