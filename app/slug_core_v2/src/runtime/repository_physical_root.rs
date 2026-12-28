//! Inactive, closed Linux physical-root ownership. Trusted native setup selects
//! this exact root and excludes every external writer before factory/seal.
//! Filesystem verification does not prove descendant death or mount provenance.
//! This owner exposes no ambient-path/proc/registry mutation or activation.
//! Trusted setup and process lifecycle stay in closed native child leaves.
#[path = "repository_source_root.rs"]
pub(in crate::runtime) mod source;

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::Mutex;

use slug_bzlmod_v2::PinnedArchiveContentIdentity;
use slug_bzlmod_v2::RepositoryWorkspaceBody;
use slug_bzlmod_v2::RepositoryWorkspaceBodyAllocation;
use slug_bzlmod_v2::RepositoryWorkspaceBodyBuildError;
use slug_bzlmod_v2::RepositoryWorkspaceBodyBuilder;
use slug_bzlmod_v2::RepositoryWorkspaceMode;
use slug_bzlmod_v2::RepositoryWorkspaceOperation;
use slug_bzlmod_v2::RepositoryWorkspaceRealization;
use slug_bzlmod_v2::RepositoryWorkspaceReservation;
use slug_bzlmod_v2::RepositoryWorkspaceState;
use slug_workspace_v2::MaterializationPathAnchor;
use slug_workspace_v2::PathObservationDemand;
use slug_workspace_v2::PathObservationEpoch;
use slug_workspace_v2::PathObservationNamespace;

use super::dice::source_service::SourceServiceError;
use super::dice::source_service::SourceServiceScope;
use super::path_observation::rooted::RootedObservationError;
use super::repository_root_io::RootIo;
use super::repository_root_io::RootIoLimits;

#[path = "repository_workspace_archive.rs"]
mod archive;
pub(in crate::runtime) use archive::ArchiveReplay;
mod archive_digests;
mod archive_emission;
use archive_digests::ArchiveDigestReceipts;
pub(in crate::runtime) use archive_digests::PendingArchiveDigestReceipts;
#[path = "repository_mount_lease.rs"]
mod mount_lease;

use mount_lease::readonly_quota::FrozenArchiveQuota;
#[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) use mount_lease::selected_runtime_volume::OpenChannel;
#[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) use mount_lease::selected_runtime_volume::OpenError;
#[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) use mount_lease::selected_runtime_volume::OpenResult;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) use mount_lease::selected_runtime_volume::SelectedProcessObservation;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) use mount_lease::selected_runtime_volume::SelectedProcessReplay;
#[cfg(all(test, target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) use mount_lease::selected_runtime_volume::SelectedWorkspace;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use mount_lease::selected_runtime_volume::archive_overlay::ArchiveMounts;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use mount_lease::selected_runtime_volume::archive_overlay::SealedArchiveBacking;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[path = "repository_process_owner.rs"]
mod process_owner;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) use process_owner::InstalledProcessPlatform;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub use process_owner::InstalledStageCustody;
#[path = "repository_workspace_progress.rs"]
mod progress;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) use progress::command::RepositoryProcessJobDrain;
pub(in crate::runtime) use progress::command::RepositoryWorkspaceCommand;
pub(in crate::runtime) use progress::command::RepositoryWorkspaceRetirementObserver;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) use progress::command::RetiredWorkspaceStage;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) use progress::command::StagedSourceViews;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
use progress::command::finalize::FrozenProcessBacking;
mod image;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
mod initialize;
mod materialization;
pub(in crate::runtime) use materialization::SealedWorkspaceMaterialization;
mod observation;
pub(in crate::runtime) use observation::ObservationReductionCredit;
pub(in crate::runtime) use observation::PhysicalObservationError;
pub(in crate::runtime) use observation::PhysicalObservationPhase;
pub(in crate::runtime) use observation::RootedObservationReadLoan;
pub(in crate::runtime) use observation::RootedObservationReadPhase;
mod read_view;
use read_view::ReadRootFile;
use read_view::WorkspaceRead;
mod reader;
pub(in crate::runtime) use observation::SealedGeneralObservation;
mod body_coverage;
mod compressed_capture;
pub(in crate::runtime) use body_coverage::*;
mod resources;
mod routed;
mod seal;
pub(in crate::runtime) use seal::ArchiveFileFrame;
mod source_links;
pub(in crate::runtime) use source_links::SourceLinkSet;
pub(in crate::runtime) use source_links::ValidatedAbsoluteLink;
#[path = "repository_workspace_snapshot.rs"]
mod snapshot;
pub(in crate::runtime) use reader::RepositoryRootReader;
pub(in crate::runtime) use resources::*;
#[path = "repository_view_data.rs"]
mod view_data;
use view_data::CoveredWorkspaceRequest;
#[path = "repository_view_comparison.rs"]
mod view_comparison;
pub(in crate::runtime) use view_comparison::ViewComparison;
pub(in crate::runtime) use view_data::NativeReadViewData;
pub(in crate::runtime) use view_data::NativeReadViewDependencies;
pub(in crate::runtime) use view_data::NativeWorkspaceHistoryGuard;

/// Native launch authority retained by the configured runtime and unfinished commands.
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Clone)]
pub(in crate::runtime) enum RepositoryWorkspaceLauncher {
    Installed(InstalledProcessPlatform),
    #[cfg(any(test, feature = "repository-workspace-test-support"))]
    TestFixture,
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) async fn run_selected_process(
    decision: mount_lease::launch::SelectedExecuteDecision,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<RepositoryWorkspaceCommand, PhysicalRootError> {
    match decision {
        mount_lease::launch::SelectedExecuteDecision::Replay(command) => Ok(command),
        mount_lease::launch::SelectedExecuteDecision::Launch(launch, launcher) => {
            process_owner::run(launch, launcher.platform()?, active).await
        }
    }
}

const ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const PROCESS_BYTES: u64 = 64 * 1024 * 1024;
const ARCHIVE_INODES: u64 = 262_144;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
const COMPACT_SOURCE_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SourceArchiveOpening {
    Full,
    Compact,
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl SourceArchiveOpening {
    fn quota(self) -> (u64, u64) {
        (
            match self {
                Self::Full => ARCHIVE_BYTES,
                Self::Compact => COMPACT_SOURCE_ARCHIVE_BYTES,
            },
            ARCHIVE_INODES,
        )
    }

    fn initialize_mode(self) -> crate::runtime::repository_process_wire::RunMode {
        use crate::runtime::repository_process_wire::RunMode;
        match self {
            Self::Full => RunMode::InitializeArchive,
            Self::Compact => RunMode::InitializeCompactSourceArchive,
        }
    }

    fn finalize_mode(self) -> crate::runtime::repository_process_wire::RunMode {
        use crate::runtime::repository_process_wire::RunMode;
        match self {
            Self::Full => RunMode::FinalizeSourceArchive,
            Self::Compact => RunMode::FinalizeCompactSourceArchive,
        }
    }
}
const PROJECTED_ARCHIVE_UPPER_QUOTA: (u64, u64) = (256 * 1024, ARCHIVE_INODES);

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
fn archive_upper_quota((bytes, inodes): (u64, u64)) -> bool {
    inodes == ARCHIVE_INODES && FrozenArchiveQuota::round_bytes(bytes) == bytes
}
// Three temporary descriptors are positively counted in the separate native
// bank. FD-only mount and quota checks use the fixed metadata controls.
const IO_FD_METADATA_SCRATCH: usize = 3 * std::mem::size_of::<File>()
    + 3 * std::mem::size_of::<libc::stat>()
    + std::mem::size_of::<libc::statx>()
    + std::mem::size_of::<libc::statfs>()
    + std::mem::size_of::<libc::statvfs>()
    + 1024;
// Path operations add their path workspaces, and directory/file readers add
// the buffers they hold. Kernel RAM is separate.
const IO_METADATA_SCRATCH: usize = 5 * 4096 + IO_FD_METADATA_SCRATCH;
const IO_DIRECTORY_SCRATCH: usize =
    IO_METADATA_SCRATCH + super::repository_root_io::DIRECTORY_READ_BUFFER_BYTES;
const IO_SCRATCH: usize = IO_DIRECTORY_SCRATCH + super::repository_root_io::FILE_READ_BUFFER_BYTES;

/// Parent I/O used by one synchronous seed after the initializer is reaped.
struct LayerSeedIo<'a> {
    root: &'a File,
    resources: &'a Arc<RepositoryRootResources>,
    scope: &'a Arc<SourceServiceScope>,
    role: resources::SelectedLayerRole,
    _credit: resources::ResourceCredit,
}

impl<'a> LayerSeedIo<'a> {
    fn admit(
        root: &'a File,
        resources: &'a Arc<RepositoryRootResources>,
        scope: &'a Arc<SourceServiceScope>,
        role: resources::SelectedLayerRole,
    ) -> Result<Self, PhysicalRootError> {
        let scratch = if role == resources::SelectedLayerRole::ProjectedArchiveLower {
            // The projected seed verifies an empty directory and writes TAR
            // bytes from the separately admitted parser buffer.
            IO_DIRECTORY_SCRATCH
        } else {
            IO_SCRATCH
        };
        let credit = resources.reserve(scratch, 3, 0).map_err(|error| {
            error.at_workspace_allocation(scope, WorkspaceAllocationPhase::LayerSeedIo)
        })?;
        Ok(Self {
            root,
            resources,
            scope,
            role,
            _credit: credit,
        })
    }

    fn belongs_to(
        &self,
        resources: &Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
    ) -> bool {
        Arc::ptr_eq(self.resources, resources) && Arc::ptr_eq(self.scope, scope)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum NativeResourceBank {
    RetainedBytes,
    NativeDescriptors,
    BackingBytes,
    SelectedScratchSlots,
    WorkspaceRootSlots,
}

/// Fixed diagnostic sites in the trusted native workspace operation. The
/// original resource bank and numbers remain available without a log buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum WorkspaceAllocationPhase {
    SelectedSources,
    SourceLinks,
    RequestBodies,
    IncomingRequest,
    ExpectedRequest,
    RequestComparison,
    SemanticWorking,
    OperationIo,
    OperationWriteDecode,
    OperationDecoderRestore,
    InitialRootBinding,
    InitialRootVerification,
    InitialRootVerificationDecoderRestore,
    LayerSeedIo,
    SnapshotCapture,
    SnapshotCaptureWorking,
    SnapshotCompareDecode,
    SnapshotEncodeWorking,
    SnapshotCaptureRows,
    SnapshotCaptureMetadata,
    SnapshotCaptureEntries,
    SnapshotCaptureBody,
    SnapshotCaptureDecoderRestore,
    CompletionWorking,
    SnapshotRetained,
    CompletionScratch,
    MountPredecessor,
    WorkspacePublication,
    ArchiveDecode,
    ArchiveProjectionDecode,
    FinalizationAdmission,
    FinalizationBoundaryIo,
    FinalizationBacking,
    FinalizationEpochRestore,
    FinalizationDecoderRestore,
    FinalizationHistory,
    FinalizationDependencies,
    FinalizationBodyCoverage,
    FinalizationRootStorage,
    FinalizationVerificationWorking,
    FinalizedViewBinding,
    FinalizedViewDependencies,
    FinalizedViewProjection,
    FinalizedViewSlots,
    ProcessHostMirror(crate::runtime::repository_process_wire::RunMode),
    ProcessMetadataPlan(crate::runtime::repository_process_wire::RunMode),
    ProcessProcMountTable(crate::runtime::repository_process_wire::RunMode),
    ProcessSpawnActions(crate::runtime::repository_process_wire::RunMode),
    ProcessCapture(crate::runtime::repository_process_wire::RunMode),
    ProcessTemporary(crate::runtime::repository_process_wire::RunMode),
}

#[derive(Clone, Copy)]
enum ArchiveSeedFormat {
    Compressed(slug_bzlmod_v2::GeneratedRepositoryArchiveFormat),
    ReplayRaw,
    ReplayPacked,
}

/// Authenticated input carried through initialization and into the seed.
/// A compressed capture may still select a late replay during extraction.
#[derive(Clone, Copy)]
pub(in crate::runtime) struct ArchiveSeedInput {
    format: ArchiveSeedFormat,
    sha256: [u8; 32],
    ordinal: usize,
}

impl std::fmt::Debug for ArchiveSeedInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.format {
            ArchiveSeedFormat::Compressed(format) => write!(f, "compressed_{format:?}")?,
            ArchiveSeedFormat::ReplayRaw => f.write_str("replay_raw")?,
            ArchiveSeedFormat::ReplayPacked => f.write_str("replay_packed")?,
        }
        write!(f, " archive_ordinal={} sha256=", self.ordinal)?;
        for byte in self.sha256 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(in crate::runtime) enum PhysicalRootError {
    Io(io::Error),
    Reservation,
    Mode,
    Backing,
    RootIdentity,
    Snapshot,
    UnsupportedOperation,
    Mutation(super::repository_io::ArchiveMaterializationError),
    Protocol(slug_bzlmod_v2::RepositoryWorkspaceError),
    Resource,
    ResourceLimit {
        bank: NativeResourceBank,
        used: u64,
        requested: u64,
        limit: u64,
    },
    ResourceLimitAt {
        phase: WorkspaceAllocationPhase,
        bank: NativeResourceBank,
        used: u64,
        requested: u64,
        limit: u64,
        archive_input: Option<ArchiveSeedInput>,
    },
    SourceService(SourceServiceError),
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    XzArchiveRetained(XzArchiveRetainedError),
    Inactive,
    Observation(RootedObservationError),
}
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
mod xz_retained_diagnostic;
#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) use xz_retained_diagnostic::XzArchiveRetainedOpening;

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(in crate::runtime) struct XzArchiveRetainedError {
    pub(in crate::runtime) error: SourceServiceError,
    archive_sha256: [u8; 32],
    ordinal: usize,
    compressed_bytes: u64,
    replay: &'static str,
    replay_history: archive::ReplayHistorySnapshot,
    bank_phases: Option<Box<xz_retained_diagnostic::XzArchiveRetainedPhases>>,
}

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
impl std::fmt::Debug for XzArchiveRetainedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "xz_library {:?} sha256=", self.error)?;
        for byte in self.archive_sha256 {
            write!(f, "{byte:02x}")?;
        }
        write!(
            f,
            " archive_ordinal={} compressed_bytes={} replay={}",
            self.ordinal, self.compressed_bytes, self.replay
        )?;
        use archive::ReplayHistorySnapshot;
        match &self.replay_history {
            ReplayHistorySnapshot::Known(history) => write!(f, " history[{history:?}]"),
            ReplayHistorySnapshot::Unseen => f.write_str(" history=unseen"),
            ReplayHistorySnapshot::Saturated => f.write_str(" history=saturated"),
            ReplayHistorySnapshot::Unavailable => f.write_str(" history=unavailable"),
        }?;
        if let (Some(phases), SourceServiceError::RetainedBytes { used, .. }) =
            (&self.bank_phases, self.error)
        {
            phases.write(f, used)?;
        }
        Ok(())
    }
}

impl PhysicalRootError {
    pub(super) fn is_resource(&self) -> bool {
        matches!(
            self,
            Self::Resource
                | Self::ResourceLimit { .. }
                | Self::ResourceLimitAt { .. }
                | Self::Protocol(slug_bzlmod_v2::RepositoryWorkspaceError::RetentionLimit)
        )
    }

    pub(in crate::runtime) fn at_workspace_allocation(
        self,
        scope: &SourceServiceScope,
        phase: WorkspaceAllocationPhase,
    ) -> Self {
        match self {
            Self::ResourceLimit {
                bank,
                used,
                requested,
                limit,
            } if scope.installed_cquery_progress().is_some() => Self::ResourceLimitAt {
                phase,
                bank,
                used,
                requested,
                limit,
                archive_input: None,
            },
            other => other,
        }
    }

    pub(super) fn at_archive_seed_input(mut self, input: ArchiveSeedInput) -> Self {
        use super::repository_process_wire::RunMode;

        if let Self::ResourceLimitAt {
            phase:
                WorkspaceAllocationPhase::ProcessTemporary(RunMode::InitializeSelectedRuntime)
                | WorkspaceAllocationPhase::ArchiveProjectionDecode,
            archive_input: slot @ None,
            ..
        } = &mut self
        {
            *slot = Some(input);
        }
        self
    }

    fn retained_budget_error(error: slug_workspace_v2::ImageDescriptorBudgetRefusal) -> Self {
        use slug_workspace_v2::ImageDescriptorBudgetRefusal;
        match error {
            ImageDescriptorBudgetRefusal::Limit {
                used,
                requested,
                limit,
            } => Self::ResourceLimit {
                bank: NativeResourceBank::RetainedBytes,
                used: used as u64,
                requested: requested as u64,
                limit: limit as u64,
            },
            ImageDescriptorBudgetRefusal::Other(_) => Self::Resource,
        }
    }

    /// Recover an already recorded cause from the operation's checked scope.
    pub(in crate::runtime) fn with_source_cause(self, scope: &SourceServiceScope) -> Self {
        match self {
            error @ (Self::Mutation(_) | Self::Io(_)) => {
                scope.first_error().map_or(error, Self::SourceService)
            }
            error => error,
        }
    }

    pub(super) fn mount(error: mount_lease::MountLeaseError) -> Self {
        match error {
            mount_lease::MountLeaseError::Root(error) => error,
            mount_lease::MountLeaseError::Io(error) => Self::Io(error),
            _ => Self::Backing,
        }
    }
}
impl From<io::Error> for PhysicalRootError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<SourceServiceError> for PhysicalRootError {
    fn from(e: SourceServiceError) -> Self {
        Self::SourceService(e)
    }
}

impl From<super::repository_io::ArchiveMaterializationError> for PhysicalRootError {
    fn from(error: super::repository_io::ArchiveMaterializationError) -> Self {
        Self::Mutation(error)
    }
}

fn add(a: usize, b: usize) -> Result<usize, PhysicalRootError> {
    a.checked_add(b).ok_or(PhysicalRootError::Resource)
}
pub(super) fn arc_bytes<T>() -> Result<usize, PhysicalRootError> {
    let (layout, _) = std::alloc::Layout::new::<[usize; 2]>()
        .extend(std::alloc::Layout::new::<T>())
        .map_err(|_| PhysicalRootError::Resource)?;
    Ok(layout.pad_to_align().size())
}
fn check(scope: &SourceServiceScope, active: &dyn Fn() -> bool) -> Result<(), PhysicalRootError> {
    scope.check()?;
    if !active() {
        return Err(PhysicalRootError::Inactive);
    }
    Ok(())
}
fn quota(mode: RepositoryWorkspaceMode) -> (u64, u64) {
    match mode {
        RepositoryWorkspaceMode::Archive => (ARCHIVE_BYTES, ARCHIVE_INODES),
        RepositoryWorkspaceMode::Process => (PROCESS_BYTES, 8192),
    }
}
fn io_limits(
    mode: RepositoryWorkspaceMode,
    reservation: &RepositoryWorkspaceReservation,
) -> RootIoLimits {
    let process = mode == RepositoryWorkspaceMode::Process;
    RootIoLimits {
        max_path_bytes: 4096usize.saturating_sub(
            reservation
                .display_root()
                .as_path()
                .as_os_str()
                .len()
                .saturating_add(1),
        ),
        max_name_bytes: 255,
        max_depth: if process { 64 } else { 2048 },
        max_entries: if process { 8192 } else { 131_072 },
        max_directory_name_bytes: if process {
            1024 * 1024
        } else {
            4 * 1024 * 1024
        },
        max_file_bytes: if process {
            PROCESS_BYTES
        } else {
            1024 * 1024 * 1024
        },
        max_link_bytes: 4096,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RootIdentity {
    device: u64,
    inode: u64,
    mount: u64,
}

#[derive(Debug)]
enum RepositoryMount {
    Tmpfs,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    ArchiveOverlay(Box<ArchiveMounts>),
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    TransitioningArchiveOverlay {
        _credit: Arc<ResourceCredit>,
    },
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    SealedArchiveOverlay {
        backing: Box<SealedArchiveBacking>,
        credit: Arc<ResourceCredit>,
    },
}

/// Mutable native progress owner. Intentionally no Clone, raw FD or arbitrary
/// IO/mutation callback. Rolling leases/remount authority are not source data.
#[derive(Debug)]
pub(in crate::runtime) struct RepositoryPhysicalRootBuilder {
    file: File,
    mount: RepositoryMount,
    reservation: Arc<RepositoryWorkspaceReservation>,
    identity: RootIdentity,
    mode: RepositoryWorkspaceMode,
    resources: Arc<RepositoryRootResources>,
    backing: Arc<RepositoryRootBacking>,
    origin_scope: Arc<SourceServiceScope>,
    frozen_archive_quota: Option<FrozenArchiveQuota>,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    frozen_process: Option<FrozenProcessBacking>,
    credit: resources::ResourceCredit,
    // A bootstrap result may remain queued after the awaiting future cancels.
    // Mutable authority and its credits retire before this counted guard.
    retirement: Option<progress::command::RepositoryWorkspaceRetirementGuard>,
}

/// Sealed same-root owner. Arc cloning creates no descriptor. Field order closes
/// actual handles/drops final bodies before releasing their lifetime credits.
#[derive(Debug)]
pub(in crate::runtime) struct RepositoryPhysicalRoot {
    read_file: ReadRootFile,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    archive_overlay: Option<Box<SealedArchiveBacking>>,
    state: Arc<RepositoryWorkspaceState>,
    reservation: Arc<RepositoryWorkspaceReservation>,
    identity: RootIdentity,
    mode: RepositoryWorkspaceMode,
    anchor: MaterializationPathAnchor,
    resources: Arc<RepositoryRootResources>,
    backing: Arc<RepositoryRootBacking>,
    origin_scope: Arc<SourceServiceScope>,
    frozen_archive_quota: Option<FrozenArchiveQuota>,
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    frozen_process: Option<FrozenProcessBacking>,
    pinned_archive_content_identity: Option<PinnedArchiveContentIdentity>,
    // Drop the last final-state Arc before releasing its body and Source guards.
    _final_state_storage: Option<seal::FinalizedStateStorage>,
    source_dependencies: Arc<NativeReadViewDependencies>,
    archive_emission_origins: Option<archive_emission::ArchiveEmissionOrigins>,
    // Only final-state allocations; complete historical bodies have a separate
    // native request guard. State payloads retire before these shared leases.
    _body_coverage: Option<NativeBodySet>,
    archive_digests: Mutex<ArchiveDigestReceipts>,
    credit: resources::ResourceCredit,
}

impl RepositoryPhysicalRootBuilder {
    fn writable_backing_identity(&self) -> Result<RootIdentity, PhysicalRootError> {
        self.writable_view_identity(&self.file)
    }

    fn writable_view_identity(&self, file: &File) -> Result<RootIdentity, PhysicalRootError> {
        match &self.mount {
            RepositoryMount::Tmpfs => backing_identity(file, self.mode),
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            RepositoryMount::ArchiveOverlay(pair)
                if archive_upper_quota(pair.upper_quota())
                    == (self.mode == RepositoryWorkspaceMode::Archive) =>
            {
                pair.writable_identity(file)
            }
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            RepositoryMount::ArchiveOverlay(_)
            | RepositoryMount::TransitioningArchiveOverlay { .. }
            | RepositoryMount::SealedArchiveOverlay { .. } => Err(PhysicalRootError::Mode),
        }
    }

    pub(super) fn check_writable_backing(&self) -> Result<(), PhysicalRootError> {
        if self.writable_backing_identity()? != self.identity {
            return Err(PhysicalRootError::RootIdentity);
        }
        Ok(())
    }

    fn check_archive_write_capacity(
        &self,
        _operation: &RepositoryWorkspaceOperation,
    ) -> Result<(), PhysicalRootError> {
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if self.archive_growth_for(_operation)?.is_some() {
            return Err(PhysicalRootError::Mode);
        }
        Ok(())
    }

    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    fn archive_growth_for(
        &self,
        operation: &RepositoryWorkspaceOperation,
    ) -> Result<Option<mount_lease::quota::ArchiveUpperGrowth>, PhysicalRootError> {
        match &self.mount {
            RepositoryMount::ArchiveOverlay(pair)
                if self.mode == RepositoryWorkspaceMode::Archive =>
            {
                pair.growth_for(operation)
            }
            _ => Ok(None),
        }
    }

    fn native_quota(&self) -> (u64, u64) {
        self.frozen_archive_quota
            .map_or_else(|| quota(self.mode), |class| class.quota())
    }
    fn sealable_backing(&self) -> Result<(RootIdentity, u64), PhysicalRootError> {
        match &self.mount {
            RepositoryMount::Tmpfs => {
                backing_identity_and_flags_for_quota(&self.file, self.native_quota())
            }
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            RepositoryMount::SealedArchiveOverlay { backing, .. } => {
                backing.checked_view(&self.file)
            }
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            RepositoryMount::ArchiveOverlay(_)
            | RepositoryMount::TransitioningArchiveOverlay { .. } => Err(PhysicalRootError::Mode),
        }
    }
    pub(super) fn check_origin(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        check_origin(&self.origin_scope, scope, active)
    }
    pub(in crate::runtime) fn bind_source_claim(
        &mut self,
        claim: Arc<super::repository_io::reservations::SourceRootClaim>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        self.check_origin(scope, active)?;
        self.backing.bind_claim(&self.reservation, claim)
    }
    /// Native factory precondition: trusted setup has selected this full
    /// reservation's actual backing and stopped/closed all external writers.
    /// Process-mode handoff represents already admitted native progress; this
    /// API performs no Archive→Process transition and proves no launch history.
    pub fn from_quiescent_tmpfs(
        input: File,
        reservation: Arc<RepositoryWorkspaceReservation>,
        mode: RepositoryWorkspaceMode,
        resources: Arc<RepositoryRootResources>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        check(scope, active)?;
        check_bank(scope, &resources)?;
        let backing = RepositoryRootBacking::new(&resources, mode)?;
        Self::from_quiescent_tmpfs_with_backing(
            input,
            reservation,
            mode,
            resources,
            backing,
            scope,
            active,
        )
    }

    /// The trusted producer already prepaid this exact backing before creating
    /// it. Incoming file ownership is armed before any further refusal.
    fn from_quiescent_tmpfs_with_backing(
        input: File,
        reservation: Arc<RepositoryWorkspaceReservation>,
        mode: RepositoryWorkspaceMode,
        resources: Arc<RepositoryRootResources>,
        backing: Arc<RepositoryRootBacking>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        Self::from_writable_mount(
            input,
            reservation,
            mode,
            resources,
            backing,
            RepositoryMount::Tmpfs,
            scope,
            active,
        )
    }

    fn from_writable_mount(
        input: File,
        reservation: Arc<RepositoryWorkspaceReservation>,
        mode: RepositoryWorkspaceMode,
        resources: Arc<RepositoryRootResources>,
        backing: Arc<RepositoryRootBacking>,
        mount: RepositoryMount,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Self, PhysicalRootError> {
        struct Incoming {
            file: File,
            mount: RepositoryMount,
            backing: Arc<RepositoryRootBacking>,
        }
        let incoming = Incoming {
            file: input,
            mount,
            backing,
        };
        check(scope, active)?;
        check_bank(scope, &resources)?;
        if scope.workspace() != reservation.workspace() {
            return Err(PhysicalRootError::SourceService(
                SourceServiceError::ForeignScope,
            ));
        }
        incoming.backing.matches(&resources, mode)?;
        if reservation.instance().value() == 0 || reservation.lease() == 0 {
            return Err(PhysicalRootError::Reservation);
        }
        let retained = add(
            arc_bytes::<RepositoryPhysicalRoot>()?,
            add(
                std::mem::size_of::<Self>(),
                reservation
                    .retained_storage_bytes()
                    .map_err(|_| PhysicalRootError::Resource)?,
            )?,
        )?;
        let fd = usize::from(matches!(incoming.mount, RepositoryMount::Tmpfs));
        let credit = resources.reserve(retained, fd, 0)?;
        // Arm handle-before-credit destruction immediately after admission, so
        // every later refusal closes the root before returning its FD credit.
        let mut owner = Self {
            file: incoming.file,
            mount: incoming.mount,
            reservation,
            identity: RootIdentity {
                device: 0,
                inode: 0,
                mount: 0,
            },
            mode,
            resources,
            backing: incoming.backing,
            origin_scope: scope.clone(),
            frozen_archive_quota: None,
            #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
            frozen_process: None,
            credit,
            retirement: None,
        };
        let _scratch = owner
            .resources
            .reserve(IO_METADATA_SCRATCH, 0, 0)
            .map_err(|error| {
                error.at_workspace_allocation(scope, WorkspaceAllocationPhase::InitialRootBinding)
            })?;
        owner.identity = owner.writable_backing_identity()?;
        owner.backing.bind(owner.identity, &owner.reservation)?;
        check(scope, active)?;
        Ok(owner)
    }
    pub fn seal(
        self,
        realization: &RepositoryWorkspaceRealization,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Arc<RepositoryPhysicalRoot>, PhysicalRootError> {
        let dependencies = NativeReadViewDependencies::empty(&self.resources, 0)?;
        seal::seal(
            self,
            realization,
            dependencies,
            None,
            None,
            scope,
            active,
            None,
        )
    }
    fn seal_with_dependencies(
        self,
        realization: &RepositoryWorkspaceRealization,
        dependencies: Arc<NativeReadViewDependencies>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<Arc<RepositoryPhysicalRoot>, PhysicalRootError> {
        seal::seal(
            self,
            realization,
            dependencies,
            None,
            None,
            scope,
            active,
            None,
        )
    }
    fn seal_with_body_coverage(
        self,
        realization: &RepositoryWorkspaceRealization,
        dependencies: Arc<NativeReadViewDependencies>,
        bodies: NativeBodySet,
        final_state_storage: Option<seal::FinalizedStateStorage>,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        workspace: Option<&mut view_comparison::CommandComparisonWorkspace>,
    ) -> Result<Arc<RepositoryPhysicalRoot>, PhysicalRootError> {
        seal::seal(
            self,
            realization,
            dependencies,
            Some(bodies),
            final_state_storage,
            scope,
            active,
            workspace,
        )
    }
}
impl RepositoryPhysicalRoot {
    fn native_quota(&self) -> (u64, u64) {
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if let Some(archive) = &self.archive_overlay {
            return archive.upper_quota();
        }
        self.frozen_archive_quota
            .map_or_else(|| quota(self.mode), |class| class.quota())
    }
    pub(in crate::runtime::repository_physical_root) fn frozen_archive_quota(
        &self,
    ) -> Option<FrozenArchiveQuota> {
        self.frozen_archive_quota
    }
    pub(in crate::runtime) fn check_origin(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<(), PhysicalRootError> {
        check_origin(&self.origin_scope, scope, active)
    }
    pub(in crate::runtime) fn source_claim(
        &self,
    ) -> Option<Arc<super::repository_io::reservations::SourceRootClaim>> {
        self.backing.source_claim()
    }
    pub fn reservation(&self) -> &Arc<RepositoryWorkspaceReservation> {
        &self.reservation
    }
    pub fn state(&self) -> &Arc<RepositoryWorkspaceState> {
        &self.state
    }
    pub fn anchor(&self) -> &MaterializationPathAnchor {
        &self.anchor
    }
    pub(in crate::runtime) fn can_stage_sealed_workspace(&self) -> bool {
        self.mode == RepositoryWorkspaceMode::Process || self.frozen_archive_quota.is_some()
    }

    pub(in crate::runtime) fn check_staged_workspace(&self) -> Result<(), PhysicalRootError> {
        self.check_staged_state()?;
        let flags = self.validated_backing_flags()?;
        mount_lease::readonly::validate_flags(flags).map_err(PhysicalRootError::mount)?;
        Ok(())
    }

    fn check_staged_state(&self) -> Result<(), PhysicalRootError> {
        if !self.can_stage_sealed_workspace() || !self.source_dependencies.covers_state(&self.state)
        {
            return Err(PhysicalRootError::Reservation);
        }
        Ok(())
    }

    pub(in crate::runtime) fn check_observation_scope(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        stage: Option<super::repository_io::physical_roots::StagedWorkspaceRead<'_>>,
    ) -> Result<(), PhysicalRootError> {
        self.check_observation_authority(scope, active, stage)?;
        if stage.is_some() {
            let flags = self.validated_backing_flags()?;
            mount_lease::readonly::validate_flags(flags).map_err(PhysicalRootError::mount)?;
        }
        Ok(())
    }

    fn check_observation_authority(
        &self,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        stage: Option<super::repository_io::physical_roots::StagedWorkspaceRead<'_>>,
    ) -> Result<(), PhysicalRootError> {
        if let Some(stage) = stage {
            if !stage.authorizes(self, scope) || scope.workspace() != self.reservation.workspace() {
                return Err(PhysicalRootError::SourceService(
                    SourceServiceError::ForeignScope,
                ));
            }
            check_bank(scope, &self.resources)?;
            check(scope, active)?;
            self.check_staged_state()
        } else {
            self.check_origin(scope, active)
        }
    }

    pub fn observe(
        &self,
        demands: &[PathObservationDemand],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<PathObservationEpoch, PhysicalRootError> {
        self.observe_inner(demands, scope, active, None, None, None, None)
            .map_err(|error| error.error)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::runtime) fn observe_with_archive_digests<'root>(
        &'root self,
        demands: &[PathObservationDemand],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        certificate: Option<&PathObservationEpoch>,
        stage: Option<super::repository_io::physical_roots::StagedWorkspaceRead<'_>>,
        output: Option<super::repository_io::physical_roots::PhysicalObservationOutput<'_>>,
        reduction: Option<&mut ObservationReductionCredit>,
    ) -> Result<(PathObservationEpoch, PendingArchiveDigestReceipts<'root>), PhysicalObservationError>
    {
        let mut pending = PendingArchiveDigestReceipts::new(self);
        let observations = self.observe_inner(
            demands,
            scope,
            active,
            Some((&mut pending, certificate)),
            stage,
            output,
            reduction,
        )?;
        Ok((observations, pending))
    }

    pub(in crate::runtime) fn compare_with_archive_digests<'root>(
        &'root self,
        demands: &[PathObservationDemand],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        certificate: &PathObservationEpoch,
        stage: Option<super::repository_io::physical_roots::StagedWorkspaceRead<'_>>,
    ) -> Result<(bool, PendingArchiveDigestReceipts<'root>), PhysicalObservationError> {
        let mut pending = PendingArchiveDigestReceipts::new(self);
        let unchanged = self.read_observation(
            demands,
            scope,
            active,
            Some((&mut pending, Some(certificate))),
            stage,
            None,
            None,
            |owner, tracking, _, _| {
                super::path_observation::rooted::compare_sealed_general(
                    owner,
                    demands,
                    tracking,
                    certificate,
                )
            },
        )?;
        Ok((unchanged, pending))
    }

    pub(in crate::runtime) fn publish_archive_digests(
        &self,
        pending: PendingArchiveDigestReceipts<'_>,
    ) {
        pending.publish(self);
    }

    #[allow(clippy::too_many_arguments)]
    fn observe_inner(
        &self,
        demands: &[PathObservationDemand],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        tracking: Option<(
            &mut PendingArchiveDigestReceipts<'_>,
            Option<&PathObservationEpoch>,
        )>,
        stage: Option<super::repository_io::physical_roots::StagedWorkspaceRead<'_>>,
        output: Option<super::repository_io::physical_roots::PhysicalObservationOutput<'_>>,
        reduction: Option<&mut ObservationReductionCredit>,
    ) -> Result<PathObservationEpoch, PhysicalObservationError> {
        self.read_observation(
            demands,
            scope,
            active,
            tracking,
            stage,
            output,
            reduction,
            |owner, tracking, output, loan| {
                super::path_observation::rooted::observe_sealed_general(
                    owner, demands, tracking, output, loan,
                )
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn read_observation<T>(
        &self,
        demands: &[PathObservationDemand],
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
        tracking: Option<(
            &mut PendingArchiveDigestReceipts<'_>,
            Option<&PathObservationEpoch>,
        )>,
        stage: Option<super::repository_io::physical_roots::StagedWorkspaceRead<'_>>,
        output: Option<super::repository_io::physical_roots::PhysicalObservationOutput<'_>>,
        mut reduction: Option<&mut ObservationReductionCredit>,
        read_result: impl FnOnce(
            &SealedGeneralObservation<'_>,
            Option<(
                &mut PendingArchiveDigestReceipts<'_>,
                Option<&PathObservationEpoch>,
            )>,
            Option<super::repository_io::physical_roots::PhysicalObservationOutput<'_>>,
            Option<&RootedObservationReadPhase<'_>>,
        ) -> Result<T, RootedObservationError>,
    ) -> Result<T, PhysicalObservationError> {
        use PhysicalObservationPhase as Phase;

        self.check_observation_authority(scope, active, stage)
            .map_err(PhysicalObservationError::at(Phase::Authority))?;
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        let read_credit_eligible =
            output
                .as_ref()
                .zip(reduction.as_deref())
                .is_some_and(|(output, reduction)| {
                    scope
                        .command_resources()
                        .is_some_and(|bank| Arc::ptr_eq(bank, &self.resources))
                        && reduction.same_bank_bytes(&self.resources) != 0
                        && output.covered_bytes(scope, demands) != 0
                });
        #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
        let read_credit_eligible = false;
        let controls = std::mem::size_of::<(WorkspaceRead<'_>, SealedGeneralObservation<'_>)>()
            + if read_credit_eligible {
                super::path_observation::rooted::RootedReadBatchScratch::COMMAND_CONTROL_BYTES
            } else {
                0
            };
        let credit = observation::RootedObservationCredit::new(&self.resources, scope, controls)
            .map_err(PhysicalObservationError::at(Phase::Custody))?;
        let preflight = credit
            .fd_metadata_using(reduction.as_deref_mut())
            .map_err(PhysicalObservationError::at(Phase::Preflight))?;
        let (read, flags) = (|| -> Result<_, PhysicalRootError> {
            let read = self.read_view()?;
            let flags = read.validate()?;
            if stage.is_some() {
                mount_lease::readonly::validate_flags(flags).map_err(PhysicalRootError::mount)?;
            }
            Ok((read, flags))
        })()
        .map_err(PhysicalObservationError::at(Phase::Preflight))?;
        // Only the consuming finalizer can authorize a Process backing. A
        // read-only detached view alone cannot qualify either mode.
        let tracking = tracking.filter(|_| {
            self.has_frozen_content_backing()
                && mount_lease::readonly::validate_flags(flags).is_ok()
        });
        let tracked = tracking.is_some();
        let owner = SealedGeneralObservation::new(&read, scope, active, stage)
            .map_err(PhysicalObservationError::at(Phase::Preflight))?;
        drop(preflight);
        let loan = credit.read_phase(
            &owner,
            reduction.as_deref_mut().filter(|_| read_credit_eligible),
        );
        let result = read_result(&owner, tracking, output, loan.as_ref())
            .map_err(PhysicalRootError::Observation)
            .map_err(PhysicalObservationError::at(Phase::Read))?;
        drop(loan);
        (|| -> Result<_, PhysicalRootError> {
            let _validation = credit.fd_metadata_using(reduction)?;
            let flags = read.validate()?;
            if tracked || stage.is_some() {
                mount_lease::readonly::validate_flags(flags).map_err(PhysicalRootError::mount)?;
            }
            self.check_observation_authority(scope, active, stage)
        })()
        .map_err(PhysicalObservationError::at(Phase::Recheck))?;
        Ok(result)
    }

    fn has_frozen_content_backing(&self) -> bool {
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if self.frozen_process.is_some() {
            return true;
        }
        self.mode == RepositoryWorkspaceMode::Archive && self.frozen_archive_quota.is_some()
    }
    pub fn open_member(
        self: &Arc<Self>,
        relative: &str,
        scope: &Arc<SourceServiceScope>,
        active: &dyn Fn() -> bool,
    ) -> Result<RepositoryRootReader, PhysicalRootError> {
        reader::open(self, relative, scope, active, None, None)
    }
    fn validate_backing(&self) -> Result<(), PhysicalRootError> {
        self.validated_backing_flags().map(|_| ())
    }
    fn read_view(&self) -> Result<WorkspaceRead<'_>, PhysicalRootError> {
        WorkspaceRead::new(self)
    }
    fn file_identity(&self) -> RootIdentity {
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if let Some(archive) = &self.archive_overlay {
            return RootIdentity {
                mount: archive.read_mount,
                ..self.identity
            };
        }
        self.identity
    }
    fn validated_backing_flags(&self) -> Result<u64, PhysicalRootError> {
        self.read_view()?.validate()
    }
    fn validate_read_file(&self, file: &File) -> Result<u64, PhysicalRootError> {
        let (identity, flags) = self.backing_for_view(file)?;
        if identity != self.file_identity() {
            return Err(PhysicalRootError::RootIdentity);
        }
        self.backing
            .matches_data(&self.resources, self.mode, self.frozen_archive_quota)?;
        Ok(flags)
    }
    fn backing_for_view(&self, view: &File) -> Result<(RootIdentity, u64), PhysicalRootError> {
        #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
        if let Some(archive) = &self.archive_overlay {
            return archive.checked_view(view);
        }
        backing_identity_and_flags_for_quota(view, self.native_quota())
    }
}

fn check_origin(
    original: &Arc<SourceServiceScope>,
    supplied: &Arc<SourceServiceScope>,
    active: &dyn Fn() -> bool,
) -> Result<(), PhysicalRootError> {
    if !Arc::ptr_eq(original, supplied) {
        return Err(PhysicalRootError::SourceService(
            SourceServiceError::ForeignScope,
        ));
    }
    check(original, active)
}

fn check_bank(
    scope: &SourceServiceScope,
    resources: &Arc<RepositoryRootResources>,
) -> Result<(), PhysicalRootError> {
    #[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
    if scope
        .command_resources()
        .is_some_and(|bank| !Arc::ptr_eq(bank, resources))
    {
        return Err(PhysicalRootError::SourceService(
            SourceServiceError::ForeignScope,
        ));
    }
    #[cfg(not(all(target_arch = "x86_64", target_pointer_width = "64")))]
    let _ = (scope, resources);
    Ok(())
}

fn backing_identity(
    file: &File,
    mode: RepositoryWorkspaceMode,
) -> Result<RootIdentity, PhysicalRootError> {
    backing_identity_for_quota(file, quota(mode))
}
fn backing_identity_for_quota(
    file: &File,
    expected: (u64, u64),
) -> Result<RootIdentity, PhysicalRootError> {
    backing_identity_and_flags_for_quota(file, expected).map(|(identity, _)| identity)
}

fn backing_identity_and_flags_for_quota(
    file: &File,
    expected: (u64, u64),
) -> Result<(RootIdentity, u64), PhysicalRootError> {
    let fd = file.as_raw_fd();
    let stat = nix::sys::stat::fstat(file).map_err(io::Error::from)?;
    if stat.st_mode & libc::S_IFMT != libc::S_IFDIR || stat.st_ino != 1 {
        return Err(PhysicalRootError::RootIdentity);
    }
    // A bind of a subdirectory can itself have MOUNT_ROOT; inode1 is required
    // too. Unsupported statx attributes/mount identity fail closed.
    let mut extended = std::mem::MaybeUninit::<libc::statx>::zeroed();
    let rc = unsafe {
        libc::statx(
            fd,
            c"".as_ptr(),
            libc::AT_EMPTY_PATH | libc::AT_SYMLINK_NOFOLLOW,
            libc::STATX_BASIC_STATS | libc::STATX_MNT_ID,
            extended.as_mut_ptr(),
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error().into());
    }
    let extended = unsafe { extended.assume_init() };
    let root_attr = libc::STATX_ATTR_MOUNT_ROOT as u64;
    let required = libc::STATX_MNT_ID | libc::STATX_INO | libc::STATX_TYPE;
    if extended.stx_mask & required != required
        || extended.stx_mnt_id == 0
        || extended.stx_attributes_mask & root_attr == 0
        || extended.stx_attributes & root_attr == 0
        || extended.stx_ino != stat.st_ino
        || extended.stx_mode as libc::mode_t & libc::S_IFMT != libc::S_IFDIR
    {
        return Err(PhysicalRootError::RootIdentity);
    }
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    let status = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || status < 0 {
        return Err(io::Error::last_os_error().into());
    }
    if flags & libc::FD_CLOEXEC == 0
        || status & libc::O_ACCMODE != libc::O_RDONLY
        || status & libc::O_PATH != 0
    {
        return Err(PhysicalRootError::Backing);
    }
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    let mut fs = std::mem::MaybeUninit::<libc::statfs>::zeroed();
    let mut vfs = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    if unsafe { libc::fstatfs(fd, fs.as_mut_ptr()) } != 0
        || unsafe { libc::fstatvfs(fd, vfs.as_mut_ptr()) } != 0
    {
        return Err(io::Error::last_os_error().into());
    }
    let fs = unsafe { fs.assume_init() };
    let vfs = unsafe { vfs.assume_init() };
    let (bytes, inodes) = expected;
    if page != 4096
        || fs.f_type != libc::TMPFS_MAGIC
        || fs.f_bsize != 4096
        || vfs.f_frsize != 4096
        || vfs.f_bsize != 4096
        || (vfs.f_blocks as u64).checked_mul(vfs.f_frsize as u64) != Some(bytes)
        || vfs.f_files as u64 != inodes
        || vfs.f_bfree > vfs.f_blocks
        || vfs.f_ffree > vfs.f_files
    {
        return Err(PhysicalRootError::Backing);
    }
    Ok((
        RootIdentity {
            device: stat.st_dev as u64,
            inode: stat.st_ino as u64,
            mount: extended.stx_mnt_id,
        },
        vfs.f_flag as u64,
    ))
}

#[cfg(test)]
mod native_fixture;
#[cfg(test)]
mod native_tests;
#[cfg(test)]
fn admit_archive_digest_cache_for_test(
    resources: &Arc<RepositoryRootResources>,
) -> Option<ArchiveDigestReceipts> {
    ArchiveDigestReceipts::admit_initial_rows_for_test(resources)
}

#[cfg(test)]
mod tests;

#[cfg(all(target_arch = "x86_64", target_pointer_width = "64"))]
pub(super) fn run_process_helper() -> i32 {
    mount_lease::helper::run()
}
