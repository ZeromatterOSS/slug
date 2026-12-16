/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory or the Apache License, Version 2.0
 * found in the LICENSE-APACHE file in the root directory.
 */

//! Operational, observation-backed path resolution.

mod anchor;
#[cfg(test)]
mod anchored_tests;
mod work;

use std::ffi::OsStr;
use std::fmt;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use allocative::Allocative;
pub use anchor::*;
use dice::CancellableResult;
use dice::DiceComputations;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use dupe::Dupe;

use crate::DirectoryTraversalCapability;
use crate::DirectoryTraversalObservation;
use crate::NeedPathObservations;
use crate::NormalizedAbsolutePath;
use crate::PathDirectoryEntries;
use crate::PathLstat;
use crate::PathNodeKind;
use crate::PathObservationDemand;
use crate::PathObservationEpoch;
use crate::PathObservationEpochError;
use crate::PathObservationError;
use crate::PathObservationInputMode;
use crate::PathObservationKey;
use crate::PathObservationNamespace;
use crate::PathObservationOperation;
use crate::PathObservationResult;
use crate::PathOperationResult;
use crate::PathOutcome;
use crate::PathResult;
use crate::path_observation::PathContinuationRead;
use crate::path_observation::PathObservationInputModeProjectionKey;

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub enum ObservedPathFrontierError {
    Epoch(PathObservationEpochError),
}

impl fmt::Display for ObservedPathFrontierError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Epoch(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ObservedPathFrontierError {}

impl From<PathObservationEpochError> for ObservedPathFrontierError {
    fn from(error: PathObservationEpochError) -> Self {
        Self::Epoch(error)
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ObservedResolvedPath {
    result: Result<ResolvedPath, PathResolutionError>,
    observations: PathObservationEpoch,
}

impl ObservedResolvedPath {
    pub fn result(&self) -> &Result<ResolvedPath, PathResolutionError> {
        &self.result
    }

    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

/// One physical symlink followed while resolving a logical path.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ResolvedSymlink {
    namespace: PathObservationNamespace,
    path: NormalizedAbsolutePath,
    target: Arc<PathBuf>,
}

impl ResolvedSymlink {
    pub const fn namespace(&self) -> PathObservationNamespace {
        self.namespace
    }
    pub fn path(&self) -> &NormalizedAbsolutePath {
        &self.path
    }

    pub fn target(&self) -> &Path {
        self.target.as_path()
    }
}

/// A Bazel-shaped ordered split into the path before and the cyclic/expanding chain.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct PathResolutionChain {
    path_to: Arc<[NormalizedAbsolutePath]>,
    chain: Arc<[NormalizedAbsolutePath]>,
}

impl PathResolutionChain {
    fn split(route: &[NormalizedAbsolutePath], at: usize) -> Self {
        Self {
            path_to: Arc::from(&route[..at]),
            chain: Arc::from(&route[at..]),
        }
    }

    pub fn path_to(&self) -> &[NormalizedAbsolutePath] {
        &self.path_to
    }

    pub fn chain(&self) -> &[NormalizedAbsolutePath] {
        &self.chain
    }
}

/// The final no-follow state after resolving all symlinks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Allocative, Dupe)]
pub enum ResolvedPathState {
    Present(PathLstat),
    Missing,
}

/// The terminal content location, distinct from the logical repository owner.
/// It contains only immutable resolution metadata, never native IO authority.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ResolvedPathContentOrigin {
    namespace: PathObservationNamespace,
    anchor: Option<MaterializationPathAnchor>,
}
impl ResolvedPathContentOrigin {
    pub fn new(
        namespace: PathObservationNamespace,
        anchor: Option<MaterializationPathAnchor>,
    ) -> Result<Self, MaterializationPathAnchorError> {
        if anchor
            .as_ref()
            .is_some_and(|anchor| anchor.namespace() != namespace)
        {
            return Err(MaterializationPathAnchorError::InvalidSourceContext);
        }
        Ok(Self { namespace, anchor })
    }
    pub const fn namespace(&self) -> PathObservationNamespace {
        self.namespace
    }
    pub fn anchor(&self) -> Option<&MaterializationPathAnchor> {
        self.anchor.as_ref()
    }
}

/// One complete operational resolution.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ResolvedPath {
    anchor: Option<MaterializationPathAnchor>,
    namespace: PathObservationNamespace,
    content_origin: ResolvedPathContentOrigin,
    requested_path: NormalizedAbsolutePath,
    real_path: NormalizedAbsolutePath,
    state: ResolvedPathState,
    route: Arc<[NormalizedAbsolutePath]>,
    symlinks: Arc<[ResolvedSymlink]>,
    ancestor_expansion: Option<PathResolutionChain>,
}

impl ResolvedPath {
    pub fn content_origin(&self) -> &ResolvedPathContentOrigin {
        &self.content_origin
    }
    /// Immutable selected boundary, never a native lifetime or IO capability.
    pub fn anchor(&self) -> Option<&MaterializationPathAnchor> {
        self.anchor.as_ref()
    }
    pub const fn namespace(&self) -> PathObservationNamespace {
        self.namespace
    }

    pub fn requested_path(&self) -> &NormalizedAbsolutePath {
        &self.requested_path
    }

    pub fn real_path(&self) -> &NormalizedAbsolutePath {
        &self.real_path
    }

    pub const fn state(&self) -> ResolvedPathState {
        self.state
    }

    pub fn route(&self) -> &[NormalizedAbsolutePath] {
        &self.route
    }

    pub fn symlinks(&self) -> &[ResolvedSymlink] {
        &self.symlinks
    }

    pub fn ancestor_expansion(&self) -> Option<&PathResolutionChain> {
        self.ancestor_expansion.as_ref()
    }
}

/// An exact operational resolver failure.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub enum PathResolutionError {
    Observation {
        namespace: PathObservationNamespace,
        requested_path: NormalizedAbsolutePath,
        demand: PathObservationDemand,
        error: PathObservationError,
    },
    InconsistentState {
        namespace: PathObservationNamespace,
        requested_path: NormalizedAbsolutePath,
        demand: PathObservationDemand,
        before: Option<PathLstat>,
        after: Option<PathLstat>,
    },
    Cycle {
        namespace: PathObservationNamespace,
        requested_path: NormalizedAbsolutePath,
        chain: PathResolutionChain,
    },
    InfiniteExpansion {
        namespace: PathObservationNamespace,
        requested_path: NormalizedAbsolutePath,
        chain: PathResolutionChain,
    },
}

impl PathResolutionError {
    pub const fn namespace(&self) -> PathObservationNamespace {
        match self {
            Self::Observation { namespace, .. }
            | Self::InconsistentState { namespace, .. }
            | Self::Cycle { namespace, .. }
            | Self::InfiniteExpansion { namespace, .. } => *namespace,
        }
    }

    pub fn requested_path(&self) -> &NormalizedAbsolutePath {
        match self {
            Self::Observation { requested_path, .. }
            | Self::InconsistentState { requested_path, .. }
            | Self::Cycle { requested_path, .. }
            | Self::InfiniteExpansion { requested_path, .. } => requested_path,
        }
    }
}

/// Resolves an exact logical path without filesystem IO.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct ResolvedPathKey {
    namespace: PathObservationNamespace,
    logical_path: NormalizedAbsolutePath,
}

impl ResolvedPathKey {
    pub fn new(namespace: PathObservationNamespace, logical_path: NormalizedAbsolutePath) -> Self {
        Self {
            namespace,
            logical_path,
        }
    }

    /// Carry an explicit file reader's missing fact to bounded native progress.
    #[doc(hidden)]
    pub fn prepare_file_read(&self, need: NeedPathObservations) -> NeedPathObservations {
        need.with_materialized_file_read(self.namespace, &self.logical_path)
    }

    pub const fn namespace(&self) -> PathObservationNamespace {
        self.namespace
    }

    pub fn logical_path(&self) -> &NormalizedAbsolutePath {
        &self.logical_path
    }
}

impl fmt::Display for ResolvedPathKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "resolved-path:{:?}:{:?}",
            self.namespace,
            self.logical_path.as_path()
        )
    }
}

/// The callerless observed sibling of ResolvedPathKey.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct ResolvedPathObservationKey {
    namespace: PathObservationNamespace,
    logical_path: NormalizedAbsolutePath,
}

impl ResolvedPathObservationKey {
    pub fn new(namespace: PathObservationNamespace, logical_path: NormalizedAbsolutePath) -> Self {
        Self {
            namespace,
            logical_path,
        }
    }

    /// Carry an explicit file reader's missing fact to bounded native progress.
    #[doc(hidden)]
    pub fn prepare_file_read(&self, need: NeedPathObservations) -> NeedPathObservations {
        need.with_materialized_file_read(self.namespace, &self.logical_path)
    }
}

impl fmt::Display for ResolvedPathObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "observed-resolved-path:{:?}:{:?}",
            self.namespace,
            self.logical_path.as_path()
        )
    }
}

impl crate::FileReadProgress {
    /// Replays the resolver for scheduling only. The original DICE key still
    /// consumes each observation and owns the semantic result or path error.
    pub fn resolve_with_work<E>(
        &self,
        observe: impl FnMut(&PathObservationDemand) -> Result<PathObservationResult, E>,
        before_work: impl FnMut(usize) -> Result<(), E>,
        allocation_refused: impl FnOnce() -> E,
    ) -> Result<Option<ResolvedPath>, E> {
        // Checkout observations can contain Host DirectoryTraversal witnesses.
        // The materialization replay below does not interpret that route.
        if self.checkout_file_root().is_some() {
            return Ok(None);
        }
        match work::resolve(
            self.namespace(),
            self.logical_path(),
            self.anchor(),
            observe,
            before_work,
        )? {
            Ok(path) => Ok(Some(path)),
            Err(work::ResolutionFailure::Path(_)) => Ok(None),
            Err(work::ResolutionFailure::Allocation) => Err(allocation_refused()),
        }
    }
}

#[derive(Debug, Clone)]
enum ResolverPhase {
    Begin,
    AwaitParent {
        basename: Arc<OsStr>,
    },
    ReplayParentRoute {
        entries: Vec<NormalizedAbsolutePath>,
        next: usize,
        real_child: NormalizedAbsolutePath,
    },
    AwaitLstat {
        real_path: NormalizedAbsolutePath,
    },
    AwaitReadLink {
        physical_link: NormalizedAbsolutePath,
        lstat: PathLstat,
    },
}

#[derive(Debug, Clone)]
struct ResolverFrame {
    original_path: NormalizedAbsolutePath,
    current_path: NormalizedAbsolutePath,
    phase: ResolverPhase,
    logical_chain: Vec<NormalizedAbsolutePath>,
    sorted_logical_chain: Vec<NormalizedAbsolutePath>,
    symlinks: Vec<ResolvedSymlink>,
    ancestor_expansion: Option<PathResolutionChain>,
    route_bytes: usize,
    symlink_bytes: usize,
    projection_bytes: usize,
    content_origin: ResolvedPathContentOrigin,
}

impl ResolverFrame {
    fn new(
        requested_path: NormalizedAbsolutePath,
        content_origin: ResolvedPathContentOrigin,
    ) -> Self {
        Self {
            original_path: requested_path.dupe(),
            current_path: requested_path,
            phase: ResolverPhase::Begin,
            logical_chain: Vec::new(),
            sorted_logical_chain: Vec::new(),
            symlinks: Vec::new(),
            ancestor_expansion: None,
            route_bytes: 0,
            symlink_bytes: 0,
            projection_bytes: 0,
            content_origin,
        }
    }

    fn completion(
        &self,
        namespace: PathObservationNamespace,
        real_path: NormalizedAbsolutePath,
        state: ResolvedPathState,
    ) -> ResolvedPath {
        ResolvedPath {
            anchor: None,
            namespace,
            content_origin: self.content_origin.dupe(),
            requested_path: self.original_path.dupe(),
            real_path,
            state,
            route: Arc::from(self.logical_chain.as_slice()),
            symlinks: Arc::from(self.symlinks.as_slice()),
            ancestor_expansion: self.ancestor_expansion.dupe(),
        }
    }

    fn check_only(&mut self, candidate: NormalizedAbsolutePath) -> RouteAdmission {
        self.route_candidate(candidate, false)
    }

    fn admit(&mut self, candidate: NormalizedAbsolutePath) -> RouteAdmission {
        self.route_candidate(candidate, true)
    }

    fn route_candidate(
        &mut self,
        candidate: NormalizedAbsolutePath,
        admit: bool,
    ) -> RouteAdmission {
        match self.sorted_logical_chain.binary_search(&candidate) {
            Ok(sorted_index) => {
                let repeated = &self.sorted_logical_chain[sorted_index];
                let at = self
                    .logical_chain
                    .iter()
                    .position(|path| path == repeated)
                    .expect("sorted and ordered logical chains have identical members");
                RouteAdmission::Terminal(ResolutionCause::Cycle(PathResolutionChain::split(
                    &self.logical_chain,
                    at,
                )))
            }
            Err(sorted_index) => {
                if let Some(predecessor) = sorted_index
                    .checked_sub(1)
                    .and_then(|index| self.sorted_logical_chain.get(index))
                {
                    if is_strict_descendant(&candidate, predecessor) {
                        let at = self
                            .logical_chain
                            .iter()
                            .position(|path| path == predecessor)
                            .expect("sorted and ordered logical chains have identical members");
                        let mut combined = self.logical_chain.clone();
                        combined.push(candidate);
                        return RouteAdmission::Terminal(ResolutionCause::InfiniteExpansion(
                            PathResolutionChain::split(&combined, at),
                        ));
                    }
                }
                if let Some(successor) = self.sorted_logical_chain.get(sorted_index) {
                    if is_strict_descendant(successor, &candidate)
                        && self.ancestor_expansion.is_none()
                    {
                        let at = self
                            .logical_chain
                            .iter()
                            .position(|path| path == successor)
                            .expect("sorted and ordered logical chains have identical members");
                        let mut combined = self.logical_chain.clone();
                        combined.push(candidate.dupe());
                        self.ancestor_expansion = Some(PathResolutionChain::split(&combined, at));
                    }
                }
                if admit {
                    self.route_bytes = self
                        .route_bytes
                        .saturating_add(work::path_bytes(&candidate));
                    self.sorted_logical_chain
                        .insert(sorted_index, candidate.dupe());
                    self.logical_chain.push(candidate);
                }
                RouteAdmission::Continue
            }
        }
    }
}

#[derive(Debug)]
enum ResolutionCause {
    Observation {
        demand: PathObservationDemand,
        error: PathObservationError,
    },
    InconsistentState {
        demand: PathObservationDemand,
        before: Option<PathLstat>,
        after: Option<PathLstat>,
    },
    Cycle(PathResolutionChain),
    InfiniteExpansion(PathResolutionChain),
    AnchorEscape,
}

impl ResolutionCause {
    fn with_outer_context(
        self,
        namespace: PathObservationNamespace,
        requested_path: NormalizedAbsolutePath,
    ) -> PathResolutionError {
        match self {
            Self::AnchorEscape => unreachable!("unanchored resolution has no anchor boundary"),
            Self::Observation { demand, error } => PathResolutionError::Observation {
                namespace,
                requested_path,
                demand,
                error,
            },
            Self::InconsistentState {
                demand,
                before,
                after,
            } => PathResolutionError::InconsistentState {
                namespace,
                requested_path,
                demand,
                before,
                after,
            },
            Self::Cycle(chain) => PathResolutionError::Cycle {
                namespace,
                requested_path,
                chain,
            },
            Self::InfiniteExpansion(chain) => PathResolutionError::InfiniteExpansion {
                namespace,
                requested_path,
                chain,
            },
        }
    }
}

enum RouteAdmission {
    Continue,
    Terminal(ResolutionCause),
}

#[derive(Debug)]
enum MachineStep {
    PushParent(NormalizedAbsolutePath),
    Observe(PathObservationDemand),
    Complete(Result<ResolvedPath, ResolutionCause>),
}

/// The parent data needed by its caller. A traversal witness only completes a parent frame.
struct ParentCompletion<'a> {
    content_origin: &'a ResolvedPathContentOrigin,
    real_path: &'a NormalizedAbsolutePath,
    route: &'a [NormalizedAbsolutePath],
    symlinks: &'a [ResolvedSymlink],
    is_directory: bool,
}

/// The pure state machine. Only the async adapter below performs DICE awaits.
struct ResolutionMachine {
    namespace: PathObservationNamespace,
    anchor: Option<MaterializationPathAnchor>,
    frames: Vec<ResolverFrame>,
    host_directory_traversal: bool,
}

impl ResolutionMachine {
    fn new(namespace: PathObservationNamespace, requested_path: NormalizedAbsolutePath) -> Self {
        Self {
            namespace,
            anchor: None,
            frames: vec![ResolverFrame::new(
                requested_path,
                ResolvedPathContentOrigin {
                    namespace,
                    anchor: None,
                },
            )],
            host_directory_traversal: false,
        }
    }

    fn set_anchor(&mut self, anchor: Option<MaterializationPathAnchor>) {
        self.frames[0].content_origin.anchor = anchor.dupe();
        self.anchor = anchor;
    }

    fn demand(
        &self,
        path: NormalizedAbsolutePath,
        operation: PathObservationOperation,
    ) -> MachineStep {
        let namespace = self
            .frames
            .last()
            .expect("active resolver frame")
            .content_origin
            .namespace;
        let operation = if self.host_directory_traversal
            && self.frames.len() > 1
            && namespace == PathObservationNamespace::Host
            && operation == PathObservationOperation::Lstat
        {
            PathObservationOperation::DirectoryTraversal
        } else {
            operation
        };
        MachineStep::Observe(PathObservationDemand::new(namespace, path, operation))
    }

    fn transition(&mut self) -> MachineStep {
        loop {
            if let Some(step) = self.transition_one() {
                return step;
            }
        }
    }
    fn transition_one(&mut self) -> Option<MachineStep> {
        let frame = self
            .frames
            .last_mut()
            .expect("resolution machine always has an active frame");
        match &mut frame.phase {
            ResolverPhase::Begin => {
                let at_anchor = frame
                    .content_origin
                    .anchor
                    .as_ref()
                    .is_some_and(|anchor| anchor.root() == &frame.current_path);
                if !at_anchor {
                    if let Some((parent, basename)) = parent_and_basename(&frame.current_path) {
                        frame.phase = ResolverPhase::AwaitParent { basename };
                        return Some(MachineStep::PushParent(parent));
                    }
                }
                match frame.admit(frame.current_path.dupe()) {
                    RouteAdmission::Continue => {
                        let root = frame.current_path.dupe();
                        frame.phase = ResolverPhase::AwaitLstat {
                            real_path: root.dupe(),
                        };
                        return Some(self.demand(root, PathObservationOperation::Lstat));
                    }
                    RouteAdmission::Terminal(cause) => {
                        return Some(MachineStep::Complete(Err(cause)));
                    }
                }
            }
            ResolverPhase::ReplayParentRoute {
                entries,
                next,
                real_child,
            } => {
                if *next == entries.len() {
                    let real_path = real_child.dupe();
                    frame.phase = ResolverPhase::AwaitLstat {
                        real_path: real_path.dupe(),
                    };
                    return Some(self.demand(real_path, PathObservationOperation::Lstat));
                }
                let candidate = entries[*next].dupe();
                *next += 1;
                if let RouteAdmission::Terminal(cause) = frame.admit(candidate) {
                    return Some(MachineStep::Complete(Err(cause)));
                }
            }
            ResolverPhase::AwaitParent { .. }
            | ResolverPhase::AwaitLstat { .. }
            | ResolverPhase::AwaitReadLink { .. } => {
                unreachable!("transition requires a pending parent or observation result")
            }
        }
        None
    }

    fn push_parent(&mut self, parent: NormalizedAbsolutePath) {
        let origin = self
            .frames
            .last()
            .expect("parent caller")
            .content_origin
            .dupe();
        self.frames.push(ResolverFrame::new(parent, origin));
    }

    fn finish_frame(
        &mut self,
        result: Result<ResolvedPath, ResolutionCause>,
    ) -> Option<MachineStep> {
        self.frames
            .pop()
            .expect("frame completion requires a frame");
        let Some(caller) = self.frames.last_mut() else {
            return Some(MachineStep::Complete(result));
        };
        match result {
            Err(cause) => Some(MachineStep::Complete(Err(cause))),
            Ok(parent) => Self::resume_after_parent(
                self.namespace,
                caller,
                ParentCompletion {
                    content_origin: parent.content_origin(),
                    real_path: parent.real_path(),
                    route: parent.route(),
                    symlinks: parent.symlinks(),
                    is_directory: matches!(
                        parent.state(),
                        ResolvedPathState::Present(lstat) if lstat.kind() == PathNodeKind::Directory
                    ),
                },
            ),
        }
    }

    fn finish_traversed_parent(
        &mut self,
        real_path: NormalizedAbsolutePath,
    ) -> Option<MachineStep> {
        let parent = self.frames.pop().expect("completed traversal frame");
        let caller = self.frames.last_mut().expect("traversal requires a caller");
        Self::resume_after_parent(
            self.namespace,
            caller,
            ParentCompletion {
                content_origin: &parent.content_origin,
                real_path: &real_path,
                route: &parent.logical_chain,
                symlinks: &parent.symlinks,
                is_directory: true,
            },
        )
    }

    fn resume_after_parent(
        namespace: PathObservationNamespace,
        caller: &mut ResolverFrame,
        parent: ParentCompletion<'_>,
    ) -> Option<MachineStep> {
        let ResolverPhase::AwaitParent { basename } = &caller.phase else {
            unreachable!("only a suspended caller receives parent completion")
        };
        caller.content_origin = parent.content_origin.dupe();
        caller.symlink_bytes = caller
            .symlink_bytes
            .saturating_add(work::symlink_bytes(parent.symlinks));
        caller.symlinks.extend(parent.symlinks.iter().cloned());
        let real_child = join_normalized(parent.real_path, basename.as_ref());
        if !parent.is_directory {
            return Some(MachineStep::Complete(Ok(caller.completion(
                namespace,
                real_child,
                ResolvedPathState::Missing,
            ))));
        }
        let entries: Vec<_> = parent
            .route
            .iter()
            .map(|path| join_normalized(path, basename.as_ref()))
            .collect();
        caller.projection_bytes = entries
            .iter()
            .map(work::path_bytes)
            .fold(0, usize::saturating_add);
        caller.phase = ResolverPhase::ReplayParentRoute {
            entries,
            next: 0,
            real_child,
        };
        None
    }

    fn observe_lstat(
        frame: &mut ResolverFrame,
        namespace: PathObservationNamespace,
        demand: PathObservationDemand,
        real_path: NormalizedAbsolutePath,
        result: PathOperationResult<PathLstat>,
    ) -> Option<MachineStep> {
        match result {
            PathOperationResult::Present(lstat)
                if frame
                    .content_origin
                    .anchor
                    .as_ref()
                    .is_some_and(|anchor| anchor.root() == &real_path)
                    && lstat.kind() != PathNodeKind::Directory =>
            {
                Some(MachineStep::Complete(Err(ResolutionCause::Observation {
                    demand,
                    error: PathObservationError::WrongKind {
                        expected: PathNodeKind::Directory,
                        actual: lstat.kind(),
                    },
                })))
            }
            PathOperationResult::Present(lstat) if lstat.kind() == PathNodeKind::Symlink => {
                frame.phase = ResolverPhase::AwaitReadLink {
                    physical_link: real_path.dupe(),
                    lstat,
                };
                Some(MachineStep::Observe(PathObservationDemand::new(
                    frame.content_origin.namespace,
                    real_path,
                    PathObservationOperation::ReadLink,
                )))
            }
            PathOperationResult::Present(lstat) => Some(MachineStep::Complete(Ok(
                frame.completion(namespace, real_path, ResolvedPathState::Present(lstat))
            ))),
            PathOperationResult::Missing => Some(MachineStep::Complete(Ok(frame.completion(
                namespace,
                real_path,
                ResolvedPathState::Missing,
            )))),
            PathOperationResult::Error(error) => {
                Some(MachineStep::Complete(Err(ResolutionCause::Observation {
                    demand,
                    error,
                })))
            }
        }
    }

    fn observe(
        &mut self,
        demand: PathObservationDemand,
        result: Arc<PathObservationResult>,
    ) -> Option<MachineStep> {
        let namespace = self.namespace;
        let frame = self
            .frames
            .last_mut()
            .expect("observation requires an active frame");
        let content_namespace = frame.content_origin.namespace;
        let anchor = frame.content_origin.anchor.as_ref();
        match (frame.phase.clone(), result.as_ref()) {
            (ResolverPhase::AwaitLstat { real_path }, PathObservationResult::Lstat(result)) => {
                Self::observe_lstat(frame, namespace, demand, real_path, result.dupe())
            }
            (
                ResolverPhase::AwaitLstat { real_path },
                PathObservationResult::DirectoryTraversal(result),
            ) => {
                let exact = match result {
                    PathOperationResult::Present(DirectoryTraversalObservation::Directory(_)) => {
                        return self.finish_traversed_parent(real_path);
                    }
                    PathOperationResult::Present(DirectoryTraversalObservation::ExactLstat(
                        lstat,
                    )) => PathOperationResult::Present(*lstat),
                    PathOperationResult::Missing => PathOperationResult::Missing,
                    PathOperationResult::Error(error) => PathOperationResult::Error(error.dupe()),
                };
                Self::observe_lstat(frame, namespace, demand, real_path, exact)
            }
            (
                ResolverPhase::AwaitReadLink {
                    physical_link,
                    lstat,
                },
                PathObservationResult::ReadLink(result),
            ) => match result {
                PathOperationResult::Present(target) => {
                    let target_path = if let Some(anchor) = anchor {
                        match anchor.link_target(&physical_link, target.as_path()) {
                            Ok((path, next_anchor)) => {
                                frame.content_origin = ResolvedPathContentOrigin {
                                    namespace: next_anchor.namespace(),
                                    anchor: Some(next_anchor),
                                };
                                path
                            }
                            Err(_) => {
                                return Some(MachineStep::Complete(Err(
                                    ResolutionCause::AnchorEscape,
                                )));
                            }
                        }
                    } else {
                        normalize_link_target(&physical_link, target.as_path())
                    };
                    frame.symlink_bytes = frame
                        .symlink_bytes
                        .saturating_add(work::path_bytes(&physical_link))
                        .saturating_add(target.capacity())
                        .saturating_add(64);
                    frame.symlinks.push(ResolvedSymlink {
                        namespace: content_namespace,
                        path: physical_link,
                        target: target.dupe(),
                    });
                    match frame.check_only(target_path.dupe()) {
                        RouteAdmission::Terminal(cause) => Some(MachineStep::Complete(Err(cause))),
                        RouteAdmission::Continue => {
                            frame.current_path = target_path;
                            frame.phase = ResolverPhase::Begin;
                            None
                        }
                    }
                }
                PathOperationResult::Missing => Some(MachineStep::Complete(Err(
                    ResolutionCause::InconsistentState {
                        demand,
                        before: Some(lstat),
                        after: None,
                    },
                ))),
                PathOperationResult::Error(error) => {
                    Some(MachineStep::Complete(Err(ResolutionCause::Observation {
                        demand,
                        error: error.dupe(),
                    })))
                }
            },
            _ => unreachable!("observation operation must match the pending machine phase"),
        }
    }
}

fn is_strict_descendant(path: &NormalizedAbsolutePath, ancestor: &NormalizedAbsolutePath) -> bool {
    path != ancestor && path.as_path().starts_with(ancestor.as_path())
}

fn parent_and_basename(
    path: &NormalizedAbsolutePath,
) -> Option<(NormalizedAbsolutePath, Arc<OsStr>)> {
    let parent = path.as_path().parent()?;
    let basename = path.as_path().file_name()?;
    Some((
        NormalizedAbsolutePath::new(parent.to_path_buf())
            .expect("parent of an absolute path is absolute"),
        Arc::from(basename),
    ))
}

fn filesystem_root(path: &Path) -> PathBuf {
    let mut root = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => root.push(prefix.as_os_str()),
            Component::RootDir => {
                root.push(component.as_os_str());
                break;
            }
            Component::CurDir | Component::ParentDir | Component::Normal(_) => break,
        }
    }
    root
}

fn join_normalized(parent: &NormalizedAbsolutePath, basename: &OsStr) -> NormalizedAbsolutePath {
    let parent = parent.as_path();
    #[cfg(unix)]
    let child = {
        // A resolver basename is one normal component. Size the path before
        // copying its parent so the compact owner can keep that allocation.
        let parent = parent.as_os_str();
        let separator = usize::from(!parent.as_encoded_bytes().ends_with(b"/"));
        let mut child = PathBuf::with_capacity(parent.len() + separator + basename.len());
        child.push(parent);
        child.push(basename);
        child
    };
    #[cfg(not(unix))]
    let child = parent.join(basename);
    NormalizedAbsolutePath::new(child)
        .expect("an absolute parent joined with a basename is absolute")
}

fn normalize_link_target(
    physical_link: &NormalizedAbsolutePath,
    target: &Path,
) -> NormalizedAbsolutePath {
    let path = if target.is_absolute() {
        target.to_path_buf()
    } else {
        physical_link
            .as_path()
            .parent()
            .map(|parent| parent.join(target))
            .unwrap_or_else(|| filesystem_root(physical_link.as_path()).join(target))
    };
    NormalizedAbsolutePath::new(path)
        .expect("a link target resolved from an absolute base is absolute")
}

#[cfg(test)]
#[track_caller]
fn dice_invariant<T, E: fmt::Debug>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|error| panic!("path-resolution DICE invariant failed: {error:?}"))
}

async fn drive_resolution(
    ctx: &mut DiceComputations<'_>,
    namespace: PathObservationNamespace,
    logical_path: NormalizedAbsolutePath,
    anchor: Option<MaterializationPathAnchor>,
    mut captured: Option<&mut Vec<(PathObservationDemand, Arc<PathObservationResult>)>>,
) -> CancellableResult<Result<PathResult<ResolvedPath, ResolutionCause>, PathObservationEpochError>>
{
    let mut machine = ResolutionMachine::new(namespace, logical_path.dupe());
    machine.host_directory_traversal = namespace == PathObservationNamespace::Host
        && anchor.is_none()
        && ctx
            .global_data()
            .get::<DirectoryTraversalCapability>()
            .is_ok()
        && ctx
            .compute_cancellable(&PathObservationInputModeProjectionKey)
            .await?
            == PathObservationInputMode::PerDemand;
    machine.set_anchor(anchor);
    let mut next = None;
    loop {
        let step = next.take().unwrap_or_else(|| machine.transition());
        match step {
            MachineStep::PushParent(parent) => machine.push_parent(parent),
            MachineStep::Observe(demand) => {
                let observed = ctx
                    .compute_cancellable(&PathObservationKey::new(demand.dupe()))
                    .await?;
                match observed {
                    PathOutcome::Need(need) => return Ok(Ok(PathOutcome::Need(need))),
                    PathOutcome::Complete(result) => {
                        if demand.operation() != result.operation() {
                            return Ok(Err(PathObservationEpochError::OperationMismatch {
                                demand,
                                result_operation: result.operation(),
                            }));
                        }
                        if let Some(captured) = captured.as_mut() {
                            captured.push((demand.dupe(), result.dupe()));
                        }
                        next = machine.observe(demand, result);
                    }
                }
            }
            MachineStep::Complete(result) => {
                if let Some(step) = machine.finish_frame(result) {
                    if machine.frames.is_empty() {
                        let MachineStep::Complete(result) = step else {
                            unreachable!("root-frame completion is terminal")
                        };
                        return Ok(Ok(PathOutcome::Complete(result.map(|mut resolved| {
                            resolved.anchor = machine.anchor.dupe();
                            resolved
                        }))));
                    }
                    next = Some(step);
                }
            }
        }
    }
}

fn assemble_observed_resolution(
    result: Result<ResolvedPath, PathResolutionError>,
    captured: Vec<(PathObservationDemand, Arc<PathObservationResult>)>,
) -> Result<ObservedResolvedPath, ObservedPathFrontierError> {
    let observations = PathObservationEpoch::from_shared(captured)?;
    Ok(ObservedResolvedPath {
        result,
        observations,
    })
}

impl Key for ResolvedPathKey {
    type Value = PathResult<ResolvedPath, PathResolutionError>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        Ok(
            drive_resolution(ctx, self.namespace, self.logical_path.dupe(), None, None)
                .await?
                .expect("PathObservationKey result operation matches its demand")
                .map(|result| {
                    result.map_err(|cause| {
                        cause.with_outer_context(self.namespace, self.logical_path.dupe())
                    })
                }),
        )
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

/// Semantic file contents after operational path resolution.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub enum PathFileBytes {
    Present(Arc<[u8]>),
    Missing,
}

impl Key for ResolvedPathObservationKey {
    type Value = PathOutcome<Result<ObservedResolvedPath, ObservedPathFrontierError>>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let mut captured = Vec::new();
        Ok(
            match drive_resolution(
                ctx,
                self.namespace,
                self.logical_path.dupe(),
                None,
                Some(&mut captured),
            )
            .await?
            {
                Err(error) => PathOutcome::Complete(Err(error.into())),
                Ok(PathOutcome::Need(need)) => PathOutcome::Need(need),
                Ok(PathOutcome::Complete(result)) => {
                    let result = result.map_err(|cause| {
                        cause.with_outer_context(self.namespace, self.logical_path.dupe())
                    });
                    PathOutcome::Complete(assemble_observed_resolution(result, captured))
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
/// A file-content projection failure containing only semantic identity.
/// Shared by byte and digest reads.
#[derive(Debug, Clone, Allocative, Dupe)]
pub enum PathFileBytesError {
    Observation {
        logical_path: NormalizedAbsolutePath,
        operation: PathObservationOperation,
        error: PathObservationError,
    },
    InconsistentState {
        logical_path: NormalizedAbsolutePath,
        operation: PathObservationOperation,
        before: Option<PathLstat>,
        after: Option<PathLstat>,
    },
    WrongKind {
        logical_path: NormalizedAbsolutePath,
        expected: PathNodeKind,
        actual: PathNodeKind,
    },
    Cycle {
        logical_path: NormalizedAbsolutePath,
    },
    InfiniteExpansion {
        logical_path: NormalizedAbsolutePath,
    },
}

impl PathFileBytesError {
    pub fn logical_path(&self) -> &NormalizedAbsolutePath {
        match self {
            Self::Observation { logical_path, .. }
            | Self::InconsistentState { logical_path, .. }
            | Self::WrongKind { logical_path, .. }
            | Self::Cycle { logical_path }
            | Self::InfiniteExpansion { logical_path } => logical_path,
        }
    }

    pub fn semantic_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Observation {
                    logical_path: left_path,
                    operation: left_operation,
                    error: left_error,
                },
                Self::Observation {
                    logical_path: right_path,
                    operation: right_operation,
                    error: right_error,
                },
            ) => {
                left_path == right_path
                    && left_operation == right_operation
                    && left_error == right_error
            }
            (
                Self::InconsistentState {
                    logical_path: left_path,
                    operation: left_operation,
                    before: left_before,
                    after: left_after,
                },
                Self::InconsistentState {
                    logical_path: right_path,
                    operation: right_operation,
                    before: right_before,
                    after: right_after,
                },
            ) => {
                left_path == right_path
                    && left_operation == right_operation
                    && left_before == right_before
                    && left_after == right_after
            }
            (
                Self::WrongKind {
                    logical_path: left_path,
                    expected: left_expected,
                    actual: left_actual,
                },
                Self::WrongKind {
                    logical_path: right_path,
                    expected: right_expected,
                    actual: right_actual,
                },
            ) => {
                left_path == right_path
                    && left_expected == right_expected
                    && left_actual == right_actual
            }
            (
                Self::Cycle {
                    logical_path: left_path,
                },
                Self::Cycle {
                    logical_path: right_path,
                },
            )
            | (
                Self::InfiniteExpansion {
                    logical_path: left_path,
                },
                Self::InfiniteExpansion {
                    logical_path: right_path,
                },
            ) => left_path == right_path,
            (
                Self::Observation { .. }
                | Self::InconsistentState { .. }
                | Self::WrongKind { .. }
                | Self::Cycle { .. }
                | Self::InfiniteExpansion { .. },
                _,
            ) => false,
        }
    }

    pub(crate) fn from_resolution(
        logical_path: NormalizedAbsolutePath,
        error: PathResolutionError,
    ) -> Self {
        match error {
            PathResolutionError::Observation { demand, error, .. } => Self::Observation {
                logical_path,
                operation: demand.operation(),
                error,
            },
            PathResolutionError::InconsistentState {
                demand,
                before,
                after,
                ..
            } => Self::InconsistentState {
                logical_path,
                operation: demand.operation(),
                before,
                after,
            },
            PathResolutionError::Cycle { .. } => Self::Cycle { logical_path },
            PathResolutionError::InfiniteExpansion { .. } => {
                Self::InfiniteExpansion { logical_path }
            }
        }
    }
}

impl PartialEq for PathFileBytesError {
    fn eq(&self, other: &Self) -> bool {
        self.semantic_eq(other)
    }
}

impl Eq for PathFileBytesError {}

/// Resolves and reads one exact logical regular file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct PathFileBytesKey {
    namespace: PathObservationNamespace,
    logical_path: NormalizedAbsolutePath,
}

impl PathFileBytesKey {
    pub fn new(namespace: PathObservationNamespace, logical_path: NormalizedAbsolutePath) -> Self {
        Self {
            namespace,
            logical_path,
        }
    }

    pub const fn namespace(&self) -> PathObservationNamespace {
        self.namespace
    }

    pub fn logical_path(&self) -> &NormalizedAbsolutePath {
        &self.logical_path
    }
}

impl fmt::Display for PathFileBytesKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "path-file-bytes:{:?}:{:?}",
            self.namespace,
            self.logical_path.as_path()
        )
    }
}

impl Key for PathFileBytesKey {
    type Value = PathResult<PathFileBytes, PathFileBytesError>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        let resolved = ctx
            .compute_cancellable(&ResolvedPathKey::new(
                self.namespace,
                self.logical_path.dupe(),
            ))
            .await?;
        let resolved = match resolved {
            PathOutcome::Need(need) => return Ok(PathOutcome::Need(need)),
            PathOutcome::Complete(Err(error)) => {
                return Ok(PathOutcome::Complete(Err(
                    PathFileBytesError::from_resolution(self.logical_path.dupe(), error),
                )));
            }
            PathOutcome::Complete(Ok(resolved)) => resolved,
        };
        let lstat = match resolved.state() {
            ResolvedPathState::Missing => {
                return Ok(PathOutcome::Complete(Ok(PathFileBytes::Missing)));
            }
            ResolvedPathState::Present(lstat) if lstat.kind() == PathNodeKind::RegularFile => lstat,
            ResolvedPathState::Present(lstat) => {
                return Ok(PathOutcome::Complete(Err(PathFileBytesError::WrongKind {
                    logical_path: self.logical_path.dupe(),
                    expected: PathNodeKind::RegularFile,
                    actual: lstat.kind(),
                })));
            }
        };

        let demand = PathObservationDemand::new(
            resolved.content_origin().namespace(),
            resolved.real_path().dupe(),
            PathObservationOperation::FileBytes,
        );
        let observed = ctx
            .compute_cancellable(&PathObservationKey::new(demand.dupe()))
            .await?;
        Ok(match observed {
            PathOutcome::Need(need) => PathOutcome::Need(need),
            PathOutcome::Complete(result) => match result.as_ref() {
                PathObservationResult::FileBytes(PathOperationResult::Present(bytes)) => {
                    PathOutcome::Complete(Ok(PathFileBytes::Present(bytes.dupe())))
                }
                PathObservationResult::FileBytes(PathOperationResult::Missing) => {
                    PathOutcome::Complete(Err(PathFileBytesError::InconsistentState {
                        logical_path: self.logical_path.dupe(),
                        operation: demand.operation(),
                        before: Some(lstat),
                        after: None,
                    }))
                }
                PathObservationResult::FileBytes(PathOperationResult::Error(error)) => {
                    PathOutcome::Complete(Err(PathFileBytesError::Observation {
                        logical_path: self.logical_path.dupe(),
                        operation: demand.operation(),
                        error: error.dupe(),
                    }))
                }
                PathObservationResult::InputImage(_)
                | PathObservationResult::Lstat(_)
                | PathObservationResult::ReadLink(_)
                | PathObservationResult::DirectoryEntries(_)
                | PathObservationResult::WindowsLongPath(_)
                | PathObservationResult::FileDigest(_)
                | PathObservationResult::DirectoryTraversal(_)
                | PathObservationResult::WindowsOptionPathLongName(_) => {
                    unreachable!("FileBytes demand must return a FileBytes observation")
                }
            },
        })
    }

    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        x.complete_eq(y)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_complete()
    }
}

/// Semantic direct entries after operational path resolution.
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub enum PathDirectoryListing {
    Present(PathDirectoryEntries),
    Missing,
}

/// A directory-listing projection failure containing only semantic identity.
#[derive(Debug, Clone, Allocative, Dupe)]
pub enum PathDirectoryListingError {
    Observation {
        logical_path: NormalizedAbsolutePath,
        operation: PathObservationOperation,
        error: PathObservationError,
    },
    InconsistentState {
        logical_path: NormalizedAbsolutePath,
        operation: PathObservationOperation,
        before: Option<PathLstat>,
        after: Option<PathLstat>,
    },
    WrongKind {
        logical_path: NormalizedAbsolutePath,
        expected: PathNodeKind,
        actual: PathNodeKind,
    },
    Cycle {
        logical_path: NormalizedAbsolutePath,
    },
    InfiniteExpansion {
        logical_path: NormalizedAbsolutePath,
    },
    EscapesAnchor {
        logical_path: NormalizedAbsolutePath,
        anchor: MaterializationPathAnchor,
    },
}

impl PathDirectoryListingError {
    pub fn logical_path(&self) -> &NormalizedAbsolutePath {
        match self {
            Self::Observation { logical_path, .. }
            | Self::InconsistentState { logical_path, .. }
            | Self::WrongKind { logical_path, .. }
            | Self::Cycle { logical_path }
            | Self::InfiniteExpansion { logical_path }
            | Self::EscapesAnchor { logical_path, .. } => logical_path,
        }
    }

    pub fn semantic_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Observation {
                    logical_path: left_path,
                    operation: left_operation,
                    error: left_error,
                },
                Self::Observation {
                    logical_path: right_path,
                    operation: right_operation,
                    error: right_error,
                },
            ) => {
                left_path == right_path
                    && left_operation == right_operation
                    && left_error == right_error
            }
            (
                Self::InconsistentState {
                    logical_path: left_path,
                    operation: left_operation,
                    before: left_before,
                    after: left_after,
                },
                Self::InconsistentState {
                    logical_path: right_path,
                    operation: right_operation,
                    before: right_before,
                    after: right_after,
                },
            ) => {
                left_path == right_path
                    && left_operation == right_operation
                    && left_before == right_before
                    && left_after == right_after
            }
            (
                Self::WrongKind {
                    logical_path: left_path,
                    expected: left_expected,
                    actual: left_actual,
                },
                Self::WrongKind {
                    logical_path: right_path,
                    expected: right_expected,
                    actual: right_actual,
                },
            ) => {
                left_path == right_path
                    && left_expected == right_expected
                    && left_actual == right_actual
            }
            (
                Self::Cycle {
                    logical_path: left_path,
                },
                Self::Cycle {
                    logical_path: right_path,
                },
            )
            | (
                Self::InfiniteExpansion {
                    logical_path: left_path,
                },
                Self::InfiniteExpansion {
                    logical_path: right_path,
                },
            ) => left_path == right_path,
            (
                Self::EscapesAnchor {
                    logical_path: left_path,
                    anchor: left_anchor,
                },
                Self::EscapesAnchor {
                    logical_path: right_path,
                    anchor: right_anchor,
                },
            ) => left_path == right_path && left_anchor == right_anchor,
            (
                Self::Observation { .. }
                | Self::InconsistentState { .. }
                | Self::WrongKind { .. }
                | Self::Cycle { .. }
                | Self::InfiniteExpansion { .. }
                | Self::EscapesAnchor { .. },
                _,
            ) => false,
        }
    }

    fn from_resolution(logical_path: NormalizedAbsolutePath, error: PathResolutionError) -> Self {
        match error {
            PathResolutionError::Observation { demand, error, .. } => Self::Observation {
                logical_path,
                operation: demand.operation(),
                error,
            },
            PathResolutionError::InconsistentState {
                demand,
                before,
                after,
                ..
            } => Self::InconsistentState {
                logical_path,
                operation: demand.operation(),
                before,
                after,
            },
            PathResolutionError::Cycle { .. } => Self::Cycle { logical_path },
            PathResolutionError::InfiniteExpansion { .. } => {
                Self::InfiniteExpansion { logical_path }
            }
        }
    }
}

impl PartialEq for PathDirectoryListingError {
    fn eq(&self, other: &Self) -> bool {
        self.semantic_eq(other)
    }
}

impl Eq for PathDirectoryListingError {}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
pub struct ObservedPathDirectoryListing {
    result: Result<PathDirectoryListing, PathDirectoryListingError>,
    observations: PathObservationEpoch,
}

impl ObservedPathDirectoryListing {
    pub fn result(&self) -> &Result<PathDirectoryListing, PathDirectoryListingError> {
        &self.result
    }

    pub fn observations(&self) -> &PathObservationEpoch {
        &self.observations
    }
}

/// Resolves and lists one exact logical directory.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct PathDirectoryListingKey {
    namespace: PathObservationNamespace,
    logical_path: NormalizedAbsolutePath,
    anchor: Option<MaterializationPathAnchor>,
}

impl PathDirectoryListingKey {
    pub fn new(namespace: PathObservationNamespace, logical_path: NormalizedAbsolutePath) -> Self {
        Self {
            namespace,
            logical_path,
            anchor: None,
        }
    }

    pub fn new_anchored(
        anchor: MaterializationPathAnchor,
        logical_path: impl AsRef<Path>,
    ) -> Result<Self, MaterializationPathAnchorError> {
        let checked = AnchoredResolvedPathKey::new(anchor, logical_path)?;
        Ok(Self {
            namespace: checked.anchor().namespace(),
            logical_path: checked.logical_path().dupe(),
            anchor: Some(checked.anchor().dupe()),
        })
    }

    pub const fn namespace(&self) -> PathObservationNamespace {
        self.namespace
    }

    pub fn logical_path(&self) -> &NormalizedAbsolutePath {
        &self.logical_path
    }
}

impl fmt::Display for PathDirectoryListingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "path-directory-listing:{:?}:{:?}",
            self.namespace,
            self.logical_path.as_path()
        )
    }
}

#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative, Dupe)]
pub struct PathDirectoryListingObservationKey(PathDirectoryListingKey);

impl PathDirectoryListingObservationKey {
    pub fn new(namespace: PathObservationNamespace, logical_path: NormalizedAbsolutePath) -> Self {
        Self(PathDirectoryListingKey::new(namespace, logical_path))
    }

    pub fn new_anchored(
        anchor: MaterializationPathAnchor,
        logical_path: impl AsRef<Path>,
    ) -> Result<Self, MaterializationPathAnchorError> {
        PathDirectoryListingKey::new_anchored(anchor, logical_path).map(Self)
    }
}

impl fmt::Display for PathDirectoryListingObservationKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "observed-{}", self.0)
    }
}

type ObservedDirectoryListingOutcome =
    PathOutcome<Result<ObservedPathDirectoryListing, ObservedPathFrontierError>>;

fn complete_directory_listing(
    result: Result<PathDirectoryListing, PathDirectoryListingError>,
    observations: PathObservationEpoch,
) -> ObservedDirectoryListingOutcome {
    PathOutcome::Complete(Ok(ObservedPathDirectoryListing {
        result,
        observations,
    }))
}

async fn compute_directory_listing(
    ctx: &mut DiceComputations<'_>,
    namespace: PathObservationNamespace,
    logical_path: &NormalizedAbsolutePath,
    anchor: Option<&MaterializationPathAnchor>,
    observed_mode: bool,
) -> CancellableResult<ObservedDirectoryListingOutcome> {
    let (resolved, mut observations) = if let Some(anchor) = anchor {
        let key = AnchoredResolvedPathObservationKey::new(anchor.dupe(), logical_path.as_path())
            .expect("anchored directory-listing constructor validates membership");
        match ctx.compute_cancellable(&key).await? {
            PathOutcome::Need(need) => {
                return Ok(PathOutcome::Need(if observed_mode {
                    key.prepare_directory_listing(need)
                } else {
                    need
                }));
            }
            PathOutcome::Complete(Err(error)) => return Ok(PathOutcome::Complete(Err(error))),
            PathOutcome::Complete(Ok(observed)) => (
                observed.result().clone().map_err(|error| match error {
                    AnchoredPathResolutionError::Resolution(error) => {
                        PathDirectoryListingError::from_resolution(logical_path.dupe(), error)
                    }
                    AnchoredPathResolutionError::WorkingStorageRefused => {
                        unreachable!("guarded sync allocation error cannot come from DICE")
                    }
                    AnchoredPathResolutionError::EscapesAnchor { anchor, .. } => {
                        PathDirectoryListingError::EscapesAnchor {
                            logical_path: logical_path.dupe(),
                            anchor,
                        }
                    }
                }),
                if observed_mode {
                    observed.observations().dupe()
                } else {
                    PathObservationEpoch::empty()
                },
            ),
        }
    } else if observed_mode {
        match ctx
            .compute_cancellable(&ResolvedPathObservationKey::new(
                namespace,
                logical_path.dupe(),
            ))
            .await?
        {
            PathOutcome::Need(need) => return Ok(PathOutcome::Need(need)),
            PathOutcome::Complete(Err(error)) => return Ok(PathOutcome::Complete(Err(error))),
            PathOutcome::Complete(Ok(observed)) => (
                observed.result.map_err(|error| {
                    PathDirectoryListingError::from_resolution(logical_path.dupe(), error)
                }),
                observed.observations,
            ),
        }
    } else {
        match ctx
            .compute_cancellable(&ResolvedPathKey::new(namespace, logical_path.dupe()))
            .await?
        {
            PathOutcome::Need(need) => return Ok(PathOutcome::Need(need)),
            PathOutcome::Complete(result) => (
                result.map_err(|error| {
                    PathDirectoryListingError::from_resolution(logical_path.dupe(), error)
                }),
                PathObservationEpoch::empty(),
            ),
        }
    };
    let resolved = match resolved {
        Err(error) => {
            return Ok(complete_directory_listing(Err(error), observations));
        }
        Ok(resolved) => resolved,
    };
    let lstat = match resolved.state() {
        ResolvedPathState::Missing => {
            return Ok(complete_directory_listing(
                Ok(PathDirectoryListing::Missing),
                observations,
            ));
        }
        ResolvedPathState::Present(lstat) if lstat.kind() == PathNodeKind::Directory => lstat,
        ResolvedPathState::Present(lstat) => {
            return Ok(complete_directory_listing(
                Err(PathDirectoryListingError::WrongKind {
                    logical_path: logical_path.dupe(),
                    expected: PathNodeKind::Directory,
                    actual: lstat.kind(),
                }),
                observations,
            ));
        }
    };
    let demand = PathObservationDemand::new(
        resolved.content_origin().namespace(),
        resolved.real_path().dupe(),
        PathObservationOperation::DirectoryEntries,
    );
    let result = match ctx
        .compute_cancellable(&PathObservationKey::new(demand.dupe()))
        .await?
    {
        PathOutcome::Need(need) => return Ok(PathOutcome::Need(need)),
        PathOutcome::Complete(result) => result,
    };
    if observed_mode {
        observations = match PathObservationEpoch::from_shared(
            observations
                .observations()
                .iter()
                .map(|(known, result)| (known.dupe(), result.dupe()))
                .chain(std::iter::once((demand.dupe(), result.dupe()))),
        ) {
            Ok(observations) => observations,
            Err(error) => return Ok(PathOutcome::Complete(Err(error.into()))),
        };
    }
    let result = match result.as_ref() {
        PathObservationResult::DirectoryEntries(PathOperationResult::Present(entries)) => {
            Ok(PathDirectoryListing::Present(entries.dupe()))
        }
        PathObservationResult::DirectoryEntries(PathOperationResult::Missing) => {
            Err(PathDirectoryListingError::InconsistentState {
                logical_path: logical_path.dupe(),
                operation: demand.operation(),
                before: Some(lstat),
                after: None,
            })
        }
        PathObservationResult::DirectoryEntries(PathOperationResult::Error(error)) => {
            Err(PathDirectoryListingError::Observation {
                logical_path: logical_path.dupe(),
                operation: demand.operation(),
                error: error.dupe(),
            })
        }
        PathObservationResult::InputImage(_)
        | PathObservationResult::Lstat(_)
        | PathObservationResult::ReadLink(_)
        | PathObservationResult::FileBytes(_)
        | PathObservationResult::WindowsLongPath(_)
        | PathObservationResult::FileDigest(_)
        | PathObservationResult::DirectoryTraversal(_)
        | PathObservationResult::WindowsOptionPathLongName(_) => {
            unreachable!("DirectoryEntries demand must return a DirectoryEntries observation")
        }
    };
    Ok(complete_directory_listing(result, observations))
}

impl Key for PathDirectoryListingKey {
    type Value = PathResult<PathDirectoryListing, PathDirectoryListingError>;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        Ok(
            match compute_directory_listing(
                ctx,
                self.namespace,
                &self.logical_path,
                self.anchor.as_ref(),
                false,
            )
            .await?
            {
                PathOutcome::Need(need) => PathOutcome::Need(need),
                PathOutcome::Complete(Ok(observed)) => PathOutcome::Complete(observed.result),
                PathOutcome::Complete(Err(error)) => {
                    panic!("legacy directory-listing frontier invariant failed: {error}")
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

impl Key for PathDirectoryListingObservationKey {
    type Value = ObservedDirectoryListingOutcome;

    async fn compute_cancellable(
        &self,
        ctx: &mut DiceComputations<'_>,
        _cancellations: &CancellationContext,
    ) -> CancellableResult<Self::Value> {
        compute_directory_listing(
            ctx,
            self.0.namespace,
            &self.0.logical_path,
            self.0.anchor.as_ref(),
            true,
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

#[cfg(test)]
mod tests {
    use std::fmt;
    use std::hash::Hash;
    use std::hash::Hasher;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    use allocative::Allocative;
    use async_trait::async_trait;
    use dice::ActivationData;
    use dice::ActivationTracker;
    use dice::DetectCycles;
    use dice::Dice;
    use dice::DiceComputations;
    use dice::DiceProjectionComputations;
    use dice::DiceTransaction;
    use dice::DynKey;
    use dice::InjectedKey;
    use dice::Key;
    use dice::ProjectionKey;
    use dice::UserComputationData;
    use dice_futures::cancellation::CancellationContext;
    use dupe::Dupe;

    use super::ObservedPathFrontierError;
    use super::ObservedResolvedPath;
    use super::PathDirectoryListing;
    use super::PathDirectoryListingError;
    use super::PathDirectoryListingKey;
    use super::PathDirectoryListingObservationKey;
    use super::PathFileBytes;
    use super::PathFileBytesError;
    use super::PathFileBytesKey;
    use super::PathResolutionChain;
    use super::PathResolutionError;
    use super::ResolvedPath;
    use super::ResolvedPathKey;
    use super::ResolvedPathObservationKey;
    use super::ResolvedPathState;
    use super::assemble_observed_resolution;
    use crate::DirectoryTraversalCapability;
    use crate::DirectoryTraversalObservation;
    use crate::DirectoryTraversalWitness;
    use crate::NeedPathObservations;
    use crate::NormalizedAbsolutePath;
    use crate::PathDirectoryEntries;
    use crate::PathDirectoryEntry;
    use crate::PathDirectoryEntryKind;
    use crate::PathDirectoryName;
    use crate::PathIoErrorKind;
    use crate::PathLstat;
    use crate::PathNodeKind;
    use crate::PathObservationDemand;
    use crate::PathObservationEpoch;
    use crate::PathObservationEpochError;
    use crate::PathObservationEpochKey;
    use crate::PathObservationError;
    use crate::PathObservationInstanceId;
    use crate::PathObservationNamespace;
    use crate::PathObservationOperation;
    use crate::PathObservationResult;
    use crate::PathOperationResult;
    use crate::PathOutcome;
    use crate::PathResult;
    use crate::inject_path_observation_inputs;

    type ScriptEntry = (PathObservationDemand, PathObservationResult);

    #[derive(Debug, Clone, PartialEq, Eq, Allocative, Dupe)]
    struct TestSelector {
        namespace: PathObservationNamespace,
        logical_path: NormalizedAbsolutePath,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
    struct TestSelectorKey;

    impl fmt::Display for TestSelectorKey {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("path-resolution-test-selector")
        }
    }

    impl InjectedKey for TestSelectorKey {
        type Value = TestSelector;

        fn equality(x: &Self::Value, y: &Self::Value) -> bool {
            x == y
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
    struct OperationalProjectionKey;

    impl fmt::Display for OperationalProjectionKey {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("path-resolution-operational-projection")
        }
    }

    #[async_trait]
    impl Key for OperationalProjectionKey {
        type Value = PathResult<ResolvedPath, PathResolutionError>;

        async fn compute(
            &self,
            ctx: &mut DiceComputations,
            _cancellations: &CancellationContext,
        ) -> Self::Value {
            let selector = super::dice_invariant(ctx.compute(&TestSelectorKey).await);
            super::dice_invariant(
                ctx.compute(&ResolvedPathKey::new(
                    selector.namespace,
                    selector.logical_path.dupe(),
                ))
                .await,
            )
        }

        fn equality(x: &Self::Value, y: &Self::Value) -> bool {
            ResolvedPathKey::equality(x, y)
        }

        fn validity(value: &Self::Value) -> bool {
            ResolvedPathKey::validity(value)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
    struct SemanticProjectionKey;

    impl fmt::Display for SemanticProjectionKey {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("path-resolution-semantic-projection")
        }
    }

    #[async_trait]
    impl Key for SemanticProjectionKey {
        type Value = PathResult<PathFileBytes, PathFileBytesError>;

        async fn compute(
            &self,
            ctx: &mut DiceComputations,
            _cancellations: &CancellationContext,
        ) -> Self::Value {
            let selector = super::dice_invariant(ctx.compute(&TestSelectorKey).await);
            super::dice_invariant(
                ctx.compute(&PathFileBytesKey::new(
                    selector.namespace,
                    selector.logical_path.dupe(),
                ))
                .await,
            )
        }

        fn equality(x: &Self::Value, y: &Self::Value) -> bool {
            PathFileBytesKey::equality(x, y)
        }

        fn validity(value: &Self::Value) -> bool {
            PathFileBytesKey::validity(value)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
    struct SemanticValueProjectionKey;

    impl fmt::Display for SemanticValueProjectionKey {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("path-resolution-semantic-value-projection")
        }
    }

    impl ProjectionKey for SemanticValueProjectionKey {
        type DeriveFromKey = SemanticProjectionKey;
        type Value = PathResult<PathFileBytes, PathFileBytesError>;

        fn compute(
            &self,
            derive_from: &<Self::DeriveFromKey as Key>::Value,
            _ctx: &DiceProjectionComputations,
        ) -> Self::Value {
            derive_from.dupe()
        }

        fn equality(x: &Self::Value, y: &Self::Value) -> bool {
            PathFileBytesKey::equality(x, y)
        }

        fn validity(value: &Self::Value) -> bool {
            PathFileBytesKey::validity(value)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Allocative, Dupe)]
    enum CounterKind {
        Operational,
        Semantic,
    }

    #[derive(Debug, Clone, Allocative, Dupe)]
    struct CounterKey {
        kind: CounterKind,
        #[allocative(skip)]
        counter: Arc<AtomicUsize>,
    }

    impl PartialEq for CounterKey {
        fn eq(&self, other: &Self) -> bool {
            self.kind == other.kind && Arc::ptr_eq(&self.counter, &other.counter)
        }
    }

    impl Eq for CounterKey {}

    impl Hash for CounterKey {
        fn hash<H: Hasher>(&self, state: &mut H) {
            self.kind.hash(state);
            Arc::as_ptr(&self.counter).hash(state);
        }
    }

    impl fmt::Display for CounterKey {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                f,
                "path-resolution-{:?}-counter:{:p}",
                self.kind,
                Arc::as_ptr(&self.counter)
            )
        }
    }

    #[async_trait]
    impl Key for CounterKey {
        type Value = PathOutcome<usize>;

        async fn compute(
            &self,
            ctx: &mut DiceComputations,
            _cancellations: &CancellationContext,
        ) -> Self::Value {
            let projection = match self.kind {
                CounterKind::Operational => {
                    super::dice_invariant(ctx.compute(&OperationalProjectionKey).await).map(|_| ())
                }
                CounterKind::Semantic => {
                    let semantic =
                        super::dice_invariant(ctx.compute_opaque(&SemanticProjectionKey).await);
                    super::dice_invariant(ctx.projection(&semantic, &SemanticValueProjectionKey))
                        .map(|_| ())
                }
            };
            projection.map(|()| self.counter.fetch_add(1, Ordering::SeqCst) + 1)
        }

        fn equality(x: &Self::Value, y: &Self::Value) -> bool {
            x.complete_eq(y)
        }

        fn validity(value: &Self::Value) -> bool {
            value.is_complete()
        }
    }

    fn path(value: &str) -> NormalizedAbsolutePath {
        NormalizedAbsolutePath::new(value).unwrap()
    }

    fn lstat(kind: PathNodeKind) -> PathLstat {
        PathLstat::new(kind, 1, 2, 3, 4, 0o755)
    }

    fn demand(
        namespace: PathObservationNamespace,
        value: &str,
        operation: PathObservationOperation,
    ) -> PathObservationDemand {
        PathObservationDemand::new(namespace, path(value), operation)
    }

    fn observed_lstat(
        namespace: PathObservationNamespace,
        value: &str,
        result: PathOperationResult<PathLstat>,
    ) -> ScriptEntry {
        (
            demand(namespace, value, PathObservationOperation::Lstat),
            PathObservationResult::Lstat(result),
        )
    }

    fn observed_traversal(
        value: &str,
        result: PathOperationResult<DirectoryTraversalObservation>,
    ) -> ScriptEntry {
        (
            demand(
                PathObservationNamespace::Host,
                value,
                PathObservationOperation::DirectoryTraversal,
            ),
            PathObservationResult::DirectoryTraversal(result),
        )
    }

    fn present(
        namespace: PathObservationNamespace,
        value: &str,
        kind: PathNodeKind,
    ) -> ScriptEntry {
        observed_lstat(namespace, value, PathOperationResult::Present(lstat(kind)))
    }

    fn missing(namespace: PathObservationNamespace, value: &str) -> ScriptEntry {
        observed_lstat(namespace, value, PathOperationResult::Missing)
    }

    fn lstat_error(
        namespace: PathObservationNamespace,
        value: &str,
        error: PathObservationError,
    ) -> ScriptEntry {
        observed_lstat(namespace, value, PathOperationResult::Error(error))
    }

    fn read_link(
        namespace: PathObservationNamespace,
        value: &str,
        target: impl Into<PathBuf>,
    ) -> ScriptEntry {
        (
            demand(namespace, value, PathObservationOperation::ReadLink),
            PathObservationResult::ReadLink(PathOperationResult::Present(Arc::new(target.into()))),
        )
    }

    fn read_link_result(
        namespace: PathObservationNamespace,
        value: &str,
        result: PathOperationResult<Arc<PathBuf>>,
    ) -> ScriptEntry {
        (
            demand(namespace, value, PathObservationOperation::ReadLink),
            PathObservationResult::ReadLink(result),
        )
    }

    fn file_bytes_result(
        namespace: PathObservationNamespace,
        value: &str,
        result: PathOperationResult<Arc<[u8]>>,
    ) -> ScriptEntry {
        (
            demand(namespace, value, PathObservationOperation::FileBytes),
            PathObservationResult::FileBytes(result),
        )
    }

    fn file_bytes(
        namespace: PathObservationNamespace,
        value: &str,
        bytes: &'static [u8],
    ) -> ScriptEntry {
        file_bytes_result(
            namespace,
            value,
            PathOperationResult::Present(Arc::from(bytes)),
        )
    }

    fn directory_entries_result(
        namespace: PathObservationNamespace,
        value: &str,
        result: PathOperationResult<PathDirectoryEntries>,
    ) -> ScriptEntry {
        (
            demand(namespace, value, PathObservationOperation::DirectoryEntries),
            PathObservationResult::DirectoryEntries(result),
        )
    }

    fn directory_entries(
        namespace: PathObservationNamespace,
        value: &str,
        entries: &[(&str, PathDirectoryEntryKind)],
    ) -> ScriptEntry {
        let entries = PathDirectoryEntries::new(entries.iter().map(|(name, kind)| {
            PathDirectoryEntry::new(PathDirectoryName::new(*name).unwrap(), *kind)
        }));
        directory_entries_result(namespace, value, PathOperationResult::Present(entries))
    }

    fn linked_file_script(
        namespace: PathObservationNamespace,
        target: &str,
        metadata: PathLstat,
        bytes: PathOperationResult<Arc<[u8]>>,
    ) -> Vec<ScriptEntry> {
        vec![
            present(namespace, "/", PathNodeKind::Directory),
            present(namespace, "/entry", PathNodeKind::Symlink),
            read_link(namespace, "/entry", target),
            observed_lstat(namespace, target, PathOperationResult::Present(metadata)),
            file_bytes_result(namespace, target, bytes),
        ]
    }

    fn direct_file_script(
        namespace: PathObservationNamespace,
        metadata: PathOperationResult<PathLstat>,
        bytes: Option<PathOperationResult<Arc<[u8]>>>,
    ) -> Vec<ScriptEntry> {
        let mut script = vec![
            present(namespace, "/", PathNodeKind::Directory),
            observed_lstat(namespace, "/file", metadata),
        ];
        if let Some(bytes) = bytes {
            script.push(file_bytes_result(namespace, "/file", bytes));
        }
        script
    }

    async fn resolve_script(
        namespace: PathObservationNamespace,
        logical_path: &str,
        script: &[ScriptEntry],
    ) -> Result<ResolvedPath, PathResolutionError> {
        let key = ResolvedPathKey::new(namespace, path(logical_path));
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut transaction = dice.updater().commit().await;

        for prefix_len in 0..=script.len() {
            let epoch = PathObservationEpoch::new(
                script[..prefix_len]
                    .iter()
                    .map(|(demand, result)| (demand.dupe(), result.dupe())),
            )
            .unwrap();
            let mut updater = transaction.into_updater();
            updater
                .changed_to(vec![(PathObservationEpochKey, epoch)])
                .unwrap();
            transaction = updater.commit().await;

            let outcome = transaction.compute(&key).await.unwrap();
            if prefix_len < script.len() {
                let PathOutcome::Need(need) = &outcome else {
                    panic!(
                        "script for {logical_path:?} completed after {prefix_len} of {} observations",
                        script.len()
                    );
                };
                assert_eq!(
                    need.demands(),
                    &[script[prefix_len].0.dupe()],
                    "unexpected demand after script prefix {prefix_len} for {logical_path:?}"
                );
                assert!(!ResolvedPathKey::validity(&outcome));
                assert!(!ResolvedPathKey::equality(&outcome, &outcome));
            } else {
                let PathOutcome::Complete(result) = outcome else {
                    panic!("full script for {logical_path:?} did not complete");
                };
                assert!(ResolvedPathKey::validity(&PathOutcome::Complete(
                    result.dupe()
                )));
                assert!(ResolvedPathKey::equality(
                    &PathOutcome::Complete(result.dupe()),
                    &PathOutcome::Complete(result.dupe())
                ));
                return result;
            }
        }
        unreachable!("inclusive prefix loop always reaches the full script")
    }

    async fn resolve_bytes_script(
        namespace: PathObservationNamespace,
        logical_path: &str,
        script: &[ScriptEntry],
    ) -> Result<PathFileBytes, PathFileBytesError> {
        let key = PathFileBytesKey::new(namespace, path(logical_path));
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut transaction = dice.updater().commit().await;

        for prefix_len in 0..=script.len() {
            let epoch = PathObservationEpoch::new(
                script[..prefix_len]
                    .iter()
                    .map(|(demand, result)| (demand.dupe(), result.dupe())),
            )
            .unwrap();
            let mut updater = transaction.into_updater();
            updater
                .changed_to(vec![(PathObservationEpochKey, epoch)])
                .unwrap();
            transaction = updater.commit().await;

            let outcome = transaction.compute(&key).await.unwrap();
            if prefix_len < script.len() {
                let PathOutcome::Need(need) = &outcome else {
                    panic!(
                        "byte script for {logical_path:?} completed after {prefix_len} of {} observations",
                        script.len()
                    );
                };
                assert_eq!(
                    need.demands(),
                    &[script[prefix_len].0.dupe()],
                    "unexpected byte demand after prefix {prefix_len} for {logical_path:?}"
                );
                assert!(!PathFileBytesKey::validity(&outcome));
                assert!(!PathFileBytesKey::equality(&outcome, &outcome));
            } else {
                let PathOutcome::Complete(result) = outcome else {
                    panic!("full byte script for {logical_path:?} did not complete");
                };
                assert!(PathFileBytesKey::validity(&PathOutcome::Complete(
                    result.dupe()
                )));
                assert!(PathFileBytesKey::equality(
                    &PathOutcome::Complete(result.dupe()),
                    &PathOutcome::Complete(result.dupe())
                ));
                return result;
            }
        }
        unreachable!("inclusive prefix loop always reaches the full byte script")
    }

    async fn resolve_directory_script(
        namespace: PathObservationNamespace,
        logical_path: &str,
        script: &[ScriptEntry],
    ) -> Result<PathDirectoryListing, PathDirectoryListingError> {
        let key = PathDirectoryListingKey::new(namespace, path(logical_path));
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut transaction = dice.updater().commit().await;

        for prefix_len in 0..=script.len() {
            let epoch = PathObservationEpoch::new(
                script[..prefix_len]
                    .iter()
                    .map(|(demand, result)| (demand.dupe(), result.dupe())),
            )
            .unwrap();
            let mut updater = transaction.into_updater();
            updater
                .changed_to(vec![(PathObservationEpochKey, epoch)])
                .unwrap();
            transaction = updater.commit().await;

            let outcome = transaction.compute(&key).await.unwrap();
            if prefix_len < script.len() {
                let PathOutcome::Need(need) = &outcome else {
                    panic!(
                        "directory script for {logical_path:?} completed after {prefix_len} of {} observations",
                        script.len()
                    );
                };
                assert_eq!(
                    need.demands(),
                    &[script[prefix_len].0.dupe()],
                    "unexpected directory demand after prefix {prefix_len} for {logical_path:?}"
                );
                assert!(!PathDirectoryListingKey::validity(&outcome));
                assert!(!PathDirectoryListingKey::equality(&outcome, &outcome));
            } else {
                let PathOutcome::Complete(result) = outcome else {
                    panic!("full directory script for {logical_path:?} did not complete");
                };
                assert!(PathDirectoryListingKey::validity(&PathOutcome::Complete(
                    result.dupe()
                )));
                assert!(PathDirectoryListingKey::equality(
                    &PathOutcome::Complete(result.dupe()),
                    &PathOutcome::Complete(result.dupe())
                ));
                return result;
            }
        }
        unreachable!("inclusive prefix loop always reaches the full directory script")
    }

    async fn update_projection_state(
        transaction: DiceTransaction,
        namespace: PathObservationNamespace,
        logical_path: &str,
        script: &[ScriptEntry],
    ) -> DiceTransaction {
        let epoch = PathObservationEpoch::new(
            script
                .iter()
                .map(|(demand, result)| (demand.dupe(), result.dupe())),
        )
        .unwrap();
        let mut updater = transaction.into_updater();
        updater
            .changed_to(vec![(
                TestSelectorKey,
                TestSelector {
                    namespace,
                    logical_path: path(logical_path),
                },
            )])
            .unwrap();
        updater
            .changed_to(vec![(PathObservationEpochKey, epoch)])
            .unwrap();
        updater.commit().await
    }

    async fn run_projection_counters(
        transaction: &mut DiceTransaction,
        operational: &CounterKey,
        semantic: &CounterKey,
    ) -> (usize, usize) {
        let operational_projection = transaction
            .compute(&OperationalProjectionKey)
            .await
            .unwrap();
        let semantic_projection = transaction.compute(&SemanticProjectionKey).await.unwrap();
        assert!(matches!(operational_projection, PathOutcome::Complete(_)));
        assert!(matches!(semantic_projection, PathOutcome::Complete(_)));
        let operational_value = transaction.compute(operational).await.unwrap();
        let semantic_value = transaction.compute(semantic).await.unwrap();
        assert!(matches!(operational_value, PathOutcome::Complete(_)));
        assert!(matches!(semantic_value, PathOutcome::Complete(_)));
        (
            operational.counter.load(Ordering::SeqCst),
            semantic.counter.load(Ordering::SeqCst),
        )
    }

    async fn operational_projection(
        transaction: &mut DiceTransaction,
    ) -> Result<ResolvedPath, PathResolutionError> {
        let PathOutcome::Complete(result) = transaction
            .compute(&OperationalProjectionKey)
            .await
            .unwrap()
        else {
            panic!("complete retained epoch must resolve operationally");
        };
        result
    }

    async fn semantic_projection(
        transaction: &mut DiceTransaction,
    ) -> Result<PathFileBytes, PathFileBytesError> {
        let PathOutcome::Complete(result) =
            transaction.compute(&SemanticProjectionKey).await.unwrap()
        else {
            panic!("complete retained epoch must resolve semantically");
        };
        result
    }

    fn assert_paths(actual: &[NormalizedAbsolutePath], expected: &[&str]) {
        assert_eq!(
            actual.iter().map(|path| path.as_path()).collect::<Vec<_>>(),
            expected.iter().map(Path::new).collect::<Vec<_>>()
        );
    }

    fn assert_complete(
        result: &ResolvedPath,
        namespace: PathObservationNamespace,
        requested: &str,
        real: &str,
        state: ResolvedPathState,
        route: &[&str],
    ) {
        assert_eq!(result.namespace(), namespace);
        assert_eq!(result.requested_path().as_path(), Path::new(requested));
        assert_eq!(result.real_path().as_path(), Path::new(real));
        assert_eq!(result.state(), state);
        assert_paths(result.route(), route);
    }

    fn assert_chain(chain: &PathResolutionChain, path_to: &[&str], cyclic: &[&str]) {
        assert_paths(chain.path_to(), path_to);
        assert_paths(chain.chain(), cyclic);
    }

    fn assert_error_context(
        error: &PathResolutionError,
        namespace: PathObservationNamespace,
        requested_path: &str,
    ) {
        assert_eq!(error.namespace(), namespace);
        assert_eq!(error.requested_path().as_path(), Path::new(requested_path));
    }

    fn assert_symlinks(resolved: &ResolvedPath, expected: &[(&str, &str)]) {
        assert_eq!(resolved.symlinks().len(), expected.len());
        for (actual, (physical, target)) in resolved.symlinks().iter().zip(expected) {
            assert_eq!(actual.path().as_path(), Path::new(physical));
            assert_eq!(actual.target(), Path::new(target));
        }
    }

    fn assert_error_not_equal(left: &PathResolutionError, right: PathResolutionError) {
        let left = PathOutcome::Complete(Err::<ResolvedPath, _>(left.dupe()));
        let right = PathOutcome::Complete(Err::<ResolvedPath, _>(right));
        assert!(!ResolvedPathKey::equality(&left, &right));
    }

    fn host_root() -> ScriptEntry {
        present(PathObservationNamespace::Host, "/", PathNodeKind::Directory)
    }

    #[test]
    fn path_resolution_public_schema_roots_and_pure_route_admission() {
        let host = PathObservationNamespace::Host;
        let materialized =
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(9));
        let host_key = ResolvedPathKey::new(host, path("/x"));
        let materialized_key = ResolvedPathKey::new(materialized, path("/x"));
        assert_eq!(host_key.namespace(), host);
        assert_eq!(host_key.logical_path().as_path(), Path::new("/x"));
        assert_ne!(host_key, materialized_key);
        assert!(host_key.to_string().contains("resolved-path"));

        let mut frame = super::ResolverFrame::new(
            path("/prefix"),
            super::ResolvedPathContentOrigin::new(PathObservationNamespace::Host, None).unwrap(),
        );
        assert!(matches!(
            frame.admit(path("/prefix")),
            super::RouteAdmission::Continue
        ));
        let super::RouteAdmission::Terminal(super::ResolutionCause::Cycle(chain)) =
            frame.check_only(path("/prefix"))
        else {
            panic!("an exact repeat must be a cycle");
        };
        assert_chain(&chain, &[], &["/prefix"]);

        let mut frame = super::ResolverFrame::new(
            path("/prefix"),
            super::ResolvedPathContentOrigin::new(PathObservationNamespace::Host, None).unwrap(),
        );
        assert!(matches!(
            frame.admit(path("/prefix")),
            super::RouteAdmission::Continue
        ));
        let super::RouteAdmission::Terminal(super::ResolutionCause::InfiniteExpansion(chain)) =
            frame.check_only(path("/prefix/child"))
        else {
            panic!("a descendant expansion must be terminal");
        };
        assert_chain(&chain, &[], &["/prefix", "/prefix/child"]);

        let mut frame = super::ResolverFrame::new(
            path("/a/a"),
            super::ResolvedPathContentOrigin::new(PathObservationNamespace::Host, None).unwrap(),
        );
        assert!(matches!(
            frame.admit(path("/a/a")),
            super::RouteAdmission::Continue
        ));
        assert!(matches!(
            frame.check_only(path("/a")),
            super::RouteAdmission::Continue
        ));
        assert_chain(
            frame.ancestor_expansion.as_ref().unwrap(),
            &[],
            &["/a/a", "/a"],
        );

        assert!(super::parent_and_basename(&path("/")).is_none());
        let (parent, basename) = super::parent_and_basename(&path("/a")).unwrap();
        assert_eq!(parent.as_path(), Path::new("/"));
        assert_eq!(basename.as_ref(), std::ffi::OsStr::new("a"));
        assert_eq!(
            super::normalize_link_target(&path("/repo/link"), Path::new("../../outside")).as_path(),
            Path::new("/outside")
        );
        assert_eq!(
            super::normalize_link_target(&path("/clamp"), Path::new("/../../target")).as_path(),
            Path::new("/target")
        );
    }

    #[test]
    fn path_resolution_complete_equality_is_fully_structural_and_need_is_transient() {
        let ns = PathObservationNamespace::Host;
        let symlink = super::ResolvedSymlink {
            namespace: ns,
            path: path("/link"),
            target: Arc::new(PathBuf::from("target")),
        };
        assert_eq!(symlink.path().as_path(), Path::new("/link"));
        assert_eq!(symlink.target(), Path::new("target"));
        let marker = PathResolutionChain {
            path_to: Arc::from([path("/link")]),
            chain: Arc::from([path("/target/child"), path("/target")]),
        };
        let baseline = ResolvedPath {
            anchor: None,
            namespace: ns,
            content_origin: super::ResolvedPathContentOrigin::new(ns, None).unwrap(),
            requested_path: path("/link"),
            real_path: path("/target"),
            state: ResolvedPathState::Present(lstat(PathNodeKind::RegularFile)),
            route: Arc::from([path("/link"), path("/target")]),
            symlinks: Arc::from([symlink]),
            ancestor_expansion: Some(marker),
        };
        let complete = PathOutcome::Complete(Ok::<_, PathResolutionError>(baseline.dupe()));
        assert!(ResolvedPathKey::equality(&complete, &complete));
        assert!(ResolvedPathKey::validity(&complete));

        let mut variants = Vec::new();
        let mut changed = baseline.dupe();
        changed.namespace =
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(1));
        variants.push(changed);
        let mut changed = baseline.dupe();
        changed.requested_path = path("/other");
        variants.push(changed);
        let mut changed = baseline.dupe();
        changed.content_origin = super::ResolvedPathContentOrigin::new(
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(1)),
            None,
        )
        .unwrap();
        variants.push(changed);
        let mut changed = baseline.dupe();
        changed.real_path = path("/other");
        variants.push(changed);
        let mut changed = baseline.dupe();
        changed.state = ResolvedPathState::Missing;
        variants.push(changed);
        let mut changed = baseline.dupe();
        changed.route = Arc::from([path("/link"), path("/other")]);
        variants.push(changed);
        let mut changed = baseline.dupe();
        changed.symlinks = Arc::from([super::ResolvedSymlink {
            namespace: ns,
            path: path("/link"),
            target: Arc::new(PathBuf::from("other")),
        }]);
        variants.push(changed);
        let mut changed = baseline.dupe();
        changed.ancestor_expansion = None;
        variants.push(changed);
        for changed in variants {
            assert!(!ResolvedPathKey::equality(
                &complete,
                &PathOutcome::Complete(Ok(changed))
            ));
        }

        let observation_error = PathResolutionError::Observation {
            namespace: ns,
            requested_path: path("/logical"),
            demand: demand(ns, "/physical", PathObservationOperation::Lstat),
            error: PathObservationError::Io {
                kind: PathIoErrorKind::PermissionDenied,
                raw_os_error: Some(13),
            },
        };
        let error_complete =
            PathOutcome::Complete(Err::<ResolvedPath, _>(observation_error.dupe()));
        assert!(ResolvedPathKey::equality(
            &error_complete,
            &PathOutcome::Complete(Err(observation_error.dupe()))
        ));
        for changed in [
            PathResolutionError::Observation {
                namespace: PathObservationNamespace::Materialization(
                    PathObservationInstanceId::new(2),
                ),
                requested_path: path("/logical"),
                demand: demand(ns, "/physical", PathObservationOperation::Lstat),
                error: PathObservationError::Io {
                    kind: PathIoErrorKind::PermissionDenied,
                    raw_os_error: Some(13),
                },
            },
            PathResolutionError::Observation {
                namespace: ns,
                requested_path: path("/other"),
                demand: demand(ns, "/physical", PathObservationOperation::Lstat),
                error: PathObservationError::Io {
                    kind: PathIoErrorKind::PermissionDenied,
                    raw_os_error: Some(13),
                },
            },
            PathResolutionError::Observation {
                namespace: ns,
                requested_path: path("/logical"),
                demand: demand(
                    PathObservationNamespace::Materialization(PathObservationInstanceId::new(3)),
                    "/physical",
                    PathObservationOperation::Lstat,
                ),
                error: PathObservationError::Io {
                    kind: PathIoErrorKind::PermissionDenied,
                    raw_os_error: Some(13),
                },
            },
            PathResolutionError::Observation {
                namespace: ns,
                requested_path: path("/logical"),
                demand: demand(ns, "/other", PathObservationOperation::Lstat),
                error: PathObservationError::Io {
                    kind: PathIoErrorKind::PermissionDenied,
                    raw_os_error: Some(13),
                },
            },
            PathResolutionError::Observation {
                namespace: ns,
                requested_path: path("/logical"),
                demand: demand(ns, "/physical", PathObservationOperation::ReadLink),
                error: PathObservationError::Io {
                    kind: PathIoErrorKind::PermissionDenied,
                    raw_os_error: Some(13),
                },
            },
            PathResolutionError::Observation {
                namespace: ns,
                requested_path: path("/logical"),
                demand: demand(ns, "/physical", PathObservationOperation::Lstat),
                error: PathObservationError::Io {
                    kind: PathIoErrorKind::TimedOut,
                    raw_os_error: Some(13),
                },
            },
            PathResolutionError::Observation {
                namespace: ns,
                requested_path: path("/logical"),
                demand: demand(ns, "/physical", PathObservationOperation::Lstat),
                error: PathObservationError::Io {
                    kind: PathIoErrorKind::PermissionDenied,
                    raw_os_error: Some(5),
                },
            },
        ] {
            assert_error_not_equal(&observation_error, changed);
        }

        let inconsistent = PathResolutionError::InconsistentState {
            namespace: ns,
            requested_path: path("/logical"),
            demand: demand(ns, "/physical", PathObservationOperation::ReadLink),
            before: Some(lstat(PathNodeKind::Symlink)),
            after: None,
        };
        assert_error_not_equal(
            &inconsistent,
            PathResolutionError::InconsistentState {
                namespace: ns,
                requested_path: path("/logical"),
                demand: demand(ns, "/physical", PathObservationOperation::ReadLink),
                before: Some(lstat(PathNodeKind::RegularFile)),
                after: None,
            },
        );
        assert_error_not_equal(
            &inconsistent,
            PathResolutionError::InconsistentState {
                namespace: ns,
                requested_path: path("/logical"),
                demand: demand(ns, "/physical", PathObservationOperation::ReadLink),
                before: Some(lstat(PathNodeKind::Symlink)),
                after: Some(lstat(PathNodeKind::RegularFile)),
            },
        );

        let cycle = PathResolutionError::Cycle {
            namespace: ns,
            requested_path: path("/logical"),
            chain: PathResolutionChain {
                path_to: Arc::from([path("/prefix")]),
                chain: Arc::from([path("/a"), path("/b")]),
            },
        };
        for changed in [
            PathResolutionError::Cycle {
                namespace: PathObservationNamespace::Materialization(
                    PathObservationInstanceId::new(4),
                ),
                requested_path: path("/logical"),
                chain: PathResolutionChain {
                    path_to: Arc::from([path("/prefix")]),
                    chain: Arc::from([path("/a"), path("/b")]),
                },
            },
            PathResolutionError::Cycle {
                namespace: ns,
                requested_path: path("/other"),
                chain: PathResolutionChain {
                    path_to: Arc::from([path("/prefix")]),
                    chain: Arc::from([path("/a"), path("/b")]),
                },
            },
            PathResolutionError::InfiniteExpansion {
                namespace: ns,
                requested_path: path("/logical"),
                chain: PathResolutionChain {
                    path_to: Arc::from([path("/prefix")]),
                    chain: Arc::from([path("/a"), path("/b")]),
                },
            },
            PathResolutionError::Cycle {
                namespace: ns,
                requested_path: path("/logical"),
                chain: PathResolutionChain {
                    path_to: Arc::from([path("/prefix")]),
                    chain: Arc::from([path("/a"), path("/other")]),
                },
            },
            PathResolutionError::Cycle {
                namespace: ns,
                requested_path: path("/logical"),
                chain: PathResolutionChain {
                    path_to: Arc::from([]),
                    chain: Arc::from([path("/prefix"), path("/a"), path("/b")]),
                },
            },
            PathResolutionError::Cycle {
                namespace: ns,
                requested_path: path("/logical"),
                chain: PathResolutionChain {
                    path_to: Arc::from([path("/other")]),
                    chain: Arc::from([path("/a"), path("/b")]),
                },
            },
            PathResolutionError::Cycle {
                namespace: ns,
                requested_path: path("/logical"),
                chain: PathResolutionChain {
                    path_to: Arc::from([path("/prefix")]),
                    chain: Arc::from([path("/b"), path("/a")]),
                },
            },
        ] {
            assert_error_not_equal(&cycle, changed);
        }

        let need = PathOutcome::<Result<ResolvedPath, PathResolutionError>>::Need(
            NeedPathObservations::singleton(demand(
                ns,
                "/physical",
                PathObservationOperation::Lstat,
            )),
        );
        assert!(!ResolvedPathKey::validity(&need));
        assert!(!ResolvedPathKey::equality(&need, &need));
        assert!(!ResolvedPathKey::equality(&complete, &need));
    }

    #[tokio::test]
    async fn path_resolution_basics_suppress_children_and_preserve_routes() {
        let ns = PathObservationNamespace::Host;

        let ordinary = resolve_script(
            ns,
            "/a/b/c",
            &[
                host_root(),
                present(ns, "/a", PathNodeKind::Directory),
                present(ns, "/a/b", PathNodeKind::Directory),
                present(ns, "/a/b/c", PathNodeKind::RegularFile),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &ordinary,
            ns,
            "/a/b/c",
            "/a/b/c",
            ResolvedPathState::Present(lstat(PathNodeKind::RegularFile)),
            &["/a/b/c"],
        );
        assert!(ordinary.symlinks().is_empty());
        assert!(ordinary.ancestor_expansion().is_none());

        let root_missing = resolve_script(ns, "/a/b", &[missing(ns, "/")])
            .await
            .unwrap();
        assert_complete(
            &root_missing,
            ns,
            "/a/b",
            "/a/b",
            ResolvedPathState::Missing,
            &[],
        );

        let non_directory = resolve_script(
            ns,
            "/a/b",
            &[host_root(), present(ns, "/a", PathNodeKind::RegularFile)],
        )
        .await
        .unwrap();
        assert_complete(
            &non_directory,
            ns,
            "/a/b",
            "/a/b",
            ResolvedPathState::Missing,
            &[],
        );

        let special = resolve_script(
            ns,
            "/special",
            &[
                host_root(),
                present(ns, "/special", PathNodeKind::SpecialFile),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &special,
            ns,
            "/special",
            "/special",
            ResolvedPathState::Present(lstat(PathNodeKind::SpecialFile)),
            &["/special"],
        );
    }

    #[tokio::test]
    async fn path_resolution_follows_direct_transitive_parent_and_escaping_links() {
        let ns = PathObservationNamespace::Host;

        for (logical, target) in [("/relative", "target"), ("/absolute", "/target")] {
            let resolved = resolve_script(
                ns,
                logical,
                &[
                    host_root(),
                    present(ns, logical, PathNodeKind::Symlink),
                    read_link(ns, logical, target),
                    present(ns, "/target", PathNodeKind::RegularFile),
                ],
            )
            .await
            .unwrap();
            assert_complete(
                &resolved,
                ns,
                logical,
                "/target",
                ResolvedPathState::Present(lstat(PathNodeKind::RegularFile)),
                &[logical, "/target"],
            );
            assert_symlinks(&resolved, &[(logical, target)]);
        }

        let escaped = resolve_script(
            ns,
            "/repo/link",
            &[
                host_root(),
                present(ns, "/repo", PathNodeKind::Directory),
                present(ns, "/repo/link", PathNodeKind::Symlink),
                read_link(ns, "/repo/link", "../../outside"),
                present(ns, "/outside", PathNodeKind::RegularFile),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &escaped,
            ns,
            "/repo/link",
            "/outside",
            ResolvedPathState::Present(lstat(PathNodeKind::RegularFile)),
            &["/repo/link", "/outside"],
        );
        assert_symlinks(&escaped, &[("/repo/link", "../../outside")]);

        let clamped = resolve_script(
            ns,
            "/clamp",
            &[
                host_root(),
                present(ns, "/clamp", PathNodeKind::Symlink),
                read_link(ns, "/clamp", "/../../target"),
                present(ns, "/target", PathNodeKind::RegularFile),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &clamped,
            ns,
            "/clamp",
            "/target",
            ResolvedPathState::Present(lstat(PathNodeKind::RegularFile)),
            &["/clamp", "/target"],
        );
        assert_symlinks(&clamped, &[("/clamp", "/../../target")]);

        let transitive = resolve_script(
            ns,
            "/a",
            &[
                host_root(),
                present(ns, "/a", PathNodeKind::Symlink),
                read_link(ns, "/a", "b"),
                present(ns, "/b", PathNodeKind::Symlink),
                read_link(ns, "/b", "c"),
                present(ns, "/c", PathNodeKind::RegularFile),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &transitive,
            ns,
            "/a",
            "/c",
            ResolvedPathState::Present(lstat(PathNodeKind::RegularFile)),
            &["/a", "/b", "/c"],
        );
        assert_symlinks(&transitive, &[("/a", "b"), ("/b", "c")]);

        let parent_link = resolve_script(
            ns,
            "/link",
            &[
                host_root(),
                present(ns, "/link", PathNodeKind::Symlink),
                read_link(ns, "/link", "/x/y"),
                present(ns, "/x", PathNodeKind::Symlink),
                read_link(ns, "/x", "/z"),
                present(ns, "/z", PathNodeKind::Directory),
                present(ns, "/z/y", PathNodeKind::RegularFile),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &parent_link,
            ns,
            "/link",
            "/z/y",
            ResolvedPathState::Present(lstat(PathNodeKind::RegularFile)),
            &["/link", "/x/y", "/z/y"],
        );
        assert_symlinks(&parent_link, &[("/link", "/x/y"), ("/x", "/z")]);
    }

    #[tokio::test]
    async fn path_resolution_detects_exact_cycles_and_expansion_chains() {
        let ns = PathObservationNamespace::Host;

        let self_cycle = resolve_script(
            ns,
            "/self",
            &[
                host_root(),
                present(ns, "/self", PathNodeKind::Symlink),
                read_link(ns, "/self", "self"),
            ],
        )
        .await
        .unwrap_err();
        assert_error_context(&self_cycle, ns, "/self");
        let PathResolutionError::Cycle {
            namespace,
            requested_path,
            chain,
        } = self_cycle
        else {
            panic!("expected self-cycle");
        };
        assert_eq!(namespace, ns);
        assert_eq!(requested_path.as_path(), Path::new("/self"));
        assert_chain(&chain, &[], &["/self"]);

        let two_cycle = resolve_script(
            ns,
            "/a",
            &[
                host_root(),
                present(ns, "/a", PathNodeKind::Symlink),
                read_link(ns, "/a", "b"),
                present(ns, "/b", PathNodeKind::Symlink),
                read_link(ns, "/b", "a"),
            ],
        )
        .await
        .unwrap_err();
        assert_error_context(&two_cycle, ns, "/a");
        let PathResolutionError::Cycle { chain, .. } = two_cycle else {
            panic!("expected two-link cycle");
        };
        assert_chain(&chain, &[], &["/a", "/b"]);

        let prefixed = resolve_script(
            ns,
            "/prefix",
            &[
                host_root(),
                present(ns, "/prefix", PathNodeKind::Symlink),
                read_link(ns, "/prefix", "a"),
                present(ns, "/a", PathNodeKind::Symlink),
                read_link(ns, "/a", "b"),
                present(ns, "/b", PathNodeKind::Symlink),
                read_link(ns, "/b", "a"),
            ],
        )
        .await
        .unwrap_err();
        assert_error_context(&prefixed, ns, "/prefix");
        let PathResolutionError::Cycle { chain, .. } = prefixed else {
            panic!("expected prefixed cycle");
        };
        assert_chain(&chain, &["/prefix"], &["/a", "/b"]);

        for target in ["a/child", "/a/child"] {
            let descendant = resolve_script(
                ns,
                "/prefix",
                &[
                    host_root(),
                    present(ns, "/prefix", PathNodeKind::Symlink),
                    read_link(ns, "/prefix", "a"),
                    present(ns, "/a", PathNodeKind::Symlink),
                    read_link(ns, "/a", target),
                ],
            )
            .await
            .unwrap_err();
            assert_error_context(&descendant, ns, "/prefix");
            let PathResolutionError::InfiniteExpansion { chain, .. } = descendant else {
                panic!("expected descendant expansion");
            };
            assert_chain(&chain, &["/prefix"], &["/a", "/a/child"]);
        }

        let root_cycle = resolve_script(
            ns,
            "/",
            &[
                present(ns, "/", PathNodeKind::Symlink),
                read_link(ns, "/", "/"),
            ],
        )
        .await
        .unwrap_err();
        assert_error_context(&root_cycle, ns, "/");
        let PathResolutionError::Cycle { chain, .. } = root_cycle else {
            panic!("expected root cycle");
        };
        assert_chain(&chain, &[], &["/"]);
    }

    #[tokio::test]
    async fn path_resolution_retains_first_marker_and_parent_provenance() {
        let ns = PathObservationNamespace::Host;
        let ancestor = resolve_script(
            ns,
            "/prefix",
            &[
                host_root(),
                present(ns, "/prefix", PathNodeKind::Symlink),
                read_link(ns, "/prefix", "/a/a"),
                present(ns, "/a", PathNodeKind::Directory),
                present(ns, "/a/a", PathNodeKind::Symlink),
                read_link(ns, "/a/a", "../a"),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &ancestor,
            ns,
            "/prefix",
            "/a",
            ResolvedPathState::Present(lstat(PathNodeKind::Directory)),
            &["/prefix", "/a/a", "/a"],
        );
        assert_chain(
            ancestor.ancestor_expansion().unwrap(),
            &["/prefix"],
            &["/a/a", "/a"],
        );
        assert_symlinks(&ancestor, &[("/prefix", "/a/a"), ("/a/a", "../a")]);

        let first_marker = resolve_script(
            ns,
            "/f",
            &[
                host_root(),
                present(ns, "/f", PathNodeKind::Symlink),
                read_link(ns, "/f", "/a/b/c"),
                present(ns, "/a", PathNodeKind::Symlink),
                read_link(ns, "/a", "/x"),
                present(ns, "/x", PathNodeKind::Directory),
                present(ns, "/x/b", PathNodeKind::Directory),
                present(ns, "/x/b/c", PathNodeKind::Symlink),
                read_link(ns, "/x/b/c", "/a/b"),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &first_marker,
            ns,
            "/f",
            "/x/b",
            ResolvedPathState::Present(lstat(PathNodeKind::Directory)),
            &["/f", "/a/b/c", "/x/b/c", "/a/b", "/x/b"],
        );
        assert_chain(
            first_marker.ancestor_expansion().unwrap(),
            &["/f"],
            &["/a/b/c", "/x/b/c", "/a/b"],
        );
        assert_symlinks(
            &first_marker,
            &[
                ("/f", "/a/b/c"),
                ("/a", "/x"),
                ("/x/b/c", "/a/b"),
                ("/a", "/x"),
            ],
        );

        let requested_ancestor = resolve_script(
            ns,
            "/alias/leaf",
            &[
                host_root(),
                present(ns, "/alias", PathNodeKind::Symlink),
                read_link(ns, "/alias", "/real"),
                present(ns, "/real", PathNodeKind::Directory),
                present(ns, "/real/leaf", PathNodeKind::RegularFile),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &requested_ancestor,
            ns,
            "/alias/leaf",
            "/real/leaf",
            ResolvedPathState::Present(lstat(PathNodeKind::RegularFile)),
            &["/alias/leaf", "/real/leaf"],
        );
        assert_symlinks(&requested_ancestor, &[("/alias", "/real")]);

        let nested = resolve_script(
            ns,
            "/a/a/b",
            &[
                host_root(),
                present(ns, "/a", PathNodeKind::Directory),
                present(ns, "/a/a", PathNodeKind::Symlink),
                read_link(ns, "/a/a", "../a"),
                present(ns, "/a/b", PathNodeKind::RegularFile),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &nested,
            ns,
            "/a/a/b",
            "/a/b",
            ResolvedPathState::Present(lstat(PathNodeKind::RegularFile)),
            &["/a/a/b", "/a/b"],
        );
        assert_symlinks(&nested, &[("/a/a", "../a")]);
        assert!(nested.ancestor_expansion().is_none());
    }

    #[tokio::test]
    async fn path_resolution_distinguishes_dangling_inconsistent_and_io_errors() {
        let ns = PathObservationNamespace::Materialization(PathObservationInstanceId::new(17));
        let dangling = resolve_script(
            ns,
            "/dangling",
            &[
                present(ns, "/", PathNodeKind::Directory),
                present(ns, "/dangling", PathNodeKind::Symlink),
                read_link(ns, "/dangling", "missing"),
                missing(ns, "/missing"),
            ],
        )
        .await
        .unwrap();
        assert_complete(
            &dangling,
            ns,
            "/dangling",
            "/missing",
            ResolvedPathState::Missing,
            &["/dangling", "/missing"],
        );
        assert_symlinks(&dangling, &[("/dangling", "missing")]);

        let inconsistent = resolve_script(
            ns,
            "/bad",
            &[
                present(ns, "/", PathNodeKind::Directory),
                present(ns, "/bad", PathNodeKind::Symlink),
                read_link_result(ns, "/bad", PathOperationResult::Missing),
            ],
        )
        .await
        .unwrap_err();
        assert_eq!(inconsistent.namespace(), ns);
        assert_eq!(inconsistent.requested_path().as_path(), Path::new("/bad"));
        let PathResolutionError::InconsistentState {
            demand,
            before,
            after,
            ..
        } = inconsistent
        else {
            panic!("missing readlink must be inconsistent");
        };
        assert_eq!(demand.namespace(), ns);
        assert_eq!(demand.path().as_path(), Path::new("/bad"));
        assert_eq!(demand.operation(), PathObservationOperation::ReadLink);
        assert_eq!(before, Some(lstat(PathNodeKind::Symlink)));
        assert_eq!(after, None);

        let io = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        let lstat_failure = resolve_script(
            ns,
            "/file/child",
            &[
                present(ns, "/", PathNodeKind::Directory),
                lstat_error(ns, "/file", io.clone()),
            ],
        )
        .await
        .unwrap_err();
        assert_error_context(&lstat_failure, ns, "/file/child");
        let PathResolutionError::Observation {
            namespace,
            requested_path,
            demand,
            error,
        } = lstat_failure
        else {
            panic!("expected lstat observation error");
        };
        assert_eq!(namespace, ns);
        assert_eq!(requested_path.as_path(), Path::new("/file/child"));
        assert_eq!(demand.namespace(), ns);
        assert_eq!(demand.path().as_path(), Path::new("/file"));
        assert_eq!(demand.operation(), PathObservationOperation::Lstat);
        assert_eq!(error, io);

        let readlink_failure = resolve_script(
            ns,
            "/denied",
            &[
                present(ns, "/", PathNodeKind::Directory),
                present(ns, "/denied", PathNodeKind::Symlink),
                read_link_result(ns, "/denied", PathOperationResult::Error(io.clone())),
            ],
        )
        .await
        .unwrap_err();
        assert_error_context(&readlink_failure, ns, "/denied");
        let PathResolutionError::Observation {
            namespace,
            requested_path,
            demand,
            error,
        } = readlink_failure
        else {
            panic!("expected readlink observation error");
        };
        assert_eq!(namespace, ns);
        assert_eq!(requested_path.as_path(), Path::new("/denied"));
        assert_eq!(demand.namespace(), ns);
        assert_eq!(demand.path().as_path(), Path::new("/denied"));
        assert_eq!(demand.operation(), PathObservationOperation::ReadLink);
        assert_eq!(error, io);

        let not_a_link_failure = resolve_script(
            ns,
            "/not-a-link",
            &[
                present(ns, "/", PathNodeKind::Directory),
                present(ns, "/not-a-link", PathNodeKind::Symlink),
                read_link_result(
                    ns,
                    "/not-a-link",
                    PathOperationResult::Error(PathObservationError::NotALink),
                ),
            ],
        )
        .await
        .unwrap_err();
        let PathResolutionError::Observation {
            namespace,
            requested_path,
            demand,
            error,
        } = not_a_link_failure
        else {
            panic!("expected not-a-link readlink observation error");
        };
        assert_eq!(namespace, ns);
        assert_eq!(requested_path.as_path(), Path::new("/not-a-link"));
        assert_eq!(demand.namespace(), ns);
        assert_eq!(demand.path().as_path(), Path::new("/not-a-link"));
        assert_eq!(demand.operation(), PathObservationOperation::ReadLink);
        assert_eq!(error, PathObservationError::NotALink);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn path_resolution_preserves_non_utf8_raw_link_targets() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::ffi::OsStringExt;

        let ns = PathObservationNamespace::Host;
        let target = OsString::from_vec(vec![b't', 0xff]);
        let raw_target = Arc::new(PathBuf::from(target));
        let raw_absolute = NormalizedAbsolutePath::new(Path::new("/").join(raw_target.as_path()))
            .expect("raw target resolves below the root");
        let raw_demand =
            PathObservationDemand::new(ns, raw_absolute.dupe(), PathObservationOperation::Lstat);
        let resolved = resolve_script(
            ns,
            "/raw",
            &[
                host_root(),
                present(ns, "/raw", PathNodeKind::Symlink),
                read_link_result(ns, "/raw", PathOperationResult::Present(raw_target.dupe())),
                (
                    raw_demand,
                    PathObservationResult::Lstat(PathOperationResult::Present(lstat(
                        PathNodeKind::RegularFile,
                    ))),
                ),
            ],
        )
        .await
        .unwrap();
        assert_eq!(resolved.namespace(), ns);
        assert_eq!(resolved.requested_path().as_path(), Path::new("/raw"));
        assert_eq!(
            resolved.state(),
            ResolvedPathState::Present(lstat(PathNodeKind::RegularFile))
        );
        assert_eq!(resolved.route().len(), 2);
        assert_eq!(
            resolved.route()[0].as_path().as_os_str().as_bytes(),
            b"/raw"
        );
        assert_eq!(
            resolved.route()[1].as_path().as_os_str().as_bytes(),
            raw_absolute.as_path().as_os_str().as_bytes()
        );
        assert_eq!(resolved.symlinks()[0].path().as_path(), Path::new("/raw"));
        assert_eq!(
            raw_target.as_os_str().as_bytes(),
            resolved.symlinks()[0].target().as_os_str().as_bytes()
        );
        assert_eq!(
            raw_absolute.as_path().as_os_str().as_bytes(),
            resolved.real_path().as_path().as_os_str().as_bytes()
        );
    }

    #[test]
    fn path_directory_listing_semantic_equality_is_field_complete_and_physical_identity_free() {
        let host = PathObservationNamespace::Host;
        let materialized =
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(42));
        let key = PathDirectoryListingKey::new(host, path("/logical"));
        assert_eq!(key.namespace(), host);
        assert_eq!(key.logical_path().as_path(), Path::new("/logical"));
        assert!(key.to_string().contains("path-directory-listing"));

        let io = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        let left = PathDirectoryListingError::from_resolution(
            path("/logical"),
            PathResolutionError::Observation {
                namespace: host,
                requested_path: path("/outer-a"),
                demand: demand(
                    host,
                    "/physical-a",
                    PathObservationOperation::DirectoryEntries,
                ),
                error: io.clone(),
            },
        );
        let right = PathDirectoryListingError::from_resolution(
            path("/logical"),
            PathResolutionError::Observation {
                namespace: materialized,
                requested_path: path("/outer-b"),
                demand: demand(
                    materialized,
                    "/different-root/physical-b",
                    PathObservationOperation::DirectoryEntries,
                ),
                error: io.clone(),
            },
        );
        assert!(left.semantic_eq(&right));
        assert_eq!(left, right);
        assert_eq!(left.logical_path().as_path(), Path::new("/logical"));

        for unequal in [
            PathDirectoryListingError::Observation {
                logical_path: path("/other"),
                operation: PathObservationOperation::DirectoryEntries,
                error: io.clone(),
            },
            PathDirectoryListingError::Observation {
                logical_path: path("/logical"),
                operation: PathObservationOperation::Lstat,
                error: io.clone(),
            },
            PathDirectoryListingError::Observation {
                logical_path: path("/logical"),
                operation: PathObservationOperation::DirectoryEntries,
                error: PathObservationError::Io {
                    kind: PathIoErrorKind::TimedOut,
                    raw_os_error: Some(13),
                },
            },
        ] {
            assert_ne!(left, unequal);
        }

        let inconsistent = PathDirectoryListingError::InconsistentState {
            logical_path: path("/logical"),
            operation: PathObservationOperation::DirectoryEntries,
            before: Some(lstat(PathNodeKind::Directory)),
            after: None,
        };
        assert_ne!(
            inconsistent,
            PathDirectoryListingError::InconsistentState {
                logical_path: path("/logical"),
                operation: PathObservationOperation::DirectoryEntries,
                before: Some(lstat(PathNodeKind::RegularFile)),
                after: None,
            }
        );
        assert_ne!(
            inconsistent,
            PathDirectoryListingError::InconsistentState {
                logical_path: path("/logical"),
                operation: PathObservationOperation::DirectoryEntries,
                before: Some(lstat(PathNodeKind::Directory)),
                after: Some(lstat(PathNodeKind::Directory)),
            }
        );

        let wrong_kind = PathDirectoryListingError::WrongKind {
            logical_path: path("/logical"),
            expected: PathNodeKind::Directory,
            actual: PathNodeKind::RegularFile,
        };
        assert_ne!(
            wrong_kind,
            PathDirectoryListingError::WrongKind {
                logical_path: path("/logical"),
                expected: PathNodeKind::RegularFile,
                actual: PathNodeKind::RegularFile,
            }
        );
        assert_ne!(
            wrong_kind,
            PathDirectoryListingError::WrongKind {
                logical_path: path("/logical"),
                expected: PathNodeKind::Directory,
                actual: PathNodeKind::SpecialFile,
            }
        );

        let cycle_a = PathDirectoryListingError::from_resolution(
            path("/logical"),
            PathResolutionError::Cycle {
                namespace: host,
                requested_path: path("/outer-a"),
                chain: PathResolutionChain {
                    path_to: Arc::from([path("/prefix")]),
                    chain: Arc::from([path("/a"), path("/b")]),
                },
            },
        );
        let cycle_b = PathDirectoryListingError::from_resolution(
            path("/logical"),
            PathResolutionError::Cycle {
                namespace: materialized,
                requested_path: path("/outer-b"),
                chain: PathResolutionChain {
                    path_to: Arc::from([]),
                    chain: Arc::from([path("/other")]),
                },
            },
        );
        assert_eq!(cycle_a, cycle_b);
        assert_ne!(
            cycle_a,
            PathDirectoryListingError::InfiniteExpansion {
                logical_path: path("/logical"),
            }
        );

        let entries = PathDirectoryEntries::new([PathDirectoryEntry::new(
            PathDirectoryName::new("child").unwrap(),
            PathDirectoryEntryKind::File,
        )]);
        let present = PathOutcome::Complete(Ok::<_, PathDirectoryListingError>(
            PathDirectoryListing::Present(entries),
        ));
        assert!(PathDirectoryListingKey::equality(&present, &present));
        assert!(!PathDirectoryListingKey::equality(
            &present,
            &PathOutcome::Complete(Ok(PathDirectoryListing::Missing))
        ));
        assert!(!PathDirectoryListingKey::equality(
            &present,
            &PathOutcome::Complete(Err(left))
        ));
    }

    #[test]
    fn path_file_bytes_semantic_equality_is_field_complete_and_physical_identity_free() {
        let host = PathObservationNamespace::Host;
        let materialized =
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(41));
        let key = PathFileBytesKey::new(host, path("/logical"));
        assert_eq!(key.namespace(), host);
        assert_eq!(key.logical_path().as_path(), Path::new("/logical"));
        assert!(key.to_string().contains("path-file-bytes"));

        let io = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        let left_operational = PathResolutionError::Observation {
            namespace: host,
            requested_path: path("/outer-a"),
            demand: demand(host, "/physical-a", PathObservationOperation::FileBytes),
            error: io.clone(),
        };
        let right_operational = PathResolutionError::Observation {
            namespace: materialized,
            requested_path: path("/outer-b"),
            demand: demand(
                materialized,
                "/different-root/physical-b",
                PathObservationOperation::FileBytes,
            ),
            error: io.clone(),
        };
        let left = PathFileBytesError::from_resolution(path("/logical"), left_operational);
        let right = PathFileBytesError::from_resolution(path("/logical"), right_operational);
        assert!(left.semantic_eq(&right));
        assert_eq!(left, right);
        assert_eq!(left.logical_path().as_path(), Path::new("/logical"));

        let cycle_a = PathFileBytesError::from_resolution(
            path("/logical"),
            PathResolutionError::Cycle {
                namespace: host,
                requested_path: path("/outer-a"),
                chain: PathResolutionChain {
                    path_to: Arc::from([path("/prefix")]),
                    chain: Arc::from([path("/a"), path("/b")]),
                },
            },
        );
        let cycle_b = PathFileBytesError::from_resolution(
            path("/logical"),
            PathResolutionError::Cycle {
                namespace: materialized,
                requested_path: path("/outer-b"),
                chain: PathResolutionChain {
                    path_to: Arc::from([]),
                    chain: Arc::from([path("/other"), path("/order")]),
                },
            },
        );
        assert_eq!(cycle_a, cycle_b);

        let observation = PathFileBytesError::Observation {
            logical_path: path("/logical"),
            operation: PathObservationOperation::FileBytes,
            error: io.clone(),
        };
        for unequal in [
            PathFileBytesError::Observation {
                logical_path: path("/other"),
                operation: PathObservationOperation::FileBytes,
                error: io.clone(),
            },
            PathFileBytesError::Observation {
                logical_path: path("/logical"),
                operation: PathObservationOperation::ReadLink,
                error: io.clone(),
            },
            PathFileBytesError::Observation {
                logical_path: path("/logical"),
                operation: PathObservationOperation::FileBytes,
                error: PathObservationError::Io {
                    kind: PathIoErrorKind::TimedOut,
                    raw_os_error: Some(13),
                },
            },
            PathFileBytesError::Observation {
                logical_path: path("/logical"),
                operation: PathObservationOperation::FileBytes,
                error: PathObservationError::Io {
                    kind: PathIoErrorKind::PermissionDenied,
                    raw_os_error: Some(5),
                },
            },
        ] {
            assert!(!observation.semantic_eq(&unequal));
            assert_ne!(observation, unequal);
        }

        let inconsistent = PathFileBytesError::InconsistentState {
            logical_path: path("/logical"),
            operation: PathObservationOperation::FileBytes,
            before: Some(lstat(PathNodeKind::RegularFile)),
            after: None,
        };
        assert_ne!(
            inconsistent,
            PathFileBytesError::InconsistentState {
                logical_path: path("/logical"),
                operation: PathObservationOperation::FileBytes,
                before: Some(lstat(PathNodeKind::Directory)),
                after: None,
            }
        );
        assert_ne!(
            inconsistent,
            PathFileBytesError::InconsistentState {
                logical_path: path("/logical"),
                operation: PathObservationOperation::FileBytes,
                before: Some(lstat(PathNodeKind::RegularFile)),
                after: Some(lstat(PathNodeKind::RegularFile)),
            }
        );

        let theoretical_symlink_wrong_kind = PathFileBytesError::WrongKind {
            logical_path: path("/logical"),
            expected: PathNodeKind::RegularFile,
            actual: PathNodeKind::Symlink,
        };
        assert_ne!(
            theoretical_symlink_wrong_kind,
            PathFileBytesError::WrongKind {
                logical_path: path("/logical"),
                expected: PathNodeKind::Directory,
                actual: PathNodeKind::Symlink,
            }
        );
        assert_ne!(
            theoretical_symlink_wrong_kind,
            PathFileBytesError::WrongKind {
                logical_path: path("/logical"),
                expected: PathNodeKind::RegularFile,
                actual: PathNodeKind::Directory,
            }
        );
        assert_ne!(
            cycle_a,
            PathFileBytesError::InfiniteExpansion {
                logical_path: path("/logical"),
            }
        );

        let present = PathOutcome::Complete(Ok::<_, PathFileBytesError>(PathFileBytes::Present(
            Arc::from(&b"same"[..]),
        )));
        assert!(PathFileBytesKey::equality(&present, &present));
        assert!(!PathFileBytesKey::equality(
            &present,
            &PathOutcome::Complete(Ok(PathFileBytes::Missing))
        ));
        assert!(!PathFileBytesKey::equality(
            &present,
            &PathOutcome::Complete(Err(observation))
        ));
        let need = PathOutcome::<Result<PathFileBytes, PathFileBytesError>>::Need(
            NeedPathObservations::singleton(demand(
                host,
                "/physical",
                PathObservationOperation::FileBytes,
            )),
        );
        assert!(!PathFileBytesKey::validity(&need));
        assert!(!PathFileBytesKey::equality(&need, &need));
    }

    #[tokio::test]
    async fn path_directory_listing_cumulative_projection_is_total_and_exact() {
        let ns = PathObservationNamespace::Host;
        let present_entries = PathDirectoryEntries::new([
            PathDirectoryEntry::new(
                PathDirectoryName::new("z").unwrap(),
                PathDirectoryEntryKind::Directory,
            ),
            PathDirectoryEntry::new(
                PathDirectoryName::new("a").unwrap(),
                PathDirectoryEntryKind::File,
            ),
        ]);
        let present_listing = resolve_directory_script(
            ns,
            "/directory",
            &[
                present(ns, "/", PathNodeKind::Directory),
                present(ns, "/directory", PathNodeKind::Directory),
                directory_entries(
                    ns,
                    "/directory",
                    &[
                        ("z", PathDirectoryEntryKind::Directory),
                        ("a", PathDirectoryEntryKind::File),
                    ],
                ),
            ],
        )
        .await
        .unwrap();
        assert_eq!(
            present_listing,
            PathDirectoryListing::Present(present_entries)
        );

        assert_eq!(
            resolve_directory_script(ns, "/directory", &[missing(ns, "/")])
                .await
                .unwrap(),
            PathDirectoryListing::Missing
        );
        assert_eq!(
            resolve_directory_script(
                ns,
                "/directory",
                &[
                    present(ns, "/", PathNodeKind::Directory),
                    missing(ns, "/directory"),
                ],
            )
            .await
            .unwrap(),
            PathDirectoryListing::Missing
        );
        assert_eq!(
            resolve_directory_script(
                ns,
                "/file/child",
                &[
                    present(ns, "/", PathNodeKind::Directory),
                    present(ns, "/file", PathNodeKind::RegularFile),
                ],
            )
            .await
            .unwrap(),
            PathDirectoryListing::Missing
        );

        for (logical, kind) in [
            ("/file", PathNodeKind::RegularFile),
            ("/special", PathNodeKind::SpecialFile),
        ] {
            assert_eq!(
                resolve_directory_script(
                    ns,
                    logical,
                    &[
                        present(ns, "/", PathNodeKind::Directory),
                        present(ns, logical, kind),
                    ],
                )
                .await
                .unwrap_err(),
                PathDirectoryListingError::WrongKind {
                    logical_path: path(logical),
                    expected: PathNodeKind::Directory,
                    actual: kind,
                }
            );
        }

        let linked = resolve_directory_script(
            ns,
            "/link",
            &[
                present(ns, "/", PathNodeKind::Directory),
                present(ns, "/link", PathNodeKind::Symlink),
                read_link(ns, "/link", "/target"),
                present(ns, "/target", PathNodeKind::Directory),
                directory_entries(ns, "/target", &[("child", PathDirectoryEntryKind::Symlink)]),
            ],
        )
        .await
        .unwrap();
        assert!(matches!(linked, PathDirectoryListing::Present(_)));
        assert_eq!(
            resolve_directory_script(
                ns,
                "/link",
                &[
                    present(ns, "/", PathNodeKind::Directory),
                    present(ns, "/link", PathNodeKind::Symlink),
                    read_link_result(ns, "/link", PathOperationResult::Missing),
                ],
            )
            .await
            .unwrap_err(),
            PathDirectoryListingError::InconsistentState {
                logical_path: path("/link"),
                operation: PathObservationOperation::ReadLink,
                before: Some(lstat(PathNodeKind::Symlink)),
                after: None,
            }
        );

        let io = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        assert_eq!(
            resolve_directory_script(
                ns,
                "/directory",
                &[
                    present(ns, "/", PathNodeKind::Directory),
                    lstat_error(ns, "/directory", io.clone()),
                ],
            )
            .await
            .unwrap_err(),
            PathDirectoryListingError::Observation {
                logical_path: path("/directory"),
                operation: PathObservationOperation::Lstat,
                error: io.clone(),
            }
        );
        assert_eq!(
            resolve_directory_script(
                ns,
                "/directory",
                &[
                    present(ns, "/", PathNodeKind::Directory),
                    present(ns, "/directory", PathNodeKind::Directory),
                    directory_entries_result(
                        ns,
                        "/directory",
                        PathOperationResult::Error(io.clone()),
                    ),
                ],
            )
            .await
            .unwrap_err(),
            PathDirectoryListingError::Observation {
                logical_path: path("/directory"),
                operation: PathObservationOperation::DirectoryEntries,
                error: io.clone(),
            }
        );
        assert_eq!(
            resolve_directory_script(
                ns,
                "/directory",
                &[
                    present(ns, "/", PathNodeKind::Directory),
                    present(ns, "/directory", PathNodeKind::Directory),
                    directory_entries_result(ns, "/directory", PathOperationResult::Missing,),
                ],
            )
            .await
            .unwrap_err(),
            PathDirectoryListingError::InconsistentState {
                logical_path: path("/directory"),
                operation: PathObservationOperation::DirectoryEntries,
                before: Some(lstat(PathNodeKind::Directory)),
                after: None,
            }
        );
    }

    #[tokio::test]
    async fn path_file_bytes_cumulative_projection_is_total_and_exact() {
        let ns = PathObservationNamespace::Host;
        let regular = resolve_bytes_script(
            ns,
            "/file",
            &[
                present(ns, "/", PathNodeKind::Directory),
                present(ns, "/file", PathNodeKind::RegularFile),
                file_bytes(ns, "/file", b"bytes"),
            ],
        )
        .await
        .unwrap();
        assert_eq!(regular, PathFileBytes::Present(Arc::from(&b"bytes"[..])));

        assert_eq!(
            resolve_bytes_script(ns, "/file", &[missing(ns, "/")])
                .await
                .unwrap(),
            PathFileBytes::Missing
        );

        for (logical, kind) in [
            ("/directory", PathNodeKind::Directory),
            ("/special", PathNodeKind::SpecialFile),
        ] {
            let error = resolve_bytes_script(
                ns,
                logical,
                &[
                    present(ns, "/", PathNodeKind::Directory),
                    present(ns, logical, kind),
                ],
            )
            .await
            .unwrap_err();
            assert_eq!(
                error,
                PathFileBytesError::WrongKind {
                    logical_path: path(logical),
                    expected: PathNodeKind::RegularFile,
                    actual: kind,
                }
            );
        }

        let io = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        let lstat_error = resolve_bytes_script(
            ns,
            "/file",
            &[
                present(ns, "/", PathNodeKind::Directory),
                lstat_error(ns, "/file", io.clone()),
            ],
        )
        .await
        .unwrap_err();
        assert_eq!(
            lstat_error,
            PathFileBytesError::Observation {
                logical_path: path("/file"),
                operation: PathObservationOperation::Lstat,
                error: io.clone(),
            }
        );

        let file_error = resolve_bytes_script(
            ns,
            "/file",
            &[
                present(ns, "/", PathNodeKind::Directory),
                present(ns, "/file", PathNodeKind::RegularFile),
                file_bytes_result(ns, "/file", PathOperationResult::Error(io.clone())),
            ],
        )
        .await
        .unwrap_err();
        assert_eq!(
            file_error,
            PathFileBytesError::Observation {
                logical_path: path("/file"),
                operation: PathObservationOperation::FileBytes,
                error: io.clone(),
            }
        );

        let file_missing = resolve_bytes_script(
            ns,
            "/file",
            &[
                present(ns, "/", PathNodeKind::Directory),
                present(ns, "/file", PathNodeKind::RegularFile),
                file_bytes_result(ns, "/file", PathOperationResult::Missing),
            ],
        )
        .await
        .unwrap_err();
        assert_eq!(
            file_missing,
            PathFileBytesError::InconsistentState {
                logical_path: path("/file"),
                operation: PathObservationOperation::FileBytes,
                before: Some(lstat(PathNodeKind::RegularFile)),
                after: None,
            }
        );

        let readlink_missing = resolve_bytes_script(
            ns,
            "/link",
            &[
                present(ns, "/", PathNodeKind::Directory),
                present(ns, "/link", PathNodeKind::Symlink),
                read_link_result(ns, "/link", PathOperationResult::Missing),
            ],
        )
        .await
        .unwrap_err();
        assert_eq!(
            readlink_missing,
            PathFileBytesError::InconsistentState {
                logical_path: path("/link"),
                operation: PathObservationOperation::ReadLink,
                before: Some(lstat(PathNodeKind::Symlink)),
                after: None,
            }
        );

        assert_eq!(
            resolve_bytes_script(
                ns,
                "/self",
                &[
                    present(ns, "/", PathNodeKind::Directory),
                    present(ns, "/self", PathNodeKind::Symlink),
                    read_link(ns, "/self", "self"),
                ],
            )
            .await
            .unwrap_err(),
            PathFileBytesError::Cycle {
                logical_path: path("/self"),
            }
        );
        assert_eq!(
            resolve_bytes_script(
                ns,
                "/prefix",
                &[
                    present(ns, "/", PathNodeKind::Directory),
                    present(ns, "/prefix", PathNodeKind::Symlink),
                    read_link(ns, "/prefix", "a"),
                    present(ns, "/a", PathNodeKind::Symlink),
                    read_link(ns, "/a", "a/child"),
                ],
            )
            .await
            .unwrap_err(),
            PathFileBytesError::InfiniteExpansion {
                logical_path: path("/prefix"),
            }
        );
    }

    #[tokio::test]
    async fn path_file_bytes_prunes_metadata_route_instance_and_restores_operational_value() {
        let host = PathObservationNamespace::Host;
        let materialized =
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(7));
        let metadata_one = PathLstat::new(PathNodeKind::RegularFile, 1, 2, 3, 4, 0o644);
        let metadata_two = PathLstat::new(PathNodeKind::RegularFile, 2, 5, 6, 7, 0o600);
        let operational_count = Arc::new(AtomicUsize::new(0));
        let semantic_count = Arc::new(AtomicUsize::new(0));
        let operational_counter = CounterKey {
            kind: CounterKind::Operational,
            counter: operational_count,
        };
        let semantic_counter = CounterKey {
            kind: CounterKind::Semantic,
            counter: semantic_count,
        };
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let transaction = dice.updater().commit().await;

        let script = linked_file_script(
            host,
            "/a",
            metadata_one,
            PathOperationResult::Present(Arc::from(&b"same"[..])),
        );
        let mut transaction = update_projection_state(transaction, host, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (1, 1)
        );
        let first_operational = operational_projection(&mut transaction).await.unwrap();
        let first_semantic = semantic_projection(&mut transaction).await.unwrap();
        assert_eq!(
            first_semantic,
            PathFileBytes::Present(Arc::from(&b"same"[..]))
        );

        let script = linked_file_script(
            host,
            "/a",
            metadata_two,
            PathOperationResult::Present(Arc::from(&b"same"[..])),
        );
        transaction = update_projection_state(transaction, host, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (2, 1)
        );

        let script = linked_file_script(
            host,
            "/b",
            metadata_two,
            PathOperationResult::Present(Arc::from(&b"same"[..])),
        );
        transaction = update_projection_state(transaction, host, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (3, 1)
        );
        let retargeted = operational_projection(&mut transaction).await.unwrap();
        assert_eq!(retargeted.real_path().as_path(), Path::new("/b"));
        assert_paths(retargeted.route(), &["/entry", "/b"]);
        assert_symlinks(&retargeted, &[("/entry", "/b")]);

        let script = linked_file_script(
            materialized,
            "/b",
            metadata_two,
            PathOperationResult::Present(Arc::from(&b"same"[..])),
        );
        transaction = update_projection_state(transaction, materialized, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (4, 1)
        );

        let script = linked_file_script(
            host,
            "/a",
            metadata_one,
            PathOperationResult::Present(Arc::from(&b"same"[..])),
        );
        transaction = update_projection_state(transaction, host, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (5, 1)
        );
        let restored_operational = operational_projection(&mut transaction).await.unwrap();
        let restored_semantic = semantic_projection(&mut transaction).await.unwrap();
        assert_eq!(restored_operational, first_operational);
        assert_eq!(restored_semantic, first_semantic);
    }

    #[tokio::test]
    async fn path_file_bytes_prunes_equal_typed_errors_but_retains_io_fields() {
        let host = PathObservationNamespace::Host;
        let materialized =
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(8));
        let metadata = lstat(PathNodeKind::RegularFile);
        let operational_counter = CounterKey {
            kind: CounterKind::Operational,
            counter: Arc::new(AtomicUsize::new(0)),
        };
        let semantic_counter = CounterKey {
            kind: CounterKind::Semantic,
            counter: Arc::new(AtomicUsize::new(0)),
        };
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let transaction = dice.updater().commit().await;
        let denied = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };

        let script = linked_file_script(
            host,
            "/a",
            metadata,
            PathOperationResult::Error(denied.clone()),
        );
        let mut transaction = update_projection_state(transaction, host, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (1, 1)
        );
        let first_error = semantic_projection(&mut transaction).await.unwrap_err();

        let script = linked_file_script(
            host,
            "/b",
            metadata,
            PathOperationResult::Error(denied.clone()),
        );
        transaction = update_projection_state(transaction, host, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (2, 1)
        );
        assert_eq!(
            semantic_projection(&mut transaction).await.unwrap_err(),
            first_error
        );

        let script = linked_file_script(
            materialized,
            "/b",
            metadata,
            PathOperationResult::Error(denied.clone()),
        );
        transaction = update_projection_state(transaction, materialized, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (3, 1)
        );

        let timed_out = PathObservationError::Io {
            kind: PathIoErrorKind::TimedOut,
            raw_os_error: Some(13),
        };
        let script = linked_file_script(
            materialized,
            "/b",
            metadata,
            PathOperationResult::Error(timed_out),
        );
        transaction = update_projection_state(transaction, materialized, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (3, 2)
        );

        let different_raw = PathObservationError::Io {
            kind: PathIoErrorKind::TimedOut,
            raw_os_error: Some(110),
        };
        let script = linked_file_script(
            materialized,
            "/b",
            metadata,
            PathOperationResult::Error(different_raw.clone()),
        );
        transaction = update_projection_state(transaction, materialized, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (3, 3)
        );
        assert_eq!(
            semantic_projection(&mut transaction).await.unwrap_err(),
            PathFileBytesError::Observation {
                logical_path: path("/entry"),
                operation: PathObservationOperation::FileBytes,
                error: different_raw,
            }
        );
    }

    #[tokio::test]
    async fn path_file_bytes_prunes_equal_not_a_link_errors_and_invalidates_io_transitions() {
        let host = PathObservationNamespace::Host;
        let materialized =
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(42));
        let operational_counter = CounterKey {
            kind: CounterKind::Operational,
            counter: Arc::new(AtomicUsize::new(0)),
        };
        let semantic_counter = CounterKey {
            kind: CounterKind::Semantic,
            counter: Arc::new(AtomicUsize::new(0)),
        };
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let transaction = dice.updater().commit().await;
        let readlink_error_script = |namespace, error| {
            vec![
                present(namespace, "/", PathNodeKind::Directory),
                present(namespace, "/entry", PathNodeKind::Symlink),
                read_link_result(namespace, "/entry", PathOperationResult::Error(error)),
            ]
        };

        let script = readlink_error_script(host, PathObservationError::NotALink);
        let mut transaction = update_projection_state(transaction, host, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (1, 1)
        );
        let first = semantic_projection(&mut transaction).await.unwrap_err();
        assert_eq!(
            first,
            PathFileBytesError::Observation {
                logical_path: path("/entry"),
                operation: PathObservationOperation::ReadLink,
                error: PathObservationError::NotALink,
            }
        );

        let script = readlink_error_script(materialized, PathObservationError::NotALink);
        transaction = update_projection_state(transaction, materialized, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (2, 1)
        );
        assert_eq!(
            semantic_projection(&mut transaction).await.unwrap_err(),
            first
        );

        let io = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        let script = readlink_error_script(materialized, io.clone());
        transaction = update_projection_state(transaction, materialized, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (3, 2)
        );
        assert_eq!(
            semantic_projection(&mut transaction).await.unwrap_err(),
            PathFileBytesError::Observation {
                logical_path: path("/entry"),
                operation: PathObservationOperation::ReadLink,
                error: io.clone(),
            }
        );

        let script = readlink_error_script(materialized, PathObservationError::NotALink);
        transaction = update_projection_state(transaction, materialized, "/entry", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (4, 3)
        );
        assert_eq!(
            semantic_projection(&mut transaction).await.unwrap_err(),
            first
        );
    }

    #[tokio::test]
    async fn path_file_bytes_lifecycle_has_exact_operational_and_semantic_counts() {
        let ns = PathObservationNamespace::Host;
        let metadata = lstat(PathNodeKind::RegularFile);
        let operational_counter = CounterKey {
            kind: CounterKind::Operational,
            counter: Arc::new(AtomicUsize::new(0)),
        };
        let semantic_counter = CounterKey {
            kind: CounterKind::Semantic,
            counter: Arc::new(AtomicUsize::new(0)),
        };
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let transaction = dice.updater().commit().await;

        let script = direct_file_script(
            ns,
            PathOperationResult::Present(metadata),
            Some(PathOperationResult::Present(Arc::from(&b"A"[..]))),
        );
        let mut transaction = update_projection_state(transaction, ns, "/file", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (1, 1)
        );
        let first = semantic_projection(&mut transaction).await;
        assert_eq!(first, Ok(PathFileBytes::Present(Arc::from(&b"A"[..]))));

        let script = direct_file_script(
            ns,
            PathOperationResult::Present(metadata),
            Some(PathOperationResult::Present(Arc::from(&b"B"[..]))),
        );
        transaction = update_projection_state(transaction, ns, "/file", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (1, 2)
        );
        let second = semantic_projection(&mut transaction).await;
        assert_eq!(second, Ok(PathFileBytes::Present(Arc::from(&b"B"[..]))));
        assert_ne!(first, second);

        let script = direct_file_script(ns, PathOperationResult::Missing, None);
        transaction = update_projection_state(transaction, ns, "/file", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (2, 3)
        );
        let third = semantic_projection(&mut transaction).await;
        assert_eq!(third, Ok(PathFileBytes::Missing));
        assert_ne!(second, third);

        let io = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        let script = direct_file_script(
            ns,
            PathOperationResult::Present(metadata),
            Some(PathOperationResult::Error(io.clone())),
        );
        transaction = update_projection_state(transaction, ns, "/file", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (3, 4)
        );
        let fourth = semantic_projection(&mut transaction).await;
        assert_eq!(
            fourth,
            Err(PathFileBytesError::Observation {
                logical_path: path("/file"),
                operation: PathObservationOperation::FileBytes,
                error: io.clone(),
            })
        );
        assert_ne!(third, fourth);

        let script = direct_file_script(
            ns,
            PathOperationResult::Present(metadata),
            Some(PathOperationResult::Present(Arc::from(&b"A"[..]))),
        );
        transaction = update_projection_state(transaction, ns, "/file", &script).await;
        assert_eq!(
            run_projection_counters(&mut transaction, &operational_counter, &semantic_counter)
                .await,
            (3, 5)
        );
        let restored = semantic_projection(&mut transaction).await;
        assert_eq!(restored, first);
        assert_ne!(fourth, restored);
    }

    #[tokio::test]
    async fn cancelled_path_dependency_propagates_and_recovers() {
        use std::any::Any;
        use std::future::Future;
        use std::future::poll_fn;
        use std::panic::AssertUnwindSafe;
        use std::panic::catch_unwind;
        use std::pin::Pin;
        use std::task::Poll;

        use dice_futures::spawner::Spawner;
        use tokio::task::JoinHandle;

        #[derive(Default)]
        struct CancelFirstDependency {
            spawns: AtomicUsize,
            panics: Arc<AtomicUsize>,
        }

        type TaskResult = Box<dyn Any + Send>;

        impl Spawner<UserComputationData> for CancelFirstDependency {
            fn spawn(
                &self,
                _: &UserComputationData,
                mut task: Pin<Box<dyn Future<Output = TaskResult> + Send>>,
            ) -> JoinHandle<TaskResult> {
                // The new resolver starts one worker, then requests its first
                // observation on a second worker with an empty live cache.
                let cancel = self.spawns.fetch_add(1, Ordering::Relaxed) == 1;
                let panics = self.panics.clone();
                tokio::spawn(async move {
                    if cancel {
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

        let namespace = PathObservationNamespace::Host;
        let script = direct_file_script(
            namespace,
            PathOperationResult::Present(lstat(PathNodeKind::RegularFile)),
            None,
        );
        let epoch = PathObservationEpoch::new(script).unwrap();
        let spawner = Arc::new(CancelFirstDependency::default());
        let dice = Dice::builder().build(DetectCycles::Disabled);
        let mut updater = dice.updater_with_data(UserComputationData {
            spawner: spawner.clone(),
            ..UserComputationData::default()
        });
        updater
            .changed_to([(PathObservationEpochKey, epoch)])
            .unwrap();
        let mut transaction = updater.commit().await;
        let key = ResolvedPathKey::new(namespace, path("/file"));
        let error = transaction.compute(&key).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "The evaluation of this key was cancelled: HandleDropped"
        );
        assert_eq!(spawner.panics.load(Ordering::Relaxed), 0);

        let recovered = transaction.compute(&key).await.unwrap();
        assert!(matches!(recovered, PathOutcome::Complete(Ok(_))));
        let reused = transaction.compute(&key).await.unwrap();
        assert!(ResolvedPathKey::equality(&recovered, &reused));
    }

    #[cfg(windows)]
    #[test]
    fn path_resolution_preserves_windows_roots() {
        assert_eq!(
            super::filesystem_root(Path::new(r"C:\workspace\file")),
            PathBuf::from(r"C:\")
        );
        assert_eq!(
            super::filesystem_root(Path::new(r"\\server\share\workspace")),
            PathBuf::from(r"\\server\share\")
        );
        assert_eq!(
            super::filesystem_root(Path::new(r"\\?\C:\workspace\file")),
            PathBuf::from(r"\\?\C:\")
        );
    }

    async fn observed_script(logical_path: &str, script: &[ScriptEntry]) -> ObservedResolvedPath {
        let injected = PathObservationEpoch::new(
            script
                .iter()
                .map(|(demand, result)| (demand.dupe(), result.dupe())),
        )
        .unwrap();
        let key =
            ResolvedPathObservationKey::new(PathObservationNamespace::Host, path(logical_path));
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        updater
            .changed_to(vec![(PathObservationEpochKey, injected.dupe())])
            .unwrap();
        let complete = updater.commit().await.compute(&key).await.unwrap();
        assert!(ResolvedPathObservationKey::validity(&complete));
        assert!(ResolvedPathObservationKey::equality(&complete, &complete));
        let PathOutcome::Complete(Ok(observed)) = complete else {
            panic!("full observed-resolution script must complete with a carrier");
        };
        assert_eq!(observed.observations().observations().len(), script.len());
        for (demand, expected) in injected.observations() {
            let retained = observed
                .observations()
                .observations()
                .get(demand)
                .expect("every injected observation is retained");
            assert!(Arc::ptr_eq(expected, retained));
        }
        observed
    }

    #[tokio::test]
    async fn observed_resolution_retains_complete_error_frontiers() {
        let ns = PathObservationNamespace::Host;
        let io = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        let inconsistent = observed_script(
            "/bad",
            &[
                host_root(),
                present(ns, "/bad", PathNodeKind::Symlink),
                read_link_result(ns, "/bad", PathOperationResult::Missing),
            ],
        )
        .await;
        assert!(matches!(
            inconsistent.result(),
            Err(PathResolutionError::InconsistentState { .. })
        ));
        let observation = observed_script(
            "/file/child",
            &[host_root(), lstat_error(ns, "/file", io.clone())],
        )
        .await;
        assert!(matches!(
            observation.result(),
            Err(PathResolutionError::Observation { error, .. }) if *error == io
        ));
        let cycle = observed_script(
            "/self",
            &[
                host_root(),
                present(ns, "/self", PathNodeKind::Symlink),
                read_link(ns, "/self", "self"),
            ],
        )
        .await;
        assert!(matches!(
            cycle.result(),
            Err(PathResolutionError::Cycle { .. })
        ));
        let expansion = observed_script(
            "/prefix",
            &[
                host_root(),
                present(ns, "/prefix", PathNodeKind::Symlink),
                read_link(ns, "/prefix", "a"),
                present(ns, "/a", PathNodeKind::Symlink),
                read_link(ns, "/a", "a/child"),
            ],
        )
        .await;
        assert!(matches!(
            expansion.result(),
            Err(PathResolutionError::InfiniteExpansion { .. })
        ));
    }

    #[test]
    fn observed_resolution_assembly_returns_typed_outer_errors() {
        let ns = PathObservationNamespace::Host;
        let key_demand = demand(ns, "/bad", PathObservationOperation::Lstat);
        let semantic = || -> Result<ResolvedPath, PathResolutionError> {
            Err(PathResolutionError::Observation {
                namespace: ns,
                requested_path: path("/bad"),
                demand: key_demand.dupe(),
                error: PathObservationError::NotALink,
            })
        };
        let mismatch = PathOutcome::Complete(assemble_observed_resolution(
            semantic(),
            vec![(
                key_demand.dupe(),
                Arc::new(PathObservationResult::ReadLink(
                    PathOperationResult::Missing,
                )),
            )],
        ));
        assert!(matches!(
            mismatch,
            PathOutcome::Complete(Err(ObservedPathFrontierError::Epoch(
                PathObservationEpochError::OperationMismatch { .. }
            )))
        ));
        assert!(ResolvedPathObservationKey::validity(&mismatch));
        assert!(ResolvedPathObservationKey::equality(&mismatch, &mismatch));

        let (_, regular) = present(ns, "/bad", PathNodeKind::RegularFile);
        let (_, special) = present(ns, "/bad", PathNodeKind::SpecialFile);
        let conflict = PathOutcome::Complete(assemble_observed_resolution(
            semantic(),
            vec![
                (key_demand.dupe(), Arc::new(regular)),
                (key_demand, Arc::new(special)),
            ],
        ));
        assert!(matches!(
            conflict,
            PathOutcome::Complete(Err(ObservedPathFrontierError::Epoch(
                PathObservationEpochError::ConflictingDemand(_)
            )))
        ));
        assert!(ResolvedPathObservationKey::validity(&conflict));
        assert!(ResolvedPathObservationKey::equality(&conflict, &conflict));
    }

    #[tokio::test]
    async fn host_parent_traversal_preserves_symlink_route_and_terminal_lstat() {
        let ns = PathObservationNamespace::Host;
        let terminal = PathLstat::new(PathNodeKind::Directory, 17, 18, 19, 20, 0o711);
        let direct_parent = PathLstat::new(PathNodeKind::Directory, 3, 4, 5, 6, 0o700);
        let directory = DirectoryTraversalWitness::new(2, 6, 0o040700, 9, 10, 11, true);
        let exact_parent = observed_lstat(ns, "/real", PathOperationResult::Present(direct_parent));
        let script = [
            observed_traversal(
                "/",
                PathOperationResult::Present(DirectoryTraversalObservation::ExactLstat(lstat(
                    PathNodeKind::Directory,
                ))),
            ),
            observed_traversal(
                "/alias",
                PathOperationResult::Present(DirectoryTraversalObservation::ExactLstat(lstat(
                    PathNodeKind::Symlink,
                ))),
            ),
            read_link(ns, "/alias", "/real"),
            observed_traversal(
                "/real",
                PathOperationResult::Present(DirectoryTraversalObservation::Directory(directory)),
            ),
            observed_lstat(ns, "/real/leaf", PathOperationResult::Present(terminal)),
        ];
        let mut builder = Dice::builder();
        builder.set(DirectoryTraversalCapability::new());
        let dice = builder.build(DetectCycles::Enabled);
        let key = ResolvedPathObservationKey::new(ns, path("/alias/leaf"));
        let mut transaction = dice.updater().commit().await;
        for prefix in 0..=script.len() {
            let epoch = PathObservationEpoch::new(
                script[..prefix]
                    .iter()
                    .chain([&exact_parent])
                    .map(|(demand, result)| (demand.dupe(), result.dupe())),
            )
            .unwrap();
            let mut updater = transaction.into_updater();
            inject_path_observation_inputs(&mut updater, &epoch, []).unwrap();
            transaction = updater.commit().await;
            let result = transaction.compute(&key).await.unwrap();
            if let Some((next, _)) = script.get(prefix) {
                let PathOutcome::Need(need) = result else {
                    panic!("expected pending observation {next:?}");
                };
                assert_eq!(need.demands(), &[next.dupe()]);
                continue;
            }
            let PathOutcome::Complete(Ok(observed)) = result else {
                panic!("complete mixed observations must resolve");
            };
            let resolved = observed.result().as_ref().unwrap();
            assert_complete(
                resolved,
                ns,
                "/alias/leaf",
                "/real/leaf",
                ResolvedPathState::Present(terminal),
                &["/alias/leaf", "/real/leaf"],
            );
            assert_symlinks(resolved, &[("/alias", "/real")]);
            assert_eq!(resolved.content_origin().namespace(), ns);
            assert!(resolved.content_origin().anchor().is_none());
            let expected = PathObservationEpoch::new(script.clone()).unwrap();
            assert_eq!(observed.observations(), &expected);
            assert_eq!(
                epoch.observations().len(),
                expected.observations().len() + 1
            );
        }
        let direct = transaction
            .compute(&ResolvedPathObservationKey::new(ns, path("/real")))
            .await
            .unwrap();
        let PathOutcome::Complete(Ok(direct)) = direct else {
            panic!("the direct path must consume its own Lstat observation");
        };
        assert_eq!(
            direct.result().as_ref().unwrap().state(),
            ResolvedPathState::Present(direct_parent)
        );
        assert!(direct.observations().get(&exact_parent.0).is_some());
        assert!(direct.observations().get(&script[3].0).is_none());
    }

    #[tokio::test]
    async fn host_parent_traversal_requires_requested_per_demand_capability() {
        for (capability, per_demand, namespace) in [
            (true, false, PathObservationNamespace::Host),
            (false, true, PathObservationNamespace::Host),
            (
                true,
                true,
                PathObservationNamespace::Materialization(PathObservationInstanceId::new(8)),
            ),
        ] {
            let mut builder = Dice::builder();
            if capability {
                builder.set(DirectoryTraversalCapability::new());
            }
            let dice = builder.build(DetectCycles::Enabled);
            let mut updater = dice.updater();
            if per_demand {
                inject_path_observation_inputs(&mut updater, &PathObservationEpoch::empty(), [])
                    .unwrap();
            }
            let mut transaction = updater.commit().await;
            let PathOutcome::Need(need) = transaction
                .compute(&ResolvedPathKey::new(namespace, path("/parent/leaf")))
                .await
                .unwrap()
            else {
                panic!("the root Lstat must be requested");
            };
            assert_eq!(
                need.demands(),
                &[demand(namespace, "/", PathObservationOperation::Lstat)]
            );
        }
    }

    #[tokio::test]
    async fn host_parent_traversal_preserves_missing_and_exact_child_access_error() {
        let ns = PathObservationNamespace::Host;
        let denied = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        let directory = |searchable| {
            DirectoryTraversalObservation::Directory(DirectoryTraversalWitness::new(
                1, 2, 0o040644, 3, 4, 5, searchable,
            ))
        };
        for parent in [
            PathOperationResult::Missing,
            PathOperationResult::Present(DirectoryTraversalObservation::ExactLstat(lstat(
                PathNodeKind::RegularFile,
            ))),
            PathOperationResult::Present(directory(false)),
        ] {
            let use_child = matches!(
                parent,
                PathOperationResult::Present(DirectoryTraversalObservation::Directory(_))
            );
            let mut script = vec![
                observed_traversal("/", PathOperationResult::Present(directory(true))),
                observed_traversal("/parent", parent),
            ];
            let child = lstat_error(ns, "/parent/leaf", denied.clone());
            if use_child {
                script.push(child.clone());
            }
            let mut builder = Dice::builder();
            builder.set(DirectoryTraversalCapability::new());
            let dice = builder.build(DetectCycles::Enabled);
            let mut updater = dice.updater();
            let epoch = PathObservationEpoch::new(script).unwrap();
            inject_path_observation_inputs(&mut updater, &epoch, []).unwrap();
            let mut transaction = updater.commit().await;
            let PathOutcome::Complete(result) = transaction
                .compute(&ResolvedPathKey::new(ns, path("/parent/leaf")))
                .await
                .unwrap()
            else {
                panic!("the modeled parent and child observations must complete");
            };
            if use_child {
                assert_eq!(
                    result.unwrap_err(),
                    PathResolutionError::Observation {
                        namespace: ns,
                        requested_path: path("/parent/leaf"),
                        demand: child.0,
                        error: denied.clone(),
                    }
                );
            } else {
                assert_eq!(result.unwrap().state(), ResolvedPathState::Missing);
            }
        }
    }

    #[tokio::test]
    async fn observed_resolution_retains_exact_symlink_frontier_after_need() {
        let script = linked_file_script(
            PathObservationNamespace::Host,
            "/target",
            lstat(PathNodeKind::RegularFile),
            PathOperationResult::Present(Arc::from(&b"bytes"[..])),
        );
        let resolution = &script[..4];
        let key = ResolvedPathObservationKey::new(PathObservationNamespace::Host, path("/entry"));
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut updater = dice.updater();
        updater
            .changed_to(vec![(
                PathObservationEpochKey,
                PathObservationEpoch::empty(),
            )])
            .unwrap();
        let mut transaction = updater.commit().await;
        let need = transaction.compute(&key).await.unwrap();
        assert!(matches!(need, PathOutcome::Need(_)));
        assert!(!ResolvedPathObservationKey::validity(&need));

        let mut updater = transaction.into_updater();
        updater
            .changed_to(vec![(
                PathObservationEpochKey,
                PathObservationEpoch::new(
                    resolution
                        .iter()
                        .map(|(demand, result)| (demand.dupe(), result.dupe())),
                )
                .unwrap(),
            )])
            .unwrap();
        let complete = updater.commit().await.compute(&key).await.unwrap();
        let PathOutcome::Complete(Ok(observed)) = &complete else {
            panic!("full observed-resolution script must complete successfully");
        };
        assert!(matches!(
            observed.result(),
            Ok(resolved) if resolved.real_path() == &path("/target")
        ));
        assert_eq!(
            observed.observations().observations().len(),
            resolution.len()
        );
        assert!(ResolvedPathObservationKey::validity(&complete));
        assert!(ResolvedPathObservationKey::equality(&complete, &complete));
    }

    #[derive(Default)]
    struct ObservedListingTracker {
        legacy: AtomicUsize,
        observed_resolution: AtomicUsize,
        observation_demands: AtomicUsize,
    }

    impl ActivationTracker for ObservedListingTracker {
        fn key_activated(
            &self,
            key: &DynKey,
            _dependencies: &mut dyn Iterator<Item = &DynKey>,
            _activation: ActivationData,
        ) {
            if key.downcast_ref::<PathDirectoryListingKey>().is_some()
                || key.downcast_ref::<ResolvedPathKey>().is_some()
            {
                self.legacy.fetch_add(1, Ordering::SeqCst);
            } else if key.downcast_ref::<ResolvedPathObservationKey>().is_some() {
                self.observed_resolution.fetch_add(1, Ordering::SeqCst);
            } else if key.downcast_ref::<crate::PathObservationKey>().is_some() {
                self.observation_demands.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    async fn observed_listing(
        dice: &Arc<Dice>,
        tracker: &Arc<ObservedListingTracker>,
        observations: PathObservationEpoch,
    ) -> <PathDirectoryListingObservationKey as Key>::Value {
        let mut updater = dice.updater_with_data(UserComputationData {
            activation_tracker: Some(tracker.dupe() as Arc<dyn ActivationTracker>),
            ..Default::default()
        });
        updater
            .changed_to(vec![(PathObservationEpochKey, observations)])
            .unwrap();
        updater
            .commit()
            .await
            .compute(&PathDirectoryListingObservationKey::new(
                PathObservationNamespace::Host,
                path("/directory"),
            ))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn observed_directory_listing_retains_exact_arcs_without_legacy_activation() {
        let ns = PathObservationNamespace::Host;
        let epoch_a = PathObservationEpoch::new([
            host_root(),
            present(ns, "/directory", PathNodeKind::Directory),
            directory_entries(ns, "/directory", &[("a", PathDirectoryEntryKind::File)]),
        ])
        .unwrap();
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let tracker = Arc::new(ObservedListingTracker::default());
        let first = observed_listing(&dice, &tracker, epoch_a.dupe()).await;
        let PathOutcome::Complete(Ok(observed)) = &first else {
            panic!("observed listing must complete");
        };
        let result = observed.result();
        assert!(matches!(result, Ok(PathDirectoryListing::Present(_))));
        for (demand, expected) in epoch_a.observations() {
            assert!(Arc::ptr_eq(
                expected,
                observed.observations().observations().get(demand).unwrap()
            ));
        }
        assert_eq!(tracker.observation_demands.load(Ordering::SeqCst), 3);
        assert!(PathDirectoryListingObservationKey::validity(&first));
        let eq = PathDirectoryListingObservationKey::equality;
        let warm = observed_listing(&dice, &tracker, epoch_a.dupe()).await;
        assert!(eq(&warm, &first));
        let changed = observed_listing(
            &dice,
            &tracker,
            PathObservationEpoch::new([
                host_root(),
                present(ns, "/directory", PathNodeKind::Directory),
                directory_entries(ns, "/directory", &[("b", PathDirectoryEntryKind::File)]),
            ])
            .unwrap(),
        )
        .await;
        assert!(!eq(&changed, &first));
        let restored = observed_listing(&dice, &tracker, epoch_a).await;
        assert!(eq(&restored, &first));
        let need = observed_listing(&dice, &tracker, PathObservationEpoch::empty()).await;
        assert!(matches!(need, PathOutcome::Need(_)));
        assert!(!PathDirectoryListingObservationKey::validity(&need));
        assert!(!eq(&need, &need));
        assert_eq!(tracker.legacy.load(Ordering::SeqCst), 0);
        assert!(tracker.observed_resolution.load(Ordering::SeqCst) > 0);
    }

    #[tokio::test]
    async fn observed_directory_listing_preserves_errors_and_outer_polarity() {
        let ns = PathObservationNamespace::Host;
        let file = present(ns, "/directory", PathNodeKind::RegularFile);
        let io = PathObservationError::Io {
            kind: PathIoErrorKind::PermissionDenied,
            raw_os_error: Some(13),
        };
        let cases = [
            vec![missing(ns, "/")],
            vec![host_root(), file],
            vec![host_root(), lstat_error(ns, "/directory", io.clone())],
            vec![
                host_root(),
                present(ns, "/directory", PathNodeKind::Directory),
                directory_entries_result(ns, "/directory", PathOperationResult::Missing),
            ],
            vec![
                host_root(),
                present(ns, "/directory", PathNodeKind::Directory),
                directory_entries_result(ns, "/directory", PathOperationResult::Error(io.clone())),
            ],
        ];
        let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
        let tracker = Arc::new(ObservedListingTracker::default());
        for script in cases {
            let expected = resolve_directory_script(ns, "/directory", &script).await;
            let value =
                observed_listing(&dice, &tracker, PathObservationEpoch::new(script).unwrap()).await;
            let PathOutcome::Complete(Ok(observed)) = value else {
                panic!("completed legacy terminal must retain an observed carrier");
            };
            assert_eq!(observed.result(), &expected);
        }

        let directory_demand = demand(ns, "/directory", PathObservationOperation::DirectoryEntries);
        let missing_entries =
            directory_entries_result(ns, "/directory", PathOperationResult::Missing).1;
        let mismatch: <PathDirectoryListingObservationKey as Key>::Value = PathOutcome::Complete(
            PathObservationEpoch::from_shared([(
                directory_demand.dupe(),
                Arc::new(missing(ns, "/directory").1),
            )])
            .map(|_| unreachable!())
            .map_err(ObservedPathFrontierError::from),
        );
        assert!(matches!(
            mismatch,
            PathOutcome::Complete(Err(ObservedPathFrontierError::Epoch(
                PathObservationEpochError::OperationMismatch { .. }
            )))
        ));
        let conflict = PathOutcome::Complete(
            PathObservationEpoch::from_shared([
                (directory_demand.dupe(), Arc::new(missing_entries)),
                (
                    directory_demand,
                    Arc::new(directory_entries(ns, "/directory", &[]).1),
                ),
            ])
            .map(|_| unreachable!())
            .map_err(ObservedPathFrontierError::from),
        );
        assert!(matches!(
            conflict,
            PathOutcome::Complete(Err(ObservedPathFrontierError::Epoch(
                PathObservationEpochError::ConflictingDemand(_)
            )))
        ));
        assert!(PathDirectoryListingObservationKey::validity(&conflict));
        assert!(PathDirectoryListingObservationKey::equality(
            &conflict, &conflict
        ));
    }
}
