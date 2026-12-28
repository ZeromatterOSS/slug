/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License found in the LICENSE-APACHE file in the root directory of this
 * source tree. You may select the license that applies to you.
 */

use std::fs::File;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::Mutex;

use async_trait::async_trait;
use dice::DiceDataBuilder;
use sha2::Digest;
use sha2::Sha256;
use slug_bzlmod_v2::GeneratedRepositoryArchiveFormat;
use slug_bzlmod_v2::GeneratedRepositoryArchiveOutput;
use slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan;
use slug_bzlmod_v2::GeneratedRepositoryOrderedEffectRef;
use slug_bzlmod_v2::OverrideAttributeValue;
use slug_bzlmod_v2::RepoSpec;
use slug_bzlmod_v2::RepositoryIo;
use slug_bzlmod_v2::RepositoryIoOutcome;
use slug_bzlmod_v2::RepositoryMaterializationEpochEntry;
use slug_bzlmod_v2::RepositoryMaterializationGeneration;
use slug_bzlmod_v2::RepositoryMaterializationKind;
use slug_bzlmod_v2::RepositoryMaterializationPathPolicy;
use slug_bzlmod_v2::RepositoryMaterializationRequest;
#[cfg(test)]
use slug_bzlmod_v2::RepositoryMaterializationRequestId;
use slug_bzlmod_v2::RepositoryMaterializationResult;
use slug_bzlmod_v2::RepositoryMaterializationResultEpoch;
use slug_bzlmod_v2::RepositoryMaterializationSuccess;
use slug_bzlmod_v2::RepositoryTransportError;
use slug_bzlmod_v2::install_repository_io;
use slug_bzlmod_v2::source_identity;
use slug_identity_v2::CanonicalRepoName;
use slug_workspace_v2::DirectoryTraversalObservation;
use slug_workspace_v2::ImageDescriptorReservation;
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathLstat;
use slug_workspace_v2::PathNodeKind;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationInstanceId;
use slug_workspace_v2::PathObservationNamespace;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;

#[cfg(all(
    test,
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
#[path = "repository_io/command_archive_tests.rs"]
mod command_archive_tests;
mod command_scope;
mod local_request;
pub(in crate::runtime) mod physical_roots;
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub(in crate::runtime) mod process_views;
#[cfg(target_os = "linux")]
pub(in crate::runtime) mod reservations;
#[cfg(target_os = "linux")]
pub(in crate::runtime) mod source_snapshots;
use physical_roots::LegacyRootOwner;
use physical_roots::RetainedRootOwner;
pub(super) mod source_service;
#[cfg(test)]
mod source_service_tests;
use source_service::SourceServiceError;
use source_service::SourceServiceScope;
mod image_source;
mod source_generations;
pub(super) use source_generations::NativeSourceGenerations;

#[cfg(target_os = "linux")]
use super::repository_physical_root::{ObservationReductionCredit, ResourceCredit};

struct LocalRepositoryIo {
    immutable_roots: Mutex<RetainedImmutableRoots>,
}

struct RetainedImmutableRoots {
    roots: Vec<(PathObservationInstanceId, tempfile::TempDir)>,
}

impl LocalRepositoryIo {
    fn new() -> Self {
        Self {
            immutable_roots: Mutex::new(RetainedImmutableRoots { roots: Vec::new() }),
        }
    }

    fn retain(
        &self,
        root: tempfile::TempDir,
    ) -> Result<(PathBuf, PathObservationInstanceId), RepositoryTransportError> {
        let mut retained = self
            .immutable_roots
            .lock()
            .expect("immutable repository root mutex poisoned");
        let instance = super::native_identity::next_repository_instance()
            .map_err(|_| observation_instance_exhausted())?;
        let path = root.path().to_path_buf();
        retained.roots.push((instance, root));
        Ok((path, instance))
    }
}

fn observation_instance_exhausted() -> RepositoryTransportError {
    RepositoryTransportError {
        message: "repository materialization observation instance is invalid or exhausted".into(),
    }
}

#[allow(dead_code)] // The bridge is dormant until the retry-driver packet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct RepositorySessionToken(u64);

#[allow(dead_code)]
#[derive(Debug, Eq, PartialEq)]
pub(super) enum RepositorySessionError {
    Busy,
    StaleToken {
        active: Option<RepositorySessionToken>,
        supplied: RepositorySessionToken,
    },
    TokenExhausted,
    InstanceExhausted,
    WrongWorkspace,
    KindMismatch,
    ConflictingRequest(CanonicalRepoName),
    NonSuccessSelection(CanonicalRepoName),
    UnknownSelection(CanonicalRepoName),
    DuplicateSelection(CanonicalRepoName),
    InvalidValidation(CanonicalRepoName),
    ValidationAlreadyStarted,
    ValidationIncomplete,
    InvalidRetainedRoot(PathBuf),
    NativeObservation(super::path_observation::PathObservationKernelError),
    NativeWorkspace(Arc<str>),
    #[cfg(target_os = "linux")]
    NativeRootObservation(NativeRootObservationRefusal),
    #[cfg(target_os = "linux")]
    NativeStorageLimit {
        stage: RepositoryStorageStage,
        bank: super::repository_physical_root::NativeResourceBank,
        used: u64,
        requested: u64,
        limit: u64,
        replay_comparison: Option<Box<ReplayComparisonBankReceipt>>,
    },
    #[cfg(target_os = "linux")]
    NativeStorageRefused(RepositoryStorageStage),
    #[cfg(target_os = "linux")]
    AdoptWorkspaceRefused(WorkspaceAdoptionCheck),
    InvalidImageAuthority,
    SourceService(SourceServiceError),
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) struct ReplayComparisonBoundary {
    pub(super) stage: u64,
    pub(super) lease: u64,
    pub(super) phase: &'static str,
    pub(super) decoder: usize,
    pub(super) used: usize,
}

#[cfg(target_os = "linux")]
impl std::fmt::Display for ReplayComparisonBoundary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}/{}/{}/{}/{}",
            self.stage, self.lease, self.phase, self.decoder, self.used
        )
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug, Eq, PartialEq)]
pub(super) struct ReplayComparisonBankReceipt {
    pub(super) parked: ReplayComparisonBoundary,
    pub(super) failed: Option<ReplayComparisonBoundary>,
}

#[cfg(target_os = "linux")]
impl std::fmt::Display for ReplayComparisonBankReceipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, " [replay_comparison_bank_v1 park={} fail=", self.parked)?;
        match self.failed {
            Some(failed) => write!(f, "{failed}]"),
            None => f.write_str("unavailable]"),
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum RepositoryStorageStage {
    AdoptWorkspaceProjection,
    AdoptWorkspaceStateComparison,
    AdoptWorkspaceRootTable,
    AdoptWorkspaceEntryTable,
    GeneralClaimTable,
    GeneralReservationTable,
    SourceClaimTable,
    SourceSnapshotTable,
    SourceSnapshotSelection,
    ObservationDemandTable,
    PhysicalObservation,
    SourceObservation,
    ObservationComparison,
    ObservationMerge,
    ObservationMergeOutput,
    SelectedEpoch,
    AcceptanceSnapshot,
    AcceptedRoots,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum WorkspaceAdoptionCheck {
    TicketToken,
    RequestBinding,
    FinalState,
    GeneralSession,
    Scope,
    Lease,
    PublicationLimit,
    ReservationSlot,
    AlreadyAdopted,
    ReservationClaim,
    SealedClaim,
}

#[cfg(target_os = "linux")]
#[track_caller]
pub(super) fn reserve_native_storage(
    resources: &Arc<super::repository_physical_root::RepositoryRootResources>,
    bytes: usize,
    stage: RepositoryStorageStage,
    fallback: impl FnOnce(super::repository_physical_root::PhysicalRootError) -> RepositorySessionError,
) -> Result<super::repository_physical_root::ResourceCredit, RepositorySessionError> {
    resources
        .reserve(bytes, 0, 0)
        .map_err(|error| native_storage_error(stage, error, fallback))
}

#[cfg(target_os = "linux")]
fn native_storage_error(
    stage: RepositoryStorageStage,
    error: super::repository_physical_root::PhysicalRootError,
    fallback: impl FnOnce(super::repository_physical_root::PhysicalRootError) -> RepositorySessionError,
) -> RepositorySessionError {
    use super::repository_physical_root::PhysicalRootError;

    match error {
        PhysicalRootError::ResourceLimit {
            bank,
            used,
            requested,
            limit,
        } => RepositorySessionError::NativeStorageLimit {
            stage,
            bank,
            used,
            requested,
            limit,
            replay_comparison: None,
        },
        error => fallback(error),
    }
}

#[allow(dead_code)]
#[derive(Clone)]
pub(super) struct RepositoryValidation {
    request: Arc<RepositoryMaterializationRequest>,
    observations: Arc<[(PathObservationDemand, PathObservationResult)]>,
    #[cfg(target_os = "linux")]
    selection_credit: Option<Arc<RepositoryReusableValidationCredit>>,
}

#[allow(dead_code)]
impl RepositoryValidation {
    pub(super) fn new(
        request: Arc<RepositoryMaterializationRequest>,
        observations: impl Into<Arc<[(PathObservationDemand, PathObservationResult)]>>,
    ) -> Self {
        Self {
            request,
            observations: observations.into(),
            #[cfg(target_os = "linux")]
            selection_credit: None,
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn retain_selection_credit(
        &mut self,
        credit: Arc<RepositoryReusableValidationCredit>,
    ) {
        self.selection_credit = Some(credit);
    }

    pub(super) fn request(&self) -> &Arc<RepositoryMaterializationRequest> {
        &self.request
    }

    pub(super) fn reusable_after_acceptance(&self) -> bool {
        !matches!(
            self.request.kind,
            RepositoryMaterializationKind::GeneralWorkspace(_)
        )
    }

    pub(super) fn observations(&self) -> &[(PathObservationDemand, PathObservationResult)] {
        &self.observations
    }
}

#[cfg(target_os = "linux")]
pub(super) struct RepositoryReusableValidationCredit {
    pub(super) _rows: ImageDescriptorReservation,
    // The accepted slice holds the same demand and result backing as the
    // selected path epoch, including if a legacy reuse pin outlives it.
    pub(super) _paths: Arc<ImageDescriptorReservation>,
}

pub(super) struct RepositoryAcceptanceValidation {
    pub(super) rows: Vec<RepositoryValidation>,
    // The Vec and any non-reusable slices retire before this credit.
    pub(super) construction_credit: Option<ImageDescriptorReservation>,
}

impl From<Vec<RepositoryValidation>> for RepositoryAcceptanceValidation {
    fn from(rows: Vec<RepositoryValidation>) -> Self {
        Self {
            rows,
            construction_credit: None,
        }
    }
}

#[allow(dead_code)]
#[derive(Clone)]
struct AcceptedRepository {
    request: Arc<RepositoryMaterializationRequest>,
    success: RepositoryMaterializationSuccess,
    validation: Arc<[(PathObservationDemand, PathObservationResult)]>,
    #[cfg(target_os = "linux")]
    _selection_credit: Option<Arc<RepositoryReusableValidationCredit>>,
}

#[allow(dead_code)]
#[derive(Clone)]
struct RetainedRepositoryRoot {
    observation_instance: PathObservationInstanceId,
    request: Arc<RepositoryMaterializationRequest>,
    source_identity: Arc<str>,
    path_policy: RepositoryMaterializationPathPolicy,
    generation: RepositoryMaterializationGeneration,
    root: RetainedRootOwner,
    #[cfg(target_os = "linux")]
    guard: Option<Arc<super::repository_physical_root::NativeWorkspaceHistoryGuard>>,
}

#[allow(dead_code)]
struct ActiveRepositorySession {
    token: RepositorySessionToken,
    workspace_lease: u64,
    command_scope: Option<Arc<SourceServiceScope>>,
    validation: RepositorySessionValidation,
    reusable: Vec<AcceptedRepository>,
    entries: Vec<RepositoryMaterializationEpochEntry>,
    provisional_roots: Vec<RetainedRepositoryRoot>,
    #[cfg(target_os = "linux")]
    source_snapshots: Vec<source_snapshots::SourceSnapshotRow>,
    #[cfg(target_os = "linux")]
    source_snapshot_credit: Option<super::repository_physical_root::ResourceCredit>,
    #[cfg(target_os = "linux")]
    general: Option<reservations::GeneralWorkspaceSession>,
}

// Field order keeps cloned semantic owners alive under the row guards, then
// retires those guarded rows before their temporary allocation allowance.
struct AcceptanceSnapshot {
    entries: Vec<RepositoryMaterializationEpochEntry>,
    rows: Vec<RetainedRepositoryRoot>,
    cleanup_root_count: usize,
    comparison_resources: Option<Arc<super::native_source_access::NativeReaderResources>>,
    #[cfg(target_os = "linux")]
    _credit: Option<super::repository_physical_root::ResourceCredit>,
}

/// Native read-view states share one scoped state/body memo per admission.
/// Other request fields keep their complete equality; legacy acquisition and
/// comparison policy is unchanged.
struct RepositoryRequestComparison<'a> {
    #[cfg(target_os = "linux")]
    native: Option<super::repository_physical_root::ViewComparison<'a>>,
    #[cfg(target_os = "linux")]
    resources: Option<Arc<super::native_source_access::NativeReaderResources>>,
    #[cfg(target_os = "linux")]
    scope: Option<&'a SourceServiceScope>,
    _active: &'a dyn Fn() -> bool,
}
impl<'a> RepositoryRequestComparison<'a> {
    fn new(
        resources: Option<&Arc<super::native_source_access::NativeReaderResources>>,
        scope: Option<&'a SourceServiceScope>,
        active: &'a dyn Fn() -> bool,
    ) -> Result<Self, RepositorySessionError> {
        #[cfg(not(target_os = "linux"))]
        let _ = (resources, scope);
        Ok(Self {
            #[cfg(target_os = "linux")]
            native: None,
            #[cfg(target_os = "linux")]
            resources: resources.cloned(),
            #[cfg(target_os = "linux")]
            scope,
            _active: active,
        })
    }
    fn equal(
        &mut self,
        left: &RepositoryMaterializationRequest,
        right: &RepositoryMaterializationRequest,
    ) -> Result<bool, RepositorySessionError> {
        let left_general = matches!(
            left.kind,
            RepositoryMaterializationKind::GeneralWorkspace(_)
        );
        let right_general = matches!(
            right.kind,
            RepositoryMaterializationKind::GeneralWorkspace(_)
        );
        if left_general != right_general {
            return Ok(false);
        }
        if left_general {
            #[cfg(target_os = "linux")]
            {
                if self.native.is_none() {
                    self.native = self
                        .resources
                        .as_ref()
                        .zip(self.scope)
                        .map(|(resources, scope)| {
                            super::repository_physical_root::ViewComparison::new(
                                resources,
                                scope,
                                self._active,
                            )
                            .map_err(native_comparison_error)
                        })
                        .transpose()?;
                }
                if let Some(native) = &mut self.native {
                    return native
                        .request_equal(left, right)
                        .map_err(native_comparison_error);
                }
            }
            return Err(RepositorySessionError::NativeWorkspace(
                "general request comparison lacks original native scope/resources".into(),
            ));
        }
        Ok(left == right)
    }
    fn epoch_equal(
        &mut self,
        left: &RepositoryMaterializationResultEpoch,
        right: &RepositoryMaterializationResultEpoch,
    ) -> Result<bool, RepositorySessionError> {
        #[cfg(target_os = "linux")]
        if let Some(native) = &mut self.native {
            return native
                .epoch_equal(left, right)
                .map_err(native_comparison_error);
        }
        // Pinning compares every selected request before the epoch. Without a
        // memo the canonical epoch therefore contains only legacy kinds; a
        // foreign General variant differs before state data.
        Ok(left == right)
    }
}
#[cfg(target_os = "linux")]
fn native_comparison_error(
    error: super::repository_physical_root::PhysicalRootError,
) -> RepositorySessionError {
    match error {
        super::repository_physical_root::PhysicalRootError::SourceService(error) => {
            RepositorySessionError::SourceService(error)
        }
        _ => RepositorySessionError::NativeWorkspace("native request comparison refused".into()),
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NativeRootObservationOwner {
    General,
    Source,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Eq, PartialEq)]
pub(super) struct NativeRootObservationRefusal {
    pub(super) owner: NativeRootObservationOwner,
    pub(super) phase: super::repository_physical_root::PhysicalObservationPhase,
    pub(super) cause: NativeRootObservationCause,
}

#[cfg(target_os = "linux")]
#[derive(Debug, Eq, PartialEq)]
pub(super) enum NativeRootObservationCause {
    Io {
        kind: std::io::ErrorKind,
        errno: Option<i32>,
    },
    Reservation,
    Mode,
    Backing,
    RootIdentity,
    Snapshot,
    UnsupportedOperation,
    Mutation,
    Protocol,
    Resource,
    ResourceLimit {
        allocation: Option<super::repository_physical_root::WorkspaceAllocationPhase>,
        bank: super::repository_physical_root::NativeResourceBank,
        used: u64,
        requested: u64,
        limit: u64,
    },
    Inactive,
    UnauthorizedDemand,
    DuplicateDemand,
    Bound,
    Unstable,
    RootedInactive,
    RootedIo {
        kind: std::io::ErrorKind,
        errno: Option<i32>,
    },
    Epoch,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    XzArchiveRetained,
}

#[cfg(target_os = "linux")]
pub(super) fn native_root_observation_error(
    owner: NativeRootObservationOwner,
    refusal: super::repository_physical_root::PhysicalObservationError,
) -> RepositorySessionError {
    use NativeRootObservationCause as Cause;

    use super::path_observation::rooted::RootedObservationError as O;
    use super::repository_physical_root::PhysicalRootError as E;

    // Native IO, mutation and epoch errors can own path spellings. Carry
    // only fixed categories, OS error numbers and the original bank limits.
    let cause = match refusal.error {
        E::SourceService(cause) | E::Observation(O::SourceService(cause)) => {
            return RepositorySessionError::SourceService(cause);
        }
        E::Io(error) => Cause::Io {
            kind: error.kind(),
            errno: error.raw_os_error(),
        },
        E::Reservation => Cause::Reservation,
        E::Mode => Cause::Mode,
        E::Backing => Cause::Backing,
        E::RootIdentity => Cause::RootIdentity,
        E::Snapshot => Cause::Snapshot,
        E::UnsupportedOperation => Cause::UnsupportedOperation,
        E::Mutation(_) => Cause::Mutation,
        E::Protocol(_) => Cause::Protocol,
        E::Resource => Cause::Resource,
        E::ResourceLimit {
            bank,
            used,
            requested,
            limit,
        } => Cause::ResourceLimit {
            allocation: None,
            bank,
            used,
            requested,
            limit,
        },
        E::ResourceLimitAt {
            phase,
            bank,
            used,
            requested,
            limit,
            ..
        } => Cause::ResourceLimit {
            allocation: Some(phase),
            bank,
            used,
            requested,
            limit,
        },
        E::Inactive => Cause::Inactive,
        E::Observation(error) => match error {
            O::UnauthorizedDemand(_) => Cause::UnauthorizedDemand,
            O::DuplicateDemand => Cause::DuplicateDemand,
            O::Bound => Cause::Bound,
            O::Unstable => Cause::Unstable,
            O::Inactive => Cause::RootedInactive,
            O::RootIo(error) => Cause::RootedIo {
                kind: error.kind(),
                errno: error.raw_os_error(),
            },
            O::Epoch(_) => Cause::Epoch,
            O::SourceService(_) => unreachable!(),
        },
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        E::XzArchiveRetained(_) => Cause::XzArchiveRetained,
    };
    RepositorySessionError::NativeRootObservation(NativeRootObservationRefusal {
        owner,
        phase: refusal.phase,
        cause,
    })
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RepositorySessionValidation {
    Pending,
    InProgress,
    Complete,
}

#[allow(dead_code)]
struct RepositoryMaterializerState {
    active: Option<ActiveRepositorySession>,
    accepted: Vec<AcceptedRepository>,
    accepted_roots: Vec<RetainedRepositoryRoot>,
    #[cfg(target_os = "linux")]
    accepted_roots_credit: Option<Arc<super::repository_physical_root::ResourceCredit>>,
    #[cfg(target_os = "linux")]
    claim_domain: Option<Arc<reservations::NativeSelectionDomain>>,
}

#[allow(dead_code)]
pub(super) struct RepositoryMaterializer {
    source_scope: Option<Arc<SourceServiceScope>>,
    workspace: NormalizedAbsolutePath,
    state: Mutex<RepositoryMaterializerState>,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct RepositoryNativePreflight {
    path_observations: PathObservationEpoch,
    repository_results: RepositoryMaterializationResultEpoch,
    reusable_requests: Arc<[Arc<RepositoryMaterializationRequest>]>,
}

#[allow(dead_code)]
impl RepositoryNativePreflight {
    pub(super) fn path_observations(&self) -> &PathObservationEpoch {
        &self.path_observations
    }

    pub(super) fn repository_results(&self) -> &RepositoryMaterializationResultEpoch {
        &self.repository_results
    }

    pub(super) fn reusable_requests(&self) -> &[Arc<RepositoryMaterializationRequest>] {
        &self.reusable_requests
    }
}

#[allow(dead_code)]
enum RepositoryMaterializationAttempt {
    Local,
    Immutable {
        bytes: Vec<u8>,
        root: tempfile::TempDir,
    },
    GeneratedImmutable {
        source_identity: Arc<str>,
        root: tempfile::TempDir,
        path_policy: RepositoryMaterializationPathPolicy,
    },
    SpecError(String),
    TransportError(String),
    MaterializationError(String),
}

#[allow(dead_code)]
impl RepositoryMaterializer {
    pub(super) fn new(workspace: NormalizedAbsolutePath) -> Self {
        Self {
            source_scope: None,
            workspace,
            state: Mutex::new(RepositoryMaterializerState {
                active: None,
                accepted: Vec::new(),
                accepted_roots: Vec::new(),
                #[cfg(target_os = "linux")]
                claim_domain: None,
                #[cfg(target_os = "linux")]
                accepted_roots_credit: None,
            }),
        }
    }

    pub(super) fn new_scoped(
        workspace: NormalizedAbsolutePath,
        scope: Arc<SourceServiceScope>,
    ) -> Result<Self, SourceServiceError> {
        if scope.workspace() != &workspace {
            return Err(SourceServiceError::ForeignScope);
        }
        scope.check()?;
        let mut materializer = Self::new(workspace);
        materializer.source_scope = Some(scope);
        Ok(materializer)
    }

    fn check_source_scope(
        &self,
        supplied: Option<&Arc<SourceServiceScope>>,
    ) -> Result<(), RepositorySessionError> {
        source_service::check_identity(self.source_scope.as_ref(), supplied)
            .map_err(RepositorySessionError::SourceService)
    }

    pub(super) fn workspace(&self) -> &NormalizedAbsolutePath {
        &self.workspace
    }

    #[cfg(test)]
    pub(super) fn active_result_for_test(
        &self,
        token: RepositorySessionToken,
        canonical_repo: &str,
    ) -> RepositoryMaterializationResult {
        self.state
            .lock()
            .expect("repository materializer mutex poisoned")
            .active
            .as_ref()
            .filter(|active| active.token == token)
            .and_then(|active| {
                active
                    .entries
                    .iter()
                    .find(|entry| entry.request.id.canonical_repo.as_str() == canonical_repo)
            })
            .expect("active repository materialization result")
            .result
            .clone()
    }

    pub(in crate::runtime) fn workspace_lease(
        &self,
        token: RepositorySessionToken,
    ) -> Result<u64, RepositorySessionError> {
        let state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        Ok(matching_active(&state, token)?.workspace_lease)
    }

    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) fn accepted_archive_bank_holders(
        &self,
        bank: &super::repository_physical_root::RepositoryRootResources,
    ) -> Option<(usize, usize)> {
        let state = self.state.lock().ok()?;
        if state.active.is_some()
            || state
                .claim_domain
                .as_ref()
                .is_some_and(|domain| !std::ptr::eq(domain.resources().as_ref(), bank))
        {
            return None;
        }
        let table_bytes = match &state.accepted_roots_credit {
            Some(credit) => credit.retained_bytes_in(bank)?,
            None => 0,
        };
        Some((state.accepted_roots.len(), table_bytes))
    }

    pub(super) fn begin(&self) -> Result<RepositorySessionToken, RepositorySessionError> {
        self.begin_with_command_scope(self.source_scope.clone())
    }

    fn validate(
        &self,
        token: RepositorySessionToken,
        observe: &mut impl FnMut(&PathObservationDemand, Option<&Path>) -> PathObservationResult,
    ) -> Result<(), RepositorySessionError> {
        let (accepted, roots) = self.start_validation(token)?;
        let root_paths = roots
            .iter()
            .map(|(instance, root)| (*instance, root.path().to_path_buf()))
            .collect::<Vec<_>>();
        let reusable = accepted
            .into_iter()
            .filter(|accepted| {
                !validation_is_dirty(&accepted.validation, &root_paths, |demand, root| {
                    observe(demand, root)
                })
            })
            .collect::<Vec<_>>();
        self.complete_validation(token, reusable).map(|_| ())
    }

    fn start_validation(
        &self,
        token: RepositorySessionToken,
    ) -> Result<
        (
            Vec<AcceptedRepository>,
            Vec<(PathObservationInstanceId, Arc<LegacyRootOwner>)>,
        ),
        RepositorySessionError,
    > {
        self.check_source_scope(self.source_scope.as_ref())?;
        let mut state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_active_mut(&mut state, token)?;
        if active.validation != RepositorySessionValidation::Pending {
            return Err(RepositorySessionError::ValidationAlreadyStarted);
        }
        active.validation = RepositorySessionValidation::InProgress;
        let accepted = state
            .accepted
            .iter()
            .filter(|accepted| {
                !matches!(
                    accepted.request.kind,
                    RepositoryMaterializationKind::GeneralWorkspace(_)
                )
            })
            .cloned()
            .collect();
        let roots = state
            .accepted_roots
            .iter()
            .filter_map(|root| {
                root.root
                    .legacy()
                    .map(|owner| (root.observation_instance, owner.clone()))
            })
            .collect::<Vec<_>>();
        Ok((accepted, roots))
    }

    fn complete_validation(
        &self,
        token: RepositorySessionToken,
        reusable: Vec<AcceptedRepository>,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        self.check_source_scope(self.source_scope.as_ref())?;
        let mut state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        self.check_source_scope(self.source_scope.as_ref())?;
        let active = matching_active_mut(&mut state, token)?;
        let reusable = reusable
            .into_iter()
            .filter(|accepted| {
                !matches!(
                    accepted.request.kind,
                    RepositoryMaterializationKind::GeneralWorkspace(_)
                )
            })
            .collect::<Vec<_>>();
        for accepted in &reusable {
            upsert_epoch_entry(
                &mut active.entries,
                RepositoryMaterializationEpochEntry {
                    request: accepted.request.clone(),
                    result: RepositoryMaterializationResult::Success(accepted.success.clone()),
                },
            );
        }
        active.reusable = reusable;
        active.validation = RepositorySessionValidation::Complete;
        complete_epoch(&self.workspace, &active.entries)
    }

    pub(super) fn preflight_native(
        &self,
        token: RepositorySessionToken,
        demands: impl IntoIterator<Item = PathObservationDemand>,
    ) -> Result<RepositoryNativePreflight, RepositorySessionError> {
        self.preflight_impl(token, demands, |root_owners, roots, demands| {
            #[cfg(all(test, target_os = "linux"))]
            {
                let context =
                    super::source_attempt_context::SourceAttemptContext::command_preflight(
                        &self.workspace,
                    );
                super::path_observation::observe_native_scoped_with_charge_census(
                    &root_owners,
                    roots,
                    demands,
                    self.source_scope.as_ref(),
                    &mut |demand| context.report(demand),
                    &mut |scope, demand, record| context.report_charge(scope, demand, record),
                )
            }
            #[cfg(not(all(test, target_os = "linux")))]
            {
                super::path_observation::observe_native_scoped(
                    &root_owners,
                    roots,
                    demands,
                    self.source_scope.as_ref(),
                )
            }
        })
    }

    #[cfg(test)]
    fn preflight_with(
        &self,
        token: RepositorySessionToken,
        demands: impl IntoIterator<Item = PathObservationDemand>,
        observe: impl FnOnce(
            &[(PathObservationInstanceId, Arc<LegacyRootOwner>)],
            Vec<(PathObservationInstanceId, NormalizedAbsolutePath)>,
            Vec<PathObservationDemand>,
        ) -> Result<
            PathObservationEpoch,
            super::path_observation::PathObservationKernelError,
        >,
    ) -> Result<RepositoryNativePreflight, RepositorySessionError> {
        self.preflight_impl(token, demands, observe)
    }

    fn preflight_impl(
        &self,
        token: RepositorySessionToken,
        demands: impl IntoIterator<Item = PathObservationDemand>,
        observe: impl FnOnce(
            &[(PathObservationInstanceId, Arc<LegacyRootOwner>)],
            Vec<(PathObservationInstanceId, NormalizedAbsolutePath)>,
            Vec<PathObservationDemand>,
        ) -> Result<
            PathObservationEpoch,
            super::path_observation::PathObservationKernelError,
        >,
    ) -> Result<RepositoryNativePreflight, RepositorySessionError> {
        let (accepted, root_owners) = self.start_validation(token)?;
        let roots = normalize_retained_roots(&root_owners)?;
        let demands = accepted
            .iter()
            .flat_map(|accepted| accepted.validation.iter().map(|(demand, _)| demand.clone()))
            .chain(demands);
        #[cfg(target_os = "linux")]
        let (mut demands, _native_input_credit) = self.collect_native_demands(token, demands)?;
        #[cfg(not(target_os = "linux"))]
        let mut demands = demands.collect::<Vec<_>>();
        // General results are command-fresh, never reusable. Old immutable
        // source leases remain usable directly, but are not current preflight.
        {
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            demands.retain(|demand| {
                !state.accepted_roots.iter().any(|row| {
                    row.root.is_physical()
                        && demand.namespace()
                            == PathObservationNamespace::Materialization(row.observation_instance)
                })
            });
        }
        demands.sort_unstable();
        demands.dedup();
        #[cfg(target_os = "linux")]
        let mut sources = self.split_source_demands(token, demands)?;
        #[cfg(target_os = "linux")]
        let merge_rows = sources.legacy.len();
        #[cfg(target_os = "linux")]
        let mut physical =
            self.split_physical_demands(token, std::mem::take(&mut sources.legacy))?;
        #[cfg(target_os = "linux")]
        let _merge = self.reserve_native_batch_merge(
            token,
            merge_rows,
            usize::from(!physical.legacy.is_empty()) + physical.batch_count(),
        )?;
        #[cfg(target_os = "linux")]
        let demands = std::mem::take(&mut physical.legacy);
        let observed = observe(&root_owners, roots, demands).map_err(native_observation_error)?;
        #[cfg(target_os = "linux")]
        let observed = {
            let (epochs, _) = physical.observe(self, token, None, None)?;
            let merged =
                merge_native_observation_epochs(std::iter::once(&observed).chain(&epochs))?;
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            physical.recheck(&state, matching_active(&state, token)?)?;
            merged
        };
        self.check_source_scope(self.source_scope.as_ref())?;
        let reusable = accepted
            .into_iter()
            .filter(|accepted| !validation_epoch_is_dirty(&accepted.validation, &observed))
            .collect::<Vec<_>>();
        let reusable_requests = reusable
            .iter()
            .map(|accepted| accepted.request.clone())
            .collect::<Arc<[_]>>();
        let repository_results = self.complete_validation(token, reusable)?;
        Ok(RepositoryNativePreflight {
            path_observations: observed,
            repository_results,
            reusable_requests,
        })
    }

    #[cfg(test)]
    fn validate_native(&self, token: RepositorySessionToken) -> Result<(), RepositorySessionError> {
        self.preflight_native(token, std::iter::empty()).map(|_| ())
    }

    fn materialize_with(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositoryMaterializationRequest>,
        generation: RepositoryMaterializationGeneration,
        materialize: impl FnOnce() -> RepositoryMaterializationAttempt,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        self.materialize_with_scope(token, request, generation, None, materialize)
    }

    fn materialize_with_scope(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositoryMaterializationRequest>,
        generation: RepositoryMaterializationGeneration,
        scope: Option<&Arc<SourceServiceScope>>,
        materialize: impl FnOnce() -> RepositoryMaterializationAttempt,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        self.materialize_with_acquisition(token, request, generation, scope, None, materialize)
    }

    fn materialize_with_acquisition(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositoryMaterializationRequest>,
        generation: RepositoryMaterializationGeneration,
        scope: Option<&Arc<SourceServiceScope>>,
        acquisition: Option<&Arc<SourceServiceScope>>,
        materialize: impl FnOnce() -> RepositoryMaterializationAttempt,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        self.check_source_scope(scope)?;
        // Keep the daemon's fixed identity separate from the one-command
        // acquisition lease. Recheck the latter under the session lock both
        // before reuse and before adopting a new generation.
        let check_acquisition = |active: &ActiveRepositorySession| {
            if let Some(owner) = acquisition {
                if !command_scope::scope_is_current(active, Some(owner)) {
                    return Err(RepositorySessionError::SourceService(
                        SourceServiceError::ForeignScope,
                    ));
                }
                owner
                    .check_acquisition()
                    .map_err(RepositorySessionError::SourceService)?;
            }
            Ok(())
        };
        // General physical success is accepted only through the closed native
        // seal receipt. This guard also precedes replay and arbitrary closures.
        if matches!(
            request.kind,
            RepositoryMaterializationKind::GeneralWorkspace(_)
        ) {
            return Err(RepositorySessionError::KindMismatch);
        }
        if request.id.workspace != self.workspace {
            return Err(RepositorySessionError::WrongWorkspace);
        }
        {
            self.check_source_scope(scope)?;
            let mut state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            self.check_source_scope(scope)?;
            let active = matching_validated_active_mut(&mut state, token)?;
            check_acquisition(active)?;
            if let Some(existing) = active
                .entries
                .iter()
                .find(|entry| entry.request.id == request.id)
            {
                let inherited = active
                    .reusable
                    .iter()
                    .position(|accepted| accepted.request.id == request.id);
                if let Some(index) = inherited {
                    if *existing.request == *request {
                        active.reusable.remove(index);
                        return complete_epoch(&self.workspace, &active.entries);
                    }
                } else if *existing.request != *request {
                    return Err(RepositorySessionError::ConflictingRequest(
                        request.id.canonical_repo.clone(),
                    ));
                } else {
                    return complete_epoch(&self.workspace, &active.entries);
                }
            }
        }

        // Pin typed legacy symlink sources before effects run. An actor
        // discard during IO cannot retire their transitive data dependencies.
        let dependencies = self.legacy_dependencies(token, &request)?;
        if let Some(owner) = acquisition {
            self.check_command_acquisition(token, owner)?;
        }
        let attempt = materialize();
        if let Some(owner) = acquisition {
            self.check_command_acquisition(token, owner)?;
        }
        let prepared = match attempt {
            RepositoryMaterializationAttempt::Immutable { bytes, root } => {
                let identity = source_identity(&bytes);
                PreparedMaterializationAttempt::Immutable {
                    source_identity: identity,
                    root,
                    path_policy: RepositoryMaterializationPathPolicy::LegacyUnbounded,
                }
            }
            RepositoryMaterializationAttempt::GeneratedImmutable {
                source_identity,
                root,
                path_policy,
            } => PreparedMaterializationAttempt::Immutable {
                source_identity,
                root,
                path_policy,
            },
            RepositoryMaterializationAttempt::Local => PreparedMaterializationAttempt::Local,
            RepositoryMaterializationAttempt::SpecError(message) => {
                PreparedMaterializationAttempt::Result(RepositoryMaterializationResult::SpecError(
                    message.into(),
                ))
            }
            RepositoryMaterializationAttempt::TransportError(message) => {
                PreparedMaterializationAttempt::Result(
                    RepositoryMaterializationResult::TransportError {
                        generation,
                        message: message.into(),
                    },
                )
            }
            RepositoryMaterializationAttempt::MaterializationError(message) => {
                PreparedMaterializationAttempt::Result(
                    RepositoryMaterializationResult::MaterializationError {
                        generation,
                        message: message.into(),
                    },
                )
            }
        };

        let kind_matches = matches!(
            (&request.kind, &prepared),
            (
                RepositoryMaterializationKind::Local { .. },
                PreparedMaterializationAttempt::Local
            ) | (
                RepositoryMaterializationKind::Immutable,
                PreparedMaterializationAttempt::Immutable { .. }
            ) | (
                RepositoryMaterializationKind::GeneratedFileEffects(_)
                    | RepositoryMaterializationKind::GeneratedFilesystemEffects(_),
                PreparedMaterializationAttempt::Immutable {
                    path_policy: RepositoryMaterializationPathPolicy::LegacyUnbounded
                        | RepositoryMaterializationPathPolicy::GenerationRoot,
                    ..
                }
            ) | (_, PreparedMaterializationAttempt::Result(_))
        );
        if !kind_matches {
            return Err(RepositorySessionError::KindMismatch);
        }

        let mut state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        matching_validated_active(&state, token)?;
        self.check_source_scope(scope)?;
        let active = matching_validated_active(&state, token)?;
        check_acquisition(active)?;
        let mut inherited = None;
        if let Some(existing) = active
            .entries
            .iter()
            .find(|entry| entry.request.id == request.id)
        {
            inherited = active
                .reusable
                .iter()
                .position(|accepted| accepted.request.id == request.id);
            if inherited.is_none() && *existing.request != *request {
                return Err(RepositorySessionError::ConflictingRequest(
                    request.id.canonical_repo.clone(),
                ));
            } else if inherited.is_none() {
                return complete_epoch(&self.workspace, &active.entries);
            }
        }
        let result = match (request.kind.clone(), prepared) {
            (
                RepositoryMaterializationKind::Local { .. },
                PreparedMaterializationAttempt::Local,
            ) => RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Local),
            (
                RepositoryMaterializationKind::Immutable,
                PreparedMaterializationAttempt::Immutable {
                    source_identity,
                    root,
                    path_policy,
                },
            ) => {
                if let Err(error) = self.check_source_scope(scope) {
                    drop(state);
                    drop(root);
                    return Err(error);
                }
                let observation_instance = match super::native_identity::next_repository_instance()
                {
                    Ok(observation_instance) => observation_instance,
                    Err(_) => {
                        drop(state);
                        drop(root);
                        return Err(RepositorySessionError::InstanceExhausted);
                    }
                };
                if let Err(error) = self.check_source_scope(scope) {
                    drop(state);
                    drop(root);
                    return Err(error);
                }
                let generation_root = root.path().to_path_buf();
                matching_validated_active_mut(&mut state, token)?
                    .provisional_roots
                    .push(RetainedRepositoryRoot {
                        observation_instance,
                        request: request.clone(),
                        source_identity: source_identity.clone(),
                        path_policy,
                        generation,
                        root: RetainedRootOwner::Legacy(Arc::new(LegacyRootOwner::new(
                            root,
                            dependencies,
                        ))),
                        #[cfg(target_os = "linux")]
                        guard: None,
                    });
                RepositoryMaterializationResult::Success(
                    RepositoryMaterializationSuccess::Immutable {
                        source_identity,
                        generation_root,
                        observation_instance,
                        path_policy,
                    },
                )
            }
            (
                RepositoryMaterializationKind::GeneratedFileEffects(_)
                | RepositoryMaterializationKind::GeneratedFilesystemEffects(_),
                PreparedMaterializationAttempt::Immutable {
                    source_identity,
                    root,
                    path_policy,
                },
            ) => {
                if let Err(error) = self.check_source_scope(scope) {
                    drop(state);
                    drop(root);
                    return Err(error);
                }
                let observation_instance = match super::native_identity::next_repository_instance()
                {
                    Ok(observation_instance) => observation_instance,
                    Err(_) => {
                        drop(state);
                        drop(root);
                        return Err(RepositorySessionError::InstanceExhausted);
                    }
                };
                if let Err(error) = self.check_source_scope(scope) {
                    drop(state);
                    drop(root);
                    return Err(error);
                }
                let generation_root = root.path().to_path_buf();
                matching_validated_active_mut(&mut state, token)?
                    .provisional_roots
                    .push(RetainedRepositoryRoot {
                        observation_instance,
                        request: request.clone(),
                        source_identity: source_identity.clone(),
                        path_policy,
                        generation,
                        root: RetainedRootOwner::Legacy(Arc::new(LegacyRootOwner::new(
                            root,
                            dependencies,
                        ))),
                        #[cfg(target_os = "linux")]
                        guard: None,
                    });
                RepositoryMaterializationResult::Success(
                    RepositoryMaterializationSuccess::Immutable {
                        source_identity,
                        generation_root,
                        observation_instance,
                        path_policy,
                    },
                )
            }
            (_, PreparedMaterializationAttempt::Result(result)) => result,
            _ => unreachable!("materialization kind was validated before locking"),
        };
        let entry = RepositoryMaterializationEpochEntry {
            request: request.clone(),
            result,
        };
        self.check_source_scope(scope)?;
        let active = matching_validated_active_mut(&mut state, token)?;
        if let Some(index) = inherited {
            active.reusable.remove(index);
        }
        upsert_epoch_entry(&mut active.entries, entry);
        complete_epoch(&self.workspace, &active.entries)
    }

    pub(super) fn materialize_native(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositoryMaterializationRequest>,
        generation: RepositoryMaterializationGeneration,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        let workspace = self.workspace.as_path();
        let request_for_io = request.clone();
        self.materialize_native_with(token, request, generation, || {
            materialize_native_attempt(workspace, &request_for_io)
        })
    }

    fn materialize_native_with(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositoryMaterializationRequest>,
        generation: RepositoryMaterializationGeneration,
        materialize: impl FnOnce() -> RepositoryMaterializationAttempt,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        {
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            matching_validated_active(&state, token)?;
        }
        validate_native_request(&self.workspace, &request)?;
        self.materialize_with(token, request, generation, materialize)
    }

    pub(super) fn materialize_native_with_runtime(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositoryMaterializationRequest>,
        generation: RepositoryMaterializationGeneration,
        runtime: &tokio::runtime::Runtime,
        scope: Option<&Arc<SourceServiceScope>>,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        self.materialize_native_with_runtime_and_distdirs(
            token,
            request,
            generation,
            runtime,
            scope,
            &super::ArchiveDistdirPolicy::default(),
        )
    }

    pub(super) fn materialize_native_with_runtime_and_distdirs(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositoryMaterializationRequest>,
        generation: RepositoryMaterializationGeneration,
        runtime: &tokio::runtime::Runtime,
        scope: Option<&Arc<SourceServiceScope>>,
        archive_distdirs: &super::ArchiveDistdirPolicy,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        self.check_source_scope(scope)?;
        {
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            matching_validated_active(&state, token)?;
        }
        validate_native_request(&self.workspace, &request)?;
        let workspace = self.workspace.as_path();
        let request_for_io = request.clone();
        self.materialize_with_scope(token, request, generation, scope, || {
            materialize_native_attempt_with_runtime(
                workspace,
                &request_for_io,
                runtime,
                &|| self.session_is_active(token) && source_service::check(scope).is_ok(),
                scope,
                archive_distdirs,
            )
        })
    }

    /// A locked child runs on a normal daemon with no permanent acquisition
    /// scope. Never fall through to the unscoped native transport on a miss.
    pub(super) fn materialize_native_offline_with_distdirs(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositoryMaterializationRequest>,
        generation: RepositoryMaterializationGeneration,
        runtime: &tokio::runtime::Runtime,
        owner: &Arc<SourceServiceScope>,
        archive_distdirs: &super::ArchiveDistdirPolicy,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        self.check_source_scope(None)?;
        self.check_command_acquisition(token, owner)?;
        if owner.limits().allow_network {
            return Err(RepositorySessionError::SourceService(
                SourceServiceError::ForeignScope,
            ));
        }
        validate_native_request(&self.workspace, &request)?;
        if !matches!(request.kind, RepositoryMaterializationKind::Immutable) {
            return Err(RepositorySessionError::KindMismatch);
        }
        self.materialize_with_acquisition(
            token,
            request.clone(),
            generation,
            None,
            Some(owner),
            || {
                materialize_native_attempt_with_runtime(
                    self.workspace.as_path(),
                    &request,
                    runtime,
                    &|| self.session_is_active(token) && owner.check_acquisition().is_ok(),
                    Some(owner),
                    archive_distdirs,
                )
            },
        )
    }

    pub(super) fn materialize_completed_archive(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositoryMaterializationRequest>,
        generation: RepositoryMaterializationGeneration,
        scope: Option<&Arc<SourceServiceScope>>,
        materialized: Materialized,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        validate_native_request(&self.workspace, &request)?;
        self.materialize_with_scope(token, request, generation, scope, || {
            materialized_attempt(Ok(materialized))
        })
    }

    #[cfg(test)]
    pub(super) fn materialize_selected_bcr_capture_for_test(
        &self,
        token: RepositorySessionToken,
        request: Arc<RepositoryMaterializationRequest>,
        generation: RepositoryMaterializationGeneration,
        capture: impl FnOnce(&dyn Fn() -> bool) -> Result<Materialized, ArchiveMaterializationError>,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        self.materialize_native_with(token, request, generation, || {
            materialized_attempt(capture(&|| self.session_is_active(token)))
        })
    }

    pub(super) fn session_is_active(&self, token: RepositorySessionToken) -> bool {
        self.state
            .lock()
            .expect("repository materializer mutex poisoned")
            .active
            .as_ref()
            .is_some_and(|active| {
                active.token == token && active.validation == RepositorySessionValidation::Complete
            })
    }

    fn epoch(
        &self,
        token: RepositorySessionToken,
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        let state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_validated_active(&state, token)?;
        complete_epoch(&self.workspace, &active.entries)
    }

    pub(super) fn selected_epoch(
        &self,
        token: RepositorySessionToken,
        selected: &[Arc<RepositoryMaterializationRequest>],
    ) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
        let command_scope = self.command_source_scope(token)?;
        self.check_source_scope(self.source_scope.as_ref())?;
        let snapshot = {
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            let active = matching_validated_active(&state, token)?;
            #[cfg(target_os = "linux")]
            let comparison_resources = active
                .entries
                .iter()
                .any(|entry| {
                    matches!(
                        entry.request.kind,
                        RepositoryMaterializationKind::GeneralWorkspace(_)
                    ) && selected
                        .iter()
                        .any(|request| request.id == entry.request.id)
                })
                .then(|| {
                    state
                        .claim_domain
                        .as_ref()
                        .map(|domain| domain.resources().clone())
                })
                .flatten();
            #[cfg(not(target_os = "linux"))]
            let comparison_resources = None;
            #[cfg(target_os = "linux")]
            let credit = comparison_resources
                .as_ref()
                .map(|resources| {
                    let dynamic =
                        cloned_epoch_dynamic_storage(active.entries.iter().filter(|entry| {
                            selected
                                .iter()
                                .any(|request| request.id == entry.request.id)
                        }))?;
                    let bytes = selected
                        .len()
                        .checked_mul(
                            4 * std::mem::size_of::<RetainedRepositoryRoot>()
                                + 8 * std::mem::size_of::<RepositoryMaterializationEpochEntry>()
                                + 128,
                        )
                        .and_then(|bytes| bytes.checked_add(dynamic))
                        .and_then(|bytes| bytes.checked_add(4096))
                        .ok_or_else(|| {
                            RepositorySessionError::NativeWorkspace(
                                "selected epoch storage overflow".into(),
                            )
                        })?;
                    reserve_native_storage(
                        resources,
                        bytes,
                        RepositoryStorageStage::SelectedEpoch,
                        native_comparison_error,
                    )
                })
                .transpose()?;
            let mut rows = Vec::new();
            let mut entries = Vec::with_capacity(selected.len());
            for request in selected {
                let entry = active
                    .entries
                    .iter()
                    .find(|entry| entry.request.id == request.id)
                    .ok_or_else(|| {
                        RepositorySessionError::UnknownSelection(request.id.canonical_repo.clone())
                    })?;
                if matches!(
                    entry.request.kind,
                    RepositoryMaterializationKind::GeneralWorkspace(_)
                ) {
                    let mut matching = state.accepted_roots.iter().chain(&active.provisional_roots)
                        .filter(|row| Arc::ptr_eq(&row.request, &entry.request) && matches!(&entry.result,
                            RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {source_identity,generation_root,observation_instance,path_policy})
                            if source_identity==&row.source_identity && generation_root==row.root.path() && *observation_instance==row.observation_instance && *path_policy==row.path_policy));
                    let row = matching.next().ok_or_else(|| {
                        RepositorySessionError::NativeWorkspace(
                            "selected general epoch lacks native history guard".into(),
                        )
                    })?;
                    if matching.next().is_some() {
                        return Err(RepositorySessionError::NativeWorkspace(
                            "selected general epoch has ambiguous native owner".into(),
                        ));
                    }
                    #[cfg(target_os = "linux")]
                    if row.guard.is_none() {
                        return Err(RepositorySessionError::NativeWorkspace(
                            "selected general epoch lacks native history guard".into(),
                        ));
                    }
                    if rows.is_empty() {
                        rows.try_reserve_exact(selected.len()).map_err(|_| {
                            RepositorySessionError::NativeWorkspace(
                                "selected epoch guard storage unavailable".into(),
                            )
                        })?;
                    }
                    rows.push(row.clone());
                }
                entries.push(entry.clone());
            }
            AcceptanceSnapshot {
                entries,
                rows,
                cleanup_root_count: 0,
                comparison_resources,
                #[cfg(target_os = "linux")]
                _credit: credit,
            }
        };
        let active = || self.session_is_active(token);
        let mut comparison = RepositoryRequestComparison::new(
            snapshot.comparison_resources.as_ref(),
            command_scope.as_deref(),
            &active,
        )?;
        for (entry, request) in snapshot.entries.iter().zip(selected) {
            if !comparison.equal(&entry.request, request)? {
                return Err(RepositorySessionError::ConflictingRequest(
                    request.id.canonical_repo.clone(),
                ));
            }
        }
        let epoch = complete_epoch(&self.workspace, &snapshot.entries)?;
        self.command_source_scope(token)?;
        self.check_source_scope(self.source_scope.as_ref())?;
        let state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let current = matching_validated_active(&state, token)?;
        if !command_scope::scope_is_current(current, command_scope.as_ref()) {
            return Err(RepositorySessionError::SourceService(
                SourceServiceError::ForeignScope,
            ));
        }
        if snapshot.entries.iter().any(|entry| {
            !current
                .entries
                .iter()
                .any(|now| Arc::ptr_eq(&now.request, &entry.request) && now.result == entry.result)
        }) || snapshot
            .rows
            .iter()
            .any(|row| !physical_roots::association_current(&state, current, row))
        {
            return Err(RepositorySessionError::NativeWorkspace(
                "selected epoch association changed during comparison".into(),
            ));
        }
        Ok(epoch)
    }

    pub(super) fn observe_native(
        &self,
        token: RepositorySessionToken,
        demands: impl IntoIterator<Item = PathObservationDemand>,
    ) -> Result<PathObservationEpoch, RepositorySessionError> {
        #[cfg(all(test, target_os = "linux"))]
        {
            self.observe_native_impl(
                token,
                demands,
                None,
                &mut |_| {},
                &mut super::path_observation::report_unassociated_charge,
            )
        }
        #[cfg(not(all(test, target_os = "linux")))]
        {
            self.observe_native_impl(token, demands, None)
        }
    }

    /// Observe the requested demands, using available certificate rows as
    /// frame hints. The requested demand set may also contain other rows.
    #[cfg_attr(all(target_os = "linux", not(test)), allow(dead_code))]
    pub(super) fn observe_native_certificate(
        &self,
        token: RepositorySessionToken,
        demands: impl IntoIterator<Item = PathObservationDemand>,
        certificate: &PathObservationEpoch,
        #[cfg(all(test, target_os = "linux"))] on_first_refusal: &mut dyn FnMut(
            &PathObservationDemand,
        ),
        #[cfg(all(test, target_os = "linux"))]
        on_charge: &mut super::path_observation::SourceChargeCallback<'_>,
    ) -> Result<PathObservationEpoch, RepositorySessionError> {
        self.observe_native_impl(
            token,
            demands,
            Some(certificate),
            #[cfg(all(test, target_os = "linux"))]
            on_first_refusal,
            #[cfg(all(test, target_os = "linux"))]
            on_charge,
        )
    }

    /// Reobserve exactly the certificate's demands for final DICE revision
    /// validation. A partial frame hint uses observe_native_certificate.
    pub(super) fn reobserve_native_certificate(
        &self,
        token: RepositorySessionToken,
        certificate: &PathObservationEpoch,
        #[cfg(all(test, target_os = "linux"))] on_first_refusal: &mut dyn FnMut(
            &PathObservationDemand,
        ),
        #[cfg(all(test, target_os = "linux"))]
        on_charge: &mut super::path_observation::SourceChargeCallback<'_>,
    ) -> Result<PathObservationEpoch, RepositorySessionError> {
        let demands = certificate.observations().keys().cloned();
        #[cfg(not(target_os = "linux"))]
        {
            self.observe_native_certificate(token, demands, certificate)
        }
        #[cfg(target_os = "linux")]
        {
            // Keep any late output credit through the source/root rechecks.
            let mut _merge_output_credit = None;
            let observed = self.observe_native_reduce(
                token,
                demands,
                Some(certificate),
                true,
                #[cfg(test)]
                on_first_refusal,
                #[cfg(test)]
                on_charge,
                #[cfg(test)]
                &mut || {},
                |legacy, physical, sources| {
                    let epochs = std::iter::once(&legacy).chain(physical).chain(sources);
                    let epoch = reobserve_native_observation_epochs(
                        epochs,
                        certificate,
                        |rows, batches| {
                            // The prepaid heap covers both sequential traversals.
                            let (credit, _) = self.reserve_native_batch_storage(
                                token,
                                rows,
                                batches,
                                RepositoryStorageStage::ObservationMergeOutput,
                                super::path_observation::native_batch_output_bytes(rows, batches),
                                None,
                            )?;
                            _merge_output_credit = credit;
                            Ok(())
                        },
                    )?;
                    Ok((epoch, true))
                },
            );
            // This reserve precedes producer I/O. Its rejected batch and
            // input storage have unwound before we try the exact reader.
            let Err(refusal @ RepositorySessionError::NativeStorageLimit {
                stage: RepositoryStorageStage::PhysicalObservation,
                bank: super::repository_physical_root::NativeResourceBank::RetainedBytes,
                ..
            }) = observed
            else {
                return observed;
            };

            // Equality needs no replacement rows. If a row changed, keep the
            // owning admission refusal: this comparison did not retain the
            // new rows required for a revision retry.
            match self.compare_native_certificate_streamed(
                token,
                certificate,
                #[cfg(test)]
                on_first_refusal,
                #[cfg(test)]
                on_charge,
            )? {
                Some(true) => Ok(certificate.clone()),
                Some(false) | None => Err(refusal),
            }
        }
    }

    pub(super) fn compare_native_certificate(
        &self,
        token: RepositorySessionToken,
        certificate: &PathObservationEpoch,
        #[cfg(all(test, target_os = "linux"))] on_first_refusal: &mut dyn FnMut(
            &PathObservationDemand,
        ),
        #[cfg(all(test, target_os = "linux"))]
        on_charge: &mut super::path_observation::SourceChargeCallback<'_>,
    ) -> Result<Option<bool>, RepositorySessionError> {
        #[cfg(target_os = "linux")]
        {
            self.compare_native_certificate_streamed(
                token,
                certificate,
                #[cfg(test)]
                on_first_refusal,
                #[cfg(test)]
                on_charge,
            )
        }
        #[cfg(not(target_os = "linux"))]
        self.observe_native_reduce(
            token,
            certificate.observations().keys().cloned(),
            Some(certificate),
            |legacy, _, _| {
                let compared = legacy
                    .observations()
                    .keys()
                    .eq(certificate.observations().keys())
                    .then_some(&legacy == certificate);
                Ok((compared, compared == Some(true)))
            },
        )
    }

    #[cfg(target_os = "linux")]
    fn compare_native_certificate_streamed(
        &self,
        token: RepositorySessionToken,
        certificate: &PathObservationEpoch,
        #[cfg(test)] on_first_refusal: &mut dyn FnMut(&PathObservationDemand),
        #[cfg(test)] on_charge: &mut super::path_observation::SourceChargeCallback<'_>,
    ) -> Result<Option<bool>, RepositorySessionError> {
        self.check_source_scope(self.source_scope.as_ref())?;
        let root_owners = self.legacy_observation_roots(token)?;
        let roots = normalize_retained_roots(&root_owners)?;
        let (demands, mut input_credit) =
            self.collect_native_demands(token, certificate.observations().keys().cloned())?;
        let rows = demands.len();
        let mut sources = self.split_source_demands(token, demands)?;
        let mut physical =
            self.split_physical_comparison_demands(token, std::mem::take(&mut sources.legacy))?;
        let (demands, mut legacy_credit) = physical.take_legacy();
        if physical.batch_count() == 0 {
            legacy_credit = input_credit.take();
        }
        let legacy_backing = demands
            .capacity()
            .checked_mul(std::mem::size_of::<PathObservationDemand>())
            .zip(legacy_credit.as_ref())
            .map(|(bytes, credit)| (credit, bytes));
        let (reduction, reused) = self.reserve_native_batch_reduction(
            token,
            rows,
            usize::from(!demands.is_empty()) + sources.batch_count(),
            true,
            legacy_backing,
        )?;
        let observed = (|| {
            let legacy = self.observe_legacy_demands(
                &root_owners,
                roots,
                demands,
                #[cfg(test)]
                on_first_refusal,
                #[cfg(test)]
                on_charge,
            )?;
            // The legacy observer consumed only its own vector. Keep the
            // captured physical demand backing charged through the rechecks.
            let retired_legacy = legacy_credit.and_then(|mut credit| {
                (reused != 0).then(|| {
                    credit
                        .split_retained_bytes(reused)
                        .expect("preflighted legacy backing")
                })
            });
            let _reduction = ObservationReductionCredit::new(reduction, retired_legacy);
            let mut pending = Vec::with_capacity(physical.batch_count());
            let mut physical_equal = true;
            for (root, demands, staged) in physical.batches() {
                let scope = physical.scope().ok_or_else(|| {
                    RepositorySessionError::NativeWorkspace(
                        "physical comparison requires original scope".into(),
                    )
                })?;
                let (equal, receipts) = root
                    .compare_with_archive_digests(
                        demands,
                        scope,
                        &|| self.session_is_active(token),
                        certificate,
                        staged,
                    )
                    .map_err(|error| {
                        native_root_observation_error(NativeRootObservationOwner::General, error)
                    })?;
                physical_equal &= equal;
                pending.push(receipts);
            }
            if let Some(scope) = physical.scope() {
                self.check_command_scope(token, scope)?;
            }
            self.check_source_scope(self.source_scope.as_ref())?;
            let source_epochs = sources.observe(self, token, Some(certificate))?;
            let remaining = certificate
                .observations()
                .iter()
                .filter(|(demand, _)| !physical.contains(demand));
            let compared = super::path_observation::compare_native_batch_rows(
                std::iter::once(&legacy).chain(&source_epochs),
                remaining,
            )
            .map_err(|_| {
                RepositorySessionError::NativeWorkspace(
                    "mixed native observation epoch refused".into(),
                )
            })?;
            sources.recheck(self, token)?;
            Ok::<_, RepositorySessionError>((
                compared.map(|equal| equal && physical_equal),
                pending,
            ))
        })();
        self.check_source_scope(self.source_scope.as_ref())?;
        let state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_validated_active(&state, token)?;
        let (compared, pending) = observed?;
        physical.recheck(&state, active)?;
        drop(state);
        if compared == Some(true) {
            for ((root, _, _), receipts) in physical.batches().zip(pending) {
                root.publish_archive_digests(receipts);
            }
        }
        Ok(compared)
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn observe_native_with_charge_origin(
        &self,
        token: RepositorySessionToken,
        demands: impl IntoIterator<Item = PathObservationDemand>,
        on_first_refusal: &mut dyn FnMut(&PathObservationDemand),
    ) -> Result<PathObservationEpoch, RepositorySessionError> {
        self.observe_native_impl(
            token,
            demands,
            None,
            on_first_refusal,
            &mut super::path_observation::report_unassociated_charge,
        )
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn observe_native_with_charge_census(
        &self,
        token: RepositorySessionToken,
        demands: impl IntoIterator<Item = PathObservationDemand>,
        on_first_refusal: &mut dyn FnMut(&PathObservationDemand),
        on_charge: &mut super::path_observation::SourceChargeCallback<'_>,
    ) -> Result<PathObservationEpoch, RepositorySessionError> {
        self.observe_native_impl(token, demands, None, on_first_refusal, on_charge)
    }

    #[cfg(target_os = "linux")]
    fn reserve_native_batch_merge(
        &self,
        token: RepositorySessionToken,
        rows: usize,
        batches: usize,
    ) -> Result<Option<super::repository_physical_root::ResourceCredit>, RepositorySessionError>
    {
        self.reserve_native_batch_reduction(token, rows, batches, false, None)
            .map(|(credit, _)| credit)
    }

    #[cfg(target_os = "linux")]
    fn reserve_native_batch_reduction(
        &self,
        token: RepositorySessionToken,
        rows: usize,
        batches: usize,
        compare_only: bool,
        retired_input: Option<(&ResourceCredit, usize)>,
    ) -> Result<(Option<ResourceCredit>, usize), RepositorySessionError> {
        let (stage, bytes) = if compare_only {
            (
                RepositoryStorageStage::ObservationComparison,
                super::path_observation::native_batch_comparison_bytes(batches),
            )
        } else {
            (
                RepositoryStorageStage::ObservationMerge,
                super::path_observation::native_batch_merge_bytes(rows, batches),
            )
        };
        self.reserve_native_batch_storage(token, rows, batches, stage, bytes, retired_input)
    }

    #[cfg(target_os = "linux")]
    fn reserve_native_batch_storage(
        &self,
        token: RepositorySessionToken,
        rows: usize,
        batches: usize,
        stage: RepositoryStorageStage,
        bytes: Option<usize>,
        retired_input: Option<(&ResourceCredit, usize)>,
    ) -> Result<(Option<ResourceCredit>, usize), RepositorySessionError> {
        let bytes = bytes.ok_or_else(|| {
            RepositorySessionError::NativeWorkspace(format!("{stage:?} storage overflow").into())
        })?;
        if bytes == 0 {
            return Ok((None, 0));
        }
        let resources = {
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            matching_active(&state, token)?;
            let domain = state.claim_domain.as_ref().ok_or_else(|| {
                RepositorySessionError::NativeWorkspace(
                    "missing native observation merge domain".into(),
                )
            })?;
            domain.resources().clone()
        };
        // Reserve the balance before any read. The input allocation remains
        // fully charged until the legacy observer consumes it.
        let reused = retired_input.map_or(0, |(credit, backing)| {
            let reused = backing.min(bytes);
            if credit.covers_retained_only(&resources, reused) {
                reused
            } else {
                0
            }
        });
        let extra = bytes - reused;
        if extra == 0 {
            return Ok((None, reused));
        }
        let credit = reserve_native_storage(&resources, extra, stage, |error| {
            RepositorySessionError::NativeWorkspace(
                format!("{stage:?} refused ({rows} rows, {batches} batches): {error:?}").into(),
            )
        })?;
        Ok((Some(credit), reused))
    }

    fn observe_native_impl(
        &self,
        token: RepositorySessionToken,
        demands: impl IntoIterator<Item = PathObservationDemand>,
        certificate: Option<&PathObservationEpoch>,
        #[cfg(all(test, target_os = "linux"))] on_first_refusal: &mut dyn FnMut(
            &PathObservationDemand,
        ),
        #[cfg(all(test, target_os = "linux"))]
        on_charge: &mut super::path_observation::SourceChargeCallback<'_>,
    ) -> Result<PathObservationEpoch, RepositorySessionError> {
        self.observe_native_reduce(
            token,
            demands,
            certificate,
            #[cfg(target_os = "linux")]
            false,
            #[cfg(all(test, target_os = "linux"))]
            on_first_refusal,
            #[cfg(all(test, target_os = "linux"))]
            on_charge,
            #[cfg(all(test, target_os = "linux"))]
            &mut || {},
            |legacy, physical, sources| {
                #[cfg(target_os = "linux")]
                let epoch = merge_native_observation_epochs(
                    std::iter::once(&legacy).chain(physical).chain(sources),
                )?;
                #[cfg(not(target_os = "linux"))]
                let epoch = {
                    let _ = (physical, sources);
                    legacy
                };
                Ok((epoch, true))
            },
        )
    }

    fn legacy_observation_roots(
        &self,
        token: RepositorySessionToken,
    ) -> Result<Vec<(PathObservationInstanceId, Arc<LegacyRootOwner>)>, RepositorySessionError>
    {
        let state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_validated_active(&state, token)?;
        Ok(state
            .accepted_roots
            .iter()
            .chain(&active.provisional_roots)
            .filter_map(|root| {
                root.root
                    .legacy()
                    .map(|owner| (root.observation_instance, owner.clone()))
            })
            .collect())
    }

    fn observe_legacy_demands(
        &self,
        root_owners: &[(PathObservationInstanceId, Arc<LegacyRootOwner>)],
        roots: Vec<(PathObservationInstanceId, NormalizedAbsolutePath)>,
        demands: impl IntoIterator<Item = PathObservationDemand>,
        #[cfg(all(test, target_os = "linux"))] on_first_refusal: &mut dyn FnMut(
            &PathObservationDemand,
        ),
        #[cfg(all(test, target_os = "linux"))]
        on_charge: &mut super::path_observation::SourceChargeCallback<'_>,
    ) -> Result<PathObservationEpoch, RepositorySessionError> {
        #[cfg(all(test, target_os = "linux"))]
        let observed = super::path_observation::observe_native_scoped_with_charge_census(
            &root_owners,
            roots,
            demands,
            self.source_scope.as_ref(),
            on_first_refusal,
            on_charge,
        );
        #[cfg(not(all(test, target_os = "linux")))]
        let observed = super::path_observation::observe_native_scoped(
            &root_owners,
            roots,
            demands,
            self.source_scope.as_ref(),
        );
        observed.map_err(native_observation_error)
    }

    fn observe_native_reduce<T>(
        &self,
        token: RepositorySessionToken,
        demands: impl IntoIterator<Item = PathObservationDemand>,
        #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] certificate: Option<
            &PathObservationEpoch,
        >,
        #[cfg(target_os = "linux")] compare_only: bool,
        #[cfg(all(test, target_os = "linux"))] on_first_refusal: &mut dyn FnMut(
            &PathObservationDemand,
        ),
        #[cfg(all(test, target_os = "linux"))]
        on_charge: &mut super::path_observation::SourceChargeCallback<'_>,
        #[cfg(all(test, target_os = "linux"))]
        after_merge_admission: &mut dyn FnMut(),
        reduce: impl FnOnce(
            PathObservationEpoch,
            &[PathObservationEpoch],
            &[PathObservationEpoch],
        ) -> Result<(T, bool), RepositorySessionError>,
    ) -> Result<T, RepositorySessionError> {
        self.check_source_scope(self.source_scope.as_ref())?;
        let root_owners = self.legacy_observation_roots(token)?;
        let roots = normalize_retained_roots(&root_owners)?;
        #[cfg(target_os = "linux")]
        let (demands, native_input_credit) = self.collect_native_demands(token, demands)?;
        #[cfg(target_os = "linux")]
        let merge_rows = demands.len();
        #[cfg(target_os = "linux")]
        let mut sources = self.split_source_demands(token, demands)?;
        #[cfg(target_os = "linux")]
        let mut physical =
            self.split_physical_demands(token, std::mem::take(&mut sources.legacy))?;
        #[cfg(target_os = "linux")]
        let input_backing = physical
            .legacy
            .capacity()
            .checked_mul(std::mem::size_of::<PathObservationDemand>())
            .zip(native_input_credit.as_ref())
            .map(|(bytes, credit)| (credit, bytes));
        #[cfg(target_os = "linux")]
        let (reduction, reused) = self.reserve_native_batch_reduction(
            token,
            merge_rows,
            usize::from(!physical.legacy.is_empty())
                + physical.batch_count()
                + sources.batch_count(),
            compare_only,
            input_backing,
        )?;
        #[cfg(target_os = "linux")]
        let demands = std::mem::take(&mut physical.legacy);
        #[cfg(all(test, target_os = "linux"))]
        after_merge_admission();
        let observed = self.observe_legacy_demands(
            &root_owners,
            roots,
            demands,
            #[cfg(all(test, target_os = "linux"))]
            on_first_refusal,
            #[cfg(all(test, target_os = "linux"))]
            on_charge,
        );
        #[cfg(target_os = "linux")]
        let retired_input = native_input_credit.and_then(|mut input| {
            // The legacy observer has consumed the vector. Its returned
            // epoch owns a separately allocated sorted map. Retain only the
            // admitted part of this debit for merge and association checks.
            (reused != 0 && observed.is_ok()).then(|| {
                input
                    .split_retained_bytes(reused)
                    .expect("preflighted input backing")
            })
        });
        #[cfg(target_os = "linux")]
        let mut reduction = ObservationReductionCredit::new(reduction, retired_input);
        #[cfg(target_os = "linux")]
        let observed = observed.and_then(|legacy| {
            let (physical_epochs, pending) =
                physical.observe(self, token, certificate, Some(&mut reduction))?;
            let source_epochs = sources.observe(self, token, certificate)?;
            let result = reduce(legacy, &physical_epochs, &source_epochs)?;
            sources.recheck(self, token)?;
            Ok((result, pending))
        });
        self.check_source_scope(self.source_scope.as_ref())?;
        let state = self
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let active = matching_validated_active(&state, token)?;
        #[cfg(target_os = "linux")]
        {
            let ((result, publish_receipts), pending) = observed?;
            physical.recheck(&state, active)?;
            drop(state);
            if publish_receipts {
                physical.publish_archive_digests(pending);
            }
            Ok(result)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = active;
            reduce(observed?, &[], &[]).map(|(result, _)| result)
        }
    }

    pub(super) fn accept(
        &self,
        token: RepositorySessionToken,
        selected: &[Arc<RepositoryMaterializationRequest>],
        validation: impl Into<RepositoryAcceptanceValidation>,
    ) -> Result<(), RepositorySessionError> {
        let validation = validation.into();
        let command_scope = self.command_source_scope(token)?;
        self.check_source_scope(self.source_scope.as_ref())?;
        let snapshot = {
            let state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            if let Some(scope) = &command_scope {
                scope
                    .check()
                    .map_err(RepositorySessionError::SourceService)?;
            }
            self.check_source_scope(self.source_scope.as_ref())?;
            let active = matching_validated_active(&state, token)?;
            if !command_scope::scope_is_current(active, command_scope.as_ref()) {
                return Err(RepositorySessionError::SourceService(
                    SourceServiceError::ForeignScope,
                ));
            }
            let cleanup_root_count = state
                .accepted_roots
                .len()
                .checked_add(active.provisional_roots.len())
                .ok_or_else(|| {
                    RepositorySessionError::NativeWorkspace(
                        "selection cleanup count overflow".into(),
                    )
                })?;
            #[cfg(target_os = "linux")]
            let credit = state
                .claim_domain
                .as_ref()
                .map(|domain| {
                    let count = cleanup_root_count
                        .checked_add(selected.len())
                        .and_then(|n| n.checked_add(validation.rows.len()))
                        .ok_or_else(|| {
                            RepositorySessionError::NativeWorkspace(
                                "selection cleanup count overflow".into(),
                            )
                        })?;
                    let dynamic =
                        cloned_epoch_dynamic_storage(active.entries.iter().filter(|entry| {
                            selected
                                .iter()
                                .any(|request| request.id == entry.request.id)
                        }))?;
                    let bytes = count
                        .checked_mul(
                            8 * std::mem::size_of::<RetainedRepositoryRoot>()
                                + 16 * std::mem::size_of::<RepositoryMaterializationEpochEntry>()
                                + 128,
                        )
                        .and_then(|n| n.checked_add(4096))
                        .and_then(|n| n.checked_add(dynamic))
                        .ok_or_else(|| {
                            RepositorySessionError::NativeWorkspace(
                                "selection cleanup storage overflow".into(),
                            )
                        })?;
                    domain.reserve_acceptance_storage(
                        bytes,
                        RepositoryStorageStage::AcceptanceSnapshot,
                    )
                })
                .transpose()?;
            // Declare guards before semantic clones so even a local refusal
            // retires entries before the complete-history row guards.
            let mut rows = Vec::with_capacity(selected.len());
            let mut entries = Vec::with_capacity(selected.len());
            for entry in &active.entries {
                if !selected
                    .iter()
                    .any(|request| request.id == entry.request.id)
                {
                    continue;
                }
                if let RepositoryMaterializationResult::Success(
                    RepositoryMaterializationSuccess::Immutable {
                        observation_instance,
                        ..
                    },
                ) = &entry.result
                {
                    let mut matching = state
                        .accepted_roots
                        .iter()
                        .chain(&active.provisional_roots)
                        .filter(|row| {
                            row.observation_instance == *observation_instance
                                && Arc::ptr_eq(&row.request, &entry.request)
                        });
                    let row = matching.next().ok_or_else(|| {
                        RepositorySessionError::NativeWorkspace(
                            "selected immutable result lacks native owner".into(),
                        )
                    })?;
                    if matching.next().is_some() {
                        return Err(RepositorySessionError::NativeWorkspace(
                            "selected immutable result has ambiguous owner".into(),
                        ));
                    }
                    rows.push(row.clone());
                }
                entries.push(entry.clone());
            }
            AcceptanceSnapshot {
                entries,
                rows,
                cleanup_root_count,
                #[cfg(target_os = "linux")]
                comparison_resources: state
                    .claim_domain
                    .as_ref()
                    .map(|domain| domain.resources().clone()),
                #[cfg(not(target_os = "linux"))]
                comparison_resources: None,
                #[cfg(target_os = "linux")]
                _credit: credit,
            }
        };
        // Foreign request and validation equality can walk full immutable
        // histories. No such traversal runs while the actor mutex is held.
        let active = || self.session_is_active(token);
        let mut comparison = RepositoryRequestComparison::new(
            snapshot.comparison_resources.as_ref(),
            command_scope.as_deref(),
            &active,
        )?;
        let accepted = selected_acceptance(
            &snapshot.entries,
            selected,
            validation.rows,
            &mut |left, right| comparison.equal(left, right),
        )?;
        drop(validation.construction_credit);
        #[cfg(target_os = "linux")]
        let claim_domain;
        let released = {
            let mut state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            if let Some(scope) = &command_scope {
                scope
                    .check()
                    .map_err(RepositorySessionError::SourceService)?;
            }
            self.check_source_scope(self.source_scope.as_ref())?;
            let active = matching_validated_active(&state, token)?;
            if !command_scope::scope_is_current(active, command_scope.as_ref()) {
                return Err(RepositorySessionError::SourceService(
                    SourceServiceError::ForeignScope,
                ));
            }
            if snapshot.entries.iter().any(|entry| {
                !active.entries.iter().any(|now| {
                    Arc::ptr_eq(&now.request, &entry.request) && now.result == entry.result
                })
            }) || snapshot
                .rows
                .iter()
                .any(|row| !physical_roots::association_current(&state, active, row))
                || state
                    .accepted_roots
                    .len()
                    .checked_add(active.provisional_roots.len())
                    .is_none_or(|count| count > snapshot.cleanup_root_count)
            {
                return Err(RepositorySessionError::NativeWorkspace(
                    "selected association changed during acceptance".into(),
                ));
            }
            let selected_instances = accepted
                .iter()
                .filter_map(|accepted| match &accepted.success {
                    RepositoryMaterializationSuccess::Local => None,
                    RepositoryMaterializationSuccess::Immutable {
                        observation_instance,
                        ..
                    } => Some(*observation_instance),
                })
                .collect::<Vec<_>>();
            let keep_root = |root: &RetainedRepositoryRoot| {
                selected_instances.contains(&root.observation_instance)
                    && accepted
                        .iter()
                        .any(|selected| Arc::ptr_eq(&selected.request, &root.request))
            };
            let retained_count = state
                .accepted_roots
                .iter()
                .chain(&active.provisional_roots)
                .filter(|root| keep_root(root))
                .count();
            if retained_count > selected_instances.len() {
                return Err(RepositorySessionError::NativeWorkspace(
                    "selected immutable result has ambiguous native owner".into(),
                ));
            }
            let storage_overflow = || {
                RepositorySessionError::NativeWorkspace("accepted root storage overflow".into())
            };
            #[cfg(target_os = "linux")]
            let mut peak_credit = state
                .claim_domain
                .as_ref()
                .map(|domain| {
                    let dynamic = cloned_epoch_dynamic_storage(&snapshot.entries)?;
                    let controls = accepted
                        .len()
                        .checked_mul(128)
                        .and_then(|n| n.checked_add(256))
                        .ok_or_else(storage_overflow)?;
                    // Accepted rows own one success path. Request names and
                    // validation rows stay with their existing shared owners.
                    let durable_controls = accepted.iter().try_fold(controls, |bytes, row| {
                        let path_bytes = match &row.success {
                            RepositoryMaterializationSuccess::Immutable { generation_root, .. } => {
                                generation_root.capacity()
                            }
                            RepositoryMaterializationSuccess::Local => 0,
                        };
                        bytes.checked_add(path_bytes).ok_or_else(storage_overflow)
                    })?;
                    // Preserve the complete prior peak while the old tables
                    // and acceptance snapshots still coexist.
                    let peak = accepted
                        .len()
                        .checked_mul(
                            4 * (std::mem::size_of::<RetainedRepositoryRoot>()
                                + std::mem::size_of::<AcceptedRepository>()),
                        )
                        .and_then(|n| n.checked_add(controls))
                        .and_then(|n| n.checked_add(dynamic))
                        .ok_or_else(storage_overflow)?;
                    let credit = domain.reserve_acceptance_storage(
                        peak,
                        RepositoryStorageStage::AcceptedRoots,
                    )?;
                    Ok::<_, RepositorySessionError>((credit, peak, durable_controls))
                })
                .transpose()?;
            let mut retained = Vec::new();
            retained
                .try_reserve_exact(retained_count)
                .map_err(|_| storage_overflow())?;
            #[cfg(target_os = "linux")]
            let scratch_credit = peak_credit
                .as_mut()
                .map(|(credit, peak, controls)| {
                    let durable = accepted
                        .capacity()
                        .checked_mul(std::mem::size_of::<AcceptedRepository>())
                        .and_then(|n| {
                            n.checked_add(
                                retained
                                    .capacity()
                                    .checked_mul(std::mem::size_of::<RetainedRepositoryRoot>())?,
                            )
                        })
                        .and_then(|n| n.checked_add(*controls))
                        .ok_or_else(storage_overflow)?;
                    let scratch = peak.checked_sub(durable).ok_or_else(storage_overflow)?;
                    credit
                        .split_retained_bytes(scratch)
                        .map_err(|_| storage_overflow())
                })
                .transpose()?;
            #[cfg(target_os = "linux")]
            let next_credit = peak_credit.map(|(credit, _, _)| Arc::new(credit));
            #[cfg(target_os = "linux")]
            let old_credit = std::mem::replace(&mut state.accepted_roots_credit, next_credit);
            let mut active = state.active.take().expect("matching active session exists");
            let mut released = Vec::new();
            for root in state
                .accepted_roots
                .drain(..)
                .chain(active.provisional_roots.drain(..))
            {
                if keep_root(&root) {
                    retained.push(root);
                } else {
                    released.push(root);
                }
            }
            state.accepted_roots = retained;
            let previous = std::mem::replace(&mut state.accepted, accepted);
            #[cfg(target_os = "linux")]
            {
                claim_domain = state.claim_domain.clone();
            }
            #[cfg(not(target_os = "linux"))]
            let (old_credit, scratch_credit) = ((), ());
            // Semantic owners retire before guarded rows; the peak quote
            // stays live until these old tables and the snapshot are gone.
            (previous, active, released, old_credit, snapshot, scratch_credit)
        };
        drop(released);
        #[cfg(target_os = "linux")]
        if let Some(domain) = claim_domain {
            domain.prune_retired_claims();
        }
        Ok(())
    }

    pub(super) fn discard(
        &self,
        token: RepositorySessionToken,
    ) -> Result<(), RepositorySessionError> {
        #[cfg(target_os = "linux")]
        let claim_domain;
        let released = {
            let mut state = self
                .state
                .lock()
                .expect("repository materializer mutex poisoned");
            matching_active(&state, token)?;
            #[cfg(target_os = "linux")]
            {
                claim_domain = state.claim_domain.clone();
            }
            state.active.take().expect("matching active session exists")
        };
        drop(released);
        #[cfg(target_os = "linux")]
        if let Some(domain) = claim_domain {
            domain.prune_retired_claims();
        }
        Ok(())
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(in crate::runtime) fn claim_inventory_for_test(
        &self,
    ) -> Option<reservations::NativeClaimInventory> {
        let domain = self.state.lock().unwrap().claim_domain.clone()?;
        Some(domain.claim_inventory_for_test())
    }
}

#[allow(dead_code)]
enum PreparedMaterializationAttempt {
    Local,
    Immutable {
        source_identity: Arc<str>,
        root: tempfile::TempDir,
        path_policy: RepositoryMaterializationPathPolicy,
    },
    Result(RepositoryMaterializationResult),
}

#[allow(dead_code)]

fn matching_active(
    state: &RepositoryMaterializerState,
    token: RepositorySessionToken,
) -> Result<&ActiveRepositorySession, RepositorySessionError> {
    match state.active.as_ref() {
        Some(active) if active.token == token => Ok(active),
        active => Err(RepositorySessionError::StaleToken {
            active: active.map(|active| active.token),
            supplied: token,
        }),
    }
}

#[allow(dead_code)]
fn matching_active_mut(
    state: &mut RepositoryMaterializerState,
    token: RepositorySessionToken,
) -> Result<&mut ActiveRepositorySession, RepositorySessionError> {
    match state.active.as_mut() {
        Some(active) if active.token == token => Ok(active),
        active => Err(RepositorySessionError::StaleToken {
            active: active.as_deref().map(|active| active.token),
            supplied: token,
        }),
    }
}

#[allow(dead_code)]
fn matching_validated_active(
    state: &RepositoryMaterializerState,
    token: RepositorySessionToken,
) -> Result<&ActiveRepositorySession, RepositorySessionError> {
    let active = matching_active(state, token)?;
    if active.validation != RepositorySessionValidation::Complete {
        return Err(RepositorySessionError::ValidationIncomplete);
    }
    Ok(active)
}

#[allow(dead_code)]
fn matching_validated_active_mut(
    state: &mut RepositoryMaterializerState,
    token: RepositorySessionToken,
) -> Result<&mut ActiveRepositorySession, RepositorySessionError> {
    let active = matching_active_mut(state, token)?;
    if active.validation != RepositorySessionValidation::Complete {
        return Err(RepositorySessionError::ValidationIncomplete);
    }
    Ok(active)
}

#[allow(dead_code)]
fn upsert_epoch_entry(
    entries: &mut Vec<RepositoryMaterializationEpochEntry>,
    entry: RepositoryMaterializationEpochEntry,
) {
    let repo = &entry.request.id.canonical_repo;
    match entries.binary_search_by(|candidate| candidate.request.id.canonical_repo.cmp(repo)) {
        Ok(index) => entries[index] = entry,
        Err(index) => entries.insert(index, entry),
    }
}

#[allow(dead_code)]
fn complete_epoch(
    workspace: &NormalizedAbsolutePath,
    entries: &[RepositoryMaterializationEpochEntry],
) -> Result<RepositoryMaterializationResultEpoch, RepositorySessionError> {
    RepositoryMaterializationResultEpoch::project_entries(workspace.clone(), entries, None)
        .map_err(|_| RepositorySessionError::WrongWorkspace)
}

// Four occurrences conservatively cover snapshots, accepted-success clones,
// and the transient sorted/map projections in complete_epoch. Read borrowed
// capacities before any dynamic path, diagnostic, or canonical-key clone.
fn cloned_epoch_dynamic_storage<'a>(
    entries: impl IntoIterator<Item = &'a RepositoryMaterializationEpochEntry>,
) -> Result<usize, RepositorySessionError> {
    entries.into_iter().try_fold(0usize, |total, entry| {
        cloned_materialization_dynamic_storage(&entry.request.id.canonical_repo, &entry.result)?
            .checked_add(total)
            .ok_or_else(|| {
                RepositorySessionError::NativeWorkspace("epoch dynamic storage overflow".into())
            })
    })
}

fn cloned_materialization_dynamic_storage(
    repository: &CanonicalRepoName,
    result: &RepositoryMaterializationResult,
) -> Result<usize, RepositorySessionError> {
    let result = match result {
        RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            generation_root,
            ..
        }) => generation_root.capacity(),
        RepositoryMaterializationResult::SpecError(message)
        | RepositoryMaterializationResult::TransportError { message, .. }
        | RepositoryMaterializationResult::MaterializationError { message, .. } => {
            message.capacity()
        }
        RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Local) => 0,
    };
    result
        .checked_add(repository.retained_capacity_bytes())
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| {
            RepositorySessionError::NativeWorkspace("epoch dynamic storage overflow".into())
        })
}

#[allow(dead_code)]
fn selected_acceptance(
    entries: &[RepositoryMaterializationEpochEntry],
    selected: &[Arc<RepositoryMaterializationRequest>],
    validation: Vec<RepositoryValidation>,
    equal: &mut impl FnMut(
        &RepositoryMaterializationRequest,
        &RepositoryMaterializationRequest,
    ) -> Result<bool, RepositorySessionError>,
) -> Result<Vec<AcceptedRepository>, RepositorySessionError> {
    let mut selected = selected.to_vec();
    selected.sort_by(|left, right| left.id.canonical_repo.cmp(&right.id.canonical_repo));
    if let Some(pair) = selected.windows(2).find(|pair| pair[0].id == pair[1].id) {
        return Err(if equal(&pair[0], &pair[1])? {
            RepositorySessionError::DuplicateSelection(pair[0].id.canonical_repo.clone())
        } else {
            RepositorySessionError::ConflictingRequest(pair[0].id.canonical_repo.clone())
        });
    }
    let mut validation = validation;
    validation.sort_by(|left, right| {
        left.request
            .id
            .canonical_repo
            .cmp(&right.request.id.canonical_repo)
    });
    if let Some(pair) = validation
        .windows(2)
        .find(|pair| pair[0].request.id == pair[1].request.id)
    {
        return Err(if equal(&pair[0].request, &pair[1].request)? {
            RepositorySessionError::InvalidValidation(pair[0].request.id.canonical_repo.clone())
        } else {
            RepositorySessionError::ConflictingRequest(pair[0].request.id.canonical_repo.clone())
        });
    }
    let mut accepted = Vec::new();
    for request in selected {
        let entry = entries
            .iter()
            .find(|entry| entry.request.id == request.id)
            .ok_or_else(|| {
                RepositorySessionError::UnknownSelection(request.id.canonical_repo.clone())
            })?;
        if !equal(&entry.request, &request)? {
            return Err(RepositorySessionError::ConflictingRequest(
                request.id.canonical_repo.clone(),
            ));
        }
        let RepositoryMaterializationResult::Success(success) = &entry.result else {
            return Err(RepositorySessionError::NonSuccessSelection(
                request.id.canonical_repo.clone(),
            ));
        };
        let selected_validation = validation
            .iter()
            .find(|candidate| candidate.request.id == request.id)
            .map(|candidate| {
                if !equal(&candidate.request, &request)? {
                    Err(RepositorySessionError::ConflictingRequest(
                        request.id.canonical_repo.clone(),
                    ))
                } else {
                    Ok(candidate)
                }
            })
            .transpose()?;
        if !valid_validation(
            success,
            selected_validation
                .map(RepositoryValidation::observations)
                .unwrap_or_default(),
        ) {
            return Err(RepositorySessionError::InvalidValidation(
                request.id.canonical_repo.clone(),
            ));
        }
        // General workspaces re-enter through a fresh native scope. Their
        // exact physical root and history remain in the associated root rows.
        let reusable = selected_validation.filter(|row| row.reusable_after_acceptance());
        accepted.push(AcceptedRepository {
            request: entry.request.clone(),
            success: success.clone(),
            validation: reusable
                .map(|candidate| candidate.observations.clone())
                .unwrap_or_else(|| Arc::from([])),
            #[cfg(target_os = "linux")]
            _selection_credit: reusable.and_then(|candidate| candidate.selection_credit.clone()),
        });
    }
    if let Some(unselected) = validation.iter().find(|candidate| {
        !accepted
            .iter()
            .any(|entry| entry.request.id == candidate.request.id)
    }) {
        return Err(RepositorySessionError::InvalidValidation(
            unselected.request.id.canonical_repo.clone(),
        ));
    }
    Ok(accepted)
}

#[allow(dead_code)]
fn valid_validation(
    success: &RepositoryMaterializationSuccess,
    observations: &[(PathObservationDemand, PathObservationResult)],
) -> bool {
    observations
        .iter()
        .enumerate()
        .all(|(index, (demand, result))| {
            !observations[..index]
                .iter()
                .any(|(prior, _)| prior == demand)
                && demand.operation() == result.operation()
                && match success {
                    RepositoryMaterializationSuccess::Local => {
                        demand.namespace() == PathObservationNamespace::Host
                    }
                    RepositoryMaterializationSuccess::Immutable {
                        observation_instance,
                        ..
                    } => {
                        demand.namespace()
                            == PathObservationNamespace::Materialization(*observation_instance)
                    }
                }
        })
}

#[allow(dead_code)]
fn normalize_retained_roots(
    roots: &[(PathObservationInstanceId, Arc<LegacyRootOwner>)],
) -> Result<Vec<(PathObservationInstanceId, NormalizedAbsolutePath)>, RepositorySessionError> {
    roots
        .iter()
        .map(|(instance, root)| {
            let path = root.path().to_path_buf();
            NormalizedAbsolutePath::new(path.clone())
                .map(|root| (*instance, root))
                .map_err(|_| RepositorySessionError::InvalidRetainedRoot(path))
        })
        .collect()
}

#[allow(dead_code)]
pub(super) fn validation_epoch_is_dirty(
    previous: &[(PathObservationDemand, PathObservationResult)],
    observed: &PathObservationEpoch,
) -> bool {
    previous.iter().any(|(demand, prior_result)| {
        observed.get(demand).is_none_or(|observed| {
            observation_is_dirty(
                demand,
                prior_result,
                observed,
                previous_has_file_content(previous, demand),
            )
        })
    })
}

#[allow(dead_code)]
fn validation_is_dirty(
    previous: &[(PathObservationDemand, PathObservationResult)],
    roots: &[(PathObservationInstanceId, PathBuf)],
    mut observe: impl FnMut(&PathObservationDemand, Option<&Path>) -> PathObservationResult,
) -> bool {
    let mut observed = Vec::with_capacity(previous.len());
    for (demand, _) in previous {
        let root = match demand.namespace() {
            PathObservationNamespace::Host => None,
            PathObservationNamespace::Materialization(instance) => {
                let Some((_, root)) = roots.iter().find(|(candidate, _)| *candidate == instance)
                else {
                    return true;
                };
                Some(root.as_path())
            }
        };
        observed.push(observe(demand, root));
    }
    previous
        .iter()
        .zip(&observed)
        .any(|((demand, prior_result), observed)| {
            observation_is_dirty(
                demand,
                prior_result,
                observed,
                previous_has_file_content(previous, demand),
            )
        })
}

#[allow(dead_code)]
fn previous_has_file_content(
    previous: &[(PathObservationDemand, PathObservationResult)],
    demand: &PathObservationDemand,
) -> bool {
    previous.iter().any(|(candidate, _)| {
        candidate.namespace() == demand.namespace()
            && candidate.path() == demand.path()
            && matches!(
                candidate.operation(),
                PathObservationOperation::FileBytes | PathObservationOperation::FileDigest
            )
    })
}

#[allow(dead_code)]
fn observation_is_dirty(
    demand: &PathObservationDemand,
    previous: &PathObservationResult,
    observed: &PathObservationResult,
    has_file_content: bool,
) -> bool {
    if observed.operation() != demand.operation() || observation_has_error(observed) {
        return true;
    }
    match (previous, observed) {
        (PathObservationResult::Lstat(previous), PathObservationResult::Lstat(observed)) => {
            lstat_is_dirty(previous, observed, has_file_content)
        }
        (
            PathObservationResult::DirectoryTraversal(PathOperationResult::Present(
                DirectoryTraversalObservation::ExactLstat(previous),
            )),
            PathObservationResult::DirectoryTraversal(PathOperationResult::Present(
                DirectoryTraversalObservation::ExactLstat(observed),
            )),
        ) => lstat_is_dirty(
            &PathOperationResult::Present(*previous),
            &PathOperationResult::Present(*observed),
            has_file_content,
        ),
        (
            PathObservationResult::DirectoryTraversal(previous),
            PathObservationResult::DirectoryTraversal(observed),
        ) => previous != observed,
        (
            PathObservationResult::FileBytes(previous),
            PathObservationResult::FileBytes(observed),
        ) => previous != observed,
        (
            PathObservationResult::FileDigest(previous),
            PathObservationResult::FileDigest(observed),
        ) => previous != observed,
        (PathObservationResult::ReadLink(previous), PathObservationResult::ReadLink(observed)) => {
            previous != observed
        }
        (
            PathObservationResult::DirectoryEntries(previous),
            PathObservationResult::DirectoryEntries(observed),
        ) => previous != observed,
        (
            PathObservationResult::WindowsLongPath(previous),
            PathObservationResult::WindowsLongPath(observed),
        ) => previous != observed,
        (
            PathObservationResult::WindowsOptionPathLongName(previous),
            PathObservationResult::WindowsOptionPathLongName(observed),
        ) => previous != observed,
        _ => true,
    }
}

#[allow(dead_code)]
fn observation_has_error(result: &PathObservationResult) -> bool {
    match result {
        PathObservationResult::Lstat(result) => {
            matches!(result, PathOperationResult::Error(_))
        }
        PathObservationResult::ReadLink(result) => {
            matches!(result, PathOperationResult::Error(_))
        }
        PathObservationResult::FileBytes(result) => {
            matches!(result, PathOperationResult::Error(_))
        }
        PathObservationResult::FileDigest(result) => {
            matches!(result, PathOperationResult::Error(_))
        }
        PathObservationResult::DirectoryEntries(result) => {
            matches!(result, PathOperationResult::Error(_))
        }
        PathObservationResult::DirectoryTraversal(result) => {
            matches!(result, PathOperationResult::Error(_))
        }
        PathObservationResult::InputImage(_) => true,
        PathObservationResult::WindowsLongPath(_) => false,
        PathObservationResult::WindowsOptionPathLongName(_) => false,
    }
}

#[allow(dead_code)]
fn lstat_is_dirty(
    previous: &PathOperationResult<PathLstat>,
    observed: &PathOperationResult<PathLstat>,
    has_file_content: bool,
) -> bool {
    match (previous, observed) {
        (PathOperationResult::Missing, PathOperationResult::Missing) => false,
        (PathOperationResult::Present(previous), PathOperationResult::Present(observed)) => {
            if previous.kind() != observed.kind() {
                return true;
            }
            match previous.kind() {
                PathNodeKind::RegularFile | PathNodeKind::SpecialFile => {
                    previous.size() != observed.size()
                        || (!has_file_content
                            && (previous.node_id() != observed.node_id()
                                || previous.mtime_millis() != observed.mtime_millis()))
                }
                PathNodeKind::Directory | PathNodeKind::Symlink => false,
            }
        }
        _ => true,
    }
}

#[async_trait]
impl RepositoryIo for LocalRepositoryIo {
    async fn materialize(
        &self,
        workspace: &Path,
        repo_spec: &RepoSpec,
    ) -> Result<RepositoryIoOutcome, RepositoryTransportError> {
        let workspace = workspace.to_path_buf();
        let repo_spec = repo_spec.clone();
        let result = tokio::task::spawn_blocking(move || materialize(&workspace, &repo_spec))
            .await
            .map_err(|error| RepositoryTransportError {
                message: format!("joining repository materializer: {error}").into(),
            })??;
        match result {
            Materialized::Local { source_root } => Ok(RepositoryIoOutcome::Local { source_root }),
            Materialized::Immutable { bytes, root } => {
                let source_identity = source_identity(&bytes);
                let (generation_root, observation_instance) = self.retain(root)?;
                Ok(RepositoryIoOutcome::Immutable {
                    source_identity,
                    generation_root,
                    observation_instance,
                })
            }
            Materialized::AssociatedImmutable {
                source_identity,
                root,
                ..
            } => {
                let (generation_root, observation_instance) = self.retain(root)?;
                Ok(RepositoryIoOutcome::Immutable {
                    source_identity,
                    generation_root,
                    observation_instance,
                })
            }
        }
    }
}

pub(super) enum Materialized {
    Local {
        source_root: PathBuf,
    },
    Immutable {
        bytes: Vec<u8>,
        root: tempfile::TempDir,
    },
    AssociatedImmutable {
        source_identity: Arc<str>,
        root: tempfile::TempDir,
        path_policy: RepositoryMaterializationPathPolicy,
    },
}

fn materialize(
    workspace: &Path,
    repo_spec: &RepoSpec,
) -> Result<Materialized, RepositoryTransportError> {
    let bzl_file = repo_spec.rule_id.bzl_file.to_string();
    match (bzl_file.as_str(), repo_spec.rule_id.rule_name.as_str()) {
        ("@@bazel_tools//tools/build_defs/repo:local.bzl", "local_repository") => {
            materialize_local(workspace, repo_spec)
        }
        ("@@bazel_tools//tools/build_defs/repo:http.bzl", "http_archive") => {
            materialize_archive(repo_spec)
        }
        ("@@bazel_tools//tools/build_defs/repo:git.bzl", "git_repository") => {
            materialize_git(repo_spec)
        }
        _ => Err(unsupported("unsupported repository override rule")),
    }
}

trait GeneratedRepositoryFileEffectsIo {
    fn temporary_root(&mut self) -> Result<tempfile::TempDir, String>;
    fn create_parent(&mut self, path: &Path) -> Result<(), String>;
    fn create_file(&mut self, path: &Path) -> Result<File, String>;
    fn create_symlink(&mut self, source: &Path, path: &Path) -> Result<(), String>;
    fn write_file(&mut self, file: &mut File, content: &[u8]) -> Result<(), String>;
    fn flush_file(&mut self, file: &mut File) -> Result<(), String>;
    fn set_mode(&mut self, path: &Path, executable: bool) -> Result<(), String>;
}

struct NativeGeneratedRepositoryFileEffectsIo;

impl GeneratedRepositoryFileEffectsIo for NativeGeneratedRepositoryFileEffectsIo {
    fn temporary_root(&mut self) -> Result<tempfile::TempDir, String> {
        tempfile::tempdir().map_err(|error| error.to_string())
    }

    fn create_parent(&mut self, path: &Path) -> Result<(), String> {
        std::fs::create_dir_all(path).map_err(|error| error.to_string())
    }

    fn create_file(&mut self, path: &Path) -> Result<File, String> {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .map_err(|error| error.to_string())
    }

    fn create_symlink(&mut self, source: &Path, path: &Path) -> Result<(), String> {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(source, path).map_err(|error| error.to_string())
        }
        #[cfg(not(unix))]
        {
            let _ = (source, path);
            Err("generated repository symlinks are unsupported on this platform".into())
        }
    }

    fn write_file(&mut self, file: &mut File, content: &[u8]) -> Result<(), String> {
        file.write_all(content).map_err(|error| error.to_string())
    }

    fn flush_file(&mut self, file: &mut File) -> Result<(), String> {
        file.flush().map_err(|error| error.to_string())
    }

    fn set_mode(&mut self, path: &Path, executable: bool) -> Result<(), String> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            std::fs::set_permissions(
                path,
                std::fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 }),
            )
            .map_err(|error| error.to_string())?;
        }
        #[cfg(not(unix))]
        {
            let _ = (path, executable);
            Err("generated repository executable mode is unsupported on this platform".into())
        }
        #[cfg(unix)]
        Ok(())
    }
}

fn generated_repository_file_effect_source_association(
    plan: &GeneratedRepositoryFileEffectPlan,
) -> Arc<str> {
    let mut digest = Sha256::new();
    if plan.has_symlinks() {
        digest.update(b"slug.generated-repository-symlink-effects.v1\0");
        for effect in plan.ordered_effects() {
            match effect {
                GeneratedRepositoryOrderedEffectRef::File(file) => {
                    digest.update(b"file\0");
                    for bytes in [file.path().as_bytes(), file.content()] {
                        digest.update((bytes.len() as u64).to_be_bytes());
                        digest.update(bytes);
                    }
                    digest.update([u8::from(file.executable())]);
                }
                GeneratedRepositoryOrderedEffectRef::Symlink(link) => {
                    digest.update(b"symlink\0");
                    for bytes in [
                        link.path().as_bytes(),
                        link.source().path_str().as_bytes(),
                        link.content(),
                    ] {
                        digest.update((bytes.len() as u64).to_be_bytes());
                        digest.update(bytes);
                    }
                    match link.source().namespace() {
                        PathObservationNamespace::Host => digest.update(b"host\0"),
                        PathObservationNamespace::Materialization(instance) => {
                            digest.update(b"materialization\0");
                            digest.update(instance.value().to_be_bytes());
                        }
                    }
                }
                GeneratedRepositoryOrderedEffectRef::Archive(_)
                | GeneratedRepositoryOrderedEffectRef::Delete(_) => {
                    unreachable!("symlink/filesystem mixtures are rejected by the plan builder")
                }
            }
        }
        return Arc::from(hex::encode(digest.finalize()));
    }
    if plan.has_filesystem_operations() {
        digest.update(b"slug.generated-repository-ordered-effects.v1\0");
        for effect in plan.ordered_effects() {
            match effect {
                GeneratedRepositoryOrderedEffectRef::File(file) => {
                    digest.update(b"file\0");
                    for bytes in [file.path().as_bytes(), file.content()] {
                        digest.update((bytes.len() as u64).to_be_bytes());
                        digest.update(bytes);
                    }
                    digest.update([u8::from(file.executable())]);
                }
                GeneratedRepositoryOrderedEffectRef::Archive(archive) => {
                    match (archive.format(), archive.output()) {
                        (
                            GeneratedRepositoryArchiveFormat::TarXz,
                            GeneratedRepositoryArchiveOutput::RepositoryRoot,
                        ) => digest.update(b"tar-xz-root\0"),
                        (
                            GeneratedRepositoryArchiveFormat::TarGz,
                            GeneratedRepositoryArchiveOutput::RepositoryRoot,
                        ) => digest.update(b"tar-gz-root\0"),
                    }
                    digest.update((archive.urls().len() as u64).to_be_bytes());
                    for url in archive.urls() {
                        digest.update((url.len() as u64).to_be_bytes());
                        digest.update(url.as_bytes());
                    }
                    // Legacy plans reject omission before they can reach this identity writer.
                    digest.update(
                        archive
                            .expected_sha256()
                            .expect("validated pinned legacy plan"),
                    );
                    digest.update((archive.strip_prefix().len() as u64).to_be_bytes());
                    digest.update(archive.strip_prefix().as_bytes());
                    for bytes in [
                        archive.canonical_id().as_bytes(),
                        archive.declared_integrity().as_bytes(),
                    ] {
                        digest.update((bytes.len() as u64).to_be_bytes());
                        digest.update(bytes);
                    }
                }
                GeneratedRepositoryOrderedEffectRef::Delete(path) => {
                    digest.update(b"delete\0");
                    digest.update((path.len() as u64).to_be_bytes());
                    digest.update(path.as_bytes());
                }
                GeneratedRepositoryOrderedEffectRef::Symlink(_) => {
                    unreachable!("symlink plans use their separate source-association domain")
                }
            }
        }
        return Arc::from(hex::encode(digest.finalize()));
    }
    digest.update(b"slug.generated-repository-file-effects.v1\\0");
    for effect in plan.effects() {
        for bytes in [effect.path().as_bytes(), effect.content()] {
            digest.update((bytes.len() as u64).to_be_bytes());
            digest.update(bytes);
        }
        digest.update([u8::from(effect.executable())]);
    }
    Arc::from(hex::encode(digest.finalize()))
}

fn generated_repository_file_effect_paths_are_valid(
    plan: &GeneratedRepositoryFileEffectPlan,
) -> bool {
    let paths = plan
        .ordered_effects()
        .filter_map(|effect| match effect {
            GeneratedRepositoryOrderedEffectRef::File(file) => Some(file.path()),
            GeneratedRepositoryOrderedEffectRef::Symlink(link) => Some(link.path()),
            GeneratedRepositoryOrderedEffectRef::Archive(_)
            | GeneratedRepositoryOrderedEffectRef::Delete(_) => None,
        })
        .collect::<Vec<_>>();
    paths.iter().all(|path| {
        !path.is_empty()
            && !path.ends_with('/')
            && !path.contains('\\')
            && !path.contains('\0')
            && path
                .split('/')
                .all(|component| !component.is_empty() && component != "." && component != "..")
    }) && paths.iter().enumerate().all(|(index, path)| {
        paths.iter().skip(index + 1).all(|other| {
            !other
                .strip_prefix(path)
                .is_some_and(|suffix| suffix.starts_with('/'))
                && !path
                    .strip_prefix(other)
                    .is_some_and(|suffix| suffix.starts_with('/'))
        })
    })
}

fn generated_repository_parent_is_safe(root: &Path, parent: &Path) -> Result<(), String> {
    let relative = parent
        .strip_prefix(root)
        .map_err(|_| "generated repository destination escapes its root".to_owned())?;
    let root_metadata = std::fs::symlink_metadata(root).map_err(|error| error.to_string())?;
    if !root_metadata.file_type().is_dir() {
        return Err("generated repository root is not a real directory".into());
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err("generated repository destination has an invalid ancestor".into());
        };
        current.push(name);
        match std::fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err("generated repository destination has a symlinked ancestor".into());
            }
            Ok(metadata) if !metadata.file_type().is_dir() => {
                return Err("generated repository destination has a non-directory ancestor".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

fn materialize_generated_repository_file_effects(
    plan: &GeneratedRepositoryFileEffectPlan,
    io: &mut impl GeneratedRepositoryFileEffectsIo,
) -> RepositoryMaterializationAttempt {
    if plan.has_filesystem_operations() || !generated_repository_file_effect_paths_are_valid(plan) {
        return RepositoryMaterializationAttempt::SpecError(
            "invalid generated repository file-effect plan".into(),
        );
    }
    let source_identity = generated_repository_file_effect_source_association(plan);
    let root = match io.temporary_root() {
        Ok(root) => root,
        Err(error) => return RepositoryMaterializationAttempt::MaterializationError(error),
    };
    for effect in plan.ordered_effects() {
        let path = match &effect {
            GeneratedRepositoryOrderedEffectRef::File(file) => file.path(),
            GeneratedRepositoryOrderedEffectRef::Symlink(link) => link.path(),
            GeneratedRepositoryOrderedEffectRef::Archive(_)
            | GeneratedRepositoryOrderedEffectRef::Delete(_) => {
                return RepositoryMaterializationAttempt::SpecError(
                    "generated repository symlink/archive mixtures are unsupported".into(),
                );
            }
        };
        let target = root.path().join(path);
        if let Some(parent) = target.parent() {
            if let Err(error) = generated_repository_parent_is_safe(root.path(), parent) {
                return RepositoryMaterializationAttempt::MaterializationError(error);
            }
            if let Err(error) = io.create_parent(parent) {
                return RepositoryMaterializationAttempt::MaterializationError(error);
            }
            if let Err(error) = generated_repository_parent_is_safe(root.path(), parent) {
                return RepositoryMaterializationAttempt::MaterializationError(error);
            }
        }
        match effect {
            GeneratedRepositoryOrderedEffectRef::File(file) => {
                let mut output = match io.create_file(&target) {
                    Ok(output) => output,
                    Err(error) => {
                        return RepositoryMaterializationAttempt::MaterializationError(error);
                    }
                };
                if let Err(error) = io.write_file(&mut output, file.content()) {
                    return RepositoryMaterializationAttempt::MaterializationError(error);
                }
                if let Err(error) = io.flush_file(&mut output) {
                    return RepositoryMaterializationAttempt::MaterializationError(error);
                }
                if let Err(error) = io.set_mode(&target, file.executable()) {
                    return RepositoryMaterializationAttempt::MaterializationError(error);
                }
            }
            GeneratedRepositoryOrderedEffectRef::Symlink(link) => {
                if let Err(error) = io.create_symlink(link.source().path().as_path(), &target) {
                    return RepositoryMaterializationAttempt::MaterializationError(error);
                }
            }
            GeneratedRepositoryOrderedEffectRef::Archive(_)
            | GeneratedRepositoryOrderedEffectRef::Delete(_) => unreachable!("checked above"),
        }
    }
    RepositoryMaterializationAttempt::GeneratedImmutable {
        source_identity,
        root,
        path_policy: RepositoryMaterializationPathPolicy::LegacyUnbounded,
    }
}

pub(super) fn apply_generated_repository_file(
    root: &Path,
    file: &slug_bzlmod_v2::GeneratedRepositoryFileEffect,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
) -> Result<(), ArchiveMaterializationError> {
    let target = root.join(file.path());
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            ArchiveMaterializationError::materialization(format!(
                "creating generated file parent: {error}"
            ))
        })?;
    }
    match std::fs::symlink_metadata(&target) {
        Ok(metadata) if !metadata.file_type().is_file() => {
            return Err(ArchiveMaterializationError::materialization(
                "generated file effect collides with a non-regular archive entry",
            ));
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(ArchiveMaterializationError::materialization(format!(
                "checking generated file target: {error}"
            )));
        }
        _ => {}
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&target)
        .map_err(|error| {
            ArchiveMaterializationError::materialization(format!("writing generated file: {error}"))
        })?;
    source_service::write_counted(&mut output, file.content(), active, scope).map_err(|error| {
        ArchiveMaterializationError::materialization(format!(
            "writing generated file bytes: {error}"
        ))
    })?;
    output.flush().map_err(|error| {
        ArchiveMaterializationError::materialization(format!("flushing generated file: {error}"))
    })?;
    NativeGeneratedRepositoryFileEffectsIo
        .set_mode(&target, file.executable())
        .map_err(ArchiveMaterializationError::materialization)?;
    Ok(())
}

fn materialize_generated_repository_archive_effects(
    plan: &GeneratedRepositoryFileEffectPlan,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
    archive_distdirs: &super::ArchiveDistdirPolicy,
) -> Result<Materialized, ArchiveMaterializationError> {
    source_service::check(scope).map_err(ArchiveMaterializationError::materialization)?;
    if (scope.is_none() && !plan.has_filesystem_operations())
        || plan.has_symlinks()
        || plan.ordered_effects().any(|effect| {
            matches!(
                effect, GeneratedRepositoryOrderedEffectRef::Archive(archive)
                    if archive.expected_sha256().is_none()
            )
        })
        || !generated_repository_file_effect_paths_are_valid(plan)
    {
        return Err(ArchiveMaterializationError::spec(
            "invalid generated repository archive-effect plan",
        ));
    }
    let root = tempfile::tempdir().map_err(|error| {
        ArchiveMaterializationError::materialization(format!(
            "creating generated repository root: {error}"
        ))
    })?;
    let mut aggregate_decoded = 0u64;
    for effect in plan.ordered_effects() {
        if !active() {
            return Err(ArchiveMaterializationError::materialization(
                "repository session is no longer active",
            ));
        }
        match effect {
            GeneratedRepositoryOrderedEffectRef::Archive(archive) => {
                match (archive.format(), archive.output()) {
                    (
                        GeneratedRepositoryArchiveFormat::TarXz
                        | GeneratedRepositoryArchiveFormat::TarGz,
                        GeneratedRepositoryArchiveOutput::RepositoryRoot,
                    ) => {}
                }
                let expected = archive.expected_sha256().ok_or_else(|| {
                    ArchiveMaterializationError::spec(
                        "checksum omission requires a command-fresh General workspace",
                    )
                })?;
                let urls = archive
                    .urls()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>();
                let capture = super::repository_archive_http::capture_selected_generated_archive_with_distdirs(
                    &urls,
                    expected,
                    runtime,
                    active,
                    scope,
                    archive_distdirs,
                )?;
                super::repository_generated_archive::extract_generated_archive(
                    capture.as_file(),
                    root.path(),
                    archive.strip_prefix(),
                    archive.format(),
                    active,
                    &mut aggregate_decoded,
                    scope,
                )?;
                capture.close().map_err(|error| {
                    ArchiveMaterializationError::materialization(format!(
                        "deleting verified generated archive capture: {error}"
                    ))
                })?;
            }
            GeneratedRepositoryOrderedEffectRef::File(file) => {
                apply_generated_repository_file(root.path(), file, active, scope)?;
            }
            GeneratedRepositoryOrderedEffectRef::Delete(_) => {
                return Err(ArchiveMaterializationError::spec(
                    "repository deletion requires its live invocation prefix",
                ));
            }
            GeneratedRepositoryOrderedEffectRef::Symlink(_) => {
                return Err(ArchiveMaterializationError::spec(
                    "generated repository symlink/archive mixtures are unsupported",
                ));
            }
        }
    }
    if !active() {
        return Err(ArchiveMaterializationError::materialization(
            "repository session is no longer active",
        ));
    }
    Ok(Materialized::AssociatedImmutable {
        source_identity: generated_repository_file_effect_source_association(plan),
        root,
        path_policy: RepositoryMaterializationPathPolicy::LegacyUnbounded,
    })
}

fn materialize_native_attempt(
    workspace: &Path,
    request: &RepositoryMaterializationRequest,
) -> RepositoryMaterializationAttempt {
    if matches!(
        &request.kind,
        RepositoryMaterializationKind::GeneratedFilesystemEffects(_)
    ) {
        return RepositoryMaterializationAttempt::SpecError(
            "filesystem realization must be adopted by its live command owner".into(),
        );
    }
    if let RepositoryMaterializationKind::GeneratedFileEffects(plan) = &request.kind {
        if plan.has_filesystem_operations() {
            return RepositoryMaterializationAttempt::SpecError(
                "generated repository filesystem effects require live invocation realization"
                    .into(),
            );
        }
        return materialize_generated_repository_file_effects(
            plan,
            &mut NativeGeneratedRepositoryFileEffectsIo,
        );
    }
    let bzl_file = request.repo_spec.rule_id.bzl_file.to_string();
    match (
        bzl_file.as_str(),
        request.repo_spec.rule_id.rule_name.as_str(),
    ) {
        ("@@bazel_tools//tools/build_defs/repo:local.bzl", "local_repository") => {
            match local_request::validate(workspace, request) {
                Ok(()) => RepositoryMaterializationAttempt::Local,
                Err(error) => RepositoryMaterializationAttempt::SpecError(error.message.into()),
            }
        }
        ("@@bazel_tools//tools/build_defs/repo:http.bzl", "http_archive") => {
            materialized_attempt(materialize_archive_plan(&request.repo_spec))
        }
        ("@@bazel_tools//tools/build_defs/repo:git.bzl", "git_repository") => {
            materialized_attempt(materialize_git_staged(&request.repo_spec))
        }
        _ => RepositoryMaterializationAttempt::SpecError(
            "unsupported repository override rule".into(),
        ),
    }
}

fn materialize_native_attempt_with_runtime(
    workspace: &Path,
    request: &RepositoryMaterializationRequest,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
    archive_distdirs: &super::ArchiveDistdirPolicy,
) -> RepositoryMaterializationAttempt {
    if matches!(
        &request.kind,
        RepositoryMaterializationKind::GeneratedFilesystemEffects(_)
    ) {
        return RepositoryMaterializationAttempt::SpecError(
            "filesystem realization must be adopted by its live command owner".into(),
        );
    }
    if let RepositoryMaterializationKind::GeneratedFileEffects(plan) = &request.kind {
        if plan.has_filesystem_operations() {
            return RepositoryMaterializationAttempt::SpecError(
                "filesystem effects require a verified invocation realization".into(),
            );
        }
        // The typed invocation result selects realization, independently of
        // the rule's source/export identity. Legacy source-spec acquisition
        // below cannot replace an evaluated ordinary-file plan.
        return if scope.is_some() {
            materialized_attempt(materialize_generated_repository_archive_effects(
                plan,
                runtime,
                active,
                scope,
                archive_distdirs,
            ))
        } else {
            materialize_generated_repository_file_effects(
                plan,
                &mut NativeGeneratedRepositoryFileEffectsIo,
            )
        };
    }
    if request.repo_spec.rule_id.bzl_file.to_string()
        == "@@bazel_tools//tools/build_defs/repo:http.bzl"
        && request.repo_spec.rule_id.rule_name.as_str() == "http_archive"
    {
        return materialized_attempt(materialize_archive_plan_with_capture(
            &request.repo_spec,
            runtime,
            active,
            scope,
            archive_distdirs,
        ));
    }
    if let Some(scope) = scope {
        // Local validation does no acquisition; all other uninstrumented
        // general/Git families refuse before their native fallback can run.
        if matches!(request.kind, RepositoryMaterializationKind::Local { .. }) {
            return materialize_native_attempt(workspace, request);
        }
        let error = scope.poison(SourceServiceError::UnsupportedSourceOwner);
        return RepositoryMaterializationAttempt::TransportError(error.to_string());
    }
    materialize_native_attempt(workspace, request)
}

fn validate_native_request(
    workspace: &NormalizedAbsolutePath,
    request: &RepositoryMaterializationRequest,
) -> Result<(), RepositorySessionError> {
    if request.id.workspace != *workspace {
        return Err(RepositorySessionError::WrongWorkspace);
    }
    let bzl_file = request.repo_spec.rule_id.bzl_file.to_string();
    match (
        bzl_file.as_str(),
        request.repo_spec.rule_id.rule_name.as_str(),
        &request.kind,
    ) {
        (
            _,
            _,
            RepositoryMaterializationKind::GeneratedFileEffects(_)
            | RepositoryMaterializationKind::GeneratedFilesystemEffects(_),
        ) => Ok(()),
        (_, _, RepositoryMaterializationKind::Local { .. }) => {
            local_request::validate(workspace.as_path(), request)
                .map_err(|_| RepositorySessionError::KindMismatch)
        }
        (
            "@@bazel_tools//tools/build_defs/repo:http.bzl",
            "http_archive",
            RepositoryMaterializationKind::Immutable,
        )
        | (
            "@@bazel_tools//tools/build_defs/repo:git.bzl",
            "git_repository",
            RepositoryMaterializationKind::Immutable,
        ) => Ok(()),
        ("@@bazel_tools//tools/build_defs/repo:local.bzl", "local_repository", _)
        | ("@@bazel_tools//tools/build_defs/repo:http.bzl", "http_archive", _)
        | ("@@bazel_tools//tools/build_defs/repo:git.bzl", "git_repository", _) => {
            Err(RepositorySessionError::KindMismatch)
        }
        _ => Ok(()),
    }
}

fn materialized_attempt(
    materialized: Result<Materialized, ArchiveMaterializationError>,
) -> RepositoryMaterializationAttempt {
    match materialized {
        Ok(Materialized::Local { .. }) => RepositoryMaterializationAttempt::Local,
        Ok(Materialized::Immutable { bytes, root }) => {
            RepositoryMaterializationAttempt::Immutable { bytes, root }
        }
        Ok(Materialized::AssociatedImmutable {
            source_identity,
            root,
            path_policy,
        }) => RepositoryMaterializationAttempt::GeneratedImmutable {
            source_identity,
            root,
            path_policy,
        },
        Err(error) => match error.stage {
            ArchiveFailureStage::Spec => RepositoryMaterializationAttempt::SpecError(error.message),
            ArchiveFailureStage::Transport => {
                RepositoryMaterializationAttempt::TransportError(error.message)
            }
            ArchiveFailureStage::Materialization => {
                RepositoryMaterializationAttempt::MaterializationError(error.message)
            }
        },
    }
}

fn validate_local_spec(
    _workspace: &Path,
    repo_spec: &RepoSpec,
) -> Result<(), RepositoryTransportError> {
    local_relative_path(repo_spec).map(|_| ())
}

fn local_relative_path(repo_spec: &RepoSpec) -> Result<&Path, RepositoryTransportError> {
    reject_extra_attributes(repo_spec, &["path"])?;
    let path = Path::new(required_string(repo_spec, "path")?);
    if path.is_absolute() || !normalized_relative(path) {
        return Err(unsupported(
            "local_repository path must be normalized and workspace-relative",
        ));
    }
    Ok(path)
}

fn materialize_local(
    workspace: &Path,
    repo_spec: &RepoSpec,
) -> Result<Materialized, RepositoryTransportError> {
    validate_local_spec(workspace, repo_spec)?;
    let path = Path::new(required_string(repo_spec, "path")?);
    let source_root =
        workspace
            .join(path)
            .canonicalize()
            .map_err(|error| RepositoryTransportError {
                message: format!(
                    "canonicalizing local_repository path {}: {error}",
                    path.display()
                )
                .into(),
            })?;
    if !source_root.starts_with(workspace) {
        return Err(unsupported("local_repository path escapes the workspace"));
    }
    Ok(Materialized::Local { source_root })
}

fn materialize_archive(repo_spec: &RepoSpec) -> Result<Materialized, RepositoryTransportError> {
    materialize_archive_plan(repo_spec).map_err(ArchiveMaterializationError::into_repository)
}

fn materialize_archive_plan(
    repo_spec: &RepoSpec,
) -> Result<Materialized, ArchiveMaterializationError> {
    match super::repository_archive::parse_archive_plan(repo_spec) {
        Ok(super::repository_archive::ArchivePlan::LocalTar) => {
            super::repository_archive::materialize_local_tar(repo_spec)
        }
        Ok(super::repository_archive::ArchivePlan::SelectedBcrTarGz(plan)) => {
            let _complete_plan = (
                plan.urls,
                plan.integrity,
                plan.module_url,
                plan.module_integrity,
            );
            Err(ArchiveMaterializationError::transport(
                "selected-registry BCR archive transport is deferred",
            ))
        }
        Err(error) => Err(ArchiveMaterializationError::spec(error)),
    }
}

fn materialize_archive_plan_with_capture(
    repo_spec: &RepoSpec,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: Option<&Arc<SourceServiceScope>>,
    archive_distdirs: &super::ArchiveDistdirPolicy,
) -> Result<Materialized, ArchiveMaterializationError> {
    match super::repository_archive::parse_archive_plan(repo_spec) {
        Ok(super::repository_archive::ArchivePlan::LocalTar) => {
            if let Some(scope) = scope {
                return Err(ArchiveMaterializationError::transport(
                    scope
                        .poison(SourceServiceError::UnsupportedSourceOwner)
                        .to_string(),
                ));
            }
            super::repository_archive::materialize_local_tar(repo_spec)
        }
        Ok(super::repository_archive::ArchivePlan::SelectedBcrTarGz(plan)) => {
            super::repository_archive::materialize_selected_bcr_capture_with_distdirs(
                &plan,
                runtime,
                active,
                scope,
                archive_distdirs,
            )
        }
        Err(error) => Err(ArchiveMaterializationError::spec(error)),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ArchiveFailureStage {
    Spec,
    Transport,
    Materialization,
}

#[derive(Debug)]
pub(super) struct ArchiveMaterializationError {
    pub(super) stage: ArchiveFailureStage,
    pub(super) message: String,
    #[cfg(all(
        target_os = "linux",
        target_arch = "x86_64",
        target_pointer_width = "64"
    ))]
    pub(super) xz_library_retained: Option<SourceServiceError>,
}

impl ArchiveMaterializationError {
    pub(super) fn new(stage: ArchiveFailureStage, message: impl Into<String>) -> Self {
        Self {
            stage,
            message: message.into(),
            #[cfg(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_pointer_width = "64"
            ))]
            xz_library_retained: None,
        }
    }

    pub(super) fn spec(message: impl Into<String>) -> Self {
        Self::new(ArchiveFailureStage::Spec, message)
    }

    pub(super) fn transport(message: impl Into<String>) -> Self {
        Self::new(ArchiveFailureStage::Transport, message)
    }

    pub(super) fn materialization(message: impl Into<String>) -> Self {
        Self::new(ArchiveFailureStage::Materialization, message)
    }

    fn into_repository(self) -> RepositoryTransportError {
        let _stage = self.stage;
        RepositoryTransportError {
            message: self.message.into(),
        }
    }
}

fn materialize_git(repo_spec: &RepoSpec) -> Result<Materialized, RepositoryTransportError> {
    materialize_git_staged(repo_spec).map_err(ArchiveMaterializationError::into_repository)
}

fn materialize_git_staged(
    repo_spec: &RepoSpec,
) -> Result<Materialized, ArchiveMaterializationError> {
    materialize_git_staged_with(repo_spec, |archive, root| extract_tar(archive, root, None))
}

fn materialize_git_staged_with(
    repo_spec: &RepoSpec,
    extract: impl FnOnce(&Path, &Path) -> Result<(), RepositoryTransportError>,
) -> Result<Materialized, ArchiveMaterializationError> {
    reject_extra_attributes(repo_spec, &["remote", "commit"])
        .map_err(|error| ArchiveMaterializationError::spec(error.message))?;
    let remote = local_file_uri(
        required_string(repo_spec, "remote")
            .map_err(|error| ArchiveMaterializationError::spec(error.message))?,
    )
    .map_err(|error| ArchiveMaterializationError::spec(error.message))?;
    let commit = required_string(repo_spec, "commit")
        .map_err(|error| ArchiveMaterializationError::spec(error.message))?;
    if commit.len() != 40 || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ArchiveMaterializationError::spec(
            "git_repository commit must be an exact 40-character hexadecimal commit",
        ));
    }
    if !remote.join("HEAD").is_file() {
        return Err(ArchiveMaterializationError::transport(
            "git_repository remote must be a local bare repository",
        ));
    }
    let output = Command::new("git")
        .arg(format!("--git-dir={}", remote.display()))
        .args(["archive", "--format=tar", commit])
        .output()
        .map_err(|error| {
            ArchiveMaterializationError::transport(format!(
                "running git archive for {}: {error}",
                remote.display()
            ))
        })?;
    if !output.status.success() {
        return Err(ArchiveMaterializationError::transport(format!(
            "git archive for {} at {} failed: {}",
            remote.display(),
            commit,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let root = tempfile::tempdir().map_err(|error| {
        ArchiveMaterializationError::materialization(format!(
            "creating git materialization root: {error}"
        ))
    })?;
    let archive = tempfile::NamedTempFile::new().map_err(|error| {
        ArchiveMaterializationError::materialization(format!(
            "creating temporary git archive: {error}"
        ))
    })?;
    std::fs::write(archive.path(), &output.stdout).map_err(|error| {
        ArchiveMaterializationError::materialization(format!(
            "writing temporary git archive: {error}"
        ))
    })?;
    extract(archive.path(), root.path())
        .map_err(|error| ArchiveMaterializationError::materialization(error.message))?;
    Ok(Materialized::Immutable {
        bytes: output.stdout,
        root,
    })
}

fn extract_tar(
    archive: &Path,
    root: &Path,
    strip_prefix: Option<&Path>,
) -> Result<(), RepositoryTransportError> {
    let strip_components = match strip_prefix {
        Some(path) if !path.as_os_str().is_empty() && normalized_relative(path) => {
            path.components().count().to_string()
        }
        Some(_) => {
            return Err(unsupported(
                "http_archive strip_prefix must be normalized and relative",
            ));
        }
        None => "0".to_owned(),
    };
    let listing = Command::new("tar")
        .args(["-tf"])
        .arg(archive)
        .output()
        .map_err(|error| RepositoryTransportError {
            message: format!("listing archive {}: {error}", archive.display()).into(),
        })?;
    if !listing.status.success()
        || String::from_utf8_lossy(&listing.stdout)
            .lines()
            .any(|line| !normalized_relative(Path::new(line.trim_end_matches('/'))))
    {
        return Err(unsupported("http_archive contains a non-normalized path"));
    }
    let detailed_listing = Command::new("tar")
        .args(["-tvf"])
        .arg(archive)
        .output()
        .map_err(|error| RepositoryTransportError {
            message: format!("inspecting archive {}: {error}", archive.display()).into(),
        })?;
    if !detailed_listing.status.success()
        || String::from_utf8_lossy(&detailed_listing.stdout)
            .lines()
            .any(|line| !matches!(line.as_bytes().first(), Some(b'-' | b'd')))
    {
        return Err(unsupported(
            "http_archive contains an unsupported tar entry type",
        ));
    }
    let output = Command::new("tar")
        .args(["-xf"])
        .arg(archive)
        .args(["-C"])
        .arg(root)
        .arg(format!("--strip-components={strip_components}"))
        .output()
        .map_err(|error| RepositoryTransportError {
            message: format!("extracting archive {}: {error}", archive.display()).into(),
        })?;
    if !output.status.success() {
        return Err(RepositoryTransportError {
            message: format!(
                "extracting archive {} failed: {}",
                archive.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            )
            .into(),
        });
    }
    Ok(())
}

pub(super) fn local_file_uri(value: &str) -> Result<PathBuf, RepositoryTransportError> {
    let url = url::Url::parse(value)
        .map_err(|_| unsupported("repository source must use an absolute file:// URI"))?;
    if url.scheme() != "file"
        || url.host_str().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(unsupported(
            "repository source must use an absolute file:// URI",
        ));
    }
    url.to_file_path()
        .map_err(|_| unsupported("repository source must use an absolute file:// URI"))
}

pub(super) fn required_string<'a>(
    repo_spec: &'a RepoSpec,
    name: &str,
) -> Result<&'a str, RepositoryTransportError> {
    match repo_spec.attributes.get(name) {
        Some(OverrideAttributeValue::String(value)) => Ok(value),
        _ => Err(unsupported(&format!(
            "repository override requires string attribute {name}"
        ))),
    }
}

pub(super) fn optional_string<'a>(
    repo_spec: &'a RepoSpec,
    name: &str,
) -> Result<Option<&'a str>, RepositoryTransportError> {
    match repo_spec.attributes.get(name) {
        None => Ok(None),
        Some(OverrideAttributeValue::String(value)) => Ok(Some(value)),
        Some(_) => Err(unsupported(&format!(
            "repository override attribute {name} must be a string"
        ))),
    }
}

pub(super) fn reject_extra_attributes(
    repo_spec: &RepoSpec,
    allowed: &[&str],
) -> Result<(), RepositoryTransportError> {
    if repo_spec
        .attributes
        .keys()
        .any(|name| !allowed.contains(&name.as_str()))
    {
        return Err(unsupported(
            "repository override has unsupported attributes",
        ));
    }
    Ok(())
}

fn normalized_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && !path.is_absolute()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

fn unsupported(message: &str) -> RepositoryTransportError {
    RepositoryTransportError {
        message: message.into(),
    }
}

pub(crate) fn install(builder: &mut DiceDataBuilder) {
    install_repository_io(builder, Arc::new(LocalRepositoryIo::new()));
}

#[cfg(target_os = "linux")]
fn merge_native_observation_epochs<'a>(
    epochs: impl IntoIterator<Item = &'a PathObservationEpoch>,
) -> Result<PathObservationEpoch, RepositorySessionError> {
    super::path_observation::merge_native_batches(epochs).map_err(native_batch_error)
}

#[cfg(target_os = "linux")]
fn reobserve_native_observation_epochs<'a>(
    epochs: impl Iterator<Item = &'a PathObservationEpoch> + Clone,
    certificate: &PathObservationEpoch,
    reserve_output: impl FnOnce(usize, usize) -> Result<(), RepositorySessionError>,
) -> Result<PathObservationEpoch, RepositorySessionError> {
    match super::path_observation::compare_native_batches(epochs.clone(), certificate)
        .map_err(native_batch_error)?
    {
        Some(true) => Ok(certificate.clone()),
        Some(false) => {
            // These are the original freshly observed batches. No filesystem
            // action is repeated when producing the exact retry epoch.
            let (rows, batches) = epochs
                .clone()
                .map(|epoch| epoch.observations().len())
                .filter(|rows| *rows != 0)
                .try_fold((0usize, 0usize), |(rows, batches), len| {
                    Some((rows.checked_add(len)?, batches.checked_add(1)?))
                })
                .ok_or_else(|| {
                    RepositorySessionError::NativeWorkspace(
                        "native observation merge output count overflow".into(),
                    )
                })?;
            reserve_output(rows, batches)?;
            merge_native_observation_epochs(epochs)
        }
        None => Err(RepositorySessionError::NativeWorkspace(
            "kernel returned a different certificate demand set".into(),
        )),
    }
}

#[cfg(target_os = "linux")]
fn native_batch_error(_: slug_workspace_v2::PathObservationEpochError) -> RepositorySessionError {
    RepositorySessionError::NativeWorkspace("mixed native observation epoch refused".into())
}

fn native_observation_error(
    error: super::path_observation::PathObservationKernelError,
) -> RepositorySessionError {
    match error {
        super::path_observation::PathObservationKernelError::SourceService(error) => {
            RepositorySessionError::SourceService(error)
        }
        error => RepositorySessionError::NativeObservation(error),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::Arc;

    use compact_str::CompactString;
    use sha2::Digest;
    use slug_bzlmod_v2::GeneratedRepositoryFileEffectPlan;
    use slug_bzlmod_v2::HostRepositoryLabelPathValue;
    use slug_bzlmod_v2::RepoRuleId;
    use slug_identity_v2::CanonicalLabel;
    use starlark_map::small_map::SmallMap;

    use super::*;

    #[cfg(target_os = "linux")]
    fn native_certificate_batches(bytes: &[u8], mode: i32) -> [PathObservationEpoch; 2] {
        let row = |path, result: PathObservationResult| {
            let demand = PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(path).unwrap(),
                result.operation(),
            );
            PathObservationEpoch::new([(demand, result)]).unwrap()
        };
        [
            row(
                "/workspace/a",
                PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(bytes))),
            ),
            row(
                "/workspace/b",
                PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
                    PathNodeKind::RegularFile,
                    1,
                    2,
                    3,
                    4,
                    mode,
                ))),
            ),
        ]
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn native_certificate_reduction_reuses_unchanged_epoch_when_merge_cannot_fit() {
        use crate::runtime::path_observation::native_batch_comparison_bytes;
        use crate::runtime::path_observation::native_batch_output_bytes;
        use crate::runtime::repository_physical_root::RepositoryRootResourceLimits;
        use crate::runtime::repository_physical_root::RepositoryRootResources;

        let expected = native_certificate_batches(b"v1", 0o644);
        let certificate = merge_native_observation_epochs(&expected).unwrap();
        let new = native_certificate_batches(b"v1", 0o644);
        let key = certificate.observations().keys().next().unwrap();
        assert!(!Arc::ptr_eq(
            certificate.get(key).unwrap(),
            new[0].get(key).unwrap()
        ));

        const LIMIT: usize = 1 << 20;
        let bank = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(LIMIT, 8, 1 << 20).unwrap(),
        )
        .unwrap();
        let heap = native_batch_comparison_bytes(2).unwrap();
        let used = bank.snapshot().retained_bytes;
        let _held = bank.reserve(LIMIT - used - heap, 0, 0).unwrap();
        let _heap = bank.reserve(heap, 0, 0).unwrap();
        let output = native_batch_output_bytes(2, 2).unwrap();
        assert!(bank.reserve(output, 0, 0).is_err());
        let unchanged = reobserve_native_observation_epochs(new.iter(), &certificate, |_, _| {
            panic!("equal fresh rows need no output allocation")
        })
        .unwrap();
        assert!(certificate.shares_observations(&unchanged));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn native_certificate_reduction_preserves_changed_rows_and_refuses_inexact_keys() {
        let old = native_certificate_batches(b"v1", 0o644);
        let certificate = merge_native_observation_epochs(&old).unwrap();
        let changed = native_certificate_batches(b"v2", 0o755);
        let result =
            reobserve_native_observation_epochs(changed.iter(), &certificate, |rows, batches| {
                assert_eq!((rows, batches), (2, 2));
                Ok(())
            })
            .unwrap();
        assert!(!certificate.shares_observations(&result));
        for (demand, observed) in changed.iter().flat_map(|epoch| epoch.observations()) {
            assert_ne!(certificate.get(demand), Some(observed));
            assert!(Arc::ptr_eq(result.get(demand).unwrap(), observed));
        }
        let wrong_keys =
            reobserve_native_observation_epochs(changed[..1].iter(), &certificate, |_, _| {
                panic!("an incomplete demand set must refuse before merging")
            });
        assert_eq!(
            wrong_keys.unwrap_err(),
            RepositorySessionError::NativeWorkspace(
                "kernel returned a different certificate demand set".into()
            ),
        );
        let conflict = reobserve_native_observation_epochs(
            [&changed[0], &old[1], &changed[1]].into_iter(),
            &certificate,
            |_, _| panic!("a later conflicting demand must refuse even after an earlier change"),
        );
        assert_eq!(
            conflict.unwrap_err(),
            RepositorySessionError::NativeWorkspace(
                "mixed native observation epoch refused".into()
            ),
        );
    }

    pub(super) fn generated_plan(
        effects: impl IntoIterator<Item = (&'static str, &'static [u8], bool)>,
    ) -> GeneratedRepositoryFileEffectPlan {
        GeneratedRepositoryFileEffectPlan::build(effects.into_iter().map(
            |(path, content, executable)| {
                (
                    CompactString::new(path),
                    Arc::<[u8]>::from(content),
                    executable,
                )
            },
        ))
        .unwrap()
    }

    fn generated_symlink_plan(
        destination: &str,
        source: &Path,
        namespace: PathObservationNamespace,
        content: &[u8],
    ) -> GeneratedRepositoryFileEffectPlan {
        let mut builder = GeneratedRepositoryFileEffectPlan::builder();
        builder
            .push_symlink(
                CompactString::new(destination),
                HostRepositoryLabelPathValue::new(
                    NormalizedAbsolutePath::new(source.to_path_buf()).unwrap(),
                    namespace,
                )
                .unwrap(),
                Arc::from(content),
            )
            .unwrap();
        builder.finish()
    }

    fn selected_archive_bytes(prefix: &str, files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut directory = tar::Header::new_gnu();
        directory.set_path(prefix).unwrap();
        directory.set_entry_type(tar::EntryType::Directory);
        directory.set_size(0);
        directory.set_mode(0o755);
        directory.set_mtime(0);
        directory.set_cksum();
        builder.append(&directory, std::io::empty()).unwrap();
        for (path, bytes, mode) in files {
            let mut header = tar::Header::new_gnu();
            header.set_path(format!("{prefix}/{path}")).unwrap();
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(bytes.len() as u64);
            header.set_mode(*mode);
            header.set_mtime(0);
            header.set_cksum();
            builder.append(&header, *bytes).unwrap();
        }
        let tar = builder.into_inner().unwrap();
        let mut encoder = xz2::write::XzEncoder::new(Vec::new(), 6);
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap()
    }

    mod general_generated_effect_materialization_tests {
        include!("tests/general_generated_effect_materialization_tests.rs");
    }

    #[test]
    fn generated_archive_effects_capture_merge_and_file_overwrite_atomically() {
        let fixture = tempfile::tempdir().unwrap();
        let first = selected_archive_bytes(
            "first/component",
            &[
                ("shared.txt", b"first\n", 0o644),
                ("only-a.txt", b"a\n", 0o644),
            ],
        );
        let second = selected_archive_bytes(
            "second/component",
            &[
                ("shared.txt", b"second\n", 0o644),
                ("tool.sh", b"tool\n", 0o755),
            ],
        );
        let mut builder = GeneratedRepositoryFileEffectPlan::builder();
        for (name, bytes, prefix) in [
            ("first.tar.xz", first, "first/component"),
            ("second.tar.xz", second, "second/component"),
        ] {
            let path = fixture.path().join(name);
            std::fs::write(&path, &bytes).unwrap();
            let url = url::Url::from_file_path(&path).unwrap().to_string();
            builder
                .push_archive(
                    Arc::from([CompactString::new(url)]),
                    Sha256::digest(&bytes).into(),
                    CompactString::new(prefix),
                )
                .unwrap();
        }
        builder
            .push(
                CompactString::new("shared.txt"),
                Arc::from(&b"final\n"[..]),
                false,
            )
            .unwrap();
        let plan = builder.finish();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let materialized = materialize_generated_repository_archive_effects(
            &plan,
            &runtime,
            &|| true,
            None,
            &crate::runtime::ArchiveDistdirPolicy::default(),
        )
        .unwrap();
        let Materialized::AssociatedImmutable {
            source_identity,
            root,
            path_policy,
        } = materialized
        else {
            panic!("expected associated immutable root");
        };
        assert_eq!(
            path_policy,
            slug_bzlmod_v2::RepositoryMaterializationPathPolicy::LegacyUnbounded
        );
        assert_eq!(
            source_identity,
            generated_repository_file_effect_source_association(&plan)
        );
        assert_eq!(
            std::fs::read(root.path().join("shared.txt")).unwrap(),
            b"final\n"
        );
        assert_eq!(
            std::fs::read(root.path().join("only-a.txt")).unwrap(),
            b"a\n"
        );
        assert_eq!(
            std::fs::read(root.path().join("tool.sh")).unwrap(),
            b"tool\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(
                std::fs::metadata(root.path().join("shared.txt"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o644
            );
            assert_eq!(
                std::fs::metadata(root.path().join("tool.sh"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o755
            );
        }

        let mut wrong_sha = GeneratedRepositoryFileEffectPlan::builder();
        wrong_sha
            .push_archive(
                Arc::from([CompactString::new(
                    url::Url::from_file_path(fixture.path().join("first.tar.xz"))
                        .unwrap()
                        .to_string(),
                )]),
                [0; 32],
                CompactString::new("first/component"),
            )
            .unwrap();
        let error = materialize_generated_repository_archive_effects(
            &wrong_sha.finish(),
            &runtime,
            &|| true,
            None,
            &crate::runtime::ArchiveDistdirPolicy::default(),
        )
        .err()
        .expect("mismatched SHA must fail before publication");
        assert_eq!(error.stage, ArchiveFailureStage::Transport);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn generated_archive_distdir_preserves_original_plan_and_extracts_without_network() {
        use std::fs;
        use std::time::Duration;
        use std::time::Instant;

        use crate::runtime::ArchiveDistdirPolicy;
        use crate::runtime::dice::source_service::SourceServiceLimits;

        let fixture = tempfile::tempdir().unwrap();
        let archive = selected_archive_bytes("component", &[("payload.txt", b"archive\n", 0o644)]);
        for name in ["wrong", "verified", "alternate"] {
            fs::create_dir(fixture.path().join(name)).unwrap();
        }
        fs::write(
            fixture.path().join("wrong/probe.tar.xz"),
            b"wrong SHA bytes",
        )
        .unwrap();
        for name in ["verified", "alternate"] {
            fs::write(fixture.path().join(name).join("probe.tar.xz"), &archive).unwrap();
        }
        let original = "https://archive.invalid/probe.tar.xz";
        let mut builder = GeneratedRepositoryFileEffectPlan::builder();
        builder
            .push_archive(
                Arc::from([CompactString::new(original)]),
                Sha256::digest(&archive).into(),
                "component".into(),
            )
            .unwrap();
        builder
            .push(
                "after.txt".into(),
                Arc::from(&b"ordered file effect\n"[..]),
                false,
            )
            .unwrap();
        let plan = builder.finish();
        let original_plan = plan.clone();
        let expected_identity = generated_repository_file_effect_source_association(&plan);
        let deadline = Instant::now() + Duration::from_secs(10);
        let scope = SourceServiceScope::new_for_test(
            NormalizedAbsolutePath::new(fixture.path()).unwrap(),
            deadline,
            deadline + Duration::from_secs(2),
            SourceServiceLimits {
                allow_network: false,
                ..Default::default()
            },
        )
        .unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut roots = Vec::new();
        for raw in [
            vec!["wrong".to_owned(), "verified".to_owned()],
            vec!["alternate".to_owned()],
        ] {
            let policy = ArchiveDistdirPolicy::from_request(fixture.path(), &raw).unwrap();
            let materialized = materialize_generated_repository_archive_effects(
                &plan,
                &runtime,
                &|| true,
                Some(&scope),
                &policy,
            )
            .unwrap();
            let Materialized::AssociatedImmutable {
                source_identity,
                root,
                path_policy,
            } = materialized
            else {
                panic!("expected genuine generated archive repository")
            };
            assert_eq!(
                path_policy,
                slug_bzlmod_v2::RepositoryMaterializationPathPolicy::LegacyUnbounded
            );
            assert_eq!(source_identity, expected_identity);
            assert_eq!(
                fs::read(root.path().join("payload.txt")).unwrap(),
                b"archive\n"
            );
            assert_eq!(
                fs::read(root.path().join("after.txt")).unwrap(),
                b"ordered file effect\n"
            );
            assert!(scope.check().is_ok());
            roots.push(root);
        }
        assert_ne!(roots[0].path(), roots[1].path());
        assert_eq!(plan, original_plan);
        assert_eq!(
            fs::read(fixture.path().join("verified/probe.tar.xz")).unwrap(),
            archive
        );
        let extracted = roots
            .iter()
            .map(|root| root.path().to_path_buf())
            .collect::<Vec<_>>();
        drop(roots);
        assert!(extracted.iter().all(|path| !path.exists()));
    }

    #[derive(Clone, Copy)]
    enum ScriptedGeneratedFileEffectsFailure {
        Root,
        Parent,
        Create,
        Symlink,
        SymlinkAncestor,
        Write,
        Flush,
        Mode,
    }

    struct ScriptedGeneratedFileEffectsIo {
        failure: ScriptedGeneratedFileEffectsFailure,
        root_path: Option<PathBuf>,
        creates: usize,
    }

    impl GeneratedRepositoryFileEffectsIo for ScriptedGeneratedFileEffectsIo {
        fn temporary_root(&mut self) -> Result<tempfile::TempDir, String> {
            if matches!(self.failure, ScriptedGeneratedFileEffectsFailure::Root) {
                return Err("root".into());
            }
            let root = tempfile::tempdir().map_err(|error| error.to_string())?;
            #[cfg(unix)]
            if matches!(
                self.failure,
                ScriptedGeneratedFileEffectsFailure::SymlinkAncestor
            ) {
                std::os::unix::fs::symlink(
                    root.path().parent().expect("temporary root has a parent"),
                    root.path().join("nested"),
                )
                .map_err(|error| error.to_string())?;
            }
            self.root_path = Some(root.path().to_path_buf());
            Ok(root)
        }

        fn create_parent(&mut self, _path: &Path) -> Result<(), String> {
            if matches!(self.failure, ScriptedGeneratedFileEffectsFailure::Parent) {
                Err("parent".into())
            } else {
                Ok(())
            }
        }

        fn create_file(&mut self, path: &Path) -> Result<File, String> {
            self.creates += 1;
            if matches!(self.failure, ScriptedGeneratedFileEffectsFailure::Create) {
                return Err("create".into());
            }
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map_err(|error| error.to_string())
        }

        fn create_symlink(&mut self, source: &Path, path: &Path) -> Result<(), String> {
            if matches!(self.failure, ScriptedGeneratedFileEffectsFailure::Symlink) {
                Err("symlink".into())
            } else {
                NativeGeneratedRepositoryFileEffectsIo.create_symlink(source, path)
            }
        }

        fn write_file(&mut self, _file: &mut File, _content: &[u8]) -> Result<(), String> {
            if matches!(self.failure, ScriptedGeneratedFileEffectsFailure::Write) {
                Err("write".into())
            } else {
                Ok(())
            }
        }

        fn flush_file(&mut self, _file: &mut File) -> Result<(), String> {
            if matches!(self.failure, ScriptedGeneratedFileEffectsFailure::Flush) {
                Err("flush".into())
            } else {
                Ok(())
            }
        }

        fn set_mode(&mut self, _path: &Path, _executable: bool) -> Result<(), String> {
            if matches!(self.failure, ScriptedGeneratedFileEffectsFailure::Mode) {
                Err("mode".into())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn generated_file_effects_preflight_and_atomic_native_application_are_exact() {
        let plan = generated_plan([
            ("BUILD.bazel", b"exports_files([])\n" as &[u8], true),
            ("nested/data.txt", b"exact\0bytes" as &[u8], false),
        ]);
        let first = generated_repository_file_effect_source_association(&plan);
        let reordered = generated_plan([
            ("nested/data.txt", b"exact\0bytes" as &[u8], false),
            ("BUILD.bazel", b"exports_files([])\n" as &[u8], true),
        ]);
        assert_ne!(
            first,
            generated_repository_file_effect_source_association(&reordered)
        );
        let RepositoryMaterializationAttempt::GeneratedImmutable {
            source_identity,
            root,
            path_policy,
        } = materialize_generated_repository_file_effects(
            &plan,
            &mut NativeGeneratedRepositoryFileEffectsIo,
        )
        else {
            panic!("native generated plan must materialize immutably");
        };
        assert_eq!(
            path_policy,
            slug_bzlmod_v2::RepositoryMaterializationPathPolicy::LegacyUnbounded
        );
        assert_eq!(source_identity, first);
        assert_eq!(
            std::fs::read(root.path().join("BUILD.bazel")).unwrap(),
            b"exports_files([])\n"
        );
        assert_eq!(
            std::fs::read(root.path().join("nested/data.txt")).unwrap(),
            b"exact\0bytes"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(
                std::fs::metadata(root.path().join("BUILD.bazel"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o755
            );
            assert_eq!(
                std::fs::metadata(root.path().join("nested/data.txt"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o644
            );
        }

        let collision = generated_plan([
            ("a", b"one" as &[u8], true),
            ("a/b", b"two" as &[u8], false),
        ]);
        let mut io = ScriptedGeneratedFileEffectsIo {
            failure: ScriptedGeneratedFileEffectsFailure::Create,
            root_path: None,
            creates: 0,
        };
        assert!(matches!(
            materialize_generated_repository_file_effects(&collision, &mut io),
            RepositoryMaterializationAttempt::SpecError(_)
        ));
        assert!(io.root_path.is_none());
        assert_eq!(io.creates, 0);

        for failure in [
            ScriptedGeneratedFileEffectsFailure::Root,
            ScriptedGeneratedFileEffectsFailure::Parent,
            ScriptedGeneratedFileEffectsFailure::Create,
            ScriptedGeneratedFileEffectsFailure::Write,
            ScriptedGeneratedFileEffectsFailure::Flush,
            ScriptedGeneratedFileEffectsFailure::Mode,
        ] {
            let mut io = ScriptedGeneratedFileEffectsIo {
                failure,
                root_path: None,
                creates: 0,
            };
            assert!(matches!(
                materialize_generated_repository_file_effects(&plan, &mut io),
                RepositoryMaterializationAttempt::MaterializationError(_)
            ));
            if let Some(path) = io.root_path {
                assert!(!path.exists());
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn generated_symlink_effects_materialize_real_ordered_links_and_fail_atomically() {
        let source_root = tempfile::tempdir().unwrap();
        let source = source_root.path().join("source.bzl");
        std::fs::write(&source, b"filegroup(name='linked')\n").unwrap();
        let mut builder = GeneratedRepositoryFileEffectPlan::builder();
        builder
            .push(CompactString::new("FIRST"), Arc::from(&b"first"[..]), false)
            .unwrap();
        builder
            .push_symlink(
                CompactString::new("nested/BUILD.bazel"),
                HostRepositoryLabelPathValue::new(
                    NormalizedAbsolutePath::new(source.clone()).unwrap(),
                    PathObservationNamespace::Host,
                )
                .unwrap(),
                Arc::from(&b"filegroup(name='linked')\n"[..]),
            )
            .unwrap();
        builder
            .push(CompactString::new("LAST"), Arc::from(&b"last"[..]), false)
            .unwrap();
        let plan = builder.finish();
        let association = generated_repository_file_effect_source_association(&plan);
        let RepositoryMaterializationAttempt::GeneratedImmutable {
            source_identity,
            root,
            path_policy,
        } = materialize_generated_repository_file_effects(
            &plan,
            &mut NativeGeneratedRepositoryFileEffectsIo,
        )
        else {
            panic!("ordered symlink plan must materialize");
        };
        assert_eq!(
            path_policy,
            slug_bzlmod_v2::RepositoryMaterializationPathPolicy::LegacyUnbounded
        );
        assert_eq!(source_identity, association);
        assert_eq!(std::fs::read(root.path().join("FIRST")).unwrap(), b"first");
        assert_eq!(std::fs::read(root.path().join("LAST")).unwrap(), b"last");
        let link = root.path().join("nested/BUILD.bazel");
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_link(&link).unwrap(), source);
        assert_eq!(std::fs::read(&link).unwrap(), b"filegroup(name='linked')\n");

        let symlink_only = generated_symlink_plan(
            "nested/BUILD.bazel",
            &source,
            PathObservationNamespace::Host,
            b"filegroup(name='linked')\n",
        );
        let symlink_only_association =
            generated_repository_file_effect_source_association(&symlink_only);
        let changed_bytes = generated_symlink_plan(
            "nested/BUILD.bazel",
            &source,
            PathObservationNamespace::Host,
            b"changed",
        );
        assert_ne!(
            symlink_only_association,
            generated_repository_file_effect_source_association(&changed_bytes)
        );
        let changed_namespace = generated_symlink_plan(
            "nested/BUILD.bazel",
            &source,
            PathObservationNamespace::Materialization(PathObservationInstanceId::new(17)),
            b"filegroup(name='linked')\n",
        );
        assert_ne!(
            symlink_only_association,
            generated_repository_file_effect_source_association(&changed_namespace)
        );
        let changed_path = generated_symlink_plan(
            "nested/BUILD.bazel",
            &source_root.path().join("other.bzl"),
            PathObservationNamespace::Host,
            b"filegroup(name='linked')\n",
        );
        assert_ne!(
            symlink_only_association,
            generated_repository_file_effect_source_association(&changed_path)
        );
        assert_ne!(
            symlink_only_association,
            generated_repository_file_effect_source_association(&generated_plan([(
                "nested/BUILD.bazel",
                b"filegroup(name='linked')\n" as &[u8],
                false,
            )]))
        );

        let existing = source_root.path().join("existing");
        std::fs::write(&existing, b"keep").unwrap();
        assert!(
            NativeGeneratedRepositoryFileEffectsIo
                .create_symlink(&source, &existing)
                .is_err()
        );
        assert_eq!(std::fs::read(&existing).unwrap(), b"keep");
        assert!(
            !std::fs::symlink_metadata(&existing)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        for failure in [
            ScriptedGeneratedFileEffectsFailure::Symlink,
            ScriptedGeneratedFileEffectsFailure::SymlinkAncestor,
        ] {
            let mut io = ScriptedGeneratedFileEffectsIo {
                failure,
                root_path: None,
                creates: 0,
            };
            assert!(matches!(
                materialize_generated_repository_file_effects(&changed_namespace, &mut io),
                RepositoryMaterializationAttempt::MaterializationError(_)
            ));
            assert!(!io.root_path.unwrap().exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn generated_symlink_source_root_survives_accept_reselection_and_releases_on_discard() {
        let workspace_root = tempfile::tempdir().unwrap();
        let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let spec = || RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@extension+repo//:defs.bzl").unwrap(),
                rule_name: "generated_repository".into(),
            },
            attributes: Arc::default(),
        };
        let source_request = native_request(
            &workspace,
            "source",
            spec(),
            RepositoryMaterializationKind::GeneratedFileEffects(generated_plan([(
                "source.bzl",
                b"filegroup(name='linked')\n" as &[u8],
                false,
            )])),
        );
        let token = begin_empty(&materializer);
        materializer
            .materialize_native(
                token,
                source_request.clone(),
                RepositoryMaterializationGeneration(1),
            )
            .unwrap();
        let (source_root, source_instance) = immutable_result(&materializer, "source");
        for (namespace, path) in [
            (
                PathObservationNamespace::Materialization(PathObservationInstanceId::new(0)),
                source_root.join("source.bzl"),
            ),
            (
                PathObservationNamespace::Materialization(source_instance),
                workspace_root.path().join("foreign.bzl"),
            ),
        ] {
            let invalid = native_request(
                &workspace,
                "invalid_dependency",
                spec(),
                RepositoryMaterializationKind::GeneratedFileEffects(generated_symlink_plan(
                    "BUILD.bazel",
                    &path,
                    namespace,
                    b"filegroup(name='linked')\n",
                )),
            );
            assert!(matches!(
                materializer.materialize_native_with(
                    token,
                    invalid,
                    RepositoryMaterializationGeneration(1),
                    || panic!("invalid native dependency reached materialization IO"),
                ),
                Err(RepositorySessionError::NativeWorkspace(_))
            ));
        }
        let link_request = native_request(
            &workspace,
            "linked",
            spec(),
            RepositoryMaterializationKind::GeneratedFileEffects(generated_symlink_plan(
                "BUILD.bazel",
                &source_root.join("source.bzl"),
                PathObservationNamespace::Materialization(source_instance),
                b"filegroup(name='linked')\n",
            )),
        );
        materializer
            .materialize_native(
                token,
                link_request.clone(),
                RepositoryMaterializationGeneration(1),
            )
            .unwrap();
        let (linked_root, linked_instance) = immutable_result(&materializer, "linked");
        let link = linked_root.join("BUILD.bazel");
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        // A third root depends on the second root's already-pinned source.
        // Selecting only this root must preserve both transitive targets.
        let chain_request = native_request(
            &workspace,
            "chain",
            spec(),
            RepositoryMaterializationKind::GeneratedFileEffects(generated_symlink_plan(
                "BUILD.bazel",
                &link,
                PathObservationNamespace::Materialization(linked_instance),
                b"filegroup(name='linked')\n",
            )),
        );
        materializer
            .materialize_native(
                token,
                chain_request.clone(),
                RepositoryMaterializationGeneration(1),
            )
            .unwrap();
        let (chain_root, chain_instance) = immutable_result(&materializer, "chain");
        let chain_link = chain_root.join("BUILD.bazel");
        materializer
            .accept(
                token,
                &[
                    source_request.clone(),
                    link_request.clone(),
                    chain_request.clone(),
                ],
                Vec::new(),
            )
            .unwrap();
        assert_eq!(std::fs::read(&link).unwrap(), b"filegroup(name='linked')\n");

        let token = materializer.begin().unwrap();
        materializer
            .preflight_native(token, std::iter::empty())
            .unwrap();
        let before = immutable_result(&materializer, chain_request.id.canonical_repo.as_str());
        materializer
            .materialize_native(
                token,
                chain_request.clone(),
                RepositoryMaterializationGeneration(2),
            )
            .unwrap();
        assert_eq!(
            immutable_result(&materializer, chain_request.id.canonical_repo.as_str()),
            before
        );
        #[cfg(target_os = "linux")]
        let image = {
            let projected = slug_bzlmod_v2::RepositoryMaterialization::Immutable {
                canonical_repo: chain_request.id.canonical_repo.clone(),
                repo_spec: chain_request.repo_spec.clone(),
                source_identity: match active_result(&materializer, "chain") {
                    RepositoryMaterializationResult::Success(
                        RepositoryMaterializationSuccess::Immutable {
                            source_identity, ..
                        },
                    ) => source_identity,
                    _ => panic!("chain immutable result"),
                },
                generation_root: chain_root.clone(),
                observation_instance: chain_instance,
                path_policy: RepositoryMaterializationPathPolicy::LegacyUnbounded,
                anchor: None,
            };
            materializer
                .image_source(
                    token,
                    PathObservationNamespace::Materialization(chain_instance),
                    &NormalizedAbsolutePath::new(chain_root.clone()).unwrap(),
                    Some((&chain_request, &projected)),
                )
                .unwrap()
        };
        let selected_epoch = {
            let state = materializer.state.lock().unwrap();
            let active = matching_validated_active(&state, token).unwrap();
            complete_epoch(
                &workspace,
                &active
                    .entries
                    .iter()
                    .filter(|entry| Arc::ptr_eq(&entry.request, &chain_request))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
            .unwrap()
        };
        let bank = crate::runtime::native_source_access::new_reader_resources().unwrap();
        let selected = materializer
            .pin_selected_roots(
                token,
                std::slice::from_ref(&chain_request),
                &selected_epoch,
                &slug_bzlmod_v2::RepositorySourceSnapshotEpoch::revoked(),
                &bank,
            )
            .unwrap();
        let metadata = crate::runtime::SourceArtifactInput::for_native_lease_test(
            CanonicalLabel::parse("@@chain//:BUILD.bazel").unwrap(),
            PathObservationNamespace::Materialization(chain_instance),
            NormalizedAbsolutePath::new(chain_link.clone()).unwrap(),
            NormalizedAbsolutePath::new(source_root.join("source.bzl")).unwrap(),
            None,
            slug_workspace_v2::FileContentDigest::new([0; 32], 0).unwrap(),
        );
        let lease = selected.lease_for(&metadata).unwrap().unwrap();
        let forged_bound = crate::runtime::SourceArtifactInput::for_native_lease_test(
            metadata.label().clone(),
            metadata.namespace(),
            metadata.requested_path().clone(),
            metadata.real_path().clone(),
            Some(
                slug_workspace_v2::MaterializationPathAnchor::new(
                    metadata.namespace(),
                    NormalizedAbsolutePath::new(&chain_root).unwrap(),
                )
                .unwrap(),
            ),
            metadata.digest(),
        );
        assert!(
            selected.lease_for(&forged_bound).is_err(),
            "a caller anchor cannot change Generated legacy path policy"
        );
        drop(selected);
        materializer
            .accept(token, std::slice::from_ref(&chain_request), Vec::new())
            .unwrap();
        assert_eq!(materializer.state.lock().unwrap().accepted_roots.len(), 1);
        let source_history = Arc::downgrade(&source_request);
        let linked_history = Arc::downgrade(&link_request);
        drop(source_request);
        drop(link_request);
        assert!(
            source_history.upgrade().is_none(),
            "source data pin retained full request"
        );
        assert!(
            linked_history.upgrade().is_none(),
            "dependency data pin retained full request"
        );
        assert!(source_root.exists(), "accepted source root was released");
        assert_eq!(
            std::fs::read(&chain_link).unwrap(),
            b"filegroup(name='linked')\n"
        );
        assert_eq!(std::fs::read(&link).unwrap(), b"filegroup(name='linked')\n");

        let token = begin_empty(&materializer);
        let provisional_source = native_request(
            &workspace,
            "provisional_source",
            spec(),
            RepositoryMaterializationKind::GeneratedFileEffects(generated_plan([(
                "source.bzl",
                b"provisional" as &[u8],
                false,
            )])),
        );
        materializer
            .materialize_native(
                token,
                provisional_source,
                RepositoryMaterializationGeneration(3),
            )
            .unwrap();
        let (provisional_root, provisional_instance) =
            immutable_result(&materializer, "provisional_source");
        let provisional_link = native_request(
            &workspace,
            "provisional_link",
            spec(),
            RepositoryMaterializationKind::GeneratedFileEffects(generated_symlink_plan(
                "BUILD.bazel",
                &provisional_root.join("source.bzl"),
                PathObservationNamespace::Materialization(provisional_instance),
                b"provisional",
            )),
        );
        materializer
            .materialize_native(
                token,
                provisional_link,
                RepositoryMaterializationGeneration(3),
            )
            .unwrap();
        let (provisional_link_root, _) = immutable_result(&materializer, "provisional_link");
        assert_eq!(
            std::fs::read(provisional_link_root.join("BUILD.bazel")).unwrap(),
            b"provisional"
        );
        materializer.discard(token).unwrap();
        assert!(!provisional_root.exists());
        assert!(!provisional_link_root.exists());
        assert_eq!(std::fs::read(&link).unwrap(), b"filegroup(name='linked')\n");
        drop(materializer);
        assert_eq!(
            std::fs::read(&chain_link).unwrap(),
            b"filegroup(name='linked')\n"
        );
        drop(lease);
        #[cfg(target_os = "linux")]
        {
            assert!(source_root.exists(), "image lost transitive legacy pin");
            assert_eq!(
                std::fs::read(&chain_link).unwrap(),
                b"filegroup(name='linked')\n"
            );
            drop(image);
        }
        assert!(!source_root.exists());
        assert!(!linked_root.exists());
        assert!(!chain_root.exists());
    }

    #[test]
    fn generated_file_effect_kind_is_generic_and_nonposix_mode_fails_closed() {
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let plan = generated_plan([("BUILD.bazel", b"x" as &[u8], true)]);
        for spec in [
            local_spec("repo"),
            archive_spec("https://example.invalid/archive.tar".into(), "0".repeat(64)),
            git_spec("https://example.invalid/repo.git".into(), "0".repeat(40)),
        ] {
            let request = native_request(
                &workspace,
                "generated",
                spec,
                RepositoryMaterializationKind::GeneratedFileEffects(plan.clone()),
            );
            assert_eq!(validate_native_request(&workspace, &request), Ok(()));
        }
        let custom = RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@extension+repo//:defs.bzl").unwrap(),
                rule_name: "generated_repository".into(),
            },
            attributes: Arc::default(),
        };
        let request = native_request(
            &workspace,
            "generated",
            custom,
            RepositoryMaterializationKind::GeneratedFileEffects(plan),
        );
        assert_eq!(validate_native_request(&workspace, &request), Ok(()));

        let source = include_str!("repository_io.rs");
        let production = source.split_once("\n#[cfg(test)]\nmod tests {").unwrap().0;
        let mode = &production[production
            .find("fn set_mode(&mut self, path: &Path, executable: bool)")
            .unwrap()
            ..production
                .find("fn generated_repository_file_effect_source_association")
                .unwrap()];
        assert!(mode.contains("#[cfg(not(unix))]"));
        assert!(mode.contains(
            "Err(\"generated repository executable mode is unsupported on this platform\".into())"
        ));
    }

    #[test]
    fn generated_file_effect_sessions_conflict_replace_reuse_restore_and_discard_post_io() {
        let workspace_root = tempfile::tempdir().unwrap();
        let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let spec = || RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@extension+repo//:defs.bzl").unwrap(),
                rule_name: "generated_repository".into(),
            },
            attributes: Arc::default(),
        };
        let request = |repo: &str, content: &'static [u8]| {
            native_request(
                &workspace,
                repo,
                spec(),
                RepositoryMaterializationKind::GeneratedFileEffects(generated_plan([(
                    "BUILD.bazel",
                    content,
                    true,
                )])),
            )
        };
        let a = request("generated", b"a");
        let b = request("generated", b"b");
        let a_restore = request("generated", b"a");
        let sibling = request("sibling", b"sibling");

        let token = begin_empty(&materializer);
        materializer
            .materialize_native(token, a.clone(), RepositoryMaterializationGeneration(1))
            .unwrap();
        let (a_root, a_instance) = immutable_result(&materializer, "generated");
        materializer
            .materialize_native(token, sibling, RepositoryMaterializationGeneration(1))
            .unwrap();
        let (sibling_root, _) = immutable_result(&materializer, "sibling");
        assert_eq!(
            materializer
                .materialize_native(token, b.clone(), RepositoryMaterializationGeneration(1))
                .unwrap_err(),
            RepositorySessionError::ConflictingRequest(
                CanonicalRepoName::new("generated").unwrap()
            )
        );
        materializer
            .accept(token, std::slice::from_ref(&a), Vec::new())
            .unwrap();
        assert_eq!(materializer.state.lock().unwrap().accepted_roots.len(), 1);
        assert!(a_root.exists());
        assert!(!sibling_root.exists());

        let token = materializer.begin().unwrap();
        materializer
            .preflight_native(token, std::iter::empty())
            .unwrap();
        let before_reuse = immutable_result(&materializer, a.id.canonical_repo.as_str());
        materializer
            .materialize_native(token, a.clone(), RepositoryMaterializationGeneration(2))
            .unwrap();
        assert_eq!(
            immutable_result(&materializer, a.id.canonical_repo.as_str()),
            before_reuse
        );
        materializer.discard(token).unwrap();

        let token = begin_empty(&materializer);
        materializer
            .materialize_native(token, b.clone(), RepositoryMaterializationGeneration(3))
            .unwrap();
        let (b_root, b_instance) = immutable_result(&materializer, "generated");
        assert_ne!(a_instance, b_instance);
        materializer
            .accept(token, std::slice::from_ref(&b), Vec::new())
            .unwrap();
        assert!(b_root.exists());
        assert!(!a_root.exists(), "unleased replaced generation must retire");
        {
            let state = materializer.state.lock().unwrap();
            assert_eq!(state.accepted.len(), 1);
            assert_eq!(*state.accepted[0].request, *b);
            let RepositoryMaterializationSuccess::Immutable {
                source_identity,
                generation_root,
                ..
            } = &state.accepted[0].success
            else {
                panic!("generated acceptance must retain an immutable root")
            };
            assert_eq!(generation_root, &b_root);
            assert_eq!(
                source_identity,
                &generated_repository_file_effect_source_association(&generated_plan([(
                    "BUILD.bazel",
                    b"b" as &[u8],
                    true
                )]),)
            );
        }
        assert_eq!(std::fs::read(b_root.join("BUILD.bazel")).unwrap(), b"b");

        let token = begin_empty(&materializer);
        materializer
            .materialize_native(
                token,
                a_restore.clone(),
                RepositoryMaterializationGeneration(4),
            )
            .unwrap();
        let (restored_root, restored_instance) = immutable_result(&materializer, "generated");
        materializer
            .accept(token, std::slice::from_ref(&a_restore), Vec::new())
            .unwrap();
        assert_ne!(restored_instance, b_instance);
        assert!(restored_root.exists());
        assert!(!b_root.exists(), "unleased replaced generation must retire");
        {
            let state = materializer.state.lock().unwrap();
            assert_eq!(state.accepted.len(), 1);
            assert_eq!(*state.accepted[0].request, *a_restore);
            let RepositoryMaterializationSuccess::Immutable {
                source_identity,
                generation_root,
                ..
            } = &state.accepted[0].success
            else {
                panic!("restored generated acceptance must retain an immutable root")
            };
            assert_eq!(generation_root, &restored_root);
            assert_eq!(
                source_identity,
                &generated_repository_file_effect_source_association(&generated_plan([(
                    "BUILD.bazel",
                    b"a" as &[u8],
                    true
                )]),)
            );
        }
        assert_eq!(
            std::fs::read(restored_root.join("BUILD.bazel")).unwrap(),
            b"a"
        );

        let token = begin_empty(&materializer);
        let stale_request = request("generated", b"stale");
        let mut provisional = None;
        let error = materializer
            .materialize_with(
                token,
                stale_request,
                RepositoryMaterializationGeneration(5),
                || {
                    let root = tempfile::tempdir().unwrap();
                    provisional = Some(root.path().to_path_buf());
                    materializer.discard(token).unwrap();
                    RepositoryMaterializationAttempt::GeneratedImmutable {
                        path_policy:
                            slug_bzlmod_v2::RepositoryMaterializationPathPolicy::LegacyUnbounded,
                        source_identity: generated_repository_file_effect_source_association(
                            &generated_plan([("BUILD.bazel", b"a" as &[u8], true)]),
                        ),
                        root,
                    }
                },
            )
            .unwrap_err();
        assert!(
            matches!(error, RepositorySessionError::StaleToken { active: None, supplied } if supplied == token)
        );
        assert!(!provisional.unwrap().exists());
        assert!(restored_root.exists());
    }

    fn archive_spec(url: String, sha256: String) -> RepoSpec {
        let attributes: [(CompactString, OverrideAttributeValue); 3] = [
            (
                "urls".into(),
                OverrideAttributeValue::Iterable(Arc::new([OverrideAttributeValue::String(
                    url.into(),
                )])),
            ),
            (
                "sha256".into(),
                OverrideAttributeValue::String(sha256.into()),
            ),
            ("type".into(), OverrideAttributeValue::String("tar".into())),
        ];
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:http.bzl")
                    .unwrap(),
                rule_name: "http_archive".into(),
            },
            attributes: Arc::new(SmallMap::from_iter(attributes)),
        }
    }

    #[derive(Clone, Copy)]
    struct TarEntry<'a> {
        name: &'a [u8],
        prefix: &'a [u8],
        typeflag: u8,
        data: &'a [u8],
    }

    fn ustar(entries: &[TarEntry<'_>], terminator: bool) -> Vec<u8> {
        let mut archive = Vec::new();
        for entry in entries {
            assert!(entry.name.len() <= 100);
            assert!(entry.prefix.len() <= 155);
            let mut header = [0u8; 512];
            header[..entry.name.len()].copy_from_slice(entry.name);
            write_octal(&mut header[100..108], 0o644);
            write_octal(&mut header[108..116], 0);
            write_octal(&mut header[116..124], 0);
            write_octal(&mut header[124..136], entry.data.len());
            write_octal(&mut header[136..148], 0);
            header[148..156].fill(b' ');
            header[156] = entry.typeflag;
            header[257..263].copy_from_slice(b"ustar\0");
            header[263..265].copy_from_slice(b"00");
            header[345..345 + entry.prefix.len()].copy_from_slice(entry.prefix);
            let checksum = header.iter().map(|byte| u32::from(*byte)).sum::<u32>();
            write_octal(&mut header[148..156], checksum as usize);
            archive.extend_from_slice(&header);
            archive.extend_from_slice(entry.data);
            let padding = (512 - entry.data.len() % 512) % 512;
            archive.resize(archive.len() + padding, 0);
        }
        if terminator {
            archive.resize(archive.len() + 1024, 0);
        }
        archive
    }

    fn write_octal(field: &mut [u8], value: usize) {
        let digits = format!("{value:0width$o}", width = field.len() - 1);
        assert!(digits.len() < field.len());
        field.fill(0);
        field[..digits.len()].copy_from_slice(digits.as_bytes());
    }

    fn immutable_archive_fixture() -> (tempfile::TempDir, RepoSpec) {
        let source = tempfile::tempdir().unwrap();
        let content = source.path().join("content");
        std::fs::create_dir(&content).unwrap();
        std::fs::write(content.join("MODULE.bazel"), b"module(name = 'archive')").unwrap();
        let archive = source.path().join("source.tar");
        assert!(
            Command::new("tar")
                .args(["--format=ustar", "-cf"])
                .arg(&archive)
                .args(["-C"])
                .arg(source.path())
                .arg("content")
                .status()
                .unwrap()
                .success()
        );
        let bytes = std::fs::read(&archive).unwrap();
        let spec = archive_spec(
            url::Url::from_file_path(&archive).unwrap().to_string(),
            format!("{:x}", Sha256::digest(&bytes)),
        );
        (source, spec)
    }

    fn git_spec(remote: String, commit: String) -> RepoSpec {
        let attributes: [(CompactString, OverrideAttributeValue); 2] = [
            (
                "remote".into(),
                OverrideAttributeValue::String(remote.into()),
            ),
            (
                "commit".into(),
                OverrideAttributeValue::String(commit.into()),
            ),
        ];
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:git.bzl")
                    .unwrap(),
                rule_name: "git_repository".into(),
            },
            attributes: Arc::new(SmallMap::from_iter(attributes)),
        }
    }

    fn local_spec(path: &str) -> RepoSpec {
        let attributes: [(CompactString, OverrideAttributeValue); 1] =
            [("path".into(), OverrideAttributeValue::String(path.into()))];
        RepoSpec {
            rule_id: RepoRuleId {
                bzl_file: CanonicalLabel::parse("@@bazel_tools//tools/build_defs/repo:local.bzl")
                    .unwrap(),
                rule_name: "local_repository".into(),
            },
            attributes: Arc::new(SmallMap::from_iter(attributes)),
        }
    }

    pub(super) fn native_request(
        workspace: &NormalizedAbsolutePath,
        repo: &str,
        repo_spec: RepoSpec,
        kind: RepositoryMaterializationKind,
    ) -> Arc<RepositoryMaterializationRequest> {
        Arc::new(RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: workspace.clone(),
                canonical_repo: CanonicalRepoName::new(repo).unwrap(),
            },
            repo_spec,
            kind,
        })
    }

    pub(super) fn materialization_request(
        workspace: &NormalizedAbsolutePath,
        repo: &str,
        salt: &str,
        kind: RepositoryMaterializationKind,
    ) -> Arc<RepositoryMaterializationRequest> {
        Arc::new(RepositoryMaterializationRequest {
            id: RepositoryMaterializationRequestId {
                workspace: workspace.clone(),
                canonical_repo: CanonicalRepoName::new(repo).unwrap(),
            },
            repo_spec: git_spec(format!("file:///{salt}"), salt.into()),
            kind,
        })
    }

    pub(super) fn begin_empty(materializer: &RepositoryMaterializer) -> RepositorySessionToken {
        begin_validated(materializer, |_, _| {
            panic!("empty accepted state must not observe")
        })
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn accepted_validation_keeps_selection_credit_until_last_row_drops() {
        use super::super::repository_physical_root::RepositoryRootResourceLimits;
        use super::super::repository_physical_root::RepositoryRootResources;

        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let actor = RepositoryMaterializer::new(workspace.clone());
        let token = begin_empty(&actor);
        let request = native_request(
            &workspace,
            "local",
            local_spec("/workspace"),
            RepositoryMaterializationKind::Local {
                logical_root: workspace.clone(),
            },
        );
        actor
            .materialize_with(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(1),
                || RepositoryMaterializationAttempt::Local,
            )
            .unwrap();
        let bank = RepositoryRootResources::new(
            RepositoryRootResourceLimits::new(64 * 1024, 8, 1).unwrap(),
        )
        .unwrap();
        let baseline = bank.snapshot().retained_bytes;
        let mut reservation = bank.reserve(256, 0, 0).unwrap();
        let paths = Arc::new(reservation.split_retained_bytes(128).unwrap());
        let credit = Arc::new(RepositoryReusableValidationCredit {
            _rows: reservation.split_retained_bytes(128).unwrap(),
            _paths: paths.clone(),
        });
        drop(paths);
        let weak = Arc::downgrade(&credit);
        let mut validation = RepositoryValidation::new(
            request.clone(),
            vec![(
                validation_demand(PathObservationOperation::Lstat),
                PathObservationResult::Lstat(PathOperationResult::Missing),
            )],
        );
        let observations = Arc::downgrade(&validation.observations);
        validation.retain_selection_credit(credit.clone());
        actor.accept(token, &[request], vec![validation]).unwrap();
        drop(credit);

        let accepted = actor.state.lock().unwrap().accepted[0].clone();
        assert!(Arc::ptr_eq(
            &observations.upgrade().unwrap(),
            &accepted.validation,
        ));
        assert!(Arc::ptr_eq(
            &weak.upgrade().unwrap(),
            accepted._selection_credit.as_ref().unwrap(),
        ));
        drop(actor);
        assert_eq!(bank.snapshot().retained_bytes, baseline + 256);
        drop(accepted);
        assert!(weak.upgrade().is_none());
        assert!(observations.upgrade().is_none());
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn legacy_selected_epoch_ignores_unrelated_exhausted_general_bank() {
        use std::time::Duration;
        use std::time::Instant;

        use super::super::dice::source_service::SourceServiceLimits;
        use super::super::repository_physical_root::RepositoryRootResourceLimits;
        use super::super::repository_physical_root::RepositoryRootResources;
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let scope = SourceServiceScope::new_for_test(
            workspace.clone(),
            deadline,
            deadline + Duration::from_secs(1),
            SourceServiceLimits::default(),
        )
        .unwrap();
        let actor = RepositoryMaterializer::new_scoped(workspace.clone(), scope.clone()).unwrap();
        let token = begin_empty(&actor);
        let cap = 64 * 1024;
        let bank =
            RepositoryRootResources::new(RepositoryRootResourceLimits::new(cap, 8, 1).unwrap())
                .unwrap();
        let baseline = bank.snapshot().retained_bytes;
        actor
            .begin_general_workspace(
                token,
                bank.clone(),
                slug_bzlmod_v2::RepositoryWorkspaceRetentionLimits::new(
                    8,
                    1024 * 1024,
                    2 * 1024 * 1024 * 1024,
                )
                .unwrap(),
                &scope,
            )
            .unwrap();
        let request = native_request(
            &workspace,
            "local",
            local_spec("/workspace"),
            RepositoryMaterializationKind::Local {
                logical_root: workspace.clone(),
            },
        );
        let expected = actor
            .materialize_with_scope(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(1),
                Some(&scope),
                || RepositoryMaterializationAttempt::Local,
            )
            .unwrap();
        let foreign = Arc::new((*request).clone());
        assert!(!Arc::ptr_eq(&request, &foreign));
        let pressure = bank
            .reserve(cap - bank.snapshot().retained_bytes, 0, 0)
            .unwrap();
        let before = bank.snapshot();
        assert_eq!(actor.selected_epoch(token, &[foreign]).unwrap(), expected);
        assert_eq!(bank.snapshot().retained_bytes, before.retained_bytes);
        assert_eq!(
            bank.snapshot().peak_retained_bytes,
            before.peak_retained_bytes
        );
        drop(pressure);
        drop(actor);
        assert_eq!(bank.snapshot().retained_bytes, baseline);
    }

    fn begin_validated(
        materializer: &RepositoryMaterializer,
        mut observe: impl FnMut(&PathObservationDemand, Option<&Path>) -> PathObservationResult,
    ) -> RepositorySessionToken {
        let token = materializer.begin().unwrap();
        materializer.validate(token, &mut observe).unwrap();
        token
    }

    fn immutable_result(
        materializer: &RepositoryMaterializer,
        repo: &str,
    ) -> (PathBuf, PathObservationInstanceId) {
        let state = materializer
            .state
            .lock()
            .expect("repository materializer mutex poisoned");
        let entry = state
            .active
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .find(|entry| entry.request.id.canonical_repo.as_str() == repo)
            .unwrap();
        let RepositoryMaterializationResult::Success(RepositoryMaterializationSuccess::Immutable {
            generation_root,
            observation_instance,
            ..
        }) = &entry.result
        else {
            panic!("expected immutable success");
        };
        (generation_root.clone(), *observation_instance)
    }

    fn active_result(
        materializer: &RepositoryMaterializer,
        repo: &str,
    ) -> RepositoryMaterializationResult {
        materializer
            .state
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .entries
            .iter()
            .find(|entry| entry.request.id.canonical_repo.as_str() == repo)
            .unwrap()
            .result
            .clone()
    }

    #[test]
    fn retained_native_preflight_batches_deduplicated_demands_and_returns_complete_epochs() {
        let workspace_root = tempfile::tempdir().unwrap();
        let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let shared_path = workspace_root.path().join("shared");
        let path_a = workspace_root.path().join("a");
        let path_b = workspace_root.path().join("b");
        std::fs::write(&shared_path, b"shared").unwrap();
        std::fs::write(&path_a, b"a").unwrap();
        std::fs::write(&path_b, b"b").unwrap();
        let demand = |path: &Path| {
            PathObservationDemand::new(
                PathObservationNamespace::Host,
                NormalizedAbsolutePath::new(path.to_path_buf()).unwrap(),
                PathObservationOperation::FileBytes,
            )
        };
        let shared = demand(&shared_path);
        let only_a = demand(&path_a);
        let only_b = demand(&path_b);
        let request_a = native_request(
            &workspace,
            "a",
            local_spec("missing-a"),
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new(workspace_root.path().join("missing-a"))
                    .unwrap(),
            },
        );
        let request_b = native_request(
            &workspace,
            "b",
            local_spec("missing-b"),
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new(workspace_root.path().join("missing-b"))
                    .unwrap(),
            },
        );
        let token = begin_empty(&materializer);
        for request in [&request_a, &request_b] {
            materializer
                .materialize_native(
                    token,
                    request.clone(),
                    RepositoryMaterializationGeneration(1),
                )
                .unwrap();
        }
        let observed = materializer
            .observe_native(token, [shared.clone(), only_a.clone(), only_b.clone()])
            .unwrap();
        materializer
            .accept(
                token,
                &[request_a.clone(), request_b.clone()],
                vec![
                    RepositoryValidation::new(
                        request_a.clone(),
                        vec![
                            (shared.clone(), epoch_result(&observed, &shared)),
                            (only_a.clone(), epoch_result(&observed, &only_a)),
                        ],
                    ),
                    RepositoryValidation::new(
                        request_b.clone(),
                        vec![
                            (shared.clone(), epoch_result(&observed, &shared)),
                            (only_b.clone(), epoch_result(&observed, &only_b)),
                        ],
                    ),
                ],
            )
            .unwrap();

        std::fs::write(&path_b, b"changed").unwrap();
        let token = materializer.begin().unwrap();
        let mut calls = 0;
        let preflight = materializer
            .preflight_with(
                token,
                [shared.clone(), shared.clone()],
                |root_owners, roots, demands| {
                    calls += 1;
                    assert_eq!(demands, [only_a.clone(), only_b.clone(), shared.clone()]);
                    super::super::path_observation::observe_native(&root_owners, roots, demands)
                },
            )
            .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(preflight.path_observations().observations().len(), 3);
        assert_eq!(
            epoch_result(preflight.path_observations(), &only_b),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                &b"changed"[..],
            )))
        );
        let expected = RepositoryMaterializationResultEpoch::new(
            workspace.clone(),
            [RepositoryMaterializationEpochEntry {
                request: request_a,
                result: RepositoryMaterializationResult::Success(
                    RepositoryMaterializationSuccess::Local,
                ),
            }],
        )
        .unwrap();
        assert_eq!(preflight.repository_results(), &expected);
        assert_eq!(materializer.epoch(token).unwrap(), expected);
        materializer.discard(token).unwrap();

        let empty = RepositoryMaterializer::new(workspace.clone());
        let token = empty.begin().unwrap();
        let mut empty_calls = 0;
        let preflight = empty
            .preflight_with(token, [], |root_owners, roots, demands| {
                empty_calls += 1;
                assert!(root_owners.is_empty());
                assert!(roots.is_empty());
                assert!(demands.is_empty());
                Ok(PathObservationEpoch::empty())
            })
            .unwrap();
        assert_eq!(empty_calls, 1);
        assert_eq!(
            preflight.path_observations(),
            &PathObservationEpoch::empty()
        );
        assert_eq!(
            preflight.repository_results(),
            &RepositoryMaterializationResultEpoch::new(workspace, []).unwrap()
        );
        empty.discard(token).unwrap();
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn retained_scoped_file_preflight_rereads_original_validation_and_maps_source_refusal() {
        use std::time::Duration;
        use std::time::Instant;

        use crate::runtime::dice::source_service::SourceServiceLimits;

        let directory = tempfile::tempdir().unwrap();
        let workspace = NormalizedAbsolutePath::new(directory.path().to_path_buf()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let scope = SourceServiceScope::new_for_test(
            workspace.clone(),
            deadline,
            deadline + Duration::from_secs(1),
            SourceServiceLimits::default(),
        )
        .unwrap();
        let materializer =
            RepositoryMaterializer::new_scoped(workspace.clone(), scope.clone()).unwrap();
        let file = directory.path().join("body");
        std::fs::write(&file, b"abc").unwrap();
        let demand = PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(file.clone()).unwrap(),
            PathObservationOperation::FileBytes,
        );
        std::fs::create_dir(directory.path().join("local-scoped")).unwrap();
        let request = native_request(
            &workspace,
            "scoped",
            local_spec("local-scoped"),
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new(directory.path().join("local-scoped"))
                    .unwrap(),
            },
        );
        let token = materializer.begin().unwrap();
        materializer.preflight_native(token, []).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        materializer
            .materialize_native_with_runtime(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(1),
                &runtime,
                Some(&scope),
            )
            .unwrap();
        let initial = materializer
            .observe_native(token, [demand.clone()])
            .unwrap();
        materializer
            .accept(
                token,
                &[request.clone()],
                vec![RepositoryValidation::new(
                    request,
                    vec![(demand.clone(), epoch_result(&initial, &demand))],
                )],
            )
            .unwrap();
        assert_eq!(scope.snapshot().source_attempts, 1);
        assert_eq!(scope.snapshot().decoded_bytes, 3);

        std::fs::write(&file, b"xyz").unwrap();
        let token = materializer.begin().unwrap();
        let preflight = materializer
            .preflight_native(token, [demand.clone(), demand.clone()])
            .unwrap();
        assert!(preflight.reusable_requests().is_empty());
        assert_eq!(
            epoch_result(preflight.path_observations(), &demand),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(&b"xyz"[..])))
        );
        assert_eq!(scope.snapshot().source_attempts, 2);
        assert_eq!(scope.snapshot().decoded_bytes, 6);
        assert_eq!(scope.snapshot().registry_attempts, 0);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        scope.cancel();
        assert_eq!(
            materializer.observe_native(token, [demand]),
            Err(RepositorySessionError::SourceService(
                SourceServiceError::Cancelled
            ))
        );
        materializer.discard(token).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let scope = SourceServiceScope::new_for_test(
            workspace.clone(),
            deadline,
            deadline + Duration::from_secs(1),
            SourceServiceLimits::default(),
        )
        .unwrap();
        let materializer = RepositoryMaterializer::new_scoped(workspace, scope.clone()).unwrap();
        let token = materializer.begin().unwrap();
        std::fs::File::create(&file)
            .unwrap()
            .set_len((crate::runtime::dice::source_service::HOST_FILE_OBJECT_BYTES + 1) as u64)
            .unwrap();
        let demand = PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(file).unwrap(),
            PathObservationOperation::FileBytes,
        );
        assert!(matches!(
            materializer.preflight_native(token, [demand]),
            Err(RepositorySessionError::SourceService(
                SourceServiceError::Limit(source_service::SourceCounter::DecodedBytes)
            ))
        ));
        assert_eq!(scope.snapshot().source_attempts, 1);
        assert_eq!(scope.snapshot().live_buffer_bytes, 0);
        materializer.discard(token).unwrap();
    }

    #[test]
    fn retained_native_materialization_classifies_stable_spec_and_generation_scoped_http_failures()
    {
        let workspace_root = tempfile::tempdir().unwrap();
        let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
        let good_bytes = ustar(
            &[TarEntry {
                name: b"file",
                prefix: b"",
                typeflag: b'0',
                data: b"good",
            }],
            false,
        );
        let good_path = workspace_root.path().join("good.tar");
        std::fs::write(&good_path, &good_bytes).unwrap();
        let malformed_bytes = vec![b'x'; 512];
        let malformed_path = workspace_root.path().join("malformed.tar");
        std::fs::write(&malformed_path, &malformed_bytes).unwrap();
        let url = |path: &Path| url::Url::from_file_path(path).unwrap().to_string();
        let request_spec = native_request(
            &workspace,
            "spec",
            archive_spec(url(&good_path), "bad".into()),
            RepositoryMaterializationKind::Immutable,
        );
        let request_transport = native_request(
            &workspace,
            "transport",
            archive_spec(url(&good_path), "0".repeat(64)),
            RepositoryMaterializationKind::Immutable,
        );
        let request_materialization = native_request(
            &workspace,
            "materialization",
            archive_spec(
                url(&malformed_path),
                format!("{:x}", Sha256::digest(&malformed_bytes)),
            ),
            RepositoryMaterializationKind::Immutable,
        );
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let mut first_spec = None;
        for generation in [7, 8] {
            let token = begin_empty(&materializer);
            for request in [&request_spec, &request_transport, &request_materialization] {
                materializer
                    .materialize_native(
                        token,
                        request.clone(),
                        RepositoryMaterializationGeneration(generation),
                    )
                    .unwrap();
            }
            let spec = active_result(&materializer, "spec");
            assert!(matches!(
                &spec,
                RepositoryMaterializationResult::SpecError(message)
                    if message.as_str()
                        == "http_archive sha256 must be an exact 64-character hexadecimal digest"
            ));
            if let Some(first) = &first_spec {
                assert_eq!(&spec, first);
            } else {
                first_spec = Some(spec);
            }
            assert!(matches!(
                active_result(&materializer, "transport"),
                RepositoryMaterializationResult::TransportError {
                    generation: RepositoryMaterializationGeneration(current),
                    ..
                } if current == generation
            ));
            assert!(matches!(
                active_result(&materializer, "materialization"),
                RepositoryMaterializationResult::MaterializationError {
                    generation: RepositoryMaterializationGeneration(current),
                    ..
                } if current == generation
            ));
            materializer.discard(token).unwrap();
        }

        let token = begin_empty(&materializer);
        let mismatched = native_request(
            &workspace,
            "wrong-kind",
            archive_spec(url(&workspace_root.path().join("absent.tar")), "bad".into()),
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new(workspace_root.path().join("local"))
                    .unwrap(),
            },
        );
        assert_eq!(
            materializer
                .materialize_native(token, mismatched, RepositoryMaterializationGeneration(9),)
                .unwrap_err(),
            RepositorySessionError::KindMismatch
        );
        assert!(
            materializer
                .epoch(token)
                .unwrap()
                .eq(&RepositoryMaterializationResultEpoch::new(workspace, []).unwrap())
        );
        materializer.discard(token).unwrap();
    }

    #[test]
    fn retained_native_local_success_is_rootless_for_a_missing_logical_path() {
        let workspace_root = tempfile::tempdir().unwrap();
        let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let request = native_request(
            &workspace,
            "local",
            local_spec("missing"),
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new(workspace_root.path().join("missing"))
                    .unwrap(),
            },
        );
        let token = begin_empty(&materializer);
        let mismatched = native_request(
            &workspace,
            "mismatched",
            local_spec("missing"),
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new(workspace_root.path().join("other"))
                    .unwrap(),
            },
        );
        assert_eq!(
            materializer
                .materialize_native(token, mismatched, RepositoryMaterializationGeneration(1),)
                .unwrap_err(),
            RepositorySessionError::KindMismatch
        );
        materializer
            .materialize_native(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(1),
            )
            .unwrap();
        {
            let state = materializer.state.lock().unwrap();
            assert!(state.accepted_roots.is_empty());
            assert!(state.active.as_ref().unwrap().provisional_roots.is_empty());
        }
        materializer
            .accept(token, std::slice::from_ref(&request), Vec::new())
            .unwrap();
        let token = materializer.begin().unwrap();
        let preflight = materializer
            .preflight_native(token, std::iter::empty())
            .unwrap();
        assert_eq!(
            preflight.path_observations(),
            &PathObservationEpoch::empty()
        );
        assert_eq!(
            preflight.repository_results(),
            &RepositoryMaterializationResultEpoch::new(
                workspace,
                [RepositoryMaterializationEpochEntry {
                    request,
                    result: RepositoryMaterializationResult::Success(
                        RepositoryMaterializationSuccess::Local,
                    ),
                }],
            )
            .unwrap()
        );
        materializer.discard(token).unwrap();
    }

    #[test]
    fn retained_native_validation_and_materialization_reject_post_io_stale_tokens_without_mutation()
    {
        let workspace_root = tempfile::tempdir().unwrap();
        let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let request = materialization_request(
            &workspace,
            "accepted",
            "accepted",
            RepositoryMaterializationKind::Immutable,
        );
        let token = begin_empty(&materializer);
        materializer
            .materialize_with(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(1),
                || {
                    let root = tempfile::tempdir().unwrap();
                    std::fs::write(root.path().join("file"), b"accepted").unwrap();
                    RepositoryMaterializationAttempt::Immutable {
                        bytes: b"accepted".to_vec(),
                        root,
                    }
                },
            )
            .unwrap();
        let (accepted_root, instance) = immutable_result(&materializer, "accepted");
        let demand = PathObservationDemand::new(
            PathObservationNamespace::Materialization(instance),
            NormalizedAbsolutePath::new(accepted_root.join("file")).unwrap(),
            PathObservationOperation::FileBytes,
        );
        let observed = materializer
            .observe_native(token, [demand.clone()])
            .unwrap();
        materializer
            .accept(
                token,
                std::slice::from_ref(&request),
                vec![RepositoryValidation::new(
                    request.clone(),
                    vec![(demand.clone(), epoch_result(&observed, &demand))],
                )],
            )
            .unwrap();

        let token = materializer.begin().unwrap();
        let error = materializer
            .preflight_with(token, [], |root_owners, roots, demands| {
                assert!(accepted_root.exists());
                let observed =
                    super::super::path_observation::observe_native(&root_owners, roots, demands)?;
                materializer.discard(token).unwrap();
                assert!(accepted_root.exists());
                Ok(observed)
            })
            .unwrap_err();
        assert_eq!(
            error,
            RepositorySessionError::StaleToken {
                active: None,
                supplied: token,
            }
        );
        assert_eq!(materializer.state.lock().unwrap().accepted.len(), 1);
        assert!(accepted_root.exists());

        let token = materializer.begin().unwrap();
        materializer
            .preflight_native(token, std::iter::empty())
            .unwrap();
        let new_request = materialization_request(
            &workspace,
            "new",
            "new",
            RepositoryMaterializationKind::Immutable,
        );
        let mut provisional = None;
        let error = materializer
            .materialize_with(
                token,
                new_request,
                RepositoryMaterializationGeneration(2),
                || {
                    let root = tempfile::tempdir().unwrap();
                    provisional = Some(root.path().to_path_buf());
                    materializer.discard(token).unwrap();
                    assert!(root.path().exists());
                    RepositoryMaterializationAttempt::Immutable {
                        bytes: b"new".to_vec(),
                        root,
                    }
                },
            )
            .unwrap_err();
        assert_eq!(
            error,
            RepositorySessionError::StaleToken {
                active: None,
                supplied: token,
            }
        );
        assert!(!provisional.unwrap().exists());
        let state = materializer.state.lock().unwrap();
        assert_eq!(state.accepted.len(), 1);
        assert!(state.active.is_none());
    }

    #[test]
    fn retained_session_lease_allocators_cancellation_and_lock_scope_are_exact() {
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let pending = materializer.begin().unwrap();
        let pending_lease = materializer.workspace_lease(pending).unwrap();
        assert_eq!(
            materializer.epoch(pending).unwrap_err(),
            RepositorySessionError::ValidationIncomplete
        );
        assert_eq!(
            materializer.accept(pending, &[], Vec::new()).unwrap_err(),
            RepositorySessionError::ValidationIncomplete
        );
        let pending_request = materialization_request(
            &workspace,
            "pending",
            "pending",
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/logical/pending").unwrap(),
            },
        );
        let mut pending_materializations = 0;
        assert_eq!(
            materializer
                .materialize_with(
                    pending,
                    pending_request,
                    RepositoryMaterializationGeneration(1),
                    || {
                        pending_materializations += 1;
                        RepositoryMaterializationAttempt::Local
                    },
                )
                .unwrap_err(),
            RepositorySessionError::ValidationIncomplete
        );
        assert_eq!(pending_materializations, 0);
        materializer.discard(pending).unwrap();

        let token = begin_empty(&materializer);
        assert!(token.0 > pending.0);
        assert_ne!(materializer.workspace_lease(token).unwrap(), pending_lease);
        assert_eq!(
            materializer
                .validate(token, &mut |_, _| unreachable!())
                .unwrap_err(),
            RepositorySessionError::ValidationAlreadyStarted
        );
        assert_eq!(
            materializer.begin().unwrap_err(),
            RepositorySessionError::Busy
        );
        assert_eq!(
            materializer
                .state
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .token,
            token
        );

        let stale = RepositorySessionToken(0);
        assert!(matches!(
            materializer.epoch(stale),
            Err(RepositorySessionError::StaleToken { .. })
        ));
        assert!(matches!(
            materializer.accept(stale, &[], Vec::new()),
            Err(RepositorySessionError::StaleToken { .. })
        ));
        assert!(matches!(
            materializer.discard(stale),
            Err(RepositorySessionError::StaleToken { .. })
        ));
        assert_eq!(
            materializer
                .state
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .token,
            token
        );

        let request = materialization_request(
            &workspace,
            "repo",
            "one",
            RepositoryMaterializationKind::Immutable,
        );
        let mut provisional_path = None;
        materializer
            .materialize_with(
                token,
                request,
                RepositoryMaterializationGeneration(1),
                || {
                    assert_eq!(
                        materializer.begin().unwrap_err(),
                        RepositorySessionError::Busy
                    );
                    let root = tempfile::tempdir().unwrap();
                    std::fs::write(root.path().join("value"), b"one").unwrap();
                    provisional_path = Some(root.path().to_path_buf());
                    RepositoryMaterializationAttempt::Immutable {
                        bytes: b"one".to_vec(),
                        root,
                    }
                },
            )
            .unwrap();
        let first_instance = immutable_result(&materializer, "repo").1;
        let provisional_path = provisional_path.unwrap();
        assert!(provisional_path.exists());
        let copied_token = token;
        let _ = copied_token;
        assert_eq!(
            materializer.begin().unwrap_err(),
            RepositorySessionError::Busy
        );
        assert!(provisional_path.exists());

        materializer.discard(token).unwrap();
        assert!(!provisional_path.exists());
        assert_eq!(
            materializer.epoch(token).unwrap_err(),
            RepositorySessionError::StaleToken {
                active: None,
                supplied: token,
            }
        );
        let next = begin_empty(&materializer);
        assert!(next.0 > token.0);
        assert_eq!(
            materializer.discard(token).unwrap_err(),
            RepositorySessionError::StaleToken {
                active: Some(next),
                supplied: token,
            }
        );
        let request = materialization_request(
            &workspace,
            "repo",
            "two",
            RepositoryMaterializationKind::Immutable,
        );
        materializer
            .materialize_with(
                next,
                request,
                RepositoryMaterializationGeneration(2),
                || RepositoryMaterializationAttempt::Immutable {
                    bytes: b"two".to_vec(),
                    root: tempfile::tempdir().unwrap(),
                },
            )
            .unwrap();
        assert!(immutable_result(&materializer, "repo").1.value() > first_instance.value());
        materializer.discard(next).unwrap();

        // The checked process-global exhaustion boundary is tested against
        // independent counters in native_identity; live tests never reset it.
    }
    #[test]
    fn retained_session_epochs_acceptance_reuse_and_old_roots_are_exact() {
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let token = begin_empty(&materializer);
        let request_b = materialization_request(
            &workspace,
            "b",
            "b",
            RepositoryMaterializationKind::Immutable,
        );
        let request_a = materialization_request(
            &workspace,
            "a",
            "a",
            RepositoryMaterializationKind::Immutable,
        );
        let request_local = materialization_request(
            &workspace,
            "local",
            "local",
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/logical/local").unwrap(),
            },
        );
        let mut paths = Vec::new();
        for (request, value) in [(&request_b, b"b".as_slice()), (&request_a, b"a".as_slice())] {
            materializer
                .materialize_with(
                    token,
                    request.clone(),
                    RepositoryMaterializationGeneration(1),
                    || {
                        let root = tempfile::tempdir().unwrap();
                        std::fs::write(root.path().join("value"), value).unwrap();
                        paths.push(root.path().to_path_buf());
                        RepositoryMaterializationAttempt::Immutable {
                            bytes: value.to_vec(),
                            root,
                        }
                    },
                )
                .unwrap();
        }
        let roots_after_immutable = materializer
            .state
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .provisional_roots
            .len();
        materializer
            .materialize_with(
                token,
                request_local.clone(),
                RepositoryMaterializationGeneration(1),
                || RepositoryMaterializationAttempt::Local,
            )
            .unwrap();
        {
            let state = materializer.state.lock().unwrap();
            assert_eq!(
                state.active.as_ref().unwrap().provisional_roots.len(),
                roots_after_immutable
            );
            let active = state.active.as_ref().unwrap();
            assert_eq!(
                active
                    .entries
                    .iter()
                    .map(|entry| entry.request.id.canonical_repo.as_str())
                    .collect::<Vec<_>>(),
                ["a", "b", "local"]
            );
        }
        let (path_a, instance_a) = immutable_result(&materializer, "a");
        let (path_b, _) = immutable_result(&materializer, "b");
        let validation_a = RepositoryValidation::new(
            request_a.clone(),
            vec![(
                PathObservationDemand::new(
                    PathObservationNamespace::Materialization(instance_a),
                    NormalizedAbsolutePath::new("/MODULE.bazel").unwrap(),
                    PathObservationOperation::FileBytes,
                ),
                PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                    &b"a"[..],
                ))),
            )],
        );
        let validation_local = RepositoryValidation::new(
            request_local.clone(),
            vec![(
                PathObservationDemand::new(
                    PathObservationNamespace::Host,
                    NormalizedAbsolutePath::new("/logical/local").unwrap(),
                    PathObservationOperation::Lstat,
                ),
                PathObservationResult::Lstat(PathOperationResult::Missing),
            )],
        );
        materializer
            .accept(
                token,
                &[request_a.clone(), request_local.clone()],
                vec![validation_a.clone(), validation_local],
            )
            .unwrap();
        assert!(path_a.exists());
        assert!(!path_b.exists());
        {
            let state = materializer.state.lock().unwrap();
            assert_eq!(state.accepted_roots.len(), 1);
            assert_eq!(
                state
                    .accepted
                    .iter()
                    .map(|entry| entry.request.id.canonical_repo.as_str())
                    .collect::<Vec<_>>(),
                ["a", "local"]
            );
        }

        let token = begin_validated(&materializer, |demand, root| match demand.namespace() {
            PathObservationNamespace::Materialization(_) => {
                assert_eq!(root, Some(path_a.as_path()));
                validation_a.observations[0].1.clone()
            }
            PathObservationNamespace::Host => {
                assert!(root.is_none());
                PathObservationResult::Lstat(PathOperationResult::Missing)
            }
        });
        let epoch = materializer
            .materialize_with(
                token,
                request_a.clone(),
                RepositoryMaterializationGeneration(2),
                || panic!("clean exact request must reuse offline"),
            )
            .unwrap();
        assert_eq!(epoch, materializer.epoch(token).unwrap());
        let (reused_path, reused_instance) = immutable_result(&materializer, "a");
        assert_eq!(reused_path, path_a);
        assert_eq!(reused_instance, instance_a);
        materializer.discard(token).unwrap();

        let token = begin_validated(&materializer, |demand, root| match demand.namespace() {
            PathObservationNamespace::Materialization(_) => {
                assert_eq!(root, Some(path_a.as_path()));
                validation_a.observations[0].1.clone()
            }
            PathObservationNamespace::Host => {
                assert!(root.is_none());
                PathObservationResult::Lstat(PathOperationResult::Missing)
            }
        });
        let changed_request = materialization_request(
            &workspace,
            "a",
            "changed",
            RepositoryMaterializationKind::Immutable,
        );
        let mut replacement_path = None;
        materializer
            .materialize_with(
                token,
                changed_request.clone(),
                RepositoryMaterializationGeneration(2),
                || {
                    let root = tempfile::tempdir().unwrap();
                    std::fs::write(root.path().join("value"), b"changed").unwrap();
                    replacement_path = Some(root.path().to_path_buf());
                    RepositoryMaterializationAttempt::Immutable {
                        bytes: b"changed".to_vec(),
                        root,
                    }
                },
            )
            .unwrap();
        let changed_local = materialization_request(
            &workspace,
            "local",
            "local",
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/logical/other").unwrap(),
            },
        );
        let mut local_materializations = 0;
        materializer
            .materialize_with(
                token,
                changed_local,
                RepositoryMaterializationGeneration(2),
                || {
                    local_materializations += 1;
                    RepositoryMaterializationAttempt::Local
                },
            )
            .unwrap();
        assert_eq!(local_materializations, 1);
        let replacement_path = replacement_path.unwrap();
        materializer
            .accept(token, std::slice::from_ref(&changed_request), Vec::new())
            .unwrap();
        assert!(
            !path_a.exists(),
            "unselected historical owner must retire without a source lease"
        );
        assert!(replacement_path.exists());
        let state = materializer.state.lock().unwrap();
        assert_eq!(state.accepted_roots.len(), 1);
        assert_eq!(state.accepted.len(), 1);
        assert_eq!(*state.accepted[0].request, *changed_request);
    }

    #[test]
    fn retained_session_dirtiness_is_repo_local_and_discard_preserves_cache() {
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let token = begin_empty(&materializer);
        let request_a = materialization_request(
            &workspace,
            "a",
            "a",
            RepositoryMaterializationKind::Immutable,
        );
        let request_b = materialization_request(
            &workspace,
            "b",
            "b",
            RepositoryMaterializationKind::Immutable,
        );
        for request in [&request_a, &request_b] {
            materializer
                .materialize_with(
                    token,
                    request.clone(),
                    RepositoryMaterializationGeneration(1),
                    || {
                        let root = tempfile::tempdir().unwrap();
                        RepositoryMaterializationAttempt::Immutable {
                            bytes: request.id.canonical_repo.as_str().as_bytes().to_vec(),
                            root,
                        }
                    },
                )
                .unwrap();
        }
        let (accepted_path_a, instance_a) = immutable_result(&materializer, "a");
        let (_, instance_b) = immutable_result(&materializer, "b");
        let validation = [(&request_a, instance_a), (&request_b, instance_b)]
            .into_iter()
            .map(|(request, instance)| {
                RepositoryValidation::new(
                    request.clone(),
                    vec![(
                        PathObservationDemand::new(
                            PathObservationNamespace::Materialization(instance),
                            NormalizedAbsolutePath::new("/MODULE.bazel").unwrap(),
                            PathObservationOperation::Lstat,
                        ),
                        PathObservationResult::Lstat(PathOperationResult::Missing),
                    )],
                )
            })
            .collect::<Vec<_>>();
        materializer
            .accept(token, &[request_a.clone(), request_b.clone()], validation)
            .unwrap();

        let cancelled = materializer.begin().unwrap();
        let mut discarded = false;
        let error = materializer
            .validate(cancelled, &mut |_, _| {
                if !discarded {
                    discarded = true;
                    materializer.discard(cancelled).unwrap();
                }
                PathObservationResult::Lstat(PathOperationResult::Missing)
            })
            .unwrap_err();
        assert_eq!(
            error,
            RepositorySessionError::StaleToken {
                active: None,
                supplied: cancelled,
            }
        );
        assert!(discarded);
        assert_eq!(materializer.state.lock().unwrap().accepted.len(), 2);

        let token = begin_validated(&materializer, |demand, _| match demand.namespace() {
            PathObservationNamespace::Materialization(instance) if instance == instance_a => {
                PathObservationResult::Lstat(PathOperationResult::Missing)
            }
            PathObservationNamespace::Materialization(instance) if instance == instance_b => {
                lstat(PathNodeKind::RegularFile, 1, 1, 1, 1, 0o644)
            }
            _ => unreachable!(),
        });
        assert_eq!(
            materializer
                .state
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .entries
                .iter()
                .map(|entry| entry.request.id.canonical_repo.as_str())
                .collect::<Vec<_>>(),
            ["a"]
        );
        materializer
            .materialize_with(
                token,
                request_a.clone(),
                RepositoryMaterializationGeneration(2),
                || panic!("clean repository A must reuse"),
            )
            .unwrap();
        let mut dirty_materializations = 0;
        let mut dirty_path = None;
        materializer
            .materialize_with(
                token,
                request_b.clone(),
                RepositoryMaterializationGeneration(2),
                || {
                    dirty_materializations += 1;
                    let root = tempfile::tempdir().unwrap();
                    dirty_path = Some(root.path().to_path_buf());
                    RepositoryMaterializationAttempt::Immutable {
                        bytes: b"new-b".to_vec(),
                        root,
                    }
                },
            )
            .unwrap();
        assert_eq!(dirty_materializations, 1);
        let dirty_path = dirty_path.take().unwrap();
        let (_, replacement_instance_b) = immutable_result(&materializer, "b");
        let expected = RepositoryMaterializationResultEpoch::new(
            workspace.clone(),
            [
                RepositoryMaterializationEpochEntry {
                    request: request_b.clone(),
                    result: RepositoryMaterializationResult::Success(
                        RepositoryMaterializationSuccess::Immutable {
                            path_policy: slug_bzlmod_v2::RepositoryMaterializationPathPolicy::LegacyUnbounded,
                            source_identity: source_identity(b"new-b"),
                            generation_root: dirty_path.clone(),
                            observation_instance: replacement_instance_b,
                        },
                    ),
                },
                RepositoryMaterializationEpochEntry {
                    request: request_a.clone(),
                    result: RepositoryMaterializationResult::Success(
                        RepositoryMaterializationSuccess::Immutable {
                            path_policy: slug_bzlmod_v2::RepositoryMaterializationPathPolicy::LegacyUnbounded,
                            source_identity: source_identity(b"a"),
                            generation_root: accepted_path_a,
                            observation_instance: instance_a,
                        },
                    ),
                },
            ],
        )
        .unwrap();
        assert_eq!(materializer.epoch(token).unwrap(), expected);

        let local_a = materialization_request(
            &workspace,
            "a",
            "a",
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/different-logical-root").unwrap(),
            },
        );
        assert_eq!(
            materializer
                .materialize_with(
                    token,
                    local_a.clone(),
                    RepositoryMaterializationGeneration(2),
                    || {
                        dirty_materializations += 1;
                        RepositoryMaterializationAttempt::Local
                    },
                )
                .unwrap_err(),
            RepositorySessionError::ConflictingRequest(request_a.id.canonical_repo.clone())
        );
        assert_eq!(dirty_materializations, 1);
        assert!(dirty_path.exists());
        materializer.discard(token).unwrap();
        assert!(!dirty_path.exists());
        assert_eq!(materializer.state.lock().unwrap().accepted.len(), 2);

        let token = begin_validated(&materializer, |_, _| {
            PathObservationResult::Lstat(PathOperationResult::Missing)
        });
        materializer
            .materialize_with(
                token,
                request_a,
                RepositoryMaterializationGeneration(3),
                || panic!("discard must preserve the prior accepted cache"),
            )
            .unwrap();
        materializer.discard(token).unwrap();
    }

    #[test]
    fn retained_session_errors_and_full_request_misses_are_cumulative() {
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let token = begin_empty(&materializer);
        let seed = materialization_request(
            &workspace,
            "seed",
            "seed",
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/logical/seed").unwrap(),
            },
        );
        materializer
            .materialize_with(
                token,
                seed.clone(),
                RepositoryMaterializationGeneration(1),
                || RepositoryMaterializationAttempt::Local,
            )
            .unwrap();
        materializer
            .accept(token, std::slice::from_ref(&seed), Vec::new())
            .unwrap();

        let token = begin_empty(&materializer);
        let request_a = materialization_request(
            &workspace,
            "a",
            "a",
            RepositoryMaterializationKind::Immutable,
        );
        let request_b = materialization_request(
            &workspace,
            "b",
            "b",
            RepositoryMaterializationKind::Immutable,
        );
        materializer
            .materialize_with(
                token,
                request_b.clone(),
                RepositoryMaterializationGeneration(1),
                || RepositoryMaterializationAttempt::TransportError("offline".into()),
            )
            .unwrap();
        materializer
            .materialize_with(
                token,
                request_a.clone(),
                RepositoryMaterializationGeneration(1),
                || RepositoryMaterializationAttempt::SpecError("bad spec".into()),
            )
            .unwrap();
        {
            let state = materializer.state.lock().unwrap();
            assert_eq!(
                state
                    .active
                    .as_ref()
                    .unwrap()
                    .entries
                    .iter()
                    .map(|entry| entry.request.id.canonical_repo.as_str())
                    .collect::<Vec<_>>(),
                ["a", "b", "seed"]
            );
        }
        materializer
            .materialize_with(
                token,
                request_b.clone(),
                RepositoryMaterializationGeneration(2),
                || RepositoryMaterializationAttempt::MaterializationError("bad tar".into()),
            )
            .unwrap();
        let expected = RepositoryMaterializationResultEpoch::new(
            workspace.clone(),
            [
                RepositoryMaterializationEpochEntry {
                    request: seed.clone(),
                    result: RepositoryMaterializationResult::Success(
                        RepositoryMaterializationSuccess::Local,
                    ),
                },
                RepositoryMaterializationEpochEntry {
                    request: request_b.clone(),
                    result: RepositoryMaterializationResult::TransportError {
                        generation: RepositoryMaterializationGeneration(1),
                        message: "offline".into(),
                    },
                },
                RepositoryMaterializationEpochEntry {
                    request: request_a.clone(),
                    result: RepositoryMaterializationResult::SpecError("bad spec".into()),
                },
            ],
        )
        .unwrap();
        assert_eq!(materializer.epoch(token).unwrap(), expected);
        assert_eq!(
            materializer
                .accept(token, &[request_a.clone(), request_b.clone()], Vec::new(),)
                .unwrap_err(),
            RepositorySessionError::NonSuccessSelection(request_a.id.canonical_repo.clone())
        );
        {
            let state = materializer.state.lock().unwrap();
            assert_eq!(state.accepted.len(), 1);
            assert_eq!(*state.accepted[0].request, *seed);
            assert!(state.active.is_some());
        }
        materializer.discard(token).unwrap();

        let token = begin_empty(&materializer);
        let local_a = materialization_request(
            &workspace,
            "a",
            "a",
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/logical/a").unwrap(),
            },
        );
        let mut calls = 0;
        materializer
            .materialize_with(
                token,
                local_a.clone(),
                RepositoryMaterializationGeneration(3),
                || {
                    calls += 1;
                    RepositoryMaterializationAttempt::Local
                },
            )
            .unwrap();
        assert_eq!(calls, 1);
        let conflicting = materialization_request(
            &workspace,
            "a",
            "a",
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/logical/other").unwrap(),
            },
        );
        assert_eq!(
            materializer
                .materialize_with(
                    token,
                    conflicting.clone(),
                    RepositoryMaterializationGeneration(3),
                    || {
                        calls += 1;
                        RepositoryMaterializationAttempt::Local
                    },
                )
                .unwrap_err(),
            RepositorySessionError::ConflictingRequest(local_a.id.canonical_repo.clone())
        );
        assert_eq!(calls, 1);
        assert_eq!(
            materializer
                .accept(token, std::slice::from_ref(&conflicting), Vec::new())
                .unwrap_err(),
            RepositorySessionError::ConflictingRequest(local_a.id.canonical_repo.clone())
        );
        assert_eq!(
            materializer
                .accept(
                    token,
                    std::slice::from_ref(&local_a),
                    vec![RepositoryValidation::new(
                        conflicting,
                        Vec::<(PathObservationDemand, PathObservationResult)>::new(),
                    )],
                )
                .unwrap_err(),
            RepositorySessionError::ConflictingRequest(local_a.id.canonical_repo.clone())
        );
        assert_eq!(materializer.state.lock().unwrap().accepted.len(), 1);
        let wrong_workspace = materialization_request(
            &NormalizedAbsolutePath::new("/other-workspace").unwrap(),
            "a",
            "a",
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new("/logical/a").unwrap(),
            },
        );
        assert_eq!(
            materializer
                .materialize_with(
                    token,
                    wrong_workspace,
                    RepositoryMaterializationGeneration(3),
                    || panic!("wrong workspace must fail before materialization")
                )
                .unwrap_err(),
            RepositorySessionError::WrongWorkspace
        );
        materializer.discard(token).unwrap();
    }

    fn epoch_result(
        epoch: &PathObservationEpoch,
        demand: &PathObservationDemand,
    ) -> PathObservationResult {
        epoch.get(demand).unwrap().as_ref().clone()
    }

    #[test]
    fn retained_native_bridge_authority_lifecycle_and_structural_errors_are_exact() {
        let workspace = NormalizedAbsolutePath::new("/workspace").unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let token = begin_empty(&materializer);
        let request = materialization_request(
            &workspace,
            "repo",
            "native",
            RepositoryMaterializationKind::Immutable,
        );
        materializer
            .materialize_with(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(1),
                || {
                    let root = tempfile::tempdir().unwrap();
                    std::fs::write(root.path().join("file"), b"one").unwrap();
                    RepositoryMaterializationAttempt::Immutable {
                        bytes: b"identity".to_vec(),
                        root,
                    }
                },
            )
            .unwrap();
        let (root, instance) = immutable_result(&materializer, "repo");
        let file = NormalizedAbsolutePath::new(root.join("file")).unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(outside.path(), b"outside").unwrap();
        let outside_path = NormalizedAbsolutePath::new(outside.path().to_path_buf()).unwrap();
        let lstat_demand = PathObservationDemand::new(
            PathObservationNamespace::Materialization(instance),
            file.clone(),
            PathObservationOperation::Lstat,
        );
        let bytes_demand = PathObservationDemand::new(
            PathObservationNamespace::Materialization(instance),
            file,
            PathObservationOperation::FileBytes,
        );
        let escaped_demand = PathObservationDemand::new(
            PathObservationNamespace::Materialization(instance),
            outside_path.clone(),
            PathObservationOperation::FileBytes,
        );
        let host_demand = PathObservationDemand::new(
            PathObservationNamespace::Host,
            outside_path,
            PathObservationOperation::FileBytes,
        );
        let observed = materializer
            .observe_native(
                token,
                [
                    bytes_demand.clone(),
                    escaped_demand.clone(),
                    host_demand.clone(),
                    lstat_demand.clone(),
                ],
            )
            .unwrap();
        assert_eq!(
            epoch_result(&observed, &escaped_demand),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                &b"outside"[..]
            )))
        );
        assert_eq!(
            epoch_result(&observed, &host_demand),
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(
                &b"outside"[..]
            )))
        );

        for error in [
            materializer
                .observe_native(token, [bytes_demand.clone(), bytes_demand.clone()])
                .unwrap_err(),
            materializer
                .observe_native(
                    token,
                    [PathObservationDemand::new(
                        PathObservationNamespace::Materialization(PathObservationInstanceId::new(
                            0,
                        )),
                        lstat_demand.path().clone(),
                        PathObservationOperation::Lstat,
                    )],
                )
                .unwrap_err(),
            materializer
                .observe_native(
                    token,
                    [PathObservationDemand::new(
                        PathObservationNamespace::Materialization(PathObservationInstanceId::new(
                            999,
                        )),
                        lstat_demand.path().clone(),
                        PathObservationOperation::Lstat,
                    )],
                )
                .unwrap_err(),
        ] {
            assert!(matches!(
                error,
                RepositorySessionError::NativeObservation(_)
            ));
            assert!(root.exists());
            assert_eq!(
                materializer
                    .state
                    .lock()
                    .unwrap()
                    .active
                    .as_ref()
                    .unwrap()
                    .provisional_roots
                    .len(),
                1
            );
        }

        let validation = RepositoryValidation::new(
            request.clone(),
            vec![
                (lstat_demand.clone(), epoch_result(&observed, &lstat_demand)),
                (bytes_demand.clone(), epoch_result(&observed, &bytes_demand)),
            ],
        );
        materializer
            .accept(
                token,
                std::slice::from_ref(&request),
                vec![validation.clone()],
            )
            .unwrap();
        assert!(root.exists());

        let token = materializer.begin().unwrap();
        materializer.validate_native(token).unwrap();
        materializer
            .materialize_with(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(2),
                || panic!("unchanged native validation must reuse"),
            )
            .unwrap();
        assert_eq!(immutable_result(&materializer, "repo").0, root);
        materializer.discard(token).unwrap();

        std::fs::write(root.join("file"), b"two").unwrap();
        let token = materializer.begin().unwrap();
        materializer.validate_native(token).unwrap();
        assert!(
            materializer
                .state
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .entries
                .is_empty()
        );
        materializer.discard(token).unwrap();

        std::fs::remove_file(root.join("file")).unwrap();
        let token = materializer.begin().unwrap();
        materializer.validate_native(token).unwrap();
        assert!(
            materializer
                .state
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .entries
                .is_empty()
        );
        materializer.discard(token).unwrap();

        std::fs::write(root.join("file"), b"one").unwrap();
        let token = materializer.begin().unwrap();
        materializer.validate_native(token).unwrap();
        materializer
            .materialize_with(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(3),
                || panic!("exact byte restoration must reuse"),
            )
            .unwrap();
        let duplicate_validation = RepositoryValidation::new(
            request.clone(),
            vec![
                validation.observations()[0].clone(),
                validation.observations()[0].clone(),
            ],
        );
        assert!(matches!(
            materializer.accept(
                token,
                std::slice::from_ref(&request),
                vec![duplicate_validation],
            ),
            Err(RepositorySessionError::InvalidValidation(repo)) if repo == request.id.canonical_repo
        ));
        assert_eq!(materializer.state.lock().unwrap().accepted.len(), 1);
        assert!(root.exists());
        materializer.discard(token).unwrap();

        let token = materializer.begin().unwrap();
        materializer.validate_native(token).unwrap();
        materializer
            .materialize_with(
                token,
                request,
                RepositoryMaterializationGeneration(4),
                || panic!("rejected validation must leave accepted reuse intact"),
            )
            .unwrap();
        materializer.discard(token).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn retained_native_local_validation_is_host_only_and_tracks_symlink_target() {
        use std::os::unix::fs::symlink;

        let workspace_root = tempfile::tempdir().unwrap();
        let workspace = NormalizedAbsolutePath::new(workspace_root.path().to_path_buf()).unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let logical = workspace_root.path().join("logical");
        symlink("a", &logical).unwrap();
        let request = materialization_request(
            &workspace,
            "local",
            "local-native",
            RepositoryMaterializationKind::Local {
                logical_root: NormalizedAbsolutePath::new(logical.clone()).unwrap(),
            },
        );
        let token = begin_empty(&materializer);
        materializer
            .materialize_with(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(1),
                || RepositoryMaterializationAttempt::Local,
            )
            .unwrap();
        let demand = PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new(logical.clone()).unwrap(),
            PathObservationOperation::ReadLink,
        );
        let observed = materializer
            .observe_native(token, [demand.clone()])
            .unwrap();
        materializer
            .accept(
                token,
                std::slice::from_ref(&request),
                vec![RepositoryValidation::new(
                    request.clone(),
                    vec![(demand.clone(), epoch_result(&observed, &demand))],
                )],
            )
            .unwrap();

        let token = materializer.begin().unwrap();
        materializer.validate_native(token).unwrap();
        materializer
            .materialize_with(
                token,
                request.clone(),
                RepositoryMaterializationGeneration(2),
                || panic!("unchanged logical Local target must reuse"),
            )
            .unwrap();
        materializer.discard(token).unwrap();

        std::fs::remove_file(&logical).unwrap();
        symlink("b", &logical).unwrap();
        let token = materializer.begin().unwrap();
        materializer.validate_native(token).unwrap();
        assert!(
            materializer
                .state
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .entries
                .is_empty()
        );
        materializer.discard(token).unwrap();
    }

    fn lstat(
        kind: PathNodeKind,
        size: i64,
        mtime: i64,
        ctime: i64,
        node: i64,
        permissions: i32,
    ) -> PathObservationResult {
        PathObservationResult::Lstat(PathOperationResult::Present(PathLstat::new(
            kind,
            size,
            mtime,
            ctime,
            node,
            permissions,
        )))
    }

    fn validation_demand(operation: PathObservationOperation) -> PathObservationDemand {
        PathObservationDemand::new(
            PathObservationNamespace::Host,
            NormalizedAbsolutePath::new("/observed").unwrap(),
            operation,
        )
    }

    #[test]
    fn retained_validation_preserves_legacy_lstat_fallback_and_exact_traversal_identity() {
        use slug_workspace_v2::DirectoryTraversalWitness;

        let demand = validation_demand(PathObservationOperation::DirectoryTraversal);
        let raw = |mtime| {
            PathObservationResult::DirectoryTraversal(PathOperationResult::Present(
                DirectoryTraversalObservation::ExactLstat(PathLstat::new(
                    PathNodeKind::Directory,
                    12,
                    mtime,
                    mtime,
                    2,
                    0o700,
                )),
            ))
        };
        let witness = |inode| {
            PathObservationResult::DirectoryTraversal(PathOperationResult::Present(
                DirectoryTraversalObservation::Directory(DirectoryTraversalWitness::new(
                    1, inode, 0o40700, 1000, 1000, 3, true,
                )),
            ))
        };
        let dirty = |previous, fresh| {
            let previous = [(demand.clone(), previous)];
            let fresh = PathObservationEpoch::new([(demand.clone(), fresh)]).unwrap();
            validation_epoch_is_dirty(&previous, &fresh)
        };
        assert_ne!(raw(1), raw(2));
        assert!(!dirty(raw(1), raw(2)));
        assert!(dirty(raw(1), witness(2)));
        assert!(dirty(witness(2), raw(1)));
        assert!(!dirty(witness(2), witness(2)));
        assert!(dirty(witness(2), witness(3)));
    }

    #[test]
    fn retained_session_validation_dirtiness_matrix_is_exact() {
        use slug_workspace_v2::PathDirectoryEntries;
        use slug_workspace_v2::PathDirectoryEntry;
        use slug_workspace_v2::PathDirectoryEntryKind;
        use slug_workspace_v2::PathDirectoryName;
        use slug_workspace_v2::PathIoErrorKind;
        use slug_workspace_v2::PathObservationError;

        let lstat_demand = validation_demand(PathObservationOperation::Lstat);
        let missing = vec![(
            lstat_demand.clone(),
            PathObservationResult::Lstat(PathOperationResult::Missing),
        )];
        assert!(!validation_is_dirty(&missing, &[], |_, _| missing[0]
            .1
            .clone()));
        assert!(validation_is_dirty(&missing, &[], |_, _| {
            lstat(PathNodeKind::RegularFile, 1, 1, 1, 1, 0o644)
        }));
        let io_error =
            PathObservationResult::Lstat(PathOperationResult::Error(PathObservationError::Io {
                kind: PathIoErrorKind::PermissionDenied,
                raw_os_error: Some(13),
            }));
        assert!(validation_is_dirty(
            &[(lstat_demand.clone(), io_error.clone())],
            &[],
            |_, _| io_error.clone()
        ));

        let regular = lstat(PathNodeKind::RegularFile, 4, 10, 20, 30, 0o644);
        let file_demand = validation_demand(PathObservationOperation::FileBytes);
        let bytes =
            PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(&b"same"[..])));
        let with_bytes = vec![
            (lstat_demand.clone(), regular.clone()),
            (file_demand, bytes.clone()),
        ];
        assert!(!validation_is_dirty(&with_bytes, &[], |demand, _| {
            match demand.operation() {
                PathObservationOperation::Lstat => {
                    lstat(PathNodeKind::RegularFile, 4, 999, 999, 999, 0)
                }
                PathObservationOperation::FileBytes => bytes.clone(),
                _ => unreachable!(),
            }
        }));
        assert!(validation_is_dirty(&with_bytes, &[], |demand, _| {
            match demand.operation() {
                PathObservationOperation::Lstat => {
                    lstat(PathNodeKind::RegularFile, 5, 10, 20, 30, 0o644)
                }
                PathObservationOperation::FileBytes => bytes.clone(),
                _ => unreachable!(),
            }
        }));
        let special_with_bytes = vec![
            (
                lstat_demand.clone(),
                lstat(PathNodeKind::SpecialFile, 4, 10, 20, 30, 0o644),
            ),
            (
                validation_demand(PathObservationOperation::FileBytes),
                bytes.clone(),
            ),
        ];
        assert!(!validation_is_dirty(
            &special_with_bytes,
            &[],
            |demand, _| match demand.operation() {
                PathObservationOperation::Lstat => {
                    lstat(PathNodeKind::SpecialFile, 4, 999, 999, 999, 0)
                }
                PathObservationOperation::FileBytes => bytes.clone(),
                _ => unreachable!(),
            }
        ));
        assert!(validation_is_dirty(
            &special_with_bytes,
            &[],
            |demand, _| match demand.operation() {
                PathObservationOperation::Lstat => {
                    lstat(PathNodeKind::SpecialFile, 5, 10, 20, 30, 0o644)
                }
                PathObservationOperation::FileBytes => bytes.clone(),
                _ => unreachable!(),
            }
        ));
        assert!(validation_is_dirty(&with_bytes, &[], |demand, _| {
            match demand.operation() {
                PathObservationOperation::Lstat => {
                    lstat(PathNodeKind::Directory, 4, 10, 20, 30, 0o644)
                }
                PathObservationOperation::FileBytes => bytes.clone(),
                _ => unreachable!(),
            }
        }));
        assert!(validation_is_dirty(&with_bytes, &[], |demand, _| {
            match demand.operation() {
                PathObservationOperation::Lstat => regular.clone(),
                PathObservationOperation::FileBytes => PathObservationResult::FileBytes(
                    PathOperationResult::Present(Arc::from(&b"changed"[..])),
                ),
                _ => unreachable!(),
            }
        }));

        let only_lstat = vec![(lstat_demand.clone(), regular.clone())];
        for changed in [
            lstat(PathNodeKind::RegularFile, 5, 10, 20, 30, 0o644),
            lstat(PathNodeKind::RegularFile, 4, 11, 20, 30, 0o644),
            lstat(PathNodeKind::RegularFile, 4, 10, 20, 31, 0o644),
        ] {
            assert!(validation_is_dirty(&only_lstat, &[], |_, _| changed.clone()));
        }
        for clean in [
            lstat(PathNodeKind::RegularFile, 4, 10, 999, 30, 0o644),
            lstat(PathNodeKind::RegularFile, 4, 10, 20, 30, 0o600),
            lstat(PathNodeKind::Directory, 999, 999, 999, 999, 0),
            lstat(PathNodeKind::Symlink, 999, 999, 999, 999, 0),
        ] {
            let prior = match &clean {
                PathObservationResult::Lstat(PathOperationResult::Present(value))
                    if matches!(
                        value.kind(),
                        PathNodeKind::Directory | PathNodeKind::Symlink
                    ) =>
                {
                    vec![(lstat_demand.clone(), lstat(value.kind(), 1, 1, 1, 1, 0o644))]
                }
                _ => only_lstat.clone(),
            };
            assert!(!validation_is_dirty(&prior, &[], |_, _| clean.clone()));
        }
        let special = vec![(
            lstat_demand.clone(),
            lstat(PathNodeKind::SpecialFile, 4, 10, 20, 30, 0o644),
        )];
        assert!(validation_is_dirty(&special, &[], |_, _| {
            lstat(PathNodeKind::SpecialFile, 5, 10, 20, 30, 0o644)
        }));

        let readlink_demand = validation_demand(PathObservationOperation::ReadLink);
        let target = PathObservationResult::ReadLink(PathOperationResult::Present(Arc::new(
            PathBuf::from("../target"),
        )));
        assert!(!validation_is_dirty(
            &[(readlink_demand.clone(), target.clone())],
            &[],
            |_, _| target.clone()
        ));
        assert!(validation_is_dirty(
            &[(readlink_demand, target)],
            &[],
            |_, _| PathObservationResult::ReadLink(PathOperationResult::Present(Arc::new(
                PathBuf::from("../other"),
            )))
        ));

        let entries_demand = validation_demand(PathObservationOperation::DirectoryEntries);
        let entry =
            |name, kind| PathDirectoryEntry::new(PathDirectoryName::new(name).unwrap(), kind);
        let entries = PathDirectoryEntries::new([
            entry("a", PathDirectoryEntryKind::File),
            entry("b", PathDirectoryEntryKind::Directory),
        ]);
        let entries_result =
            PathObservationResult::DirectoryEntries(PathOperationResult::Present(entries.clone()));
        assert!(!validation_is_dirty(
            &[(entries_demand.clone(), entries_result.clone())],
            &[],
            |_, _| PathObservationResult::DirectoryEntries(PathOperationResult::Present(
                PathDirectoryEntries::new([
                    entry("b", PathDirectoryEntryKind::Directory),
                    entry("a", PathDirectoryEntryKind::File),
                ])
            ))
        ));
        assert!(validation_is_dirty(
            &[(entries_demand.clone(), entries_result.clone())],
            &[],
            |_, _| PathObservationResult::DirectoryEntries(PathOperationResult::Present(
                PathDirectoryEntries::new([
                    entry("a", PathDirectoryEntryKind::Directory),
                    entry("b", PathDirectoryEntryKind::Directory),
                ])
            ))
        ));

        let long_path_demand = PathObservationDemand::windows_long_path(
            NormalizedAbsolutePath::new("/windows-long-path").unwrap(),
            Arc::from("C:/PROGRA~1".encode_utf16().collect::<Vec<_>>()),
        );
        let long_path = PathObservationResult::WindowsLongPath(Arc::from(
            "C:/Program Files".encode_utf16().collect::<Vec<_>>(),
        ));
        assert!(!validation_is_dirty(
            &[(long_path_demand.clone(), long_path.clone())],
            &[],
            |_, _| long_path.clone()
        ));
        assert!(validation_is_dirty(
            &[(long_path_demand, long_path)],
            &[],
            |_, _| PathObservationResult::WindowsLongPath(Arc::from(
                "C:/Programs".encode_utf16().collect::<Vec<_>>()
            ))
        ));
    }

    #[test]
    fn independent_repository_io_owners_never_reuse_native_instances() {
        let a = LocalRepositoryIo::new();
        let b = LocalRepositoryIo::new();
        let (path_a, id_a) = a.retain(tempfile::tempdir().unwrap()).unwrap();
        let (path_b, id_b) = b.retain(tempfile::tempdir().unwrap()).unwrap();
        assert!(id_a.value() > 0 && id_b.value() > id_a.value());
        drop(a);
        assert!(!path_a.exists());
        assert!(path_b.exists());
        let c = LocalRepositoryIo::new();
        let (_, id_c) = c.retain(tempfile::tempdir().unwrap()).unwrap();
        assert!(id_c.value() > id_b.value());
    }

    #[tokio::test]
    async fn immutable_materializations_retain_prior_equal_generations() {
        let (source, spec) = immutable_archive_fixture();
        let io = LocalRepositoryIo::new();
        let RepositoryIoOutcome::Immutable {
            source_identity: first_identity,
            generation_root: first_root,
            observation_instance: first_instance,
        } = io.materialize(source.path(), &spec).await.unwrap()
        else {
            panic!("archive source must materialize immutably");
        };
        let RepositoryIoOutcome::Immutable {
            source_identity: second_identity,
            generation_root: second_root,
            observation_instance: second_instance,
        } = io.materialize(source.path(), &spec).await.unwrap()
        else {
            panic!("archive source must materialize immutably");
        };

        assert_eq!(first_identity, second_identity);
        assert_ne!(first_instance.value(), 0);
        assert_ne!(second_instance.value(), 0);
        assert_ne!(first_instance, second_instance);
        assert_ne!(first_root, second_root);
        assert_eq!(
            std::fs::read(first_root.join("content/MODULE.bazel")).unwrap(),
            b"module(name = 'archive')"
        );
        assert_eq!(
            std::fs::read(second_root.join("content/MODULE.bazel")).unwrap(),
            b"module(name = 'archive')"
        );
        let retained = io
            .immutable_roots
            .lock()
            .expect("immutable repository root mutex poisoned");
        assert_eq!(retained.roots.len(), 2);
        assert_eq!(retained.roots[0].0, first_instance);
        assert_eq!(retained.roots[0].1.path(), first_root);
        assert_eq!(retained.roots[1].0, second_instance);
        assert_eq!(retained.roots[1].1.path(), second_root);
    }

    #[tokio::test]
    async fn concurrent_immutable_materializations_get_unique_retained_instances() {
        let (source, spec) = immutable_archive_fixture();
        let io = LocalRepositoryIo::new();

        let (first, second) = tokio::join!(
            io.materialize(source.path(), &spec),
            io.materialize(source.path(), &spec)
        );
        let RepositoryIoOutcome::Immutable {
            source_identity: first_identity,
            generation_root: first_root,
            observation_instance: first_instance,
        } = first.unwrap()
        else {
            panic!("archive source must materialize immutably");
        };
        let RepositoryIoOutcome::Immutable {
            source_identity: second_identity,
            generation_root: second_root,
            observation_instance: second_instance,
        } = second.unwrap()
        else {
            panic!("archive source must materialize immutably");
        };

        assert_eq!(first_identity, second_identity);
        assert_ne!(first_instance.value(), 0);
        assert_ne!(second_instance.value(), 0);
        assert_ne!(first_instance, second_instance);
        assert_ne!(first_root, second_root);
        assert_eq!(
            std::fs::read(first_root.join("content/MODULE.bazel")).unwrap(),
            b"module(name = 'archive')"
        );
        assert_eq!(
            std::fs::read(second_root.join("content/MODULE.bazel")).unwrap(),
            b"module(name = 'archive')"
        );
        let retained = io
            .immutable_roots
            .lock()
            .expect("immutable repository root mutex poisoned");
        assert_eq!(retained.roots.len(), 2);
        for (instance, root) in [
            (first_instance, first_root.as_path()),
            (second_instance, second_root.as_path()),
        ] {
            assert!(
                retained
                    .roots
                    .iter()
                    .any(|retained| retained.0 == instance && retained.1.path() == root)
            );
        }
    }

    #[test]
    fn retained_native_git_preserves_external_tar_and_exact_stage_boundaries() {
        let directory = tempfile::tempdir().unwrap();
        let checkout = directory.path().join("checkout");
        assert!(
            Command::new("git")
                .args(["init"])
                .arg(&checkout)
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(checkout.join("MODULE.bazel"), b"module(name = 'git')").unwrap();
        for args in [
            vec!["-C", checkout.to_str().unwrap(), "add", "MODULE.bazel"],
            vec![
                "-C",
                checkout.to_str().unwrap(),
                "-c",
                "user.name=Slug test",
                "-c",
                "user.email=slug@example.com",
                "commit",
                "-m",
                "source",
            ],
        ] {
            assert!(Command::new("git").args(args).status().unwrap().success());
        }
        let commit = String::from_utf8(
            Command::new("git")
                .args(["-C"])
                .arg(&checkout)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned();
        let bare = directory.path().join("source.git");
        assert!(
            Command::new("git")
                .args(["clone", "--bare"])
                .arg(&checkout)
                .arg(&bare)
                .status()
                .unwrap()
                .success()
        );
        let remote = url::Url::from_file_path(&bare).unwrap().to_string();
        let Materialized::Immutable { root, .. } =
            materialize_git(&git_spec(remote.clone(), commit.clone())).unwrap()
        else {
            panic!("git source must materialize immutably");
        };
        assert_eq!(
            std::fs::read(root.path().join("MODULE.bazel")).unwrap(),
            b"module(name = 'git')"
        );

        let workspace = NormalizedAbsolutePath::new(directory.path().to_path_buf()).unwrap();
        let materializer = RepositoryMaterializer::new(workspace.clone());
        let token = begin_empty(&materializer);
        let request = native_request(
            &workspace,
            "git",
            git_spec(remote.clone(), commit.clone()),
            RepositoryMaterializationKind::Immutable,
        );
        materializer
            .materialize_native(token, request, RepositoryMaterializationGeneration(4))
            .unwrap();
        let (native_root, _) = immutable_result(&materializer, "git");
        assert_eq!(
            std::fs::read(native_root.join("MODULE.bazel")).unwrap(),
            b"module(name = 'git')"
        );

        let staged_spec = git_spec(remote.clone(), commit);
        let staged = native_request(
            &workspace,
            "git-stage",
            staged_spec.clone(),
            RepositoryMaterializationKind::Immutable,
        );
        materializer
            .materialize_with(
                token,
                staged,
                RepositoryMaterializationGeneration(5),
                || {
                    materialized_attempt(materialize_git_staged_with(&staged_spec, |_, _| {
                        Err(RepositoryTransportError {
                            message: "scripted external tar failure".into(),
                        })
                    }))
                },
            )
            .unwrap();
        assert!(matches!(
            active_result(&materializer, "git-stage"),
            RepositoryMaterializationResult::MaterializationError {
                generation: RepositoryMaterializationGeneration(5),
                ..
            }
        ));

        let invalid = native_request(
            &workspace,
            "invalid",
            git_spec(remote.clone(), "bad".into()),
            RepositoryMaterializationKind::Immutable,
        );
        materializer
            .materialize_native(token, invalid, RepositoryMaterializationGeneration(4))
            .unwrap();
        assert!(matches!(
            active_result(&materializer, "invalid"),
            RepositoryMaterializationResult::SpecError(_)
        ));

        let unavailable = native_request(
            &workspace,
            "unavailable",
            git_spec(remote, "0".repeat(40)),
            RepositoryMaterializationKind::Immutable,
        );
        materializer
            .materialize_native(token, unavailable, RepositoryMaterializationGeneration(4))
            .unwrap();
        assert!(matches!(
            active_result(&materializer, "unavailable"),
            RepositoryMaterializationResult::TransportError {
                generation: RepositoryMaterializationGeneration(4),
                ..
            }
        ));
        materializer.discard(token).unwrap();
    }

    #[cfg(target_os = "linux")]
    include!("tests/repository_archive_file_session_tests.rs");
}
