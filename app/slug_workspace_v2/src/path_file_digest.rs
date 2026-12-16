//! Content-only file facts and their observation-backed provenance.

use std::fmt;

use allocative::Allocative;
use dice::CancellableResult;
use dice::DiceComputations;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;

use crate::AnchoredPathResolutionError;
use crate::AnchoredResolvedPathKey;
use crate::AnchoredResolvedPathObservationKey;
use crate::MaterializationPathAnchor;
use crate::MaterializationPathAnchorError;
use crate::NormalizedAbsolutePath;
use crate::ObservedPathFrontierError;
use crate::PathFileBytesError;
use crate::PathNodeKind;
use crate::PathObservationDemand;
use crate::PathObservationEpoch;
use crate::PathObservationKey;
use crate::PathObservationNamespace;
use crate::PathObservationOperation;
use crate::PathObservationResult;
use crate::PathOperationResult;
use crate::PathOutcome;
use crate::PathResult;
use crate::ResolvedPath;
use crate::ResolvedPathObservationKey;
use crate::ResolvedPathState;

/// SHA-256 of the bytes actually read, and their REAPI-representable length.
/// This is content identity, not authority to upload a mutable host path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct FileContentDigest {
    sha256: [u8; 32],
    size_bytes: u64,
}

impl FileContentDigest {
    pub fn new(sha256: [u8; 32], size_bytes: u64) -> Option<Self> {
        (size_bytes <= i64::MAX as u64).then_some(Self { sha256, size_bytes })
    }

    pub const fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }
    pub const fn size_bytes(self) -> u64 {
        self.size_bytes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative, Dupe)]
pub enum PathFileDigest {
    Present(FileContentDigest),
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub enum PathFileDigestError {
    AnchoredResolution(AnchoredPathResolutionError),
    Read(PathFileBytesError),
    Frontier(ObservedPathFrontierError),
    SizeChanged {
        logical_path: NormalizedAbsolutePath,
        expected: i64,
        observed: u64,
    },
}

/// The content result plus every observation required to validate its provenance.
/// Consumers must validate this frontier before publishing a request result.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ObservedPathFileDigest {
    result: Result<PathFileDigest, PathFileDigestError>,
    observations: PathObservationEpoch,
}

impl ObservedPathFileDigest {
    pub fn result(&self) -> &Result<PathFileDigest, PathFileDigestError> {
        &self.result
    }
    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct PathFileDigestKey {
    namespace: PathObservationNamespace,
    logical_path: NormalizedAbsolutePath,
}

impl PathFileDigestKey {
    pub fn new(namespace: PathObservationNamespace, logical_path: NormalizedAbsolutePath) -> Self {
        Self {
            namespace,
            logical_path,
        }
    }
}

impl fmt::Display for PathFileDigestKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "path-file-digest:{:?}:{:?}",
            self.namespace,
            self.logical_path.as_path()
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct PathFileDigestObservationKey(PathFileDigestKey);

impl PathFileDigestObservationKey {
    pub fn new(namespace: PathObservationNamespace, logical_path: NormalizedAbsolutePath) -> Self {
        Self(PathFileDigestKey::new(namespace, logical_path))
    }
}

impl fmt::Display for PathFileDigestObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

impl Key for PathFileDigestKey {
    type Value = PathResult<PathFileDigest, PathFileDigestError>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let observed = ctx
            .compute_cancellable(&PathFileDigestObservationKey(self.dupe()))
            .await?;
        Ok(observed.map(|observed| match observed {
            Ok(observed) => observed.result,
            Err(error) => Err(PathFileDigestError::Frontier(error)),
        }))
    }
    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }
    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

impl Key for PathFileDigestObservationKey {
    type Value = PathResult<ObservedPathFileDigest, ObservedPathFrontierError>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let key = &self.0;
        let resolved = match ctx
            .compute_cancellable(&ResolvedPathObservationKey::new(
                key.namespace,
                key.logical_path.dupe(),
            ))
            .await?
        {
            PathOutcome::Need(need) => return Ok(PathOutcome::Need(need)),
            PathOutcome::Complete(Err(error)) => return Ok(PathOutcome::Complete(Err(error))),
            PathOutcome::Complete(Ok(resolved)) => resolved,
        };
        finish_resolved_digest(
            ctx,
            &key.logical_path,
            resolved.result().as_ref().map_err(|error| {
                PathFileDigestError::Read(PathFileBytesError::from_resolution(
                    key.logical_path.dupe(),
                    error.dupe(),
                ))
            }),
            resolved.observations().dupe(),
        )
        .await
    }
    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }
    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

/// Content observation that retains the producer-selected materialization
/// boundary through resolution. This key contains no native resource.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct AnchoredPathFileDigestObservationKey {
    anchor: MaterializationPathAnchor,
    logical_path: NormalizedAbsolutePath,
}
impl AnchoredPathFileDigestObservationKey {
    pub fn new(
        anchor: MaterializationPathAnchor,
        path: impl AsRef<std::path::Path>,
    ) -> Result<Self, MaterializationPathAnchorError> {
        let checked = AnchoredResolvedPathKey::new(anchor, path)?;
        Ok(Self {
            anchor: checked.anchor().dupe(),
            logical_path: checked.logical_path().dupe(),
        })
    }
}
impl fmt::Display for AnchoredPathFileDigestObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "anchored-file-digest:{:?}:{:?}",
            self.anchor, self.logical_path
        )
    }
}
impl Key for AnchoredPathFileDigestObservationKey {
    type Value = PathResult<ObservedPathFileDigest, ObservedPathFrontierError>;
    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let key = AnchoredResolvedPathObservationKey::new(
            self.anchor.dupe(),
            self.logical_path.as_path(),
        )
        .expect("validated anchored digest key");
        let resolved = match ctx.compute_cancellable(&key).await? {
            PathOutcome::Need(need) => return Ok(PathOutcome::Need(need)),
            PathOutcome::Complete(Err(error)) => return Ok(PathOutcome::Complete(Err(error))),
            PathOutcome::Complete(Ok(resolved)) => resolved,
        };
        finish_resolved_digest(
            ctx,
            &self.logical_path,
            resolved
                .result()
                .as_ref()
                .map_err(|error| PathFileDigestError::AnchoredResolution(error.dupe())),
            resolved.observations().dupe(),
        )
        .await
    }
    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }
    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}
async fn finish_resolved_digest(
    ctx: &mut DiceComputations<'_>,
    logical_path: &NormalizedAbsolutePath,
    resolved: Result<&ResolvedPath, PathFileDigestError>,
    mut observations: PathObservationEpoch,
) -> CancellableResult<PathResult<ObservedPathFileDigest, ObservedPathFrontierError>> {
    let complete = |result, observations| {
        Ok(PathOutcome::Complete(Ok(ObservedPathFileDigest {
            result,
            observations,
        })))
    };
    let read_error = |error| Err(PathFileDigestError::Read(error));
    let resolved = match resolved {
        Ok(resolved) => resolved,
        Err(error) => return complete(Err(error), observations),
    };
    let lstat = match resolved.state() {
        ResolvedPathState::Missing => {
            return complete(Ok(PathFileDigest::Missing), observations);
        }
        ResolvedPathState::Present(lstat) if lstat.kind() == PathNodeKind::RegularFile => lstat,
        ResolvedPathState::Present(lstat) => {
            return complete(
                read_error(PathFileBytesError::WrongKind {
                    logical_path: logical_path.dupe(),
                    expected: PathNodeKind::RegularFile,
                    actual: lstat.kind(),
                }),
                observations,
            );
        }
    };
    let demand = PathObservationDemand::new(
        resolved.content_origin().namespace(),
        resolved.real_path().dupe(),
        PathObservationOperation::FileDigest,
    );
    let result = match ctx
        .compute_cancellable(&PathObservationKey::new(demand.dupe()))
        .await?
    {
        PathOutcome::Need(need) => return Ok(PathOutcome::Need(need)),
        PathOutcome::Complete(result) => result,
    };
    observations = match PathObservationEpoch::from_shared(
        observations
            .observations()
            .iter()
            .map(|(demand, result)| (demand.dupe(), result.dupe()))
            .chain(std::iter::once((demand.dupe(), result.dupe()))),
    ) {
        Ok(epoch) => epoch,
        Err(error) => return Ok(PathOutcome::Complete(Err(error.into()))),
    };
    let result = match result.as_ref() {
        PathObservationResult::FileDigest(PathOperationResult::Present(digest)) => {
            if u64::try_from(lstat.size()).ok() != Some(digest.size_bytes()) {
                Err(PathFileDigestError::SizeChanged {
                    logical_path: logical_path.dupe(),
                    expected: lstat.size(),
                    observed: digest.size_bytes(),
                })
            } else {
                Ok(PathFileDigest::Present(*digest))
            }
        }
        PathObservationResult::FileDigest(PathOperationResult::Missing) => {
            read_error(PathFileBytesError::InconsistentState {
                logical_path: logical_path.dupe(),
                operation: demand.operation(),
                before: Some(lstat),
                after: None,
            })
        }
        PathObservationResult::FileDigest(PathOperationResult::Error(error)) => {
            read_error(PathFileBytesError::Observation {
                logical_path: logical_path.dupe(),
                operation: demand.operation(),
                error: error.dupe(),
            })
        }
        _ => unreachable!("FileDigest demand must return FileDigest observation"),
    };
    complete(result, observations)
}
#[cfg(test)]
mod tests;
